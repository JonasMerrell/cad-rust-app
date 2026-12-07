//! Cache entries that travel between computers through the rCAD server (`serve.rs`, netdash's
//! receiver `capture/receiver/rcad_projects.py`, and `remote.rs` on the computers that open its
//! documents), so a Part Studio built, a setup's toolpaths generated or a simulation run on one
//! computer isn't worked out again on the next.
//!
//! The entries are the ones the caches keep beside a document, in its folder's `.rcad-cache`:
//!
//!     .rcad-cache/<hex16>.part.gz             Part Studio builds (`build_cache`)
//!     .rcad-cache/cam-build/<hex16>.build.gz  setups' toolpaths and stock (`cam_build_cache`)
//!     .rcad-cache/cam-ops/<hex16>.state.gz    simulation states and links (`cam_sim_saves`)
//!     .rcad-cache/cam-sim/<hex16>.sim.gz      finished simulations (`cam_sim_cache`)
//!
//! Every entry is named by the key of what it was made from, so one name always holds the same
//! content: entries are only ever added, never replaced. A server takes an entry only when its name
//! is one of the above (nothing else is reachable), it isn't bigger than [`MAX_ENTRY`], it is gzip
//! and, unpacked, starts as that kind of entry does: its magic, then the key of its name. Each folder's cache is kept under [`FOLDER_LIMIT`], least recently used first.

use std::io::Read;
use std::path::{Path, PathBuf};

/// The cache folder beside a document (`build_cache::DIR`).
pub const DIR: &str = crate::build_cache::DIR;
/// Biggest entry sent or taken.
pub const MAX_ENTRY: u64 = 64 << 20;
/// Most a folder's cache keeps on a server before the least recently used entries go.
pub const FOLDER_LIMIT: u64 = 2 << 30;
/// Most sent from one computer after one save or open (the rest goes next time).
pub const MAX_PUSH: u64 = 512 << 20;

/// The kinds of entry: (subfolder, "" for the folder itself; extension after `<hex16>.`; first bytes
/// unpacked, the key follows).
const KINDS: [(&str, &str, &[&[u8; 8]]); 4] = [
    ("", crate::build_cache::EXT, &[crate::build_cache::MAGIC]),
    (crate::cam_build_cache::SUB, "build.gz", &[b"RCADBLD1"]),
    (crate::cam_sim_saves::SUB, "state.gz", &[b"RCADOPS1", b"RCADMVS1"]),
    (crate::cam_sim_cache::SUB, "sim.gz", &[b"RCADSIM1"]),
];

fn hex16(s: &str) -> Option<u64> {
    (s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| u64::from_str_radix(s, 16).ok()).flatten()
}

/// What an entry's path (relative to the document's folder, `/`-separated) names: its subfolder
/// ("" for a Part Studio build) and key. None for anything that isn't a cache entry's path.
pub fn parse(rel: &str) -> Option<(&'static str, u64)> {
    let rest = rel.strip_prefix(DIR)?.strip_prefix('/')?;
    match rest.split('/').collect::<Vec<_>>()[..] {
        [name] => Some(("", hex16(name.strip_suffix(crate::build_cache::EXT)?.strip_suffix('.')?)?)),
        [sub, name] if !sub.is_empty() => {
            let (s, ext, _) = KINDS.iter().find(|k| k.0 == sub)?;
            Some((s, hex16(name.strip_suffix(ext)?.strip_suffix('.')?)?))
        }
        _ => None,
    }
}

/// Whether `rel` is a cache entry's path.
pub fn is_entry(rel: &str) -> bool {
    parse(rel).is_some()
}

