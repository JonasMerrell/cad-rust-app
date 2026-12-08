//! Topology optimisation on a voxel grid.
//!
//! Density-based SIMP: every cell of the design space has a density x in [0, 1], its stiffness is
//! E·(e_min + (1 − e_min)·ρᵖ) where ρ is the density after a cone filter and (optionally) a
//! Heaviside projection, and the weighted compliance of the load cases is minimised for a given
//! fraction of the design space's volume with optimality-criteria updates.
//!
//! The grid's cells are identical 8-node bricks, so the stiffness matrix is never assembled: it is
//! applied cell by cell from one 24×24 element matrix scaled by each cell's stiffness, and solved
//! by conjugate gradients preconditioned with a geometric multigrid V-cycle. The coarse grids'
//! element matrices are the exact Galerkin products of the fine ones (trilinear interpolation is
//! local to a coarse cell), and the coarsest grid is factorised directly.
//!
//! Cells are `Design` (optimised), `Solid` (kept in: always density 1) or `Outside` (not part of
//! the body, or kept out: no material at all). Supports are fixed degrees of freedom, loads nodal
//! forces; the Simulation tab's Topology study voxelises a body and its faces into a `Problem`.

#![allow(dead_code)] // used by the Simulation tab's Topology study (next step)

use faer::linalg::solvers::Solve;
use faer::sparse::linalg::solvers::{Llt, SymbolicLlt};
use faer::sparse::{SparseColMatRef, SymbolicSparseColMatRef};
use faer::{Mat, Side};
use glam::DVec3;
use rayon::prelude::*;
use std::time::Instant;

/// What a grid cell is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// Not part of the design space: no material.
    Outside,
    /// Optimised.
    Design,
    /// Kept solid.
    Solid,
}

/// A box of `n` cubic cells of side `h` (mm) from `origin`. Cells are numbered x fastest, then y,
/// then z; nodes likewise on the (n + 1) lattice.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub n: [usize; 3],
    pub h: f64,
    pub origin: DVec3,
}

impl Grid {
    pub fn cells(&self) -> usize {
        self.n[0] * self.n[1] * self.n[2]
    }
    pub fn nodes(&self) -> usize {
        (self.n[0] + 1) * (self.n[1] + 1) * (self.n[2] + 1)
    }
    pub fn node(&self, i: usize, j: usize, k: usize) -> usize {
        i + (self.n[0] + 1) * (j + (self.n[1] + 1) * k)
    }
    pub fn cell(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.n[0] * (j + self.n[1] * k)
    }
    pub fn cell_ijk(&self, e: usize) -> [usize; 3] {
        [e % self.n[0], (e / self.n[0]) % self.n[1], e / (self.n[0] * self.n[1])]
    }
    pub fn node_ijk(&self, v: usize) -> [usize; 3] {
        let (px, py) = (self.n[0] + 1, self.n[1] + 1);
        [v % px, (v / px) % py, v / (px * py)]
    }
    pub fn centre(&self, e: usize) -> DVec3 {
        let [i, j, k] = self.cell_ijk(e);
        self.origin + DVec3::new(i as f64 + 0.5, j as f64 + 0.5, k as f64 + 0.5) * self.h
    }
    pub fn node_pos(&self, v: usize) -> DVec3 {
        let [i, j, k] = self.node_ijk(v);
        self.origin + DVec3::new(i as f64, j as f64, k as f64) * self.h
    }
    /// The 8 nodes of cell e, local node a = i + 2j + 4k.
    pub fn cell_nodes(&self, e: usize) -> [usize; 8] {
        let [i, j, k] = self.cell_ijk(e);
        let base = self.node(i, j, k);
        let (px, py) = (self.n[0] + 1, self.n[1] + 1);
        std::array::from_fn(|a| base + (a & 1) + px * ((a >> 1) & 1) + px * py * (a >> 2))
    }
}

/// Nodal forces (N, 3 per node) and the case's weight in the objective.
#[derive(Clone, Debug)]
pub struct LoadCase {
    pub force: Vec<f64>,
    pub weight: f64,
}

#[derive(Clone, Debug)]
pub struct Problem {
    pub grid: Grid,
    pub cells: Vec<Cell>,
    /// Young's modulus (MPa) and Poisson's ratio of the solid.
    pub e: f64,
    pub nu: f64,
    /// Fixed degrees of freedom, 3 per node.
    pub fixed: Vec<bool>,
    pub cases: Vec<LoadCase>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Material to keep, as a fraction of the design space (Design and Solid cells).
    pub volume_fraction: f64,
    /// SIMP penalty.
    pub penal: f64,
    /// Density filter radius, in cells.
    pub filter_radius: f64,
    /// Heaviside projection (η = 0.5), its sharpness doubling from 1 to `beta_max`.
    pub projection: bool,
    pub beta_max: f64,
    /// Iterations between doublings of β (it also doubles when the design settles).
    pub beta_every: usize,
    pub move_limit: f64,
    pub max_iter: usize,
    /// Stop when no density changes by more than this in an iteration.
    pub tol: f64,
    /// Stiffness of empty cells, as a fraction of the solid's.
    pub e_min: f64,
    /// Relative residual the CG solves stop at.
    pub cg_tol: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            volume_fraction: 0.3,
            penal: 3.0,
            filter_radius: 1.5,
            projection: false,
            beta_max: 16.0,
            beta_every: 40,
            move_limit: 0.2,
            max_iter: 200,
            tol: 0.01,
            e_min: 1e-9,
            cg_tol: 1e-6,
        }
    }
}

/// One design iteration.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub iter: usize,
    /// Weighted compliance Σ wᵢ fᵢ·uᵢ (N·mm) of the design the iteration analysed.
    pub compliance: f64,
    /// Its material volume fraction of the design space.
    pub volume: f64,
    /// Largest density change of the update.
    pub change: f64,
    pub beta: f64,
    /// CG iterations (all load cases).
    pub cg_iters: usize,
    pub seconds: f64,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    /// Physical density of every cell (0 outside).
    pub density: Vec<f32>,
    pub history: Vec<Step>,
    /// The design settled (at the final β) before `max_iter`.
    pub converged: bool,
    /// Compliance and volume fraction of `density`, analysed after the last update.
    pub compliance: f64,
    pub volume: f64,
}

// ---------------------------------------------------------------- element

/// Stiffness matrix (row-major 24×24, dofs 3a + c) of a cube of side h, E = 1, local node
/// a = i + 2j + 4k at (i, j, k)·h. 2×2×2 Gauss points integrate it exactly.
pub fn brick_stiffness(nu: f64, h: f64) -> [f64; 576] {
    let lam = nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
    let mu = 1.0 / (2.0 * (1.0 + nu));
    let g = 1.0 / 3f64.sqrt();
    let mut k = [0.0; 576];
    let det = (h / 2.0).powi(3);
    for gp in 0..8 {
        let xi = [if gp & 1 == 0 { -g } else { g }, if gp & 2 == 0 { -g } else { g }, if gp & 4 == 0 { -g } else { g }];
        // dN/dx for each node
        let mut dn = [[0.0; 3]; 8];
        for (a, d) in dn.iter_mut().enumerate() {
            let s = [if a & 1 == 0 { -1.0 } else { 1.0 }, if a & 2 == 0 { -1.0 } else { 1.0 }, if a & 4 == 0 { -1.0 } else { 1.0 }];
            let f = [1.0 + s[0] * xi[0], 1.0 + s[1] * xi[1], 1.0 + s[2] * xi[2]];
            for c in 0..3 {
                let mut v = s[c] / 8.0;
                for o in 0..3 {
                    if o != c {
                        v *= f[o];
                    }
                }
                d[c] = v * 2.0 / h;
            }
        }
        // B (6×24): εxx, εyy, εzz, γxy, γyz, γzx
        let mut b = [[0.0; 24]; 6];
        for a in 0..8 {
            let [dx, dy, dz] = dn[a];
            b[0][3 * a] = dx;
            b[1][3 * a + 1] = dy;
            b[2][3 * a + 2] = dz;
            b[3][3 * a] = dy;
            b[3][3 * a + 1] = dx;
            b[4][3 * a + 1] = dz;
            b[4][3 * a + 2] = dy;
            b[5][3 * a] = dz;
            b[5][3 * a + 2] = dx;
        }
        let mut d = [[0.0; 6]; 6];
        for r in 0..3 {
            for c in 0..3 {
                d[r][c] = lam + if r == c { 2.0 * mu } else { 0.0 };
            }
            d[r + 3][r + 3] = mu;
        }
        let mut db = [[0.0; 24]; 6];
        for r in 0..6 {
            for c in 0..24 {
                db[r][c] = (0..6).map(|q| d[r][q] * b[q][c]).sum();
            }
        }
        for r in 0..24 {
            for c in 0..24 {
                k[r * 24 + c] += det * (0..6).map(|q| b[q][r] * db[q][c]).sum::<f64>();
            }
        }
    }
    k
}

