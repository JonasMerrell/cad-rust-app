//! Finished flow studies kept on disk, so a study solved once isn't solved again when the document is
//! opened next time (or by the next `rcad run`). The same pattern as `cam_sim_cache`: an entry is named
//! by a key hashing the solver's format, the study's flow settings and the parts' triangles, so a stale
//! entry is never used; folders are the build cache's (`build_cache::dirs_for`) `cfd` subfolder,
//! trimmed to [`LIMIT`], least recently used first. `RCAD_NO_BUILD_CACHE=1` turns it off.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use glam::DVec3;

use super::study::{Flow, FlowResult};
use super::voxel::Grid;
use crate::fea::Input;

/// Bump when the solver's results change.
const FORMAT: u32 = 2;
pub const SUB: &str = "cfd";
const EXT: &str = "flow.gz";
const MAGIC: &[u8; 8] = b"RCADCFD1";
const LIMIT: u64 = 2 << 30;

pub fn dirs_for(doc: Option<&Path>) -> Vec<PathBuf> {
    crate::build_cache::dirs_for(doc).iter().map(|d| d.join(SUB)).collect()
}

/// The key of a flow study on these parts. `gpu`: the device class (their results differ in the last digits).
pub fn key(flow: &Flow, input: &Input, gpu: bool) -> u64 {
    use std::hash::Hasher;
    let mut h = crate::cam_sim_cache::Fnv::default();
    h.write(format!("rcad cfd {FORMAT} {}\n", if gpu { "gpu" } else { "cpu" }).as_bytes());
    h.write(serde_json::to_string(flow).unwrap_or_default().as_bytes());
    h.write(&(input.tris.len() as u64).to_le_bytes());
    for (t, (f, b)) in input.tris.iter().zip(input.face.iter().zip(&input.body)) {
        for p in t {
            for x in p.to_array() {
                h.write(&x.to_bits().to_le_bytes());
            }
        }
        h.write(&f.to_le_bytes());
        h.write(&b.to_le_bytes());
    }
    h.write(format!("{:?}", input.bodies).as_bytes());
    h.finish().max(1)
}

fn file_name(key: u64) -> String {
    format!("{key:016x}.{EXT}")
}

pub fn load(dirs: &[PathBuf], key: u64) -> Option<FlowResult> {
    if !crate::build_cache::enabled() {
        return None;
    }
    let name = file_name(key);
    for p in dirs.iter().map(|d| d.join(&name)).filter(|p| p.is_file()) {
        let Some(r) = read(&p, key) else { continue };
        if let Ok(f) = std::fs::File::options().append(true).open(&p) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Some(r);
    }
    None
}

fn read(path: &Path, key: u64) -> Option<FlowResult> {
    let file = std::fs::File::open(path).ok()?;
    let mut b = vec![];
    flate2::read::GzDecoder::new(std::io::BufReader::new(file)).read_to_end(&mut b).ok()?;
    decode(&b, key)
}

fn encode(r: &FlowResult, key: u64) -> Vec<u8> {
    let g = r.grid();
    let mut b = Vec::new();
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&key.to_le_bytes());
    let meta = serde_json::to_vec(r).unwrap_or_default();
    b.extend_from_slice(&(meta.len() as u64).to_le_bytes());
    b.extend_from_slice(&meta);
    for x in g.origin.to_array().into_iter().chain([g.h]) {
        b.extend_from_slice(&x.to_le_bytes());
    }
    for n in g.n {
        b.extend_from_slice(&(n as u64).to_le_bytes());
    }
    b.extend_from_slice(&r.kind);
    for v in &r.vel {
        for x in v {
            b.extend_from_slice(&x.to_le_bytes());
        }
    }
    for x in &r.p {
        b.extend_from_slice(&x.to_le_bytes());
    }
    b
}

fn decode(b: &[u8], key: u64) -> Option<FlowResult> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Option<&[u8]> {
        let s = b.get(at..at + n)?;
        at += n;
        Some(s)
    };
    if take(8)? != MAGIC || take(8)? != key.to_le_bytes() {
        return None;
    }
    let ml = u64::from_le_bytes(take(8)?.try_into().ok()?) as usize;
    let mut r: FlowResult = serde_json::from_slice(take(ml)?).ok()?;
    let mut f = || -> Option<f64> { Some(f64::from_le_bytes(take(8)?.try_into().ok()?)) };
    let (ox, oy, oz, h) = (f()?, f()?, f()?, f()?);
    let mut n = [0usize; 3];
    for c in n.iter_mut() {
        *c = u64::from_le_bytes(take(8)?.try_into().ok()?) as usize;
    }
    let cells = n[0].checked_mul(n[1])?.checked_mul(n[2])?;
    r.kind = take(cells)?.to_vec();
    let fl = take(cells * 12)?;
    r.vel = fl.chunks_exact(12).map(|c| [0, 1, 2].map(|k| f32::from_le_bytes(c[4 * k..4 * k + 4].try_into().unwrap()))).collect();
    let pl = take(cells * 4)?;
    r.p = pl.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
    r.grid = Some(Grid { origin: DVec3::new(ox, oy, oz), h, n });
    Some(r)
}

/// Keep a finished study under `key` in the first of `dirs`.
pub fn store(dirs: &[PathBuf], key: u64, r: &FlowResult) {
    if !crate::build_cache::enabled() {
        return;
    }
    let Some(dir) = dirs.first() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let path = dir.join(file_name(key));
    let tmp = dir.join(format!(".{}.tmp{}", file_name(key), std::process::id()));
    let ok = (|| -> std::io::Result<()> {
        let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(&tmp)?, flate2::Compression::fast());
        gz.write_all(&encode(r, key))?;
        gz.finish()?;
        std::fs::rename(&tmp, &path)
    })();
    if ok.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    trim(dir, LIMIT);
}

fn trim(dir: &Path, limit: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut e: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(EXT))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    e.sort();
    let mut total: u64 = e.iter().map(|x| x.1).sum();
    for (_, len, p) in e {
        if total <= limit {
            break;
        }
        let _ = std::fs::remove_file(p);
        total = total.saturating_sub(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let r = FlowResult {
            grid: Some(Grid { origin: DVec3::new(1.0, 2.0, 3.0), h: 0.5, n: [2, 1, 2] }),
            units: super::super::study::Units { dx: 5e-4, dt: 1e-6, rho: 1.2, nu: 1.5e-5 },
            kind: vec![0, 1, 0, 2],
            vel: vec![[1.0, 2.0, 3.0], [0.0; 3], [4.0, 5.0, 6.0], [0.0; 3]],
            p: vec![1.5, 0.0, -2.5, 0.0],
            ports: vec![],
            forces: vec![],
            max_speed_m_s: 8.7,
            max_speed_at: [1.0, 2.0, 3.0],
            steps: 10,
            simulated_s: 1e-5,
            seconds: 0.1,
            device: "CPU".into(),
            converged: true,
            cells: 4,
            fluid_cells: 2,
            lattice_speed: 0.05,
            warnings: vec![],
            history: vec![(1.0, vec![2.0])],
            force_history: vec![vec![[1.0, 2.0, 3.0]]],
        };
        let back = decode(&encode(&r, 42), 42).unwrap();
        assert_eq!(back, r);
        assert!(decode(&encode(&r, 42), 43).is_none());
    }
}
