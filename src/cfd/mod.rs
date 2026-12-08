//! Flow solver: incompressible (low-Mach) flow of air or water by the lattice Boltzmann method on a
//! voxel grid, run on the GPU (wgpu compute) when there is one and on the CPU (rayon) otherwise.
//!
//! The model is D3Q19 with a regularised BGK collision (Latt & Chopard 2006) and an optional
//! Smagorinsky large-eddy model (Hou et al. 1996), Guo forcing for a body force, half-way
//! bounce-back walls with Bouzidi interpolation where the wall's distance along a link is known,
//! moving-wall bounce-back for velocity boundaries and anti-bounce-back for pressure boundaries.
//! Distributions are stored shifted by their rest-state weights (`f - w`) in f32, which keeps the
//! small departures from rest that carry the flow accurate.
//!
//! Everything here is in lattice units: a cell is 1, a time step is 1, the fluid density at rest is
//! 1 and pressure is `ρ / 3`. The study model turns physical sizes, speeds and viscosities into
//! these. Its error grows with the Mach number of the lattice speeds (about 2 % on drag at a peak of
//! 0.13, 0.6 % at half that, see the tests), so the study keeps the fastest flow near 0.05 cells per step.
//!
//! The grid wraps around on every side (periodic); a domain with ends is made by marking the cells
//! on its border as walls, inlets or outlets.

pub mod cache;
mod cpu;
mod gpu;
pub mod study;
#[cfg(test)]
mod tests;
pub mod voxel;

use std::collections::HashMap;

pub const Q: usize = 19;

/// Lattice velocities: rest, the 6 faces, the 12 edges. Opposite directions are neighbours (1/2, 3/4, …).
pub const C: [[i32; 3]; Q] = [
    [0, 0, 0],
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
    [1, 1, 0],
    [-1, -1, 0],
    [1, 0, 1],
    [-1, 0, -1],
    [0, 1, 1],
    [0, -1, -1],
    [1, -1, 0],
    [-1, 1, 0],
    [1, 0, -1],
    [-1, 0, 1],
    [0, 1, -1],
    [0, -1, 1],
];

pub const W: [f32; Q] = [
    1.0 / 3.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 18.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
    1.0 / 36.0,
];

/// The direction `i` reflected in a plane normal to `axis`.
pub fn mirror(i: usize, axis: usize) -> usize {
    let mut c = C[i];
    c[axis] = -c[axis];
    (0..Q).find(|&k| C[k] == c).unwrap()
}

pub const fn opp(i: usize) -> usize {
    if i == 0 {
        0
    } else if i % 2 == 1 {
        i + 1
    } else {
        i - 1
    }
}

/// Cell kinds, in the low 8 bits of a cell's flags; the rest holds the wall's body or the boundary's
/// entry in the boundary table.
pub const FLUID: u32 = 0;
pub const WALL: u32 = 1;
pub const VELOCITY: u32 = 2;
pub const PRESSURE: u32 = 3;
/// A free-slip wall (symmetry plane): populations reflect off it like light off a mirror. Its boundary
/// entry's first value is the wall's normal axis (0, 1, 2).
pub const SLIP: u32 = 4;
/// The body of walls that belong to no part (outside an internal flow): no force is measured on them.
pub const NO_BODY: u32 = 0xff_ffff;
/// No boundary entry (a fluid cell with only fluid neighbours).
pub const NONE: u32 = u32::MAX;

/// Model settings in lattice units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    /// Kinematic viscosity (cells² per step); the relaxation time is `3ν + ½`.
    pub nu: f32,
    /// Smagorinsky constant for the large-eddy model (0: off; 0.1-0.17 typical).
    pub smagorinsky: f32,
    /// Body force per unit volume (drives periodic channels; gravity for buoyancy later).
    pub force: [f32; 3],
    /// Relaxation time of the stress's trace, which sets the bulk viscosity (0: the same as the shear
    /// one). 1 damps sound waves (from a sudden start, bouncing between the domain's ends) strongly
    /// without touching the incompressible flow.
    pub bulk: f32,
}

impl Default for Model {
    fn default() -> Self {
        Model { nu: 1.0 / 6.0, smagorinsky: 0.0, force: [0.0; 3], bulk: 0.0 }
    }
}

/// A grid and its boundaries, ready to hand to a [`Solver`].
#[derive(Clone, Debug)]
pub struct Setup {
    pub n: [usize; 3],
    /// Per cell: kind (low 8 bits) and body or boundary entry (the rest).
    pub flags: Vec<u32>,
    /// Boundary values, by entry: velocity (x, y, z) and density.
    pub bc: Vec<[f32; 4]>,
    /// Where walls cut links, as a fraction of the link from the fluid cell's centre: by cell, per
    /// direction (0: not known, taken as ½).
    pub cuts: HashMap<usize, [f32; Q]>,
    /// Velocity everywhere at the start.
    pub start: [f32; 3],
    pub model: Model,
}