/// Trilinear weights from a coarse cell's 8 nodes to the nodes of its sub-cell s (s = i + 2j + 4k):
/// p[a][b] for fine local node a and coarse local node b.
fn sub_interp(s: usize) -> [[f64; 8]; 8] {
    let mut p = [[0.0; 8]; 8];
    for (a, row) in p.iter_mut().enumerate() {
        for (b, w) in row.iter_mut().enumerate() {
            let mut v = 1.0;
            for ax in 0..3 {
                let t = (((s >> ax) & 1) + ((a >> ax) & 1)) as f64 / 2.0;
                v *= if (b >> ax) & 1 == 1 { t } else { 1.0 - t };
            }
            *w = v;
        }
    }
    p
}

/// out += scale · Pᵀ K P, with P = p ⊗ I₃.
fn add_ptkp(k: &[f64; 576], p: &[[f64; 8]; 8], scale: f64, out: &mut [f64; 576]) {
    let mut t = [0.0; 576];
    for r in 0..24 {
        for c in 0..8 {
            for j in 0..3 {
                let mut v = 0.0;
                for d in 0..8 {
                    v += k[r * 24 + 3 * d + j] * p[d][c];
                }
                t[r * 24 + 3 * c + j] = v;
            }
        }
    }
    for b in 0..8 {
        for i in 0..3 {
            for c in 0..24 {
                let mut v = 0.0;
                for a in 0..8 {
                    v += p[a][b] * t[(3 * a + i) * 24 + c];
                }
                out[(3 * b + i) * 24 + c] += scale * v;
            }
        }
    }
}

// ---------------------------------------------------------------- multigrid solver

enum Mats {
    /// Fine grid: the unit matrix scaled per cell (0: no material).
    Scaled(Vec<f64>),
    /// Coarse grids: one Galerkin matrix per cell.
    Full(Vec<[f32; 576]>),
}

struct Level {
    n: [usize; 3],
    free: Vec<bool>,
    mats: Mats,
    dinv: Vec<f64>,
    /// Largest eigenvalue of D⁻¹A (estimated), for the Chebyshev smoother, and its eigenvector
    /// (the next design iteration's estimate starts from it).
    lmax: f64,
    eig: Vec<f64>,
}

struct Coarsest {
    map: Vec<usize>,
    col_ptr: Vec<usize>,
    row: Vec<usize>,
    /// Where each cell's matrix entry (a·24 + b) goes in the values (u32::MAX: nowhere).
    at: Vec<[u32; 576]>,
    symbolic: Option<SymbolicLlt<usize>>,
    llt: Option<Llt<usize, f64>>,
}

/// Galerkin multigrid hierarchy over a grid; `update` sets the cells' stiffness.
pub struct Solver {
    ke: Box<[f64; 576]>,
    /// Pᵀ KE P for each sub-cell, to build the first coarse level from scaled cells.
    q: Vec<[f64; 576]>,
    p: Vec<[[f64; 8]; 8]>,
    levels: Vec<Level>,
    coarse: Option<Coarsest>,
    /// Chebyshev smoothing degree (before and after the coarse correction).
    degree: usize,
    /// Coarsen while the level has more free dofs than this.
    coarse_dofs: usize,
}

const COARSE_DOFS: usize = 5_000;
/// Smallest piece of an element-wise loop worth handing to another thread.
const MIN_LEN: usize = 4096;

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.par_iter().zip(b).with_min_len(MIN_LEN).map(|(x, y)| x * y).sum()
}

fn axis_weights(i: usize) -> ([(usize, f64); 2], usize) {
    if i % 2 == 0 { ([(i / 2, 1.0), (0, 0.0)], 1) } else { ([((i - 1) / 2, 0.5), ((i + 1) / 2, 0.5)], 2) }
}

impl Solver {
    /// `fixed` (3 per node) and the cells with material decide which degrees of freedom are free.
    pub fn new(grid: &Grid, nu: f64, fixed: &[bool], has_material: &[bool]) -> Solver {
        let ke = Box::new(brick_stiffness(nu, grid.h));
        let p: Vec<_> = (0..8).map(sub_interp).collect();
        let q = p
            .iter()
            .map(|p| {
                let mut o = [0.0; 576];
                add_ptkp(&ke, p, 1.0, &mut o);
                o
            })
            .collect();
        let mut touched = vec![false; grid.nodes()];
        for e in 0..grid.cells() {
            if has_material[e] {
                for v in grid.cell_nodes(e) {
                    touched[v] = true;
                }
            }
        }
        let free = (0..3 * grid.nodes()).map(|d| touched[d / 3] && !fixed[d]).collect();
        let fine = Level { n: grid.n, free, mats: Mats::Scaled(vec![0.0; grid.cells()]), dinv: vec![], lmax: 0.0, eig: vec![] };
        Solver { ke, q, p, levels: vec![fine], coarse: None, degree: 3, coarse_dofs: COARSE_DOFS }
    }

    pub fn levels(&self) -> usize {
        self.levels.len()
    }

    /// Set each cell's stiffness scale (E of the cell; 0 for none) and rebuild the hierarchy.
    pub fn update(&mut self, scale: &[f64]) -> Result<(), String> {
        self.levels[0].mats = Mats::Scaled(scale.to_vec());
        let first = self.coarse.is_none();
        let mut l = 0;
        loop {
            let n = self.levels[l].n;
            let nfree = self.levels[l].free.iter().filter(|f| **f).count();
            let can = n.iter().all(|v| v % 2 == 0) && nfree > self.coarse_dofs;
            if !can {
                self.levels.truncate(l + 1);
                break;
            }
            let mats = self.galerkin(l);
            let cn = [n[0] / 2, n[1] / 2, n[2] / 2];
            if l + 1 < self.levels.len() {
                self.levels[l + 1].mats = Mats::Full(mats);
            } else {
                let nodes = (cn[0] + 1) * (cn[1] + 1) * (cn[2] + 1);
                let mut lv = Level { n: cn, free: vec![true; 3 * nodes], mats: Mats::Full(mats), dinv: vec![], lmax: 0.0, eig: vec![] };
                let d = self.diagonal(&lv);
                let dmax = d.iter().cloned().fold(0.0, f64::max);
                lv.free = d.iter().map(|v| *v > 1e-14 * dmax).collect();
                self.levels.push(lv);
            }
            l += 1;
        }
        for l in 0..self.levels.len() {
            let d = self.diagonal(&self.levels[l]);
            let lv = &self.levels[l];
            let dinv = d.iter().zip(&lv.free).map(|(d, f)| if *f && *d > 0.0 { 1.0 / d } else { 0.0 }).collect();
            self.levels[l].dinv = dinv;
            if l + 1 < self.levels.len() {
                let (lmax, eig) = self.estimate_lmax(l);
                self.levels[l].lmax = lmax;
                self.levels[l].eig = eig;
            }
        }
        if first || self.coarse.as_ref().map(|c| c.map.len() != self.levels.last().unwrap().free.len()).unwrap_or(true) {
            self.coarse = Some(self.coarse_pattern());
        }
        self.factor_coarse()
    }

    /// The element matrix of cell e on level l, with fixed dofs masked (None: empty cell).
    fn element(&self, l: usize, e: usize) -> Option<[f64; 576]> {
        let lv = &self.levels[l];
        match &lv.mats {
            Mats::Scaled(s) => {
                if s[e] == 0.0 {
                    return None;
                }
                let nodes = cell_nodes(lv.n, e);
                let mut k = [0.0; 576];
                for r in 0..24 {
                    if !lv.free[3 * nodes[r / 3] + r % 3] {
                        continue;
                    }
                    for c in 0..24 {
                        if lv.free[3 * nodes[c / 3] + c % 3] {
                            k[r * 24 + c] = s[e] * self.ke[r * 24 + c];
                        }
                    }
                }
                Some(k)
            }
            Mats::Full(m) => Some(std::array::from_fn(|i| m[e][i] as f64)),
        }
    }

