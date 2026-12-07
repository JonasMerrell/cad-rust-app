//! Built geometry kept between sessions, so opening a document (or a project someone exported)
//! doesn't regenerate every Part Studio.
//!
//! A Part Studio's rebuild result (meshes, edges, frames, feature status) is stored under a key
//! that hashes the app version and the studio's whole document (and every studio's, when it
//! derives parts from another). Any change to the document gives another key, so a stale entry
//! is never used: only the studios that changed are rebuilt.
//!
//! Entries live in the project folder (`<project>/.rcad-cache/`), so a project ZIP carries them,
//! or in the user's cache folder for documents that aren't in a project folder. They are written
//! when the document is saved, and as studios finish building while the document has no unsaved
//! changes (so a document opened once opens quickly the next time). A project's folder keeps only
//! the entries of the document as saved; the user cache is trimmed to [`USER_LIMIT`].
//!
//! `RCAD_NO_BUILD_CACHE=1` turns it off; `RCAD_BUILD_CACHE` moves the user cache.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::doc::{Document, Op};
use crate::kernel::RebuildResult;

/// Bump when the kernel's output changes in a way the app version doesn't capture.
const FORMAT: u32 = 3;
/// The cache folder inside a project folder.
pub const DIR: &str = ".rcad-cache";
pub const EXT: &str = "part.gz";
/// Entries before [`EXT`] (gzipped JSON), removed when the folder is pruned.
const OLD_EXT: &str = "json.gz";
/// What an entry starts with (unpacked), then its key.
pub const MAGIC: &[u8; 8] = b"RCADPRT1";
/// Most the user cache may hold before the oldest entries go.
const USER_LIMIT: u64 = 2 << 30;

/// Entries still being written in the background.
static WRITING: AtomicUsize = AtomicUsize::new(0);

pub fn enabled() -> bool {
    std::env::var_os("RCAD_NO_BUILD_CACHE").is_none_or(|v| v.is_empty() || v == "0")
}

/// Whether the studio brings in parts from other studios (its result then depends on them too).
pub fn derives(doc: &Document) -> bool {
    doc.features.iter().any(|f| matches!(f.op, Op::Derived { .. }))
}

/// FNV-1a, 64 bit: stable across builds and platforms (unlike `DefaultHasher`).
struct Fnv(u64);

impl Write for Fnv {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        for b in buf {
            self.0 ^= *b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The key of a studio's rebuild result. `studios` gives the JSON of every Part Studio (as
/// sent to the kernel), asked for only when `doc` derives parts from them. Never 0.
pub fn key(doc: &Document, studios: impl FnOnce() -> String) -> u64 {
    let mut h = Fnv(0xcbf2_9ce4_8422_2325);
    let _ = write!(h, "rcad {} build {FORMAT}\n", env!("CARGO_PKG_VERSION"));
    let _ = serde_json::to_writer(&mut h, &*keyed(doc));
    if derives(doc) {
        let _ = h.write_all(b"\nstudios\n");
        let text = studios();
        // the studios as the kernel gets them, each as it is keyed
        match serde_json::from_str::<Vec<Document>>(&text) {
            Ok(docs) => docs.iter().for_each(|d| {
                let _ = serde_json::to_writer(&mut h, &*keyed(d));
                let _ = h.write_all(b"\n");
            }),
            Err(_) => {
                let _ = h.write_all(text.as_bytes());
            }
        }
    }
    h.0.max(1)
}

/// A studio as its key sees it: without what doesn't change the geometry (notes, the view filter), and
/// with sketch frames to 1e-9. A sketch's frame is written back from each build, which can give it again a
/// bit off in its last digit; the kernel works it out from the sketch's plane and only shows the stored
/// one for a sketch whose plane is gone. Unrounded, saving a document gave it new keys and the next
/// computer (and the next session here) built it again.
fn keyed(doc: &Document) -> std::borrow::Cow<'_, Document> {
    let round = |v: &mut [f64; 3]| v.iter_mut().for_each(|x| *x = (*x * 1e9).round() / 1e9 + 0.0);
    let frames = doc.features.iter().any(|f| matches!(f.op, Op::Sketch { .. }));
    if doc.notes.is_empty() && doc.view.is_default() && !frames {
        return std::borrow::Cow::Borrowed(doc);
    }
    let mut d = Document { notes: vec![], view: Default::default(), ..doc.clone() };
    for f in &mut d.features {
        if let Op::Sketch { frame, .. } = &mut f.op {
            for v in [&mut frame.origin, &mut frame.x, &mut frame.y, &mut frame.normal] {
                round(v);
            }
        }
    }
    std::borrow::Cow::Owned(d)
}

fn file_name(key: u64) -> String {
    format!("{key:016x}.{EXT}")
}

fn key_of(name: &str) -> Option<u64> {
    let hex = name.strip_suffix(&format!(".{EXT}"))?;
    (hex.len() == 16).then(|| u64::from_str_radix(hex, 16).ok()).flatten()
}

/// The user's cache folder for documents outside project folders.
pub fn user_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("RCAD_BUILD_CACHE").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .or_else(|| home().map(|h| h.join(".cache")))?;
    Some(base.join("cad-rust-app").join("builds"))
}

