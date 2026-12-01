//! The surface of what is left of the stock (`cam_hd::Field`) in a box, at a chosen spacing: surface nets
//! on a grid in the part's coordinates, the grid's crossings found by bisection on the exact material test
//! (so every vertex is on the surface to a thousandth of the spacing), normals from the exact cuts.
//!
//! Only blocks of the grid the surface can pass through are looked at: a block every setup's cuts stay
//! clear of (inside the stock) or that one setup's cut takes whole is skipped, from the least and most each
//! setup's envelope reaches over the block's shadow.

use glam::{DVec2, DVec3};

use crate::cam_hd::{EnvMap, Field, NONE, shadow};

/// A vertex on the box's own faces (a section through the material where the box cuts it).
pub const CAP: u32 = u32::MAX - 1;

#[derive(Clone, Debug, Default)]
pub struct HdMesh {
    pub pos: Vec<[f32; 3]>,
    pub nrm: Vec<[f32; 3]>,
    /// The move that cut the surface at each vertex (global index), NONE for the stock's own faces, CAP for
    /// the box's.
    pub by: Vec<u32>,
    pub idx: Vec<u32>,
}

impl HdMesh {
    pub fn triangles(&self) -> usize {
        self.idx.len() / 3
    }

    /// The enclosed volume (for a closed surface).
    #[cfg(test)]
    pub fn volume(&self) -> f64 {
        let p = |i: u32| DVec3::from(self.pos[i as usize].map(|v| v as f64));
        self.idx.chunks(3).map(|t| p(t[0]).dot(p(t[1]).cross(p(t[2])))).sum::<f64>() / 6.0
    }
}

/// Cells per side of a block.
const B: usize = 8;
/// Grid points per side of an envelope tile.
const T: usize = 8;

/// The least and most of an envelope over tiles of T × T grid points, widened by how much it changes between
/// neighbouring points there (the cuts are convex between grid points, and the steepest change bounds how far
/// they dip between them).
struct Bounds {
    tx: usize,
    ty: usize,
    lo: Vec<f32>,
    hi: Vec<f32>,
}

impl Bounds {
    fn new(m: &EnvMap) -> Bounds {
        let tx = m.nx.div_ceil(T);
        let ty = m.ny.div_ceil(T);
        let mut lo = vec![f32::INFINITY; tx * ty];
        let mut hi = vec![f32::NEG_INFINITY; tx * ty];
        for bj in 0..ty {
            for bi in 0..tx {
                let (mut a, mut b, mut step) = (f32::INFINITY, f32::NEG_INFINITY, 0.0f32);
                // one point further each way, so a tile's bounds cover the cells to its neighbours
                let j0 = (bj * T).saturating_sub(1);
                let i0 = (bi * T).saturating_sub(1);
                for j in j0..((bj + 1) * T + 1).min(m.ny) {
                    for i in i0..((bi + 1) * T + 1).min(m.nx) {
                        let z = m.z[j * m.nx + i];
                        a = a.min(z);
                        b = b.max(z);
                        if i + 1 < m.nx {
                            let d = (m.z[j * m.nx + i + 1] - z).abs();
                            if d.is_finite() {
                                step = step.max(d);
                            }
                        }
                        if j + 1 < m.ny {
                            let d = (m.z[(j + 1) * m.nx + i] - z).abs();
                            if d.is_finite() {
                                step = step.max(d);
                            }
                        }
                    }
                }
                let k = bj * tx + bi;
                let pad = step * 1.5 + 1e-3;
                lo[k] = a - pad;
                hi[k] = b + pad;
            }
        }
        Bounds { tx, ty, lo, hi }
    }