    fn galerkin(&self, l: usize) -> Vec<[f32; 576]> {
        let lv = &self.levels[l];
        let n = lv.n;
        let cn = [n[0] / 2, n[1] / 2, n[2] / 2];
        let count = cn[0] * cn[1] * cn[2];
        (0..count)
            .into_par_iter()
            .with_min_len(64)
            .map(|ce| {
                let [ci, cj, ck] = [ce % cn[0], (ce / cn[0]) % cn[1], ce / (cn[0] * cn[1])];
                let mut out = [0.0f64; 576];
                for s in 0..8 {
                    let fe = (2 * ci + (s & 1)) + n[0] * ((2 * cj + ((s >> 1) & 1)) + n[1] * (2 * ck + (s >> 2)));
                    match &lv.mats {
                        Mats::Scaled(sc) => {
                            if sc[fe] == 0.0 {
                                continue;
                            }
                            let all_free = cell_nodes(n, fe).iter().all(|v| (0..3).all(|c| lv.free[3 * v + c]));
                            if all_free {
                                for (o, q) in out.iter_mut().zip(self.q[s].iter()) {
                                    *o += sc[fe] * q;
                                }
                            } else if let Some(k) = self.element(l, fe) {
                                add_ptkp(&k, &self.p[s], 1.0, &mut out);
                            }
                        }
                        Mats::Full(_) => {
                            let k = self.element(l, fe).unwrap();
                            add_ptkp(&k, &self.p[s], 1.0, &mut out);
                        }
                    }
                }
                std::array::from_fn(|i| out[i] as f32)
            })
            .collect()
    }

    fn diagonal(&self, lv: &Level) -> Vec<f64> {
        let n = lv.n;
        let (px, py) = (n[0] + 1, n[1] + 1);
        let mut d = vec![0.0; 3 * px * py * (n[2] + 1)];
        d.par_chunks_mut(3 * px * py).enumerate().with_min_len((MIN_LEN / (px * py)).max(1)).for_each(|(k, ds)| {
            for j in 0..py {
                for i in 0..px {
                    let mut acc = [0.0; 3];
                    for_cells_around(n, [i, j, k], |e, a| match &lv.mats {
                        Mats::Scaled(s) => {
                            for c in 0..3 {
                                acc[c] += s[e] * self.ke[(3 * a + c) * 25];
                            }
                        }
                        Mats::Full(m) => {
                            for c in 0..3 {
                                acc[c] += m[e][(3 * a + c) * 25] as f64;
                            }
                        }
                    });
                    let v = i + px * j;
                    ds[3 * v..3 * v + 3].copy_from_slice(&acc);
                }
            }
        });
        d
    }