impl Setup {
    pub fn new(n: [usize; 3], model: Model) -> Setup {
        Setup { n, flags: vec![FLUID; n[0] * n[1] * n[2]], bc: Vec::new(), cuts: HashMap::new(), start: [0.0; 3], model }
    }
    pub fn cells(&self) -> usize {
        self.flags.len()
    }
    pub fn idx(&self, x: usize, y: usize, z: usize) -> usize {
        x + self.n[0] * (y + self.n[1] * z)
    }
    pub fn xyz(&self, i: usize) -> [usize; 3] {
        [i % self.n[0], (i / self.n[0]) % self.n[1], i / (self.n[0] * self.n[1])]
    }
    /// The neighbour of cell `i` one step along `c`, wrapping around the grid.
    pub fn step(&self, i: usize, c: [i32; 3]) -> usize {
        let p = self.xyz(i);
        let w = |a: usize, d: i32, n: usize| ((a as i64 + d as i64).rem_euclid(n as i64)) as usize;
        self.idx(w(p[0], c[0], self.n[0]), w(p[1], c[1], self.n[1]), w(p[2], c[2], self.n[2]))
    }
    pub fn kind(&self, i: usize) -> u32 {
        self.flags[i] & 0xff
    }
    pub fn set_wall(&mut self, i: usize, body: u32) {
        self.flags[i] = WALL | (body << 8);
    }
    /// A new boundary entry: velocity and density.
    pub fn add_bc(&mut self, v: [f32; 4]) -> u32 {
        self.bc.push(v);
        (self.bc.len() - 1) as u32
    }
    /// The cell is a moving wall (inlet, lid) with the velocity of boundary entry `bc`.
    pub fn set_velocity(&mut self, i: usize, bc: u32) {
        self.flags[i] = VELOCITY | (bc << 8);
    }
    /// The cell is a free-slip wall (symmetry plane) normal to the axis of boundary entry `bc` (its first value).
    pub fn set_slip(&mut self, i: usize, bc: u32) {
        self.flags[i] = SLIP | (bc << 8);
    }
    /// The cell is an opening at the density of boundary entry `bc` (pressure `ρ / 3`).
    pub fn set_pressure(&mut self, i: usize, bc: u32) {
        self.flags[i] = PRESSURE | (bc << 8);
    }
    /// Marks the cells whose centres are inside a solid as walls of `body`; `cut(p, d)` gives where
    /// the segment from `p` to `p + d` (a fluid cell's centre and a lattice link) first enters the
    /// solid, as a fraction of it, and is used for the wall's exact position (Bouzidi).
    pub fn solid(&mut self, body: u32, inside: impl Fn([f64; 3]) -> bool + Sync, cut: impl Fn([f64; 3], [f64; 3]) -> Option<f64>) {
        let centre = |s: &Setup, i: usize| {
            let p = s.xyz(i);
            [p[0] as f64, p[1] as f64, p[2] as f64]
        };
        for i in 0..self.cells() {
            if inside(centre(self, i)) {
                self.set_wall(i, body);
            }
        }
        for i in 0..self.cells() {
            if self.kind(i) != FLUID {
                continue;
            }
            let p = centre(self, i);
            for k in 1..Q {
                let j = self.step(i, C[k]);
                if self.kind(j) != WALL || self.flags[j] >> 8 != body {
                    continue;
                }
                let d = [C[k][0] as f64, C[k][1] as f64, C[k][2] as f64];
                if let Some(q) = cut(p, d) {
                    self.cuts.entry(i).or_insert([0.0; Q])[k] = q.clamp(1e-3, 1.0) as f32;
                }
            }
        }
    }

    /// The cells next to anything that isn't fluid, each with its 19 cut fractions: the boundary table.
    fn boundary(&self) -> (Vec<u32>, Vec<u32>, Vec<f32>) {
        let mut index = vec![NONE; self.cells()];
        let mut cells = Vec::new();
        let mut q = Vec::new();
        for i in 0..self.cells() {
            if self.kind(i) != FLUID {
                continue;
            }
            if (1..Q).any(|k| self.kind(self.step(i, C[k])) != FLUID) {
                index[i] = cells.len() as u32;
                cells.push(i as u32);
                q.extend_from_slice(&self.cuts.get(&i).copied().unwrap_or([0.0; Q]));
            }
        }
        (index, cells, q)
    }

    /// Memory the solver needs (bytes): two copies of the distributions plus flags and boundary index.
    pub fn memory(cells: usize) -> u64 {
        cells as u64 * (2 * Q as u64 * 4 + 8)
    }
}