/// Why `bytes` can't be the entry `rel`, or None when they can.
pub fn check(rel: &str, bytes: &[u8]) -> Option<String> {
    let Some((sub, key)) = parse(rel) else { return Some("that isn't a cache entry".into()) };
    if bytes.len() as u64 > MAX_ENTRY {
        return Some("the entry is too big".into());
    }
    if !bytes.starts_with(&[0x1f, 0x8b, 8]) {
        return Some("a cache entry is gzip".into());
    }
    let mut head = vec![];
    if flate2::read::GzDecoder::new(bytes).take(16).read_to_end(&mut head).is_err() {
        return Some("the entry isn't valid gzip".into());
    }
    let magics = KINDS.iter().find(|k| k.0 == sub).map(|k| k.2).unwrap_or(&[]);
    let ok = head.len() == 16 && magics.iter().any(|m| head[..8] == m[..]) && head[8..16] == key.to_le_bytes();
    (!ok).then(|| "that isn't this kind of cache entry, or not this one".into())
}

/// The entries in the cache folder `cache` (a folder's `.rcad-cache`): (path relative to the
/// folder holding it, file, size, modified), plain files only.
pub fn entries(cache: &Path) -> Vec<(String, PathBuf, u64, std::time::SystemTime)> {
    let mut out = vec![];
    let mut scan = |dir: &Path, prefix: String| {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.filter_map(|e| e.ok()) {
            let rel = format!("{prefix}/{}", e.file_name().to_string_lossy());
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if m.is_file() && is_entry(&rel) {
                out.push((rel, e.path(), m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)));
            }
        }
    };
    if std::fs::symlink_metadata(cache).is_ok_and(|m| m.is_dir()) {
        scan(cache, DIR.to_string());
        for (sub, _, _) in KINDS.iter().filter(|k| !k.0.is_empty()) {
            let d = cache.join(sub);
            if std::fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir()) {
                scan(&d, format!("{DIR}/{sub}"));
            }
        }
    }
    out
}

/// The file for entry `rel` in the folder `folder` (a document's folder), or None when `rel` isn't
/// an entry's path or a folder on the way is a link or not a folder.
pub fn file_in(folder: &Path, rel: &str) -> Option<PathBuf> {
    let (sub, _) = parse(rel)?;
    let mut d = folder.join(DIR);
    let bad = |d: &Path| std::fs::symlink_metadata(d).is_ok_and(|m| !m.is_dir());
    if bad(&d) {
        return None;
    }
    if !sub.is_empty() {
        d = d.join(sub);
        if bad(&d) {
            return None;
        }
    }
    let f = folder.join(rel);
    (!std::fs::symlink_metadata(&f).is_ok_and(|m| m.file_type().is_symlink())).then_some(f)
}