    /// y = A x on level l (x is zero at the level's fixed dofs; so is y). Cell by cell in 8 passes
    /// of cells of one parity, which share no nodes, so each pass adds into y in parallel.
    fn apply(&self, l: usize, x: &[f64], y: &mut [f64]) {
        let lv = &self.levels[l];
        let n = lv.n;
        let (px, py) = (n[0] + 1, n[1] + 1);
        let offs: [usize; 8] = std::array::from_fn(|b| (b & 1) + px * ((b >> 1) & 1) + px * py * (b >> 2));
        y.par_iter_mut().with_min_len(MIN_LEN).for_each(|y| *y = 0.0);
        let yp = SyncPtr(y.as_mut_ptr());
        for color in 0..8 {
            let (ci, cj, ck) = (color & 1, (color >> 1) & 1, color >> 2);
            let (mj, mk) = ((n[1] + 1 - cj) / 2, (n[2] + 1 - ck) / 2);
            (0..mj * mk).into_par_iter().with_min_len((1024 / (n[0] / 2 + 1)).max(1)).for_each(|row| {
                let (j, k) = (cj + 2 * (row % mj), ck + 2 * (row / mj));
                #[cfg(target_arch = "x86_64")]
                if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
                    // SAFETY: the CPU has the features.
                    unsafe { apply_row_avx(&self.ke, lv, x, &yp, &offs, ci, j, k) };
                    return;
                }
                apply_row::<{ cfg!(target_arch = "aarch64") }>(&self.ke, lv, x, &yp, &offs, ci, j, k);
            });
        }
        y.par_iter_mut().zip(&lv.free).with_min_len(MIN_LEN).for_each(|(y, f)| {
            if !f {
                *y = 0.0
            }
        });
    }

    /// Coarse level l+1 → fine level l.
    fn prolong(&self, l: usize, xc: &[f64], xf: &mut [f64]) {
        let (fl, cl) = (&self.levels[l], &self.levels[l + 1]);
        let (px, py) = (fl.n[0] + 1, fl.n[1] + 1);
        let (cx, cy) = (cl.n[0] + 1, cl.n[1] + 1);
        xf.par_chunks_mut(3 * px * py).enumerate().with_min_len((MIN_LEN / (px * py)).max(1)).for_each(|(k, xs)| {
            let (wk, nk) = axis_weights(k);
            for j in 0..py {
                let (wj, nj) = axis_weights(j);
                for i in 0..px {
                    let (wi, ni) = axis_weights(i);
                    let mut acc = [0.0; 3];
                    for &(kk, a) in &wk[..nk] {
                        for &(jj, b) in &wj[..nj] {
                            for &(ii, c) in &wi[..ni] {
                                let w = a * b * c;
                                let cv = 3 * (ii + cx * (jj + cy * kk));
                                for d in 0..3 {
                                    acc[d] += w * xc[cv + d];
                                }
                            }
                        }
                    }
                    let v = i + px * j;
                    let g = 3 * (v + px * py * k);
                    for d in 0..3 {
                        xs[3 * v + d] = if fl.free[g + d] { acc[d] } else { 0.0 };
                    }
                }
            }
        });
    }

    /// Fine level l → coarse level l+1 (transpose of `prolong`).
    fn restrict(&self, l: usize, xf: &[f64], xc: &mut [f64]) {
        let (fl, cl) = (&self.levels[l], &self.levels[l + 1]);
        let (px, py, pz) = (fl.n[0] + 1, fl.n[1] + 1, fl.n[2] + 1);
        let (cx, cy) = (cl.n[0] + 1, cl.n[1] + 1);
        let span = |c: usize, len: usize| {
            let mut v = [(0usize, 0.0f64); 3];
            let mut m = 0;
            for f in (2 * c).saturating_sub(1)..=(2 * c + 1).min(len - 1) {
                v[m] = (f, if f == 2 * c { 1.0 } else { 0.5 });
                m += 1;
            }
            (v, m)
        };
        xc.par_chunks_mut(3 * cx * cy).enumerate().with_min_len((MIN_LEN / (cx * cy)).max(1)).for_each(|(kc, xs)| {
            let (sk, mk) = span(kc, pz);
            for jc in 0..cy {
                let (sj, mj) = span(jc, py);
                for ic in 0..cx {
                    let (si, mi) = span(ic, px);
                    let mut acc = [0.0; 3];
                    for &(k, a) in &sk[..mk] {
                        for &(j, b) in &sj[..mj] {
                            for &(i, c) in &si[..mi] {
                                let w = a * b * c;
                                let f = 3 * (i + px * (j + py * k));
                                for d in 0..3 {
                                    acc[d] += w * xf[f + d];
                                }
                            }
                        }
                    }
                    let v = ic + cx * jc;
                    let g = 3 * (v + cx * cy * kc);
                    for d in 0..3 {
                        xs[3 * v + d] = if cl.free[g + d] { acc[d] } else { 0.0 };
                    }
                }
            }
        });
    }

    fn coarse_pattern(&self) -> Coarsest {
        let lv = self.levels.last().unwrap();
        let n = lv.n;
        let (px, py, pz) = (n[0] + 1, n[1] + 1, n[2] + 1);
        let mut map = vec![usize::MAX; lv.free.len()];
        let mut m = 0;
        for (d, f) in lv.free.iter().enumerate() {
            if *f {
                map[d] = m;
                m += 1;
            }
        }
        let mut col_ptr = vec![0];
        let mut row = vec![];
        for d in 0..lv.free.len() {
            if !lv.free[d] {
                continue;
            }
            let [i, j, k] = [(d / 3) % px, (d / 3 / px) % py, d / 3 / (px * py)];
            for kk in k.saturating_sub(1)..=(k + 1).min(pz - 1) {
                for jj in j.saturating_sub(1)..=(j + 1).min(py - 1) {
                    for ii in i.saturating_sub(1)..=(i + 1).min(px - 1) {
                        for c in 0..3 {
                            let r = 3 * (ii + px * (jj + py * kk)) + c;
                            if r >= d && lv.free[r] {
                                row.push(map[r]);
                            }
                        }
                    }
                }
            }
            col_ptr.push(row.len());
        }
        let at = (0..n[0] * n[1] * n[2])
            .map(|e| {
                let nodes = cell_nodes(n, e);
                std::array::from_fn(|i| {
                    let (a, b) = (i / 24, i % 24);
                    let ra = map[3 * nodes[a / 3] + a % 3];
                    let cb = map[3 * nodes[b / 3] + b % 3];
                    if ra == usize::MAX || cb == usize::MAX || ra < cb {
                        return u32::MAX;
                    }
                    let (s, t) = (col_ptr[cb], col_ptr[cb + 1]);
                    (s + row[s..t].binary_search(&ra).expect("pattern")) as u32
                })
            })
            .collect();
        Coarsest { map, col_ptr, row, at, symbolic: None, llt: None }
    }

    fn factor_coarse(&mut self) -> Result<(), String> {
        let l = self.levels.len() - 1;
        let n = self.levels[l].n;
        let cells = n[0] * n[1] * n[2];
        let co = self.coarse.as_ref().unwrap();
        let mut vals = vec![0.0; co.row.len()];
        let lv = &self.levels[l];
        for e in 0..cells {
            let at = &co.at[e];
            match &lv.mats {
                Mats::Scaled(sc) => {
                    if sc[e] != 0.0 {
                        for i in 0..576 {
                            if at[i] != u32::MAX {
                                vals[at[i] as usize] += sc[e] * self.ke[i];
                            }
                        }
                    }
                }
                Mats::Full(m) => {
                    for i in 0..576 {
                        if at[i] != u32::MAX {
                            vals[at[i] as usize] += m[e][i] as f64;
                        }
                    }
                }
            }
        }
        let co = self.coarse.as_mut().unwrap();
        let nf = co.col_ptr.len() - 1;
        let sym = SymbolicSparseColMatRef::new_checked(nf, nf, &co.col_ptr, None, &co.row);
        if co.symbolic.is_none() {
            co.symbolic = Some(SymbolicLlt::try_new(sym, Side::Lower).map_err(|e| format!("factorisation failed: {e:?}"))?);
        }
        let a = SparseColMatRef::new(sym, &vals);
        co.llt = Some(Llt::try_new_with_symbolic(co.symbolic.clone().unwrap(), a, Side::Lower).map_err(|e| match e {
            faer::sparse::linalg::LltError::Numeric(_) => "The design space is not held well enough: add supports so it cannot move freely".to_string(),
            _ => format!("Not enough memory to factorise {nf} unknowns: use bigger cells"),
        })?);
        Ok(())
    }

    fn coarse_solve(&self, r: &[f64], z: &mut [f64]) {
        let co = self.coarse.as_ref().unwrap();
        let nf = co.col_ptr.len() - 1;
        let mut rhs = Mat::<f64>::zeros(nf, 1);
        for (d, m) in co.map.iter().enumerate() {
            if *m != usize::MAX {
                rhs[(*m, 0)] = r[d];
            }
        }
        let x = co.llt.as_ref().unwrap().solve(&rhs);
        for (d, m) in co.map.iter().enumerate() {
            z[d] = if *m != usize::MAX { x[(*m, 0)] } else { 0.0 };
        }
    }

    /// Largest eigenvalue of D⁻¹A on level l by power iteration, with a margin, and its vector. It
    /// starts from the last update's vector, which needs few iterations as the densities change little.
    fn estimate_lmax(&self, l: usize) -> (f64, Vec<f64>) {
        let lv = &self.levels[l];
        let n = lv.free.len();
        let warm = lv.eig.len() == n;
        let mut v: Vec<f64> = if warm {
            lv.eig.clone()
        } else {
            (0..n).map(|i| if lv.free[i] { (((i as u64).wrapping_mul(0x9E3779B97F4A7C15) >> 40) as f64 / (1u64 << 24) as f64) - 0.5 } else { 0.0 }).collect()
        };
        let mut av = vec![0.0; n];
        let mut lam = 1.0;
        for _ in 0..if warm { 4 } else { 20 } {
            let vn = dot(&v, &v).sqrt();
            if vn == 0.0 {
                return (1.0, v);
            }
            v.par_iter_mut().with_min_len(MIN_LEN).for_each(|x| *x /= vn);
            self.apply(l, &v, &mut av);
            av.par_iter_mut().zip(&lv.dinv).with_min_len(MIN_LEN).for_each(|(a, d)| *a *= d);
            lam = dot(&av, &av).sqrt();
            std::mem::swap(&mut v, &mut av);
        }
        (1.15 * lam, v)
    }

    /// Chebyshev smoothing of A z = r on level l from z, damping D⁻¹A's eigenvalues in [λmax/10, λmax].
    fn smooth(&self, l: usize, r: &[f64], z: &mut [f64], t: &mut [f64], zero_start: bool) {
        let lv = &self.levels[l];
        let (b, a) = (lv.lmax, lv.lmax / 10.0);
        let (theta, delta) = ((b + a) / 2.0, (b - a) / 2.0);
        let sigma = theta / delta;
        let mut rho = 1.0 / sigma;
        let dinv = &lv.dinv;
        let mut d = vec![0.0; r.len()];
        if zero_start {
            d.par_iter_mut().zip(r).zip(dinv).with_min_len(MIN_LEN).for_each(|((d, r), di)| *d = di * r / theta);
        } else {
            self.apply(l, z, t);
            d.par_iter_mut().zip(r).zip(&*t).zip(dinv).with_min_len(MIN_LEN).for_each(|(((d, r), t), di)| *d = di * (r - t) / theta);
        }
        z.par_iter_mut().zip(&d).with_min_len(MIN_LEN).for_each(|(z, d)| *z += d);
        for _ in 1..self.degree {
            let rho1 = 1.0 / (2.0 * sigma - rho);
            self.apply(l, z, t);
            let (c1, c2) = (rho1 * rho, 2.0 * rho1 / delta);
            d.par_iter_mut().zip(r).zip(&*t).zip(dinv).with_min_len(MIN_LEN).for_each(|(((d, r), t), di)| *d = c1 * *d + c2 * di * (r - t));
            z.par_iter_mut().zip(&d).with_min_len(MIN_LEN).for_each(|(z, d)| *z += d);
            rho = rho1;
        }
    }

    fn vcycle(&self, l: usize, r: &[f64], z: &mut [f64]) {
        if l + 1 == self.levels.len() {
            self.coarse_solve(r, z);
            return;
        }
        let len = r.len();
        let mut t = vec![0.0; len];
        z.par_iter_mut().with_min_len(MIN_LEN).for_each(|z| *z = 0.0);
        self.smooth(l, r, z, &mut t, true);
        self.apply(l, z, &mut t);
        let res: Vec<f64> = r.par_iter().zip(&t).with_min_len(MIN_LEN).map(|(r, t)| r - t).collect();
        let cl = self.levels[l + 1].free.len();
        let mut rc = vec![0.0; cl];
        self.restrict(l, &res, &mut rc);
        let mut zc = vec![0.0; cl];
        self.vcycle(l + 1, &rc, &mut zc);
        self.prolong(l, &zc, &mut t);
        z.par_iter_mut().zip(&t).with_min_len(MIN_LEN).for_each(|(z, t)| *z += t);
        self.smooth(l, r, z, &mut t, false);
    }

    /// Solve K u = f by preconditioned CG from `u` (which is updated). Returns the iterations.
    pub fn solve(&self, f: &[f64], u: &mut [f64], tol: f64, max_iter: usize) -> Result<usize, String> {
        let free = &self.levels[0].free;
        let b: Vec<f64> = f.iter().zip(free).map(|(f, fr)| if *fr { *f } else { 0.0 }).collect();
        u.iter_mut().zip(free).for_each(|(u, fr)| {
            if !fr {
                *u = 0.0
            }
        });
        let bn = dot(&b, &b).sqrt();
        if bn == 0.0 {
            u.fill(0.0);
            return Ok(0);
        }
        if self.levels.len() == 1 {
            self.coarse_solve(&b, u);
            return Ok(1);
        }
        let n = b.len();
        let mut q = vec![0.0; n];
        self.apply(0, u, &mut q);
        let mut r: Vec<f64> = b.iter().zip(&q).map(|(b, q)| b - q).collect();
        let mut z = vec![0.0; n];
        self.vcycle(0, &r, &mut z);
        let mut p = z.clone();
        let mut rz = dot(&r, &z);
        for it in 1..=max_iter {
            self.apply(0, &p, &mut q);
            let pq = dot(&p, &q);
            if pq <= 0.0 {
                return Err("The stiffness matrix is not positive definite: the design space is not held well enough".into());
            }
            let alpha = rz / pq;
            u.par_iter_mut().zip(&p).with_min_len(MIN_LEN).for_each(|(u, p)| *u += alpha * p);
            r.par_iter_mut().zip(&q).with_min_len(MIN_LEN).for_each(|(r, q)| *r -= alpha * q);
            if dot(&r, &r).sqrt() <= tol * bn {
                return Ok(it);
            }
            self.vcycle(0, &r, &mut z);
            let rz2 = dot(&r, &z);
            let beta = rz2 / rz;
            rz = rz2;
            p.par_iter_mut().zip(&z).with_min_len(MIN_LEN).for_each(|(p, z)| *p = z + beta * *p);
        }
        Err(format!("The solver did not converge in {max_iter} iterations"))
    }
}