/// The equilibrium distribution.
#[inline]
pub fn feq(i: usize, rho: f32, u: [f32; 3]) -> f32 {
    let c = C[i];
    let cu = c[0] as f32 * u[0] + c[1] as f32 * u[1] + c[2] as f32 * u[2];
    let uu = u[0] * u[0] + u[1] * u[1] + u[2] * u[2];
    W[i] * rho * (1.0 + 3.0 * cu + 4.5 * cu * cu - 1.5 * uu)
}

/// Which hardware to run on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    /// The GPU when there is one (and `RCAD_CFD_CPU` isn't set), else the CPU.
    Auto,
    Gpu,
    Cpu,
}

pub(crate) struct Tables {
    pub n: [u32; 3],
    pub flags: Vec<u32>,
    pub bc: Vec<[f32; 4]>,
    pub bidx: Vec<u32>,
    pub bcells: Vec<u32>,
    pub q: Vec<f32>,
    pub model: Model,
}

enum Backend {
    Cpu(cpu::Cpu),
    Gpu(gpu::Gpu),
}

/// A running flow simulation.
pub struct Solver {
    backend: Backend,
    n: [usize; 3],
    /// Boundary cells (where forces are measured), in boundary-table order.
    bcells: Vec<u32>,
    pub steps: u64,
}

impl Solver {
    pub fn new(setup: &Setup, device: Device) -> Result<Solver, String> {
        let (bidx, bcells, q) = setup.boundary();
        if setup.bc.len() >= 1 << 24 {
            return Err("too many boundary entries".into());
        }
        let nu = setup.model.nu;
        if !(nu > 0.0) {
            return Err(format!("viscosity must be positive (lattice ν = {nu})"));
        }
        let t = Tables {
            n: [setup.n[0] as u32, setup.n[1] as u32, setup.n[2] as u32],
            flags: setup.flags.clone(),
            bc: setup.bc.clone(),
            bidx,
            bcells: bcells.clone(),
            q,
            model: setup.model,
        };
        let cpu_forced = std::env::var_os("RCAD_CFD_CPU").is_some_and(|v| !v.is_empty() && v != "0");
        let backend = match device {
            Device::Cpu => Backend::Cpu(cpu::Cpu::new(t, setup.start)),
            Device::Gpu => Backend::Gpu(gpu::Gpu::new(&t, setup.start)?),
            Device::Auto if cpu_forced => Backend::Cpu(cpu::Cpu::new(t, setup.start)),
            Device::Auto => match gpu::Gpu::new(&t, setup.start) {
                Ok(g) => Backend::Gpu(g),
                Err(e) => {
                    log::info!("flow solver on the CPU: {e}");
                    Backend::Cpu(cpu::Cpu::new(t, setup.start))
                }
            },
        };
        Ok(Solver { backend, n: setup.n, bcells, steps: 0 })
    }

    /// What it runs on, e.g. "GPU: Tesla P4 (Vulkan)" or "CPU (12 threads)".
    pub fn device(&self) -> String {
        match &self.backend {
            Backend::Cpu(_) => format!("CPU ({} threads)", rayon::current_num_threads()),
            Backend::Gpu(g) => format!("GPU: {}", g.name),
        }
    }
    pub fn on_gpu(&self) -> bool {
        matches!(self.backend, Backend::Gpu(_))
    }
    pub fn size(&self) -> [usize; 3] {
        self.n
    }

    pub fn run(&mut self, steps: u32) {
        match &mut self.backend {
            Backend::Cpu(c) => c.run(steps),
            Backend::Gpu(g) => g.run(steps),
        }
        self.steps += steps as u64;
    }

    /// Density and velocity of every cell (zero outside the fluid).
    pub fn moments(&mut self) -> Vec<[f32; 4]> {
        match &mut self.backend {
            Backend::Cpu(c) => c.moments(),
            Backend::Gpu(g) => g.moments(),
        }
    }

    /// Force of the fluid on each wall body over the last step (index = body id), by momentum exchange.
    pub fn forces(&mut self) -> Vec<[f64; 3]> {
        let raw = match &mut self.backend {
            Backend::Cpu(c) => c.forces(),
            Backend::Gpu(g) => g.forces(),
        };
        let mut out: Vec<[f64; 3]> = Vec::new();
        for f in raw.iter().take(self.bcells.len()) {
            if f[3] < 0.0 || f[3] as u32 >= NO_BODY {
                continue;
            }
            let b = f[3] as usize;
            if out.len() <= b {
                out.resize(b + 1, [0.0; 3]);
            }
            for a in 0..3 {
                out[b][a] += f[a] as f64;
            }
        }
        out
    }

    /// Changes a boundary entry (e.g. ramping an inlet up).
    pub fn set_bc(&mut self, entry: u32, v: [f32; 4]) {
        match &mut self.backend {
            Backend::Cpu(c) => c.t.bc[entry as usize] = v,
            Backend::Gpu(g) => g.set_bc(entry, v),
        }
    }
}