/// Where to look for a document's entries, the folder written to first. A document in a
/// project folder (or next to a cache folder) uses that cache, and the user cache as well, for
/// entries made before it was moved there; any other uses the user cache.
pub fn dirs_for(doc: Option<&Path>) -> Vec<PathBuf> {
    if !enabled() {
        return vec![];
    }
    let mut dirs = vec![];
    if let Some(doc) = doc {
        // a project folder, or a folder that has a cache already (a project imported next to
        // another of the same name lands in "<name> 2" and keeps its document's name)
        let dir = if crate::project::is_project_folder(doc) { crate::project::folder_of(doc) } else { doc.parent().filter(|d| d.join(DIR).is_dir()).map(Path::to_path_buf) };
        dirs.extend(dir.map(|d| d.join(DIR)));
    }
    dirs.extend(user_dir());
    dirs
}

/// The entry for `key`, if one of `dirs` has it.
pub fn find(dirs: &[PathBuf], key: u64) -> Option<PathBuf> {
    let name = file_name(key);
    dirs.iter().map(|d| d.join(&name)).find(|p| p.is_file())
}

/// Read an entry (None when it is damaged, another key's or from an incompatible build).
pub fn load(path: &Path, key: u64) -> Option<RebuildResult> {
    let file = std::fs::File::open(path).ok()?;
    let mut b = vec![];
    flate2::read::GzDecoder::new(std::io::BufReader::new(file)).read_to_end(&mut b).ok()?;
    let mut r = decode(&b, key)?;
    r.key = key;
    Some(r)
}

/// An entry, unpacked: [`MAGIC`], the key, the result as JSON without its meshes (`u64` length first), then
/// the meshes as raw little-endian numbers, each array its length (`u64`) then its items: per body the
/// positions, normals, indices, triangle faces and each edge's points; then each curve's points. Binary,
/// so the meshes read back bit for bit and quickly; the rest is small, and JSON keeps its serde attributes.
fn encode_raw(r: &RebuildResult) -> Vec<u8> {
    let mut rest = r.clone();
    let mut bulk = vec![];
    let n = |b: &mut Vec<u8>, n: usize| b.extend((n as u64).to_le_bytes());
    for body in &mut rest.bodies {
        for a in [std::mem::take(&mut body.positions), std::mem::take(&mut body.normals)] {
            n(&mut bulk, a.len());
            a.iter().for_each(|x| bulk.extend(x.to_bits().to_le_bytes()));
        }
        for a in [std::mem::take(&mut body.indices), std::mem::take(&mut body.tri_face)] {
            n(&mut bulk, a.len());
            a.iter().for_each(|x| bulk.extend(x.to_le_bytes()));
        }
        for e in &mut body.edges {
            pts(&mut bulk, &std::mem::take(&mut e.pts));
        }
    }
    for c in &mut rest.curves {
        pts(&mut bulk, &std::mem::take(&mut c.pts));
    }
    let json = serde_json::to_vec(&rest).unwrap_or_default();
    let mut out = Vec::with_capacity(24 + json.len() + bulk.len());
    out.extend(MAGIC);
    out.extend(r.key.to_le_bytes());
    n(&mut out, json.len());
    out.extend(json);
    out.extend(bulk);
    out
}

fn pts(b: &mut Vec<u8>, p: &[[f32; 3]]) {
    b.extend((p.len() as u64).to_le_bytes());
    p.iter().flatten().for_each(|x| b.extend(x.to_bits().to_le_bytes()));
}