/// The cells (i, j, k), i = ci, ci + 2, … of one parity row: y += Kₑ xₑ. `FMA` uses fused
/// multiply-adds (only where the CPU has them; otherwise they are slow library calls).
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn apply_row<const FMA: bool>(ke: &[f64; 576], lv: &Level, x: &[f64], yp: &SyncPtr, offs: &[usize; 8], ci: usize, j: usize, k: usize) {
    let n = lv.n;
    let (px, py) = (n[0] + 1, n[1] + 1);
    let madd = |a: f64, b: f64, c: f64| if FMA { a.mul_add(b, c) } else { a * b + c };
    for i in (ci..n[0]).step_by(2) {
        let e = i + n[0] * (j + n[1] * k);
        let base = i + px * (j + py * k);
        let mut ue = [0.0; 24];
        for b in 0..8 {
            let nb = 3 * (base + offs[b]);
            ue[3 * b..3 * b + 3].copy_from_slice(&x[nb..nb + 3]);
        }
        let mut out = [0.0f64; 24];
        match &lv.mats {
            Mats::Scaled(s) => {
                let s = s[e];
                if s == 0.0 {
                    continue;
                }
                for b in 0..24 {
                    let col: &[f64; 24] = ke[b * 24..b * 24 + 24].try_into().unwrap();
                    let u = ue[b] * s;
                    for r in 0..24 {
                        out[r] = madd(col[r], u, out[r]);
                    }
                }
            }
            Mats::Full(m) => {
                let m = &m[e];
                for b in 0..24 {
                    let col: &[f32; 24] = m[b * 24..b * 24 + 24].try_into().unwrap();
                    let u = ue[b];
                    for r in 0..24 {
                        out[r] = madd(col[r] as f64, u, out[r]);
                    }
                }
            }
        }
        for b in 0..8 {
            let nb = 3 * (base + offs[b]);
            // SAFETY: cells of one parity share no nodes, so no two tasks write the same entry.
            unsafe {
                for c in 0..3 {
                    *yp.0.add(nb + c) += out[3 * b + c];
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn apply_row_avx(ke: &[f64; 576], lv: &Level, x: &[f64], yp: &SyncPtr, offs: &[usize; 8], ci: usize, j: usize, k: usize) {
    apply_row::<true>(ke, lv, x, yp, offs, ci, j, k)
}

struct SyncPtr(*mut f64);
unsafe impl Sync for SyncPtr {}

fn cell_nodes(n: [usize; 3], e: usize) -> [usize; 8] {
    let (px, py) = (n[0] + 1, n[1] + 1);
    let [i, j, k] = [e % n[0], (e / n[0]) % n[1], e / (n[0] * n[1])];
    let base = i + px * (j + py * k);
    std::array::from_fn(|a| base + (a & 1) + px * ((a >> 1) & 1) + px * py * (a >> 2))
}

/// Calls f(cell, local node index of the node in that cell) for the up to 8 cells around node (i, j, k).
#[inline(always)]
fn for_cells_around(n: [usize; 3], [i, j, k]: [usize; 3], mut f: impl FnMut(usize, usize)) {
    for dk in 0..2 {
        if k < dk || k - dk >= n[2] {
            continue;
        }
        for dj in 0..2 {
            if j < dj || j - dj >= n[1] {
                continue;
            }
            for di in 0..2 {
                if i < di || i - di >= n[0] {
                    continue;
                }
                let e = (i - di) + n[0] * ((j - dj) + n[1] * (k - dk));
                f(e, di + 2 * dj + 4 * dk);
            }
        }
    }
}

// ---------------------------------------------------------------- filter

/// Cone (linear hat) density filter over the design space's cells, normalised per cell.
pub struct Filter {
    n: [usize; 3],
    offs: Vec<([isize; 3], f64)>,
    /// Sum of the weights over each cell's neighbours in the design space (0 outside).
    hs: Vec<f64>,
}

impl Filter {
    /// Neighbours within ⌈r⌉ − 1 cells, weighted r − distance (the 2011/2014 educational codes').
    pub fn new(grid: &Grid, cells: &[Cell], r: f64) -> Filter {
        let m = (r.ceil() as isize - 1).max(0);
        let mut offs = vec![];
        for dk in -m..=m {
            for dj in -m..=m {
                for di in -m..=m {
                    let w = r - ((di * di + dj * dj + dk * dk) as f64).sqrt();
                    if w > 0.0 {
                        offs.push(([di, dj, dk], w));
                    }
                }
            }
        }
        let mut f = Filter { n: grid.n, offs, hs: vec![] };
        let ones: Vec<f64> = cells.iter().map(|c| if *c == Cell::Outside { 0.0 } else { 1.0 }).collect();
        f.hs = f.conv(&ones, cells);
        f
    }

    fn conv(&self, x: &[f64], cells: &[Cell]) -> Vec<f64> {
        let n = self.n;
        (0..x.len())
            .into_par_iter()
            .with_min_len(MIN_LEN)
            .map(|e| {
                if cells[e] == Cell::Outside {
                    return 0.0;
                }
                let [i, j, k] = [(e % n[0]) as isize, ((e / n[0]) % n[1]) as isize, (e / (n[0] * n[1])) as isize];
                let mut s = 0.0;
                for ([di, dj, dk], w) in &self.offs {
                    let (a, b, c) = (i + di, j + dj, k + dk);
                    if a < 0 || b < 0 || c < 0 || a >= n[0] as isize || b >= n[1] as isize || c >= n[2] as isize {
                        continue;
                    }
                    s += w * x[a as usize + n[0] * (b as usize + n[1] * c as usize)];
                }
                s
            })
            .collect()
    }

    /// Filtered densities (x is 0 outside).
    pub fn apply(&self, x: &[f64], cells: &[Cell]) -> Vec<f64> {
        let mut y = self.conv(x, cells);
        y.iter_mut().zip(&self.hs).for_each(|(y, h)| *y = if *h > 0.0 { *y / h } else { 0.0 });
        y
    }

    /// Gradient with respect to x of a function with gradient g with respect to the filtered field.
    pub fn adjoint(&self, g: &[f64], cells: &[Cell]) -> Vec<f64> {
        let gh: Vec<f64> = g.iter().zip(&self.hs).map(|(g, h)| if *h > 0.0 { g / h } else { 0.0 }).collect();
        self.conv(&gh, cells)
    }
}

fn project(x: f64, beta: f64) -> (f64, f64) {
    let eta = 0.5;
    let d = (beta * eta).tanh() + (beta * (1.0 - eta)).tanh();
    let t = (beta * (x - eta)).tanh();
    (((beta * eta).tanh() + t) / d, beta * (1.0 - t * t) / d)
}

// ---------------------------------------------------------------- optimiser

impl Problem {
    pub fn check(&self) -> Result<(), String> {
        let g = &self.grid;
        if self.cells.len() != g.cells() || self.fixed.len() != 3 * g.nodes() {
            return Err("grid size mismatch".into());
        }
        if self.cases.is_empty() || self.cases.iter().any(|c| c.force.len() != 3 * g.nodes()) {
            return Err("no load cases, or a load case of the wrong size".into());
        }
        if !self.cells.iter().any(|c| *c != Cell::Outside) {
            return Err("The design space is empty".into());
        }
        if !self.fixed.iter().any(|f| *f) {
            return Err("No supports: the design space must be held".into());
        }
        Ok(())
    }

    fn element_energies(&self, ke: &[f64; 576], u: &[f64]) -> Vec<f64> {
        (0..self.grid.cells())
            .into_par_iter()
            .with_min_len(512)
            .map(|e| {
                if self.cells[e] == Cell::Outside {
                    return 0.0;
                }
                let nodes = self.grid.cell_nodes(e);
                let mut ue = [0.0; 24];
                for b in 0..8 {
                    ue[3 * b..3 * b + 3].copy_from_slice(&u[3 * nodes[b]..3 * nodes[b] + 3]);
                }
                let mut s = 0.0;
                for r in 0..24 {
                    let row = &ke[r * 24..r * 24 + 24];
                    s += ue[r] * row.iter().zip(&ue).map(|(k, u)| k * u).sum::<f64>();
                }
                s
            })
            .collect()
    }
}

/// Displacements of every load case and the weighted compliance for physical densities `rho`.
pub fn analyse(p: &Problem, rho: &[f64], s: &Settings) -> Result<(Vec<Vec<f64>>, f64), String> {
    p.check()?;
    in_pool(p.grid.cells(), || analyse_in(p, rho, s))
}

/// Run f on a thread pool sized to the grid: the many small parallel loops of a small problem cost
/// more in hand-overs between threads than they save, above all on a busy computer.
fn in_pool<R: Send>(cells: usize, f: impl FnOnce() -> R + Send) -> R {
    let threads = (cells / 8192).clamp(1, std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
    match rayon::ThreadPoolBuilder::new().num_threads(threads).build() {
        Ok(pool) => pool.install(f),
        Err(_) => f(),
    }
}

fn analyse_in(p: &Problem, rho: &[f64], s: &Settings) -> Result<(Vec<Vec<f64>>, f64), String> {
    let has: Vec<bool> = p.cells.iter().map(|c| *c != Cell::Outside).collect();
    let mut solver = Solver::new(&p.grid, p.nu, &p.fixed, &has);
    solver.update(&stiffness(p, rho, s))?;
    let mut us = vec![];
    let mut c = 0.0;
    for case in &p.cases {
        let mut u = vec![0.0; case.force.len()];
        solver.solve(&case.force, &mut u, s.cg_tol, 2000)?;
        c += case.weight * case.force.iter().zip(&u).map(|(f, u)| f * u).sum::<f64>();
        us.push(u);
    }
    Ok((us, c))
}

fn stiffness(p: &Problem, rho: &[f64], s: &Settings) -> Vec<f64> {
    p.cells.iter().zip(rho).map(|(c, r)| if *c == Cell::Outside { 0.0 } else { p.e * (s.e_min + (1.0 - s.e_min) * r.powf(s.penal)) }).collect()
}

/// Minimise the weighted compliance for the volume fraction. `progress` sees each iteration and
/// the physical densities it analysed.
pub fn optimise(p: &Problem, s: &Settings, progress: &mut (dyn FnMut(&Step, &[f64]) + Send), cancel: &(dyn Fn() -> bool + Sync)) -> Result<Outcome, String> {
    p.check()?;
    in_pool(p.grid.cells(), || optimise_in(p, s, progress, cancel))
}

fn optimise_in(p: &Problem, s: &Settings, progress: &mut (dyn FnMut(&Step, &[f64]) + Send), cancel: &(dyn Fn() -> bool + Sync)) -> Result<Outcome, String> {
    let nc = p.grid.cells();
    let domain = p.cells.iter().filter(|c| **c != Cell::Outside).count() as f64;
    let solid = p.cells.iter().filter(|c| **c == Cell::Solid).count() as f64;
    let target = s.volume_fraction * domain;
    if target < solid {
        return Err(format!("The kept-in regions alone are {:.0} % of the design space: ask for more material", 100.0 * solid / domain));
    }
    let has: Vec<bool> = p.cells.iter().map(|c| *c != Cell::Outside).collect();
    let mut solver = Solver::new(&p.grid, p.nu, &p.fixed, &has);
    let filter = Filter::new(&p.grid, &p.cells, s.filter_radius);
    let ke = brick_stiffness(p.nu, p.grid.h);
    let design: Vec<bool> = p.cells.iter().map(|c| *c == Cell::Design).collect();
    let ndesign = design.iter().filter(|d| **d).count() as f64;
    let start = if ndesign > 0.0 { ((target - solid) / ndesign).clamp(0.0, 1.0) } else { 0.0 };
    let mut x: Vec<f64> = p
        .cells
        .iter()
        .map(|c| match c {
            Cell::Outside => 0.0,
            Cell::Design => start,
            Cell::Solid => 1.0,
        })
        .collect();
    let mut moves = vec![s.move_limit; nc];
    let mut last_step = vec![0.0; nc];
    let mut us: Vec<Vec<f64>> = p.cases.iter().map(|c| vec![0.0; c.force.len()]).collect();
    let mut beta = if s.projection { 1.0 } else { 0.0 };
    let mut since_beta = 0;
    let mut history = vec![];
    let mut converged = false;
    let physical = |x: &[f64], beta: f64| -> (Vec<f64>, Vec<f64>) {
        let xt = filter.apply(x, &p.cells);
        let mut rho = vec![0.0; nc];
        let mut drho = vec![0.0; nc];
        for e in 0..nc {
            match p.cells[e] {
                Cell::Outside => {}
                Cell::Solid => rho[e] = 1.0,
                Cell::Design => {
                    if beta > 0.0 {
                        (rho[e], drho[e]) = project(xt[e], beta);
                    } else {
                        (rho[e], drho[e]) = (xt[e], 1.0);
                    }
                }
            }
        }
        (rho, drho)
    };
    for iter in 1..=s.max_iter.max(1) {
        if cancel() {
            return Err("cancelled".into());
        }
        let t0 = Instant::now();
        let (rho, drho) = physical(&x, beta);
        solver.update(&stiffness(p, &rho, s))?;
        let mut cg = 0;
        let mut c = 0.0;
        let mut dc = vec![0.0; nc];
        for (case, u) in p.cases.iter().zip(&mut us) {
            cg += solver.solve(&case.force, u, s.cg_tol, 2000)?;
            c += case.weight * case.force.iter().zip(u.iter()).map(|(f, u)| f * u).sum::<f64>();
            let ce = p.element_energies(&ke, u);
            for e in 0..nc {
                if design[e] {
                    dc[e] -= case.weight * s.penal * rho[e].powf(s.penal - 1.0) * (1.0 - s.e_min) * p.e * ce[e];
                }
            }
        }
        let vol: f64 = rho.iter().sum();
        // chain rule through projection and filter, onto the design cells
        let g: Vec<f64> = dc.iter().zip(&drho).map(|(a, b)| a * b).collect();
        let dcx = filter.adjoint(&g, &p.cells);
        let dvx = filter.adjoint(&drho.iter().zip(&design).map(|(d, m)| if *m { *d } else { 0.0 }).collect::<Vec<_>>(), &p.cells);
        // optimality criteria with the volume linearised about the current design
        let (mut l1, mut l2) = (0.0f64, 1e9f64);
        let mut xnew = x.clone();
        while (l2 - l1) / (l1 + l2) > 1e-4 && l2 > 1e-40 {
            let lm = 0.5 * (l1 + l2);
            let mut v = vol;
            for e in 0..nc {
                if !design[e] {
                    continue;
                }
                let dv = dvx[e].max(1e-30);
                let b = (-dcx[e]).max(0.0) / (lm * dv);
                let xe = (x[e] * b.sqrt()).clamp((x[e] - moves[e]).max(0.0), (x[e] + moves[e]).min(1.0));
                xnew[e] = xe;
                v += dvx[e] * (xe - x[e]);
            }
            if beta > 0.0 {
                // the projection is far from linear: measure the volume the update gives
                v = physical(&xnew, beta).0.iter().sum();
            }
            if v > target { l1 = lm } else { l2 = lm }
        }
        let change = (0..nc).filter(|e| design[*e]).map(|e| (xnew[e] - x[e]).abs()).fold(0.0, f64::max);
        // with projection, a cell whose step reverses is oscillating: shrink its move limit; grow it
        // back otherwise (without, the classic fixed limit)
        for e in 0..nc {
            if design[e] {
                let d = xnew[e] - x[e];
                moves[e] = if !s.projection {
                    s.move_limit
                } else if d * last_step[e] < 0.0 {
                    moves[e] * 0.7
                } else {
                    moves[e] * 1.2
                }
                .clamp(0.01_f64.min(s.move_limit), s.move_limit);
                last_step[e] = d;
            }
        }
        x = xnew;
        let step = Step { iter, compliance: c, volume: vol / domain, change, beta, cg_iters: cg, seconds: t0.elapsed().as_secs_f64() };
        progress(&step, &rho);
        history.push(step);
        since_beta += 1;
        // With projection, x keeps flipping in cells the projection saturates, so a compliance that
        // has stopped changing (under tol/10 over 5 iterations) counts as settled too.
        let stalled = s.projection
            && since_beta >= 6
            && history.len() >= 6
            && history[history.len() - 6..].windows(2).all(|w| (w[1].compliance - w[0].compliance).abs() < 0.1 * s.tol * w[1].compliance);
        let settled = change < s.tol || stalled;
        if s.projection && beta < s.beta_max && (settled || since_beta >= s.beta_every) {
            beta = (beta * 2.0).min(s.beta_max);
            since_beta = 0;
            continue;
        }
        if settled && iter > 1 {
            converged = true;
            break;
        }
    }
    let (rho, _) = physical(&x, beta);
    let (_, c) = {
        solver.update(&stiffness(p, &rho, s))?;
        let mut c = 0.0;
        for (case, u) in p.cases.iter().zip(&mut us) {
            solver.solve(&case.force, u, s.cg_tol, 2000)?;
            c += case.weight * case.force.iter().zip(u.iter()).map(|(f, u)| f * u).sum::<f64>();
        }
        ((), c)
    };
    let volume = rho.iter().sum::<f64>() / domain;
    Ok(Outcome { density: rho.iter().map(|r| *r as f32).collect(), history, converged, compliance: c, volume })
}

// ---------------------------------------------------------------- benchmark problems

/// The cantilever of the 2014 educational 3D code (top3d): fixed at x = 0, a unit downward (−y) load
/// on each node of the edge x = L, y = 0. Cells of side 1 mm, E = 1.
pub fn cantilever(n: [usize; 3]) -> Problem {
    let grid = Grid { n, h: 1.0, origin: DVec3::ZERO };
    let mut fixed = vec![false; 3 * grid.nodes()];
    let mut force = vec![0.0; 3 * grid.nodes()];
    for k in 0..=n[2] {
        for j in 0..=n[1] {
            let v = grid.node(0, j, k);
            fixed[3 * v..3 * v + 3].fill(true);
        }
        force[3 * grid.node(n[0], 0, k) + 1] = -1.0;
    }
    Problem { cells: vec![Cell::Design; grid.cells()], grid, e: 1.0, nu: 0.3, fixed, cases: vec![LoadCase { force, weight: 1.0 }] }
}

/// The half MBB beam extruded: symmetry (no x motion) at x = 0, a roller (no y motion) at the
/// bottom corner x = L, a unit downward load spread over the top edge at x = 0; z free except one
/// line held to stop it sliding off.
pub fn mbb(n: [usize; 3]) -> Problem {
    let grid = Grid { n, h: 1.0, origin: DVec3::ZERO };
    let mut fixed = vec![false; 3 * grid.nodes()];
    let mut force = vec![0.0; 3 * grid.nodes()];
    for k in 0..=n[2] {
        for j in 0..=n[1] {
            fixed[3 * grid.node(0, j, k)] = true;
        }
        fixed[3 * grid.node(n[0], 0, k) + 1] = true;
        force[3 * grid.node(0, n[1], k) + 1] = -1.0 / (n[2] + 1) as f64;
    }
    for j in 0..=n[1] {
        fixed[3 * grid.node(0, j, 0) + 2] = true;
    }
    Problem { cells: vec![Cell::Design; grid.cells()], grid, e: 1.0, nu: 0.3, fixed, cases: vec![LoadCase { force, weight: 1.0 }] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brick_has_rigid_modes() {
        let k = brick_stiffness(0.3, 2.0);
        for r in 0..24 {
            for c in 0..24 {
                assert!((k[r * 24 + c] - k[c * 24 + r]).abs() < 1e-12);
            }
        }
        // translations and a rotation about z give no forces
        for t in 0..3 {
            for r in 0..24 {
                let f: f64 = (0..8).map(|b| k[r * 24 + 3 * b + t]).sum();
                assert!(f.abs() < 1e-12, "translation {t} row {r}: {f}");
            }
        }
        let mut u = [0.0; 24];
        for a in 0..8 {
            let (x, y) = ((a & 1) as f64, ((a >> 1) & 1) as f64);
            u[3 * a] = -y;
            u[3 * a + 1] = x;
        }
        for r in 0..24 {
            let f: f64 = (0..24).map(|c| k[r * 24 + c] * u[c]).sum();
            assert!(f.abs() < 1e-12);
        }
        // uniaxial stress: a unit cube stretched by δ in x with free sides carries E δ
        let k1 = brick_stiffness(0.0, 1.0);
        let f: f64 = (0..8).filter(|a| a & 1 == 1).map(|a| (0..8).filter(|b| b & 1 == 1).map(|b| k1[(3 * a) * 24 + 3 * b]).sum::<f64>()).sum();
        assert!((f - 1.0).abs() < 1e-12, "{f}");
    }

    #[test]
    fn multigrid_matches_direct() {
        // 16×8×8: multigrid (3 levels with a low coarse threshold) against the direct solve
        let p = cantilever([16, 8, 8]);
        let rho: Vec<f64> = (0..p.grid.cells()).map(|e| 0.2 + 0.8 * ((e * 7919) % 13) as f64 / 12.0).collect();
        let s = Settings::default();
        let has = vec![true; p.grid.cells()];
        let sc = stiffness(&p, &rho, &s);
        let mut direct = Solver::new(&p.grid, p.nu, &p.fixed, &has);
        direct.update(&sc).unwrap();
        assert_eq!(direct.levels(), 1);
        let mut ud = vec![0.0; p.fixed.len()];
        direct.solve(&p.cases[0].force, &mut ud, 1e-10, 10).unwrap();
        let mut mg = Solver::new(&p.grid, p.nu, &p.fixed, &has);
        mg.coarse_dofs = 100;
        mg.update(&sc).unwrap();
        assert!(mg.levels() >= 3);
        let mut um = vec![0.0; p.fixed.len()];
        let it = mg.solve(&p.cases[0].force, &mut um, 1e-10, 200).unwrap();
        let err = ud.iter().zip(&um).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        let big = ud.iter().map(|a| a.abs()).fold(0.0, f64::max);
        assert!(err < 1e-7 * big, "err {err} of {big} after {it} iterations");
        println!("{it} CG iterations");
        assert!(it < 25, "{it} CG iterations");
    }

    #[test]
    fn galerkin_coarse_operator() {
        let p = cantilever([16, 8, 8]);
        let rho: Vec<f64> = (0..p.grid.cells()).map(|e| 0.2 + 0.8 * ((e * 7919) % 13) as f64 / 12.0).collect();
        let sc = stiffness(&p, &rho, &Settings::default());
        let mut mg = Solver::new(&p.grid, p.nu, &p.fixed, &vec![true; p.grid.cells()]);
        mg.coarse_dofs = 100;
        mg.update(&sc).unwrap();
        let nf = mg.levels[0].free.len();
        let nc = mg.levels[1].free.len();
        let xc: Vec<f64> = (0..nc).map(|i| if mg.levels[1].free[i] { ((i * 31) % 17) as f64 - 8.0 } else { 0.0 }).collect();
        let mut xf = vec![0.0; nf];
        mg.prolong(0, &xc, &mut xf);
        let mut af = vec![0.0; nf];
        mg.apply(0, &xf, &mut af);
        let mut rap = vec![0.0; nc];
        mg.restrict(0, &af, &mut rap);
        let mut ac = vec![0.0; nc];
        mg.apply(1, &xc, &mut ac);
        let err = rap.iter().zip(&ac).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        let big = rap.iter().map(|a| a.abs()).fold(0.0, f64::max);
        // the coarse operator is Pᵀ A P
        assert!(err < 1e-4 * big);
    }

    fn run(p: &Problem, s: &Settings) -> Outcome {
        optimise(p, s, &mut |_, _| {}, &|| false).unwrap()
    }

    #[test]
    fn volume_constraint_holds() {
        let p = cantilever([24, 8, 4]);
        for projection in [false, true] {
            let s = Settings { volume_fraction: 0.35, projection, max_iter: 150, ..Settings::default() };
            let o = run(&p, &s);
            assert!((o.volume - 0.35).abs() < 0.005, "projection {projection}: volume {}", o.volume);
            // the compliance fell well below the uniform start's
            let first = o.history[0].compliance;
            assert!(o.compliance < 0.6 * first, "{} vs {first}", o.compliance);
            if projection {
                let grey = o.density.iter().filter(|d| **d > 0.1 && **d < 0.9).count();
                assert!(grey < o.density.len() / 10, "{grey} grey cells");
            }
        }
    }

    #[test]
    fn kept_in_and_out_cells() {
        let mut p = cantilever([24, 8, 4]);
        // keep the top far corner (unloaded, so the optimiser would empty it) and keep out a block
        let g = p.grid.clone();
        for e in 0..g.cells() {
            let [i, j, _] = g.cell_ijk(e);
            if i >= 20 && j >= 6 {
                p.cells[e] = Cell::Solid;
            }
            if (8..12).contains(&i) && j < 3 {
                p.cells[e] = Cell::Outside;
            }
        }
        let s = Settings { volume_fraction: 0.4, projection: true, max_iter: 120, ..Settings::default() };
        let o = run(&p, &s);
        for e in 0..g.cells() {
            match p.cells[e] {
                Cell::Solid => assert_eq!(o.density[e], 1.0),
                Cell::Outside => assert_eq!(o.density[e], 0.0),
                Cell::Design => {}
            }
        }
        assert!((o.volume - 0.4).abs() < 0.005, "volume {}", o.volume);
    }

    #[test]
    fn too_much_kept_in() {
        let mut p = cantilever([8, 4, 2]);
        p.cells.iter_mut().take(40).for_each(|c| *c = Cell::Solid);
        let s = Settings { volume_fraction: 0.3, ..Settings::default() };
        assert!(optimise(&p, &s, &mut |_, _| {}, &|| false).unwrap_err().contains("kept-in"));
    }

    #[test]
    #[ignore]
    fn bench_matvec() {
        let p = cantilever(
            std::env::var("TOPOPT_N")
                .map(|v| {
                    let v: Vec<usize> = v.split('x').map(|a| a.parse().unwrap()).collect();
                    [v[0], v[1], v[2]]
                })
                .unwrap_or([128, 64, 64]),
        );
        let rho = vec![0.5; p.grid.cells()];
        let mut mg = Solver::new(&p.grid, p.nu, &p.fixed, &vec![true; p.grid.cells()]);
        mg.update(&stiffness(&p, &rho, &Settings::default())).unwrap();
        let x: Vec<f64> = (0..p.fixed.len()).map(|i| if mg.levels[0].free[i] { (i % 7) as f64 } else { 0.0 }).collect();
        let mut y = vec![0.0; x.len()];
        let t = Instant::now();
        for _ in 0..20 {
            mg.apply(0, &x, &mut y);
        }
        let dt = t.elapsed().as_secs_f64() / 20.0;
        println!("matvec {} cells: {:.4} s, {:.1} GFlop/s", p.grid.cells(), dt, p.grid.cells() as f64 * 1152.0 / dt / 1e9);
        for l in 0..mg.levels() {
            let n = mg.levels[l].free.len();
            let x = vec![1.0; n];
            let mut y = vec![0.0; n];
            let t = Instant::now();
            for _ in 0..10 {
                mg.apply(l, &x, &mut y);
            }
            let ta = t.elapsed().as_secs_f64() / 10.0;
            let t = Instant::now();
            for _ in 0..10 {
                mg.vcycle(l, &x, &mut y);
            }
            println!("level {l} {:?}: apply {:.5} s, vcycle {:.5} s", mg.levels[l].n, ta, t.elapsed().as_secs_f64() / 10.0);
        }
    }

    /// Benchmarks: `cargo test --release topopt::tests::bench -- --ignored --nocapture`, with
    /// TOPOPT_BENCH_OUT=dir to write each density field (raw f32, x fastest) and history (CSV).
    #[test]
    #[ignore]
    fn bench() {
        let out = std::env::var("TOPOPT_BENCH_OUT").ok();
        let which = std::env::var("TOPOPT_BENCH").unwrap_or_else(|_| "mbb,cantilever,timing".into());
        let save = |name: &str, p: &Problem, o: &Outcome| {
            let Some(dir) = &out else { return };
            std::fs::create_dir_all(dir).unwrap();
            let bytes: Vec<u8> = o.density.iter().flat_map(|d| d.to_le_bytes()).collect();
            std::fs::write(format!("{dir}/{name}-{}x{}x{}.f32", p.grid.n[0], p.grid.n[1], p.grid.n[2]), bytes).unwrap();
            let mut csv = String::from("iter,compliance,volume,change,beta,cg_iters,seconds\n");
            for h in &o.history {
                csv += &format!("{},{},{},{},{},{},{}\n", h.iter, h.compliance, h.volume, h.change, h.beta, h.cg_iters, h.seconds);
            }
            std::fs::write(format!("{dir}/{name}.csv"), csv).unwrap();
        };
        let report = |name: &str, p: &Problem, o: &Outcome| {
            let t: f64 = o.history.iter().map(|h| h.seconds).sum();
            let cg: usize = o.history.iter().map(|h| h.cg_iters).sum();
            println!(
                "{name} {:?}: {} cells, {} iterations ({}), c = {:.4}, volume {:.4}, {:.2} s ({:.3} s/iteration, {:.1} CG/iteration)",
                p.grid.n,
                p.grid.cells(),
                o.history.len(),
                if o.converged { "converged" } else { "max" },
                o.compliance,
                o.volume,
                t,
                t / o.history.len() as f64,
                cg as f64 / o.history.len() as f64
            );
        };
        if which.contains("mbb") {
            let p = mbb([60, 20, 1]);
            let s = Settings { volume_fraction: 0.5, filter_radius: 1.5, cg_tol: 1e-9, ..Settings::default() };
            let o = run(&p, &s);
            report("mbb", &p, &o);
            save("mbb", &p, &o);
        }
        if which.contains("cantilever") {
            let p = cantilever([60, 20, 4]);
            let s = Settings { volume_fraction: 0.3, filter_radius: 1.5, cg_tol: 1e-9, ..Settings::default() };
            let o = run(&p, &s);
            report("cantilever", &p, &o);
            save("cantilever", &p, &o);
        }
        if which.contains("projection") {
            let p = cantilever([96, 32, 16]);
            let s = Settings { volume_fraction: 0.15, filter_radius: 2.0, projection: true, max_iter: 250, ..Settings::default() };
            let o = run(&p, &s);
            report("cantilever-projection", &p, &o);
            save("cantilever-projection", &p, &o);
        }
        if which.contains("timing") {
            for n in [[64, 32, 32], [128, 64, 64], [192, 96, 96]] {
                let p = cantilever(n);
                let s = Settings { volume_fraction: 0.12, filter_radius: 2.0, max_iter: 5, ..Settings::default() };
                let o = run(&p, &s);
                report("timing", &p, &o);
            }
        }
    }
}
