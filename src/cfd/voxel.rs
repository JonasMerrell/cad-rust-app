//! Parts to voxels: which cells of a grid are inside a part, and where a part's surface cuts the
//! lattice links between cells (with the CAD face it cuts them on).

use glam::DVec3;
use rayon::prelude::*;

/// A box of cubic cells. Positions in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Centre of cell (0, 0, 0).
    pub origin: DVec3,
    /// Cell size.
    pub h: f64,
    pub n: [usize; 3],
}

impl Grid {
    /// The grid of `h` cells covering `lo`..`hi`.
    pub fn covering(lo: DVec3, hi: DVec3, h: f64) -> Grid {
        let size = hi - lo;
        let n = [0, 1, 2].map(|a| ((size[a] / h).ceil() as usize).max(1));
        // centred on the box
        let span = DVec3::new(n[0] as f64, n[1] as f64, n[2] as f64) * h;
        let origin = (lo + hi) / 2.0 - span / 2.0 + DVec3::splat(h / 2.0);
        Grid { origin, h, n }
    }
    pub fn cells(&self) -> usize {
        self.n[0] * self.n[1] * self.n[2]
    }
    pub fn idx(&self, x: usize, y: usize, z: usize) -> usize {
        x + self.n[0] * (y + self.n[1] * z)
    }
    pub fn xyz(&self, i: usize) -> [usize; 3] {
        [i % self.n[0], (i / self.n[0]) % self.n[1], i / (self.n[0] * self.n[1])]
    }
    pub fn centre(&self, i: usize) -> DVec3 {
        let p = self.xyz(i);
        self.origin + DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64) * self.h
    }
    /// The cell holding a point (None: outside the grid).
    pub fn cell_at(&self, p: DVec3) -> Option<usize> {
        let q = (p - self.origin) / self.h + DVec3::splat(0.5);
        if q.min_element() < 0.0 {
            return None;
        }
        let c = [q.x as usize, q.y as usize, q.z as usize];
        (c[0] < self.n[0] && c[1] < self.n[1] && c[2] < self.n[2]).then(|| self.idx(c[0], c[1], c[2]))
    }
    pub fn lo(&self) -> DVec3 {
        self.origin - DVec3::splat(self.h / 2.0)
    }
    pub fn hi(&self) -> DVec3 {
        self.origin + DVec3::new(self.n[0] as f64, self.n[1] as f64, self.n[2] as f64) * self.h - DVec3::splat(self.h / 2.0)
    }
}

/// No part in this cell.
pub const EMPTY: u32 = u32::MAX;

/// The part (index into the bodies) each cell's centre is inside, by counting surface crossings along
/// x for each row of cells, part by part. Closed surfaces are assumed; rows are nudged off the cell
/// centres by a tiny amount so they don't run along mesh edges.
pub fn solid(grid: &Grid, tris: &[[DVec3; 3]], body: &[u32]) -> Vec<u32> {
    let [nx, ny, nz] = grid.n;
    let h = grid.h;
    let (ey, ez) = (h * 1.37e-6, h * 2.71e-6);
    let row_y = |j: usize| grid.origin.y + j as f64 * h + ey;
    let row_z = |k: usize| grid.origin.z + k as f64 * h + ez;
    // the crossings of each row (x, body)
    let mut rows: Vec<Vec<(f64, u32)>> = vec![Vec::new(); ny * nz];
    for (t, &b) in tris.iter().zip(body) {
        let (ylo, yhi) = (t[0].y.min(t[1].y).min(t[2].y), t[0].y.max(t[1].y).max(t[2].y));
        let (zlo, zhi) = (t[0].z.min(t[1].z).min(t[2].z), t[0].z.max(t[1].z).max(t[2].z));
        let j0 = (((ylo - grid.origin.y) / h).floor().max(0.0)) as usize;
        let j1 = (((yhi - grid.origin.y) / h).ceil().max(0.0) as usize).min(ny.saturating_sub(1));
        let k0 = (((zlo - grid.origin.z) / h).floor().max(0.0)) as usize;
        let k1 = (((zhi - grid.origin.z) / h).ceil().max(0.0) as usize).min(nz.saturating_sub(1));
        if j0 > j1 || k0 > k1 {
            continue;
        }
        // barycentric coordinates in the yz projection
        let (a, bb, c) = (t[0], t[1], t[2]);
        let d = (bb.y - a.y) * (c.z - a.z) - (c.y - a.y) * (bb.z - a.z);
        if d.abs() < 1e-300 {
            continue;
        }
        for k in k0..=k1 {
            let z = row_z(k);
            for j in j0..=j1 {
                let y = row_y(j);
                let l1 = ((y - a.y) * (c.z - a.z) - (c.y - a.y) * (z - a.z)) / d;
                let l2 = ((bb.y - a.y) * (z - a.z) - (y - a.y) * (bb.z - a.z)) / d;
                if l1 < 0.0 || l2 < 0.0 || l1 + l2 > 1.0 {
                    continue;
                }
                let x = a.x + l1 * (bb.x - a.x) + l2 * (c.x - a.x);
                rows[j + ny * k].push((x, b));
            }
        }
    }
    let mut out = vec![EMPTY; grid.cells()];
    out.par_chunks_mut(nx).zip(rows.par_iter_mut()).for_each(|(row, hits)| {
        hits.sort_by(|p, q| p.1.cmp(&q.1).then(p.0.total_cmp(&q.0)));
        for g in hits.chunk_by(|p, q| p.1 == q.1) {
            for pair in g.chunks(2) {
                if pair.len() < 2 {
                    break;
                }
                let i0 = ((pair[0].0 - grid.origin.x) / h).ceil().max(0.0) as usize;
                let i1 = (((pair[1].0 - grid.origin.x) / h).floor() + 1.0).clamp(0.0, nx as f64) as usize;
                for c in row.iter_mut().take(i1).skip(i0) {
                    if *c == EMPTY {
                        *c = pair[0].1;
                    }
                }
            }
        }
    });
    out
}