fn decode(b: &[u8], key: u64) -> Option<RebuildResult> {
    // lengths are checked against what is left, so a damaged entry is a miss
    struct Rd<'a>(&'a [u8]);
    impl<'a> Rd<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            (self.0.len() >= n).then(|| {
                let (a, rest) = self.0.split_at(n);
                self.0 = rest;
                a
            })
        }
        fn len(&mut self, item: usize) -> Option<usize> {
            let n = u64::from_le_bytes(self.take(8)?.try_into().ok()?) as usize;
            (n.checked_mul(item)? <= self.0.len()).then_some(n)
        }
        fn words(&mut self) -> Option<Vec<u32>> {
            let n = self.len(4)?;
            Some(self.take(n * 4)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
        }
        fn floats(&mut self) -> Option<Vec<f32>> {
            Some(self.words()?.into_iter().map(f32::from_bits).collect())
        }
        fn pts(&mut self) -> Option<Vec<[f32; 3]>> {
            let n = self.len(12)?;
            Some(self.take(n * 12)?.chunks_exact(12).map(|c| std::array::from_fn(|i| f32::from_bits(u32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap())))).collect())
        }
    }
    let mut rd = Rd(b);
    if rd.take(8)? != MAGIC || rd.take(8)? != key.to_le_bytes() {
        return None;
    }
    let json_len = rd.len(1)?;
    let mut out: RebuildResult = serde_json::from_slice(rd.take(json_len)?).ok()?;
    for body in &mut out.bodies {
        body.positions = rd.floats()?;
        body.normals = rd.floats()?;
        body.indices = rd.words()?;
        body.tri_face = rd.words()?;
        for e in &mut body.edges {
            e.pts = rd.pts()?;
        }
    }
    for c in &mut out.curves {
        c.pts = rd.pts()?;
    }
    rd.0.is_empty().then_some(out)
}

fn encode(r: &RebuildResult) -> std::io::Result<Vec<u8>> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&encode_raw(r))?;
    gz.finish()
}