    /// The least and most over the grid's XY box `a`..`b`.
    fn over(&self, m: &EnvMap, a: DVec2, b: DVec2) -> (f32, f32) {
        let t = |v: f64, o: f64, n: usize| (((v - o) / m.h / T as f64).floor().max(0.0) as usize).min(n - 1);
        let (i0, i1) = (t(a.x, m.x0, self.tx), t(b.x, m.x0, self.tx));
        let (j0, j1) = (t(a.y, m.y0, self.ty), t(b.y, m.y0, self.ty));
        let mut out = (f32::INFINITY, f32::NEG_INFINITY);
        // outside the grid nothing is cut
        if b.x < m.x0 || b.y < m.y0 || a.x > m.x0 + (m.nx - 1) as f64 * m.h || a.y > m.y0 + (m.ny - 1) as f64 * m.h {
            return (f32::INFINITY, f32::INFINITY);
        }
        for j in j0..=j1 {
            for i in i0..=i1 {
                let k = j * self.tx + i;
                out.0 = out.0.min(self.lo[k]);
                out.1 = out.1.max(self.hi[k]);
            }
        }
        out
    }
}

/// A grid crossing: the point on the surface, and what cut it there.
#[derive(Clone, Copy)]
struct Cross {
    key: u64,
    p: [f32; 3],
    by: u32,
    /// The edge's low end is the material one.
    low: bool,
}