/// Triangles binned on a coarse grid, for finding where short segments cross the surface.
pub struct Bins<'a> {
    tris: &'a [[DVec3; 3]],
    lo: DVec3,
    size: f64,
    n: [usize; 3],
    bins: Vec<Vec<u32>>,
}

impl<'a> Bins<'a> {
    pub fn new(tris: &'a [[DVec3; 3]], lo: DVec3, hi: DVec3, size: f64) -> Bins<'a> {
        let n = [0, 1, 2].map(|a| (((hi[a] - lo[a]) / size).ceil() as usize).clamp(1, 1024));
        let mut bins = vec![Vec::new(); n[0] * n[1] * n[2]];
        for (i, t) in tris.iter().enumerate() {
            let tl = t[0].min(t[1]).min(t[2]);
            let th = t[0].max(t[1]).max(t[2]);
            let (Some(a), Some(b)) = (Self::cell(lo, size, n, tl, false), Self::cell(lo, size, n, th, false)) else { continue };
            for z in a[2]..=b[2] {
                for y in a[1]..=b[1] {
                    for x in a[0]..=b[0] {
                        bins[x + n[0] * (y + n[1] * z)].push(i as u32);
                    }
                }
            }
        }
        Bins { tris, lo, size, n, bins }
    }
    fn cell(lo: DVec3, size: f64, n: [usize; 3], p: DVec3, strict: bool) -> Option<[usize; 3]> {
        let q = (p - lo) / size;
        if strict && (q.min_element() < 0.0 || q.x >= n[0] as f64 || q.y >= n[1] as f64 || q.z >= n[2] as f64) {
            return None;
        }
        Some([0, 1, 2].map(|a| (q[a].floor().max(0.0) as usize).min(n[a] - 1)))
    }
    /// The first crossing of the segment p → p + d: its fraction along the segment and the triangle.
    pub fn first_hit(&self, p: DVec3, d: DVec3) -> Option<(f64, u32)> {
        let a = Self::cell(self.lo, self.size, self.n, p.min(p + d), false)?;
        let b = Self::cell(self.lo, self.size, self.n, p.max(p + d), false)?;
        let mut best: Option<(f64, u32)> = None;
        for z in a[2]..=b[2] {
            for y in a[1]..=b[1] {
                for x in a[0]..=b[0] {
                    for &ti in &self.bins[x + self.n[0] * (y + self.n[1] * z)] {
                        if let Some(t) = segment_tri(p, d, &self.tris[ti as usize]) {
                            if best.is_none_or(|b| t < b.0) {
                                best = Some((t, ti));
                            }
                        }
                    }
                }
            }
        }
        best
    }
}

/// Möller-Trumbore: where p + t d (0 ≤ t ≤ 1) crosses the triangle.
fn segment_tri(p: DVec3, d: DVec3, t: &[DVec3; 3]) -> Option<f64> {
    let e1 = t[1] - t[0];
    let e2 = t[2] - t[0];
    let pv = d.cross(e2);
    let det = e1.dot(pv);
    if det.abs() < 1e-18 {
        return None;
    }
    let inv = 1.0 / det;
    let s = p - t[0];
    let u = s.dot(pv) * inv;
    if !(-1e-9..=1.0 + 1e-9).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < -1e-9 || u + v > 1.0 + 1e-9 {
        return None;
    }
    let tt = e2.dot(q) * inv;
    (-1e-9..=1.0 + 1e-9).contains(&tt).then_some(tt.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed box as triangles.
    pub fn cuboid(lo: DVec3, hi: DVec3) -> Vec<[DVec3; 3]> {
        let c = |i: usize| DVec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        quads.iter().flat_map(|q| [[c(q[0]), c(q[1]), c(q[2])], [c(q[0]), c(q[2]), c(q[3])]]).collect()
    }

    #[test]
    fn box_fills_its_cells() {
        let tris = cuboid(DVec3::new(1.0, 2.0, 3.0), DVec3::new(5.0, 6.0, 7.0));
        let g = Grid::covering(DVec3::ZERO, DVec3::splat(10.0), 0.5);
        let s = solid(&g, &tris, &vec![0; tris.len()]);
        let n = s.iter().filter(|c| **c == 0).count();
        // 4 mm / 0.5 mm = 8 cells a side
        assert_eq!(n, 8 * 8 * 8);
        let bins = Bins::new(&tris, g.lo(), g.hi(), 1.0);
        let (t, _) = bins.first_hit(DVec3::new(0.0, 4.0, 5.0), DVec3::new(2.0, 0.0, 0.0)).unwrap();
        assert!((t - 0.5).abs() < 1e-12);
        assert!(bins.first_hit(DVec3::new(0.0, 4.0, 5.0), DVec3::new(0.5, 0.0, 0.0)).is_none());
    }
}