/// Write `r` under its key into `dir` (now; see [`store`] for the background version).
pub fn store_now(dir: &Path, r: &RebuildResult) -> std::io::Result<()> {
    if r.key == 0 {
        return Ok(());
    }
    let path = dir.join(file_name(r.key));
    if path.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        // not for version control: it is remade from the document
        let _ = std::fs::write(&ignore, "# rCAD's built geometry, remade from the document when missing\n*\n");
    }
    let bytes = encode(r)?;
    // a name of its own, so two writers of the same entry don't trip over each other
    static N: AtomicUsize = AtomicUsize::new(0);
    let tmp = dir.join(format!(".{:016x}.{}.{}.tmp", r.key, std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let res = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Write `r` under its key into `dir` on a background thread (unless it is there already).
pub fn store(dir: &Path, r: &RebuildResult) {
    if r.key == 0 || dir.join(file_name(r.key)).is_file() {
        return;
    }
    let (dir, r) = (dir.to_path_buf(), r.clone());
    WRITING.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        if let Err(e) = store_now(&dir, &r) {
            log::warn!("could not cache built geometry in {}: {e}", dir.display());
        }
        WRITING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Wait (up to `limit`) for background writes to finish, e.g. before a project is exported.
pub fn wait_written(limit: std::time::Duration) {
    let start = std::time::Instant::now();
    while WRITING.load(Ordering::SeqCst) > 0 && start.elapsed() < limit {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Entries in `dir` (key, path, size, modified).
fn entries(dir: &Path) -> Vec<(u64, PathBuf, u64, std::time::SystemTime)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.filter_map(|e| e.ok())
        .filter_map(|e| {
            let k = key_of(&e.file_name().to_string_lossy())?;
            let m = e.metadata().ok()?;
            Some((k, e.path(), m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)))
        })
        .collect()
}

/// Remove entries of the format before this one (gzipped JSON), which nothing reads any more.
fn drop_old(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.strip_suffix(&format!(".{OLD_EXT}")).is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit())) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Remove a project's entries other than `keep` (the studios of the document as saved).
pub fn prune_project(dir: &Path, keep: &HashSet<u64>) {
    drop_old(dir);
    for (k, p, _, _) in entries(dir) {
        if !keep.contains(&k) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Trim the user cache to `limit` bytes, oldest entries first.
pub fn prune_user(dir: &Path, limit: u64) {
    drop_old(dir);
    let mut all = entries(dir);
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

/// The keys of every studio in `docs` (the workspace's Part Studios, as sent to the kernel).
pub fn keys(docs: &[Document]) -> Vec<u64> {
    let mut json: Option<String> = None;
    docs.iter().map(|d| key(d, || json.get_or_insert_with(|| serde_json::to_string(docs).unwrap_or_default()).clone())).collect()
}

/// After a save to `doc_path`: store every studio result that matches the document as saved,
/// then drop entries the project no longer needs.
pub fn saved(app: &crate::app::App, doc_path: &Path) {
    let dirs = dirs_for(Some(doc_path));
    let Some(dir) = dirs.first() else { return };
    let docs = app.studio_docs();
    let keys = keys(&docs);
    for (i, k) in keys.iter().enumerate() {
        let r = if i == app.cur_studio { Some(&app.result) } else { app.studio_results.get(&i) };
        if let Some(r) = r.filter(|r| r.key == *k) {
            store(dir, r);
        }
    }
    if dirs.len() > 1 {
        // a project folder: it keeps just what opening the saved document needs
        let keep: HashSet<u64> = keys.into_iter().collect();
        prune_project(dir, &keep);
    } else {
        prune_user(dir, USER_LIMIT);
    }
}

/// Drop the entries for `keys` from `dirs` (so the next rebuild really rebuilds).
pub fn forget(dirs: &[PathBuf], keys: &[u64]) {
    for d in dirs {
        for k in keys {
            let _ = std::fs::remove_file(d.join(file_name(*k)));
        }
    }
}

/// Entries a ZIP of a loose document (one outside a project folder) should carry, as
/// (file name, bytes): those of its studios found in the user cache.
pub fn entries_for(doc_path: &Path) -> Vec<(String, Vec<u8>)> {
    let Some(user) = user_dir().filter(|_| enabled()) else { return vec![] };
    let Ok(ws) = std::fs::read_to_string(doc_path).map_err(|e| e.to_string()).and_then(|s| crate::workspace::Workspace::from_json(&s)) else {
        return vec![];
    };
    let docs: Vec<Document> = ws.studios.into_iter().map(|s| s.doc).collect();
    let mut seen = HashSet::new();
    keys(&docs)
        .into_iter()
        .filter(|k| seen.insert(*k))
        .filter_map(|k| {
            let name = file_name(k);
            std::fs::read(user.join(&name)).ok().map(|b| (name, b))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio(len: &str) -> Document {
        let mut d = Document::default();
        d.variables.push(crate::doc::Variable { name: "len".into(), expr: len.into() });
        d
    }

    #[test]
    fn keys_follow_the_document() {
        let a = studio("10");
        let k = key(&a, String::new);
        assert_eq!(k, key(&a.clone(), String::new), "same document, same key");
        assert_ne!(k, key(&studio("11"), String::new), "an edit gives a new key");
        // stable through a save and reopen
        let ws = crate::workspace::Workspace { studios: vec![crate::workspace::Studio { name: "A".into(), doc: a }], ..Default::default() };
        let back = crate::workspace::Workspace::from_json(&ws.to_json()).unwrap();
        assert_eq!(key(&back.studios[0].doc, String::new), k);
        // other studios only matter to a studio deriving from them
        assert_eq!(keys(&[studio("10"), studio("1")])[0], keys(&[studio("10"), studio("2")])[0]);
        let mut d = studio("10");
        d.features.push(crate::doc::Feature { id: 1, name: "Derived 1".into(), suppressed: false, hidden: false, op: Op::Derived { studio: 1, bodies: vec![] } });
        assert_ne!(keys(&[d.clone(), studio("1")])[0], keys(&[d, studio("2")])[0]);
    }

    #[test]
    fn a_frame_a_bit_off_keeps_the_key() {
        let s = crate::sketch::Sketch::default();
        let mut a = studio("10");
        let top = crate::doc::Ref::OriginPlane { plane: crate::doc::OriginPlane::Top };
        a.insert("Sketch 1".into(), Op::Sketch { plane: top, sketch: s, frame: crate::sketch::Frame::TOP });
        let k = key(&a, String::new);
        let set = |d: &mut Document, f: &dyn Fn(&mut crate::sketch::Frame)| {
            for x in &mut d.features {
                if let Op::Sketch { frame, .. } = &mut x.op {
                    f(frame);
                }
            }
        };
        // written back from a build a bit off in its last digit: the same studio
        let mut b = a.clone();
        set(&mut b, &|fr| fr.normal[0] = 1.0469030674929673e-17);
        assert_eq!(key(&b, String::new), k);
        set(&mut b, &|fr| fr.origin[2] = -0.0);
        assert_eq!(key(&b, String::new), k);
        // moved: another
        set(&mut b, &|fr| fr.origin[2] = 1e-6);
        assert_ne!(key(&b, String::new), k);
        // and the same through the studios a derived part comes from
        let mut d = studio("1");
        d.features.push(crate::doc::Feature { id: 9, name: "Derived 1".into(), suppressed: false, hidden: false, op: Op::Derived { studio: 1, bodies: vec![] } });
        let (mut a2, mut b2) = (a.clone(), a.clone());
        set(&mut a2, &|fr| fr.x[1] = 1e-18);
        set(&mut b2, &|fr| fr.x[1] = -2e-17);
        assert_eq!(keys(&[d.clone(), a2])[0], keys(&[d.clone(), b2.clone()])[0]);
        set(&mut b2, &|fr| fr.x[1] = 0.01);
        assert_ne!(keys(&[d.clone(), a.clone()])[0], keys(&[d, b2])[0]);
    }

    #[test]
    fn numbers_survive_a_save_and_reopen() {
        // without serde_json's float_roundtrip some numbers read back a bit off, so a document saved on one
        // computer had other keys when opened on the next (and was built again)
        for x in [-51.519999999999996f64, 0.1 + 0.2, 1e-7 / 3.0, 123456.78901234567] {
            let back: f64 = serde_json::from_str(&serde_json::to_string(&x).unwrap()).unwrap();
            assert_eq!(back.to_bits(), x.to_bits(), "{x}");
        }
    }

    #[test]
    fn entries_come_back_bit_for_bit() {
        let mut r = RebuildResult::default();
        let edge = crate::kernel::EdgeInfo { pts: vec![[0.1, -0.0, f32::MIN_POSITIVE], [1e-30, 3.3, 7.0]], mid: [0.1 + 0.2, 0.0, -51.519999999999996], length: 1.0 / 3.0, ..Default::default() };
        r.bodies.push(crate::kernel::BodyMesh {
            name: "Part 1".into(),
            positions: vec![0.1, 1.5, -2.25, f32::EPSILON],
            normals: vec![0.0, -0.0, 1.0],
            indices: vec![0, 1, 2, u32::MAX],
            tri_face: vec![7],
            edges: vec![edge.clone(), Default::default()],
            volume: 12.345678901234567,
            ..Default::default()
        });
        r.bodies.push(Default::default());
        r.curves.push(crate::kernel::CurveMesh { feature: 3, pts: vec![[1.0, 2.0, 3.0]] });
        r.key = 0xfeed;
        let raw = encode_raw(&r);
        let back = decode(&raw, 0xfeed).unwrap();
        // every number bit for bit, the meshes and the rest
        let bits = |r: &RebuildResult| serde_json::to_string(&serde_json::to_value(r).unwrap()).unwrap();
        assert_eq!(bits(&back), bits(&r));
        assert_eq!(back.bodies[0].positions.iter().map(|x| x.to_bits()).collect::<Vec<_>>(), r.bodies[0].positions.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
        assert_eq!(back.bodies[0].normals[1].to_bits(), (-0.0f32).to_bits());
        assert_eq!(back.bodies[0].edges[0].pts, edge.pts);
        assert_eq!(back.curves[0].pts, vec![[1.0, 2.0, 3.0]]);
        // another key's, cut short or with more after it: a miss
        assert!(decode(&raw, 0xbeef).is_none());
        assert!(decode(&raw[..raw.len() - 1], 0xfeed).is_none());
        assert!(decode(&[raw.as_slice(), &[0]].concat(), 0xfeed).is_none());
        assert!(decode(b"RCADPRT1", 0xfeed).is_none());
    }

    #[test]
    fn store_find_load_prune() {
        let dir = std::env::temp_dir().join(format!("rcad-build-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = RebuildResult::default();
        r.bodies.push(crate::kernel::BodyMesh { name: "Part 1".into(), positions: vec![0.0, 1.5, -2.25], volume: 12.5, ..Default::default() });
        r.key = 0x1234;
        store_now(&dir, &r).unwrap();
        let p = find(&[dir.join("nope"), dir.clone()], 0x1234).expect("stored entry is found");
        let back = load(&p, 0x1234).unwrap();
        assert_eq!(back.key, 0x1234);
        assert_eq!(back.bodies[0].positions, vec![0.0, 1.5, -2.25]);
        assert_eq!(back.bodies[0].volume, 12.5);
        assert!(find(&[dir.clone()], 0x9999).is_none());
        // a damaged entry is a miss, not an error
        std::fs::write(dir.join(file_name(0x5555)), b"not gzip").unwrap();
        assert!(load(&dir.join(file_name(0x5555)), 0x5555).is_none());
        std::fs::write(dir.join("00000000000000aa.json.gz"), b"old").unwrap();
        prune_project(&dir, &[0x1234].into_iter().collect());
        assert!(!dir.join("00000000000000aa.json.gz").exists(), "the old format goes");
        assert!(find(&[dir.clone()], 0x5555).is_none());
        assert!(find(&[dir.clone()], 0x1234).is_some());
        prune_user(&dir, 0);
        assert!(find(&[dir.clone()], 0x1234).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