/// The surface of `f`'s material inside `lo`..`hi` (part coordinates) at spacing `h`. Where the box cuts through
/// material its faces close the surface (vertices marked CAP).
pub fn surface(f: &Field, lo: DVec3, hi: DVec3, h: f64) -> HdMesh {
    let (slo, shi) = f.job.stock;
    // the box, no bigger than the stock (and a cell round it, so the stock's faces are crossed)
    let blo = lo.max(slo - DVec3::splat(h));
    let bhi = hi.min(shi + DVec3::splat(h));
    let mut out = HdMesh::default();
    if !(bhi.x > blo.x && bhi.y > blo.y && bhi.z > blo.z) {
        return out;
    }
    // cells 0..c per axis (one more outside the box each way, its grid points forced to air), grid points 0..=c
    let c = [((bhi.x - blo.x) / h).ceil() as usize + 2, ((bhi.y - blo.y) / h).ceil() as usize + 2, ((bhi.z - blo.z) / h).ceil() as usize + 2];
    let n = [c[0] + 1, c[1] + 1, c[2] + 1];
    let o = blo - DVec3::splat(h);
    let at = |i: usize, j: usize, k: usize| o + DVec3::new(i as f64, j as f64, k as f64) * h;
    let inside = |p: DVec3| p.x >= blo.x - 1e-9 && p.y >= blo.y - 1e-9 && p.z >= blo.z - 1e-9 && p.x <= bhi.x + 1e-9 && p.y <= bhi.y + 1e-9 && p.z <= bhi.z + 1e-9;
    let mat = |p: DVec3| -> (bool, u32) {
        if !inside(p) {
            return (false, CAP);
        }
        f.material(p)
    };
    let bounds: Vec<Bounds> = f.maps.iter().map(Bounds::new).collect();
    let nb = [c[0].div_ceil(B), c[1].div_ceil(B), c[2].div_ceil(B)];
    let total = nb[0] * nb[1] * nb[2];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let key = |i: usize, j: usize, k: usize, axis: usize| (((k * n[1] + j) * n[0] + i) * 3 + axis) as u64;
    let busy = std::sync::atomic::AtomicUsize::new(0);
    let crossings: Vec<Cross> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..threads)
            .map(|_| {
                sc.spawn(|| {
                    let mut mine: Vec<Cross> = vec![];
                    let w = B + 1;
                    let mut vals: Vec<(bool, u32)> = vec![(false, NONE); w * w * w];
                    loop {
                        let b = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if b >= total {
                            break;
                        }
                        let s0 = [(b % nb[0]) * B, ((b / nb[0]) % nb[1]) * B, (b / (nb[0] * nb[1])) * B];
                        let s1 = [(s0[0] + B).min(c[0]), (s0[1] + B).min(c[1]), (s0[2] + B).min(c[2])];
                        if !mixed(f, &bounds, at(s0[0], s0[1], s0[2]), at(s1[0], s1[1], s1[2]), (blo, bhi)) {
                            continue;
                        }
                        busy.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let ix = |i: usize, j: usize, k: usize| ((k - s0[2]) * w + (j - s0[1])) * w + (i - s0[0]);
                        for k in s0[2]..=s1[2] {
                            for j in s0[1]..=s1[1] {
                                for i in s0[0]..=s1[0] {
                                    vals[ix(i, j, k)] = mat(at(i, j, k));
                                }
                            }
                        }
                        // the edges this block owns: from its grid points, but not those on its far faces (the next
                        // block's) unless the grid ends there
                        let own = |v: usize, d: usize, along: bool| if along { v < s1[d] } else { v < s1[d] || s1[d] == c[d] };
                        for k in s0[2]..=s1[2] {
                            for j in s0[1]..=s1[1] {
                                for i in s0[0]..=s1[0] {
                                    let here = vals[ix(i, j, k)];
                                    for axis in 0..3 {
                                        if !(own(i, 0, axis == 0) && own(j, 1, axis == 1) && own(k, 2, axis == 2)) {
                                            continue;
                                        }
                                        let (ii, jj, kk) = (i + (axis == 0) as usize, j + (axis == 1) as usize, k + (axis == 2) as usize);
                                        let there = vals[ix(ii, jj, kk)];
                                        if here.0 == there.0 {
                                            continue;
                                        }
                                        // bisect, `a` on the material side
                                        let (mut a, mut z, mut by) = if here.0 { (at(i, j, k), at(ii, jj, kk), there.1) } else { (at(ii, jj, kk), at(i, j, k), here.1) };
                                        for _ in 0..12 {
                                            let m = (a + z) * 0.5;
                                            let r = mat(m);
                                            if r.0 {
                                                a = m;
                                            } else {
                                                z = m;
                                                by = r.1;
                                            }
                                        }
                                        let p = (a + z) * 0.5;
                                        mine.push(Cross { key: key(i, j, k, axis), p: [p.x as f32, p.y as f32, p.z as f32], by, low: here.0 });
                                    }
                                }
                            }
                        }
                    }
                    mine
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let mut crossings = crossings;
    if std::env::var("CAD_TIME").is_ok() {
        eprintln!("hd surface: {total} blocks, {} looked at, {} crossings", busy.into_inner(), crossings.len());
    }
    crossings.sort_unstable_by_key(|c| c.key);
    // the cells round each crossing edge get a vertex: the mean of their crossings
    let cell_key = |i: usize, j: usize, k: usize| ((k * c[1] + j) * c[0] + i) as u64;
    let mut cells: Vec<u64> = Vec::with_capacity(crossings.len() * 2);
    let decode = |e: u64| {
        let axis = (e % 3) as usize;
        let q = (e / 3) as usize;
        let i = q % n[0];
        let j = (q / n[0]) % n[1];
        let k = q / (n[0] * n[1]);
        (i, j, k, axis)
    };
    // the four cells sharing an edge (some may be off the grid)
    let around = |i: usize, j: usize, k: usize, axis: usize| -> [Option<(usize, usize, usize)>; 4] {
        let (i, j, k) = (i as i64, j as i64, k as i64);
        let off: [(i64, i64, i64); 4] = match axis {
            0 => [(0, 0, 0), (0, -1, 0), (0, -1, -1), (0, 0, -1)],
            1 => [(0, 0, 0), (0, 0, -1), (-1, 0, -1), (-1, 0, 0)],
            _ => [(0, 0, 0), (-1, 0, 0), (-1, -1, 0), (0, -1, 0)],
        };
        off.map(|(a, b, d)| {
            let (x, y, z) = (i + a, j + b, k + d);
            (x >= 0 && y >= 0 && z >= 0 && (x as usize) < c[0] && (y as usize) < c[1] && (z as usize) < c[2]).then_some((x as usize, y as usize, z as usize))
        })
    };
    for x in &crossings {
        let (i, j, k, axis) = decode(x.key);
        for cell in around(i, j, k, axis).into_iter().flatten() {
            cells.push(cell_key(cell.0, cell.1, cell.2));
        }
    }
    cells.sort_unstable();
    cells.dedup();
    let find = |key: u64| crossings.binary_search_by_key(&key, |c| c.key).ok().map(|i| &crossings[i]);
    // each cell's vertex, in parallel
    let verts: Vec<([f32; 3], [f32; 3], u32)> = {
        let chunk = cells.len().div_ceil(threads).max(1);
        std::thread::scope(|sc| {
            let hs: Vec<_> = cells
                .chunks(chunk)
                .map(|part| {
                    sc.spawn(move || {
                        part.iter()
                            .map(|&ck| {
                                let i = (ck as usize) % c[0];
                                let j = (ck as usize / c[0]) % c[1];
                                let k = ck as usize / (c[0] * c[1]);
                                let mut sum = DVec3::ZERO;
                                let mut cnt = 0.0f64;
                                let mut by = NONE;
                                let mut caps = 0;
                                // the cell's 12 edges
                                for (a, b, d, axis) in [
                                    (0, 0, 0, 0),
                                    (0, 1, 0, 0),
                                    (0, 0, 1, 0),
                                    (0, 1, 1, 0),
                                    (0, 0, 0, 1),
                                    (1, 0, 0, 1),
                                    (0, 0, 1, 1),
                                    (1, 0, 1, 1),
                                    (0, 0, 0, 2),
                                    (1, 0, 0, 2),
                                    (0, 1, 0, 2),
                                    (1, 1, 0, 2),
                                ] {
                                    if let Some(x) = find(key(i + a, j + b, k + d, axis)) {
                                        sum += DVec3::new(x.p[0] as f64, x.p[1] as f64, x.p[2] as f64);
                                        cnt += 1.0;
                                        if x.by == CAP {
                                            caps += 1;
                                        } else if by == NONE || (x.by != NONE && x.by < by) {
                                            by = x.by;
                                        }
                                    }
                                }
                                let p = sum / cnt.max(1.0);
                                // a vertex on the box's faces only when all its crossings are
                                let by = if caps as f64 == cnt { CAP } else { by };
                                let nrm = if by == CAP { cap_normal(p, blo, bhi) } else { f.normal(p, by, h * 0.25) };
                                ([p.x as f32, p.y as f32, p.z as f32], [nrm.x as f32, nrm.y as f32, nrm.z as f32], by)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
        })
    };
    out.pos = verts.iter().map(|v| v.0).collect();
    out.nrm = verts.iter().map(|v| v.1).collect();
    out.by = verts.iter().map(|v| v.2).collect();
    // a quad round each crossing edge, facing from the material out
    let vid = |c: (usize, usize, usize)| cells.binary_search(&cell_key(c.0, c.1, c.2)).ok().map(|i| i as u32);
    for x in &crossings {
        let (i, j, k, axis) = decode(x.key);
        let q = around(i, j, k, axis);
        let ids: Vec<u32> = q.iter().filter_map(|c| c.and_then(vid)).collect();
        if ids.len() != 4 {
            continue;
        }
        let (a, b, c2, d) = (ids[0], ids[1], ids[2], ids[3]);
        let quad = if x.low { [a, b, c2, a, c2, d] } else { [a, d, c2, a, c2, b] };
        out.idx.extend(quad);
    }
    out
}

/// Whether the surface may pass through the block `lo`..`hi`: not when it is out of the box or the stock, all
/// cut away by one setup, or clear of every setup's cuts inside the stock.
fn mixed(f: &Field, bounds: &[Bounds], lo: DVec3, hi: DVec3, bx: (DVec3, DVec3)) -> bool {
    let (slo, shi) = f.job.stock;
    let (alo, ahi) = (slo.max(bx.0), shi.min(bx.1));
    // all outside the stock and box
    if hi.x < alo.x || hi.y < alo.y || hi.z < alo.z || lo.x > ahi.x || lo.y > ahi.y || lo.z > ahi.z {
        return false;
    }
    let inside = lo.x > alo.x && lo.y > alo.y && lo.z > alo.z && hi.x < ahi.x && hi.y < ahi.y && hi.z < ahi.z;
    let mut clear = inside;
    for (si, m) in f.maps.iter().enumerate() {
        let rot = f.job.setups[si].rot;
        let (a, b) = shadow(rot, lo, hi);
        let (zlo, zhi) = (0..8)
            .map(|c| (rot * DVec3::new([lo.x, hi.x][c & 1], [lo.y, hi.y][(c >> 1) & 1], [lo.z, hi.z][(c >> 2) & 1])).z)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |s, z| (s.0.min(z), s.1.max(z)));
        let (elo, ehi) = bounds[si].over(m, a, b);
        // all above this setup's cut: gone
        if ehi.is_finite() && zlo as f32 > ehi {
            return false;
        }
        if (zhi as f32) >= elo || f.undercuts_near(si, a, b) {
            clear = false;
        }
    }
    !clear
}

fn cap_normal(p: DVec3, lo: DVec3, hi: DVec3) -> DVec3 {
    let d = [p.x - lo.x, hi.x - p.x, p.y - lo.y, hi.y - p.y, p.z - lo.z, hi.z - p.z];
    let k = (0..6).min_by(|a, b| d[*a].abs().total_cmp(&d[*b].abs())).unwrap();
    [-DVec3::X, DVec3::X, -DVec3::Y, DVec3::Y, -DVec3::Z, DVec3::Z][k]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cam::{Tool, ToolKind};
    use crate::cam_hd::{Cutter, Job, Seg, Setup};
    use glam::DMat3;

    #[test]
    fn a_slotted_block_is_closed_and_has_the_right_volume() {
        let t = Tool { id: 1, kind: ToolKind::Ball, diameter: 6.0, flute_length: 20.0, stickout: 30.0, ..Default::default() };
        let mut s = Setup { rot: DMat3::IDENTITY, segs: vec![], first: 0, path_ops: vec![1], path_intended: vec![false], secs: vec![] };
        for (a, b) in [
            (DVec3::new(-5.0, 10.0, 15.0), DVec3::new(-5.0, 10.0, 8.0)),
            (DVec3::new(-5.0, 10.0, 8.0), DVec3::new(45.0, 10.0, 8.0)),
            (DVec3::new(45.0, 10.0, 8.0), DVec3::new(45.0, 10.0, 15.0)),
        ] {
            s.segs.push(Seg { a, b, cutter: 0, path: 0 });
        }
        let job = Job { stock: (DVec3::ZERO, DVec3::new(40.0, 20.0, 10.0)), setups: vec![s], cutters: vec![Cutter::new(&t)] };
        let f = Field::new(&job, job.total(), job.stock.0, job.stock.1, 0.2);
        let m = surface(&f, DVec3::splat(-100.0), DVec3::splat(100.0), 0.2);
        // the slot: a ball r 3 with its centre 1 below the top: the cross-section is the circle's cap above z = 10
        let (r, c) = (3.0f64, 1.0f64);
        let cap = r * r * (c / r).acos() - c * (r * r - c * c).sqrt();
        let want = 40.0 * 20.0 * 10.0 - cap * 40.0;
        let v = m.volume();
        assert!((v - want).abs() / want < 2e-3, "{v} vs {want} ({} triangles)", m.triangles());
        // every vertex on the surface to well under the spacing: on the stock's faces or the slot's round
        for (p, by) in m.pos.iter().zip(&m.by) {
            let p = DVec3::from(p.map(|v| v as f64));
            // (away from the slot's ends, where surface nets rounds the corner with the stock's face within a cell)
            if *by == 1 && p.x > 0.4 && p.x < 39.6 && p.z < 9.8 {
                let d = DVec2::new(p.y - 10.0, p.z - 11.0).length();
                assert!((d - 3.0).abs() < 0.02, "{p} {d}");
            }
        }
    }
}