/// Put a checked entry in place (atomically; never over one that is there). False when it was there.
pub fn write(file: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    if file.exists() {
        return Ok(false);
    }
    let dir = file.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    // the cache folders stay out of version control, as the caches keep them
    for d in [dir, dir.parent().unwrap_or(dir)] {
        if d.file_name().is_some_and(|n| n == DIR || KINDS.iter().any(|k| n == k.0)) && !d.join(".gitignore").exists() {
            let _ = std::fs::write(d.join(".gitignore"), "# rCAD's caches, remade from the document when missing\n*\n");
        }
    }
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tmp = dir.join(format!(".sync.{}.{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let res = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, file));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map(|_| true)
}

/// Mark an entry as just used (it goes last when the folder is trimmed).
pub fn touch(file: &Path) {
    if let Ok(f) = std::fs::File::options().append(true).open(file) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// Trim a folder's cache (`cache`, its `.rcad-cache`) to `limit` bytes, least recently used first.
pub fn trim(cache: &Path, limit: u64) {
    let mut all = entries(cache);
    let mut total: u64 = all.iter().map(|e| e.2).sum();
    if total <= limit {
        return;
    }
    all.sort_by_key(|e| e.3);
    for (_, p, size, _) in all {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gz(b: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn only_entry_paths() {
        assert_eq!(parse(".rcad-cache/00000000000000ab.part.gz"), Some(("", 0xab)));
        assert_eq!(parse(".rcad-cache/cam-build/00000000000000ab.build.gz"), Some(("cam-build", 0xab)));
        assert_eq!(parse(".rcad-cache/cam-ops/00000000000000ab.state.gz"), Some(("cam-ops", 0xab)));
        assert_eq!(parse(".rcad-cache/cam-sim/00000000000000ab.sim.gz"), Some(("cam-sim", 0xab)));
        for bad in [
            ".rcad-cache/0000000000000ab.part.gz",
            ".rcad-cache/00000000000000ab.json.gz",
            ".rcad-cache/00000000000000AB.part.gz",
            ".rcad-cache/00000000000000ab.sim.gz",
            ".rcad-cache/cam-sim/00000000000000ab.part.gz",
            ".rcad-cache/cam-sim/../00000000000000ab.sim.gz",
            ".rcad-cache/../x/00000000000000ab.part.gz",
            ".rcad-cache/cam-x/00000000000000ab.sim.gz",
            ".rcad-cache/cam-sim/a/00000000000000ab.sim.gz",
            ".rcad-cache/.gitignore",
            ".rcad-chats/00000000000000ab.part.gz",
            "/.rcad-cache/00000000000000ab.part.gz",
            ".rcad-cache/cam-sim/.00000000000000ab.sim.gz",
            ".rcad-cache/cam-sim/00000000000000ab.xsim.gz",
        ] {
            assert!(!is_entry(bad), "{bad}");
        }
    }

    #[test]
    fn content_must_match() {
        let mut sim = b"RCADSIM1".to_vec();
        sim.extend(0xabu64.to_le_bytes());
        sim.extend([1, 2, 3]);
        assert_eq!(check(".rcad-cache/cam-sim/00000000000000ab.sim.gz", &gz(&sim)), None);
        // another key, another kind, not gzip
        assert!(check(".rcad-cache/cam-sim/00000000000000ac.sim.gz", &gz(&sim)).is_some());
        assert!(check(".rcad-cache/cam-build/00000000000000ab.build.gz", &gz(&sim)).is_some());
        assert!(check(".rcad-cache/cam-sim/00000000000000ab.sim.gz", &sim).is_some());
        let mut part = b"RCADPRT1".to_vec();
        part.extend(0xabu64.to_le_bytes());
        assert_eq!(check(".rcad-cache/00000000000000ab.part.gz", &gz(&part)), None);
        assert!(check(".rcad-cache/00000000000000ab.part.gz", &gz(b"{\"bodies\":[]}")).is_some());
        assert!(check(".rcad-cache/00000000000000ab.part.gz", &gz(&sim)).is_some());
        let mut moves = b"RCADMVS1".to_vec();
        moves.extend(0xabu64.to_le_bytes());
        assert_eq!(check(".rcad-cache/cam-ops/00000000000000ab.state.gz", &gz(&moves)), None);
    }

    #[test]
    fn write_list_trim() {
        let dir = std::env::temp_dir().join(format!("rcad-cache-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = file_in(&dir, ".rcad-cache/cam-sim/00000000000000ab.sim.gz").unwrap();
        assert!(write(&a, b"one").unwrap());
        assert!(!write(&a, b"two").unwrap(), "an entry is never replaced");
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        let b = file_in(&dir, ".rcad-cache/00000000000000ab.part.gz").unwrap();
        write(&b, b"twotwo").unwrap();
        std::fs::write(dir.join(DIR).join("notes.txt"), b"x").unwrap();
        assert!(dir.join(DIR).join(".gitignore").is_file() && dir.join(DIR).join("cam-sim").join(".gitignore").is_file());
        let mut got: Vec<String> = entries(&dir.join(DIR)).into_iter().map(|e| e.0).collect();
        got.sort();
        assert_eq!(got, vec![".rcad-cache/00000000000000ab.part.gz", ".rcad-cache/cam-sim/00000000000000ab.sim.gz"]);
        // the least recently used goes first
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().append(true).open(&b).unwrap().set_modified(old).unwrap();
        trim(&dir.join(DIR), 3);
        assert!(!b.exists() && a.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn no_links() {
        let dir = std::env::temp_dir().join(format!("rcad-cache-sync-ln-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
        std::fs::create_dir_all(dir.join("doc").join(DIR)).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("doc").join(DIR).join("cam-sim")).unwrap();
        assert!(file_in(&dir.join("doc"), ".rcad-cache/cam-sim/00000000000000ab.sim.gz").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
