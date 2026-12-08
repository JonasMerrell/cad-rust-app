//! A flow study of a Part Studio's parts: the fluid, the domain (inside the parts or a wind tunnel
//! around them), openings on picked faces (inlets, outlets, fans), and its results in physical units.
//!
//! Units at this level: lengths mm, speeds m/s, pressures Pa (above ambient), flow rates l/min,
//! forces N, density kg/m³, dynamic viscosity Pa·s.

use std::collections::HashMap;

use glam::DVec3;
use serde::{Deserialize, Serialize};

use super::voxel::{self, Bins, Grid};
use super::{C, Device, Model, NO_BODY, Q, Setup, Solver, WALL};
use crate::doc::BodyId;
use crate::fea::{FacePick, Input};

/// Where the fluid is.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    /// Air or water flowing round the parts in a box (a wind tunnel), at `wind`.
    #[default]
    External,
    /// The space inside the parts (ducts, enclosures), reached from the openings; every opening must be
    /// closed with a lid whose inner face is picked.
    Internal,
}

impl Domain {
    pub fn key(self) -> &'static str {
        match self {
            Domain::External => "external",
            Domain::Internal => "internal",
        }
    }
}

/// What an opening does.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OpeningKind {
    /// Fluid enters at this speed (m/s), along the face's normal into the fluid.
    Velocity { speed: f64 },
    /// Fluid enters at this flow rate (l/min), spread evenly over the faces.
    FlowRate { flow: f64 },
    /// Open to the surroundings at this pressure above ambient (Pa): an outlet.
    Pressure {
        #[serde(default)]
        pressure: f64,
    },
    /// A fan blowing into the fluid, with a straight-line fan curve: `flow` (l/min) at no back pressure
    /// down to none at `pressure` (Pa).
    Fan { flow: f64, pressure: f64 },
}

impl OpeningKind {
    pub fn key(&self) -> &'static str {
        match self {
            OpeningKind::Velocity { .. } => "velocity",
            OpeningKind::FlowRate { .. } => "flow_rate",
            OpeningKind::Pressure { .. } => "pressure",
            OpeningKind::Fan { .. } => "fan",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Opening {
    pub id: u64,
    pub name: String,
    #[serde(flatten)]
    pub kind: OpeningKind,
    pub faces: Vec<FacePick>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suppressed: bool,
}

/// A flow study's settings (the `flow` of a Simulation tab whose analysis is `flow`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Flow {
    #[serde(default)]
    pub domain: Domain,
    /// "air" or "water"; `density` and `viscosity` override it.
    #[serde(default = "air")]
    pub fluid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viscosity: Option<f64>,
    /// External flow: the air's velocity far from the parts (m/s).
    #[serde(default = "wind")]
    pub wind: [f64; 3],
    /// External flow: the tunnel's box (mm); None: sized round the parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<[[f64; 3]; 2]>,
    #[serde(default)]
    pub openings: Vec<Opening>,
    /// Cell size (mm); None: worked out from the domain's size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<f64>,
    /// How long to simulate (s of flow); None: until the flow settles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f64>,
    /// Large-eddy turbulence model (Smagorinsky).
    #[serde(default = "yes")]
    pub turbulence: bool,
    #[serde(default)]
    pub next_id: u64,
}

fn air() -> String {
    "air".into()
}
fn wind() -> [f64; 3] {
    [5.0, 0.0, 0.0]
}
fn yes() -> bool {
    true
}

impl Default for Flow {
    fn default() -> Self {
        Flow {
            domain: Domain::External,
            fluid: air(),
            density: None,
            viscosity: None,
            wind: wind(),
            tunnel: None,
            openings: vec![],
            cell: None,
            time: None,
            turbulence: true,
            next_id: 1,
        }
    }
}

/// Fluids: name, density kg/m³, dynamic viscosity Pa·s (20 °C).
pub const FLUIDS: &[(&str, f64, f64)] = &[("air", 1.204, 1.825e-5), ("water", 998.2, 1.002e-3)];

impl Flow {
    pub fn is_default(&self) -> bool {
        *self == Flow::default()
    }
    /// Density (kg/m³) and dynamic viscosity (Pa·s).
    pub fn fluid_props(&self) -> (f64, f64) {
        let base = FLUIDS.iter().find(|f| f.0.eq_ignore_ascii_case(&self.fluid)).copied().unwrap_or(FLUIDS[0]);
        (self.density.unwrap_or(base.1), self.viscosity.unwrap_or(base.2))
    }
    pub fn add_opening(&mut self, kind: OpeningKind) -> u64 {
        self.next_id = self.next_id.max(1 + self.openings.iter().map(|o| o.id).max().unwrap_or(0));
        let id = self.next_id;
        self.next_id += 1;
        let label = match kind {
            OpeningKind::Velocity { .. } | OpeningKind::FlowRate { .. } => "Inlet",
            OpeningKind::Pressure { .. } => "Outlet",
            OpeningKind::Fan { .. } => "Fan",
        };
        let n = self.openings.iter().filter(|o| std::mem::discriminant(&o.kind) == std::mem::discriminant(&kind)).count() + 1;
        self.openings.push(Opening { id, name: format!("{label} {n}"), kind, faces: vec![], suppressed: false });
        id
    }
    fn active(&self) -> impl Iterator<Item = &Opening> {
        self.openings.iter().filter(|o| !o.suppressed)
    }
}

/// Cells a run aims for when the cell size is automatic: as many as the device gets through in about a
/// minute of a typical run.
pub fn target_cells(gpu: bool) -> f64 {
    if gpu { 4.0e6 } else { 3.0e5 }
}

/// Most times the flow passes through the box in a run with no time given.
const MAX_FLOW_THROUGHS: f64 = 8.0;
/// Checks per flow-through (the settle check compares the means of the last two flow-throughs).
const CHECKS: f64 = 10.0;

/// Relaxation time of the bulk part (see `Model::bulk`): sound from the start dies out in a few passes.
pub const BULK: f32 = 1.0;

/// Speed the fastest flow should have in lattice units: the method's error grows with its square.
const U_LATTICE: f64 = 0.05;

/// The box the fluid fills (mm) before it is cut into cells, and the flow's main direction.
fn domain_box(flow: &Flow, input: &Input) -> (DVec3, DVec3) {
    let (lo, hi) = input.bounds();
    match flow.domain {
        Domain::Internal => (lo, hi),
        Domain::External => {
            if let Some(t) = flow.tunnel {
                return (DVec3::from(t[0]).min(DVec3::from(t[1])), DVec3::from(t[0]).max(DVec3::from(t[1])));
            }
            let size = (hi - lo).max_element().max(1e-3);
            let w = DVec3::from(flow.wind);
            let dir = if w.length() > 0.0 { w / w.length() } else { DVec3::X };
            // 2.5 sizes to the sides (a cube's drag is then within a few % of an endless space's), 2
            // upstream, 5 downstream for the wake
            let mut a = lo - DVec3::splat(2.5 * size);
            let mut b = hi + DVec3::splat(2.5 * size);
            for ax in 0..3 {
                if dir[ax] > 0.3 {
                    a[ax] = lo[ax] - 2.0 * size;
                    b[ax] = hi[ax] + 5.0 * size;
                } else if dir[ax] < -0.3 {
                    a[ax] = lo[ax] - 5.0 * size;
                    b[ax] = hi[ax] + 2.0 * size;
                }
            }
            (a, b)
        }
    }
}

/// The study's grid of `h` cells. Internal flows get two cells round the parts, so the grid's
/// wrap-around never joins two sides.
fn domain_grid(flow: &Flow, input: &Input, h: f64) -> Grid {
    let (lo, hi) = domain_box(flow, input);
    match flow.domain {
        Domain::Internal => Grid::covering(lo - DVec3::splat(2.0 * h), hi + DVec3::splat(2.0 * h), h),
        Domain::External => Grid::covering(lo, hi, h),
    }
}

/// The cell size a study uses (mm).
pub fn cell_size(flow: &Flow, input: &Input, gpu: bool) -> f64 {
    if let Some(h) = flow.cell.filter(|h| *h > 0.0) {
        return h;
    }
    let (lo, hi) = domain_box(flow, input);
    let v = (hi - lo).x * (hi - lo).y * (hi - lo).z;
    crate::fea::nice((v.max(1e-9) / target_cells(gpu)).cbrt())
}

/// Area (mm²) of the faces of the parts an opening is on, and their mean normal.
fn faces_of(input: &Input, picks: &[FacePick]) -> (Vec<u32>, f64) {
    let ids: Vec<u32> = picks.iter().filter_map(|p| input.resolve(p)).collect();
    let area = input.tris.iter().zip(&input.face).filter(|(_, f)| ids.contains(f)).map(|(t, _)| (t[1] - t[0]).cross(t[2] - t[0]).length() / 2.0).sum();
    (ids, area)
}

fn unit_normal(picks: &[FacePick]) -> DVec3 {
    let n: DVec3 = picks.iter().map(|p| DVec3::from(p.normal).normalize_or_zero()).sum();
    n.normalize_or_zero()
}

/// The speed (m/s) the study's fastest flow is expected to reach, which sets its time step.
fn reference_speed(flow: &Flow, input: &Input) -> f64 {
    let mut u: f64 = 0.0;
    let mut inflow = 0.0; // m³/s
    let mut outlet_area = 0.0; // m²
    for o in flow.active() {
        let (_, area) = faces_of(input, &o.faces);
        let a = area * 1e-6;
        match o.kind {
            OpeningKind::Velocity { speed } => {
                u = u.max(speed.abs());
                inflow += speed.max(0.0) * a;
            }
            OpeningKind::FlowRate { flow } | OpeningKind::Fan { flow, .. } => {
                let q = flow.max(0.0) / 60_000.0;
                if a > 0.0 {
                    u = u.max(q / a);
                }
                inflow += q;
            }
            OpeningKind::Pressure { .. } => outlet_area += a,
        }
    }
    if flow.domain == Domain::External {
        u = u.max(DVec3::from(flow.wind).length() * 1.5);
    }
    // the flow speeds up where the way out is narrower than the way in
    if outlet_area > 0.0 {
        u = u.max(inflow / outlet_area);
    }
    u.max(1e-3)
}

/// Lattice and physical units of a run.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Units {
    /// Cell size (m).
    pub dx: f64,
    /// Time step (s).
    pub dt: f64,
    /// Fluid density (kg/m³).
    pub rho: f64,
    /// Kinematic viscosity (m²/s).
    pub nu: f64,
}

impl Units {
    fn new(h_mm: f64, u_ref: f64, rho: f64, mu: f64) -> Units {
        let dx = h_mm * 1e-3;
        let nu = mu / rho;
        let mut dt = U_LATTICE * dx / u_ref;
        // slow, viscous flows: keep the relaxation time sensible (lattice viscosity at most 0.4)
        dt = dt.min(0.4 * dx * dx / nu);
        Units { dx, dt, rho, nu }
    }
    pub fn speed(&self, v: f64) -> f64 {
        v * self.dt / self.dx
    }
    pub fn speed_phys(&self, v: f64) -> f64 {
        v * self.dx / self.dt
    }
    /// Lattice density for a pressure above ambient (Pa).
    pub fn density(&self, p: f64) -> f64 {
        1.0 + 3.0 * p / (self.rho * (self.dx / self.dt).powi(2))
    }
    /// Pressure above ambient (Pa) of a lattice density.
    pub fn pressure(&self, rho: f64) -> f64 {
        (rho - 1.0) / 3.0 * self.rho * (self.dx / self.dt).powi(2)
    }
    pub fn force(&self, f: f64) -> f64 {
        f * self.rho * self.dx.powi(4) / (self.dt * self.dt)
    }
    pub fn nu_lattice(&self) -> f64 {
        self.nu * self.dt / (self.dx * self.dx)
    }
}

/// What a run will take.
#[derive(Clone, Copy, Debug)]
pub struct Cost {
    pub cells: usize,
    pub cell_mm: f64,
    pub bytes: u64,
    pub steps: u64,
    pub secs: f64,
}

/// Speed in cell updates per second (million) a device manages; measured on a Tesla P4 and a 12-core Xeon.
fn mlups(gpu: bool) -> f64 {
    if gpu { 800.0 } else { 15.0 }
}

pub fn gpu_name() -> Option<String> {
    if std::env::var_os("RCAD_CFD_CPU").is_some_and(|v| !v.is_empty() && v != "0") {
        return None;
    }
    super::gpu::available()
}

/// The time to simulate (s) and its steps: the given time, else up to 8 flow-throughs (a run stops
/// earlier when the flow settles).
fn run_length(flow: &Flow, grid: &Grid, u: &Units, u_ref: f64) -> (f64, u64) {
    let span = grid.n.iter().copied().max().unwrap_or(1) as f64 * u.dx;
    let t = flow.time.unwrap_or(MAX_FLOW_THROUGHS * span / u_ref);
    (t, (t / u.dt).ceil().max(1.0) as u64)
}

pub fn estimate(flow: &Flow, input: &Input) -> Cost {
    let gpu = gpu_name().is_some();
    let h = cell_size(flow, input, gpu);
    let grid = domain_grid(flow, input, h);
    let (rho, mu) = flow.fluid_props();
    let u_ref = reference_speed(flow, input);
    let units = Units::new(h, u_ref, rho, mu);
    let (_, steps) = run_length(flow, &grid, &units, u_ref);
    let cells = grid.cells();
    Cost { cells, cell_mm: h, bytes: Setup::memory(cells), steps, secs: cells as f64 * steps as f64 / (mlups(gpu) * 1e6) }
}

/// An opening as the run sees it.
struct Port {
    name: String,
    kind: OpeningKind,
    bc: u32,
    /// Unit normal into the fluid.
    normal: DVec3,
    area_m2: f64,
    /// (fluid cell, axis direction from it into the opening).
    pairs: Vec<(u32, [i32; 3])>,
}

/// A study turned into a lattice.
pub struct Prepared {
    pub setup: Setup,
    pub grid: Grid,
    pub units: Units,
    pub u_ref: f64,
    ports: Vec<Port>,
    /// Kind of each cell for the results: 0 fluid, 1 part, 2 opening, 3 not in the flow, 4 the tunnel's sides.
    pub kind: Vec<u8>,
    pub bodies: Vec<BodyId>,
    pub warnings: Vec<String>,
}

fn mm(p: DVec3) -> String {
    format!("[{:.1}, {:.1}, {:.1}]", p.x, p.y, p.z)
}

pub fn prepare(flow: &Flow, input: &Input, gpu: bool) -> Result<Prepared, String> {
    if input.tris.is_empty() {
        return Err("no parts to simulate the flow round".into());
    }
    let mut warnings = Vec::new();
    let h = cell_size(flow, input, gpu);
    let grid = domain_grid(flow, input, h);
    let cells = grid.cells();
    if cells > 400_000_000 {
        return Err(format!("{cells} cells of {h} mm is too many: give a larger cell size"));
    }
    let (rho, mu) = flow.fluid_props();
    if !(rho > 0.0 && mu > 0.0) {
        return Err("the fluid's density and viscosity must be above 0".into());
    }
    let u_ref = reference_speed(flow, input);
    let units = Units::new(h, u_ref, rho, mu);
    let nu = units.nu_lattice();

    // parts
    let solid = voxel::solid(&grid, &input.tris, &input.body);
    let bins = Bins::new(&input.tris, grid.lo() - DVec3::splat(h), grid.hi() + DVec3::splat(h), (2.0 * h).max((grid.hi() - grid.lo()).max_element() / 512.0));
    // openings: their faces
    let mut face_port: HashMap<u32, usize> = HashMap::new();
    let mut ports = Vec::new();
    for o in flow.active() {
        if o.faces.is_empty() {
            return Err(format!("opening {:?} has no faces", o.name));
        }
        let (ids, area) = faces_of(input, &o.faces);
        if ids.is_empty() {
            return Err(format!("opening {:?}: its faces aren't on the study's parts", o.name));
        }
        for f in ids {
            face_port.insert(f, ports.len());
        }
        if area / (h * h) < 16.0 {
            warnings.push(format!("opening {:?} is only about {:.0} cells across: give a smaller cell size for a good result there", o.name, (area / (h * h)).sqrt()));
        }
        ports.push(Port { name: o.name.clone(), kind: o.kind, bc: 0, normal: unit_normal(&o.faces), area_m2: area * 1e-6, pairs: vec![] });
    }

    let mut s = Setup::new(grid.n, Model { nu: nu as f32, smagorinsky: if flow.turbulence { 0.16 } else { 0.0 }, force: [0.0; 3], bulk: BULK });
    // the walls cut by each link from an empty cell: (cell, direction) → (fraction, face)
    let empty: Vec<usize> = (0..cells).filter(|&i| solid[i] == voxel::EMPTY).collect();
    let cuts: Vec<(usize, Vec<(usize, f64, u32)>)> = {
        use rayon::prelude::*;
        empty
            .par_iter()
            .filter_map(|&i| {
                let mut v = Vec::new();
                let p = grid.centre(i);
                for k in 1..Q {
                    let j = s.step(i, C[k]);
                    if solid[j] == voxel::EMPTY {
                        continue;
                    }
                    let d = DVec3::new(C[k][0] as f64, C[k][1] as f64, C[k][2] as f64) * h;
                    let (q, face) = match bins.first_hit(p, d) {
                        Some((t, ti)) => (t, input.face[ti as usize]),
                        None => (0.5, u32::MAX),
                    };
                    v.push((k, q, face));
                }
                (!v.is_empty()).then_some((i, v))
            })
            .collect()
    };
    // which solid cells are openings
    let mut port_of: HashMap<usize, usize> = HashMap::new();
    for (i, v) in &cuts {
        for &(k, _, face) in v {
            if let Some(&pi) = face_port.get(&face) {
                port_of.insert(s.step(*i, C[k]), pi);
            }
        }
    }
    let mut kind = vec![0u8; cells];
    for i in 0..cells {
        if solid[i] != voxel::EMPTY {
            s.set_wall(i, solid[i]);
            kind[i] = 1;
        }
    }
    for (pi, port) in ports.iter_mut().enumerate() {
        let n = port.normal;
        let (bc_val, is_p) = match port.kind {
            OpeningKind::Velocity { speed } => ((n * units.speed(speed)).as_vec3().to_array(), false),
            OpeningKind::FlowRate { flow } => {
                let v = if port.area_m2 > 0.0 { flow / 60_000.0 / port.area_m2 } else { 0.0 };
                ((n * units.speed(v)).as_vec3().to_array(), false)
            }
            // a fan is a pressure source (its pressure follows its curve as the run goes)
            OpeningKind::Pressure { .. } | OpeningKind::Fan { .. } => ([0.0; 3], true),
        };
        let rho_bc = match port.kind {
            OpeningKind::Pressure { pressure } | OpeningKind::Fan { pressure, .. } => units.density(pressure) as f32,
            _ => 1.0,
        };
        port.bc = s.add_bc([bc_val[0], bc_val[1], bc_val[2], rho_bc]);
        for (&c, &p) in &port_of {
            if p == pi {
                if is_p {
                    s.set_pressure(c, port.bc);
                } else {
                    s.set_velocity(c, port.bc);
                }
                kind[c] = 2;
            }
        }
    }

    // the tunnel's sides
    if flow.domain == Domain::External {
        let w = DVec3::from(flow.wind);
        let dir = w.normalize_or_zero();
        let far = s.add_bc([units.speed(w.x) as f32, units.speed(w.y) as f32, units.speed(w.z) as f32, 1.0]);
        let out = s.add_bc([0.0, 0.0, 0.0, 1.0]);
        let slip = [0.0f32, 1.0, 2.0].map(|a| s.add_bc([a, 0.0, 0.0, 1.0]));
        s.start = [units.speed(w.x) as f32, units.speed(w.y) as f32, units.speed(w.z) as f32];
        let [nx, ny, nz] = grid.n;
        for i in 0..cells {
            if kind[i] != 0 {
                continue;
            }
            let [x, y, z] = grid.xyz(i);
            // the box's sides this cell is on, as outward normals
            let mut sides = Vec::new();
            for (a, (c, n)) in [(x, nx), (y, ny), (z, nz)].into_iter().enumerate() {
                if c == 0 || c == n - 1 {
                    let mut o = DVec3::ZERO;
                    o[a] = if c == 0 { -1.0 } else { 1.0 };
                    sides.push((a, o));
                }
            }
            if sides.is_empty() {
                continue;
            }
            // upwind: the wind blows in; downwind: open at ambient pressure; along the flow: free-slip
            // walls (symmetry planes), so the tunnel's sides neither drag nor squeeze the flow
            if sides.iter().any(|(_, o)| o.dot(dir) < -0.3) {
                s.set_velocity(i, far);
            } else if sides.iter().any(|(_, o)| o.dot(dir) > 0.3) {
                s.set_pressure(i, out);
            } else {
                s.set_slip(i, slip[sides[0].0]);
            }
            kind[i] = 4;
        }
    }

    // internal: the fluid is what the openings reach
    if flow.domain == Domain::Internal {
        if ports.is_empty() {
            return Err("an internal flow needs openings: pick the inner faces of lids closing the duct's ends as inlets, outlets or fans".into());
        }
        let mut reached = vec![false; cells];
        let mut queue: Vec<usize> = Vec::new();
        for &c in port_of.keys() {
            for k in 1..Q {
                let j = s.step(c, C[k]);
                if kind[j] == 0 && !reached[j] {
                    reached[j] = true;
                    queue.push(j);
                }
            }
        }
        while let Some(i) = queue.pop() {
            let [x, y, z] = grid.xyz(i);
            if x == 0 || y == 0 || z == 0 || x == grid.n[0] - 1 || y == grid.n[1] - 1 || z == grid.n[2] - 1 {
                return Err(format!(
                    "the fluid leaks out of the parts near {} mm: close every opening with a lid and pick the lid's inner face as an inlet, outlet or fan, and keep walls thicker than a cell (or use an external flow)",
                    mm(grid.centre(i))
                ));
            }
            for k in 1..Q {
                let j = s.step(i, C[k]);
                if kind[j] == 0 && !reached[j] {
                    reached[j] = true;
                    queue.push(j);
                }
            }
        }
        for i in 0..cells {
            if kind[i] == 0 && !reached[i] {
                s.set_wall(i, NO_BODY);
                kind[i] = 3;
            }
        }
        if !reached.iter().any(|r| *r) {
            return Err("the openings reach no space inside the parts: pick the lids' inner faces (facing the inside)".into());
        }
    }

    // walls placed exactly where the links cut them
    for (i, v) in &cuts {
        if kind[*i] != 0 {
            continue;
        }
        for &(k, q, _) in v {
            let j = s.step(*i, C[k]);
            if s.kind(j) == WALL {
                s.cuts.entry(*i).or_insert([0.0; Q])[k] = (q as f32).clamp(1e-3, 1.0);
            }
        }
    }
    // the faces between the openings and the fluid, for measuring the flow through them
    for (pi, port) in ports.iter_mut().enumerate() {
        for (&c, &p) in &port_of {
            if p != pi {
                continue;
            }
            for k in 1..7 {
                let j = s.step(c, C[k]);
                if kind[j] == 0 {
                    // from the fluid cell j into the opening c is −C[k]
                    port.pairs.push((j as u32, [-C[k][0], -C[k][1], -C[k][2]]));
                }
            }
        }
        if port.pairs.is_empty() {
            return Err(format!("opening {:?} doesn't touch the flow", port.name));
        }
    }
    let fluid = kind.iter().filter(|k| **k == 0).count();
    if fluid == 0 {
        return Err("no fluid cells: the cell size is too large for the space".into());
    }
    if nu < 5e-5 && !flow.turbulence {
        warnings.push("the flow is far finer than the cells resolve (lattice viscosity below 5e-5): turn turbulence on or it may blow up".into());
    }
    Ok(Prepared { setup: s, grid, units, u_ref, ports, kind, bodies: input.bodies.clone(), warnings })
}

/// The flow through an opening and the pressure there.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PortResult {
    pub name: String,
    pub kind: String,
    /// Into the fluid through the opening (l/min); negative: out.
    pub flow_l_min: f64,
    pub mean_speed_m_s: f64,
    pub mean_pressure_pa: f64,
    pub area_mm2: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BodyForce {
    pub body: BodyId,
    pub force_n: [f64; 3],
}

/// A solved flow study. Fields are averaged over the last part of the run.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FlowResult {
    #[serde(skip)]
    pub grid: Option<Grid>,
    pub units: Units,
    /// Per cell (see `Prepared::kind`).
    #[serde(skip)]
    pub kind: Vec<u8>,
    /// Velocity (m/s) per cell.
    #[serde(skip)]
    pub vel: Vec<[f32; 3]>,
    /// Pressure above ambient (Pa) per cell.
    #[serde(skip)]
    pub p: Vec<f32>,
    pub ports: Vec<PortResult>,
    pub forces: Vec<BodyForce>,
    pub max_speed_m_s: f64,
    pub max_speed_at: [f64; 3],
    pub steps: u64,
    pub simulated_s: f64,
    pub seconds: f64,
    pub device: String,
    pub converged: bool,
    pub cells: usize,
    pub fluid_cells: usize,
    /// The fastest lattice speed reached (the Mach number's share of the error).
    pub lattice_speed: f64,
    pub warnings: Vec<String>,
    /// Flow through each opening (l/min) at each check, with its time (s).
    pub history: Vec<(f64, Vec<f64>)>,
    /// Force on each part (N) at each check (same times as `history`).
    #[serde(default)]
    pub force_history: Vec<Vec<[f64; 3]>>,
}

impl FlowResult {
    pub fn grid(&self) -> Grid {
        self.grid.unwrap_or(Grid { origin: DVec3::ZERO, h: 1.0, n: [1, 1, 1] })
    }
}

/// Run a flow study. `progress(stage, fraction)`; `stopped()` ends the run early with what it has.
pub fn run(flow: &Flow, input: &Input, progress: &dyn Fn(&str, f32), stopped: &dyn Fn() -> bool) -> Result<FlowResult, String> {
    let start = std::time::Instant::now();
    let gpu = gpu_name().is_some();
    progress("voxelising", 0.0);
    let prep = prepare(flow, input, gpu)?;
    let Prepared { setup, grid, units, u_ref, mut ports, kind, bodies, mut warnings } = prep;
    let mut solver = Solver::new(&setup, Device::Auto)?;
    let (t_end, steps) = run_length(flow, &grid, &units, u_ref);
    // checks: about every tenth of a flow-through
    let span = grid.n.iter().copied().max().unwrap_or(1) as f64 * units.dx;
    let flow_through = (span / u_ref / units.dt).max(1.0);
    let every = ((flow_through / CHECKS) as u64).clamp(20, 5000) as u32;
    let fluid_cells = kind.iter().filter(|k| **k == 0).count();
    let mut history: Vec<(f64, Vec<f64>)> = Vec::new();
    let mut forces_hist: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut sum: Vec<[f64; 4]> = Vec::new();
    let mut summed = 0usize;
    let mut converged = false;
    let mut done = 0u64;
    let mut lattice_speed = 0f64;
    let min_steps = (3.0 * flow_through) as u64;
    // each fan's pressure (Pa), starting from its stall pressure (no flow yet)
    let mut fan_p: Vec<f64> = ports.iter().map(|p| if let OpeningKind::Fan { pressure, .. } = p.kind { pressure } else { 0.0 }).collect();
    while done < steps {
        let n = (every as u64).min(steps - done) as u32;
        solver.run(n);
        done += n as u64;
        let m = solver.moments();
        if m.iter().any(|v| !v[0].is_finite()) {
            return Err(format!(
                "the flow blew up after {:.3} s: {}",
                done as f64 * units.dt,
                if flow.turbulence { "give a smaller cell size" } else { "turn turbulence on or give a smaller cell size" }
            ));
        }
        let peak = m.iter().map(|v| (v[1] * v[1] + v[2] * v[2] + v[3] * v[3]).sqrt() as f64).fold(0.0, f64::max);
        lattice_speed = lattice_speed.max(peak);
        // flow through each opening and the mean pressure in front of it
        let mut flows = Vec::with_capacity(ports.len());
        for p in &ports {
            let q: f64 =
                p.pairs.iter().map(|(c, d)| -(m[*c as usize][1] as f64 * d[0] as f64 + m[*c as usize][2] as f64 * d[1] as f64 + m[*c as usize][3] as f64 * d[2] as f64)).sum();
            flows.push(q * units.dx.powi(3) / units.dt * 60_000.0);
        }
        // fans are pressure sources following their curve: the pressure they make falls as their
        // flow (which the duct's resistance and the fluid's inertia set) rises
        for (pi, p) in ports.iter().enumerate() {
            if let OpeningKind::Fan { flow: q0, pressure: p0 } = p.kind {
                let want = p0 * (1.0 - flows[pi].max(0.0) / q0.max(1e-9)).clamp(0.0, 1.0);
                fan_p[pi] += 0.3 * (want - fan_p[pi]);
                solver.set_bc(p.bc, [0.0, 0.0, 0.0, units.density(fan_p[pi]) as f32]);
            }
        }
        history.push((done as f64 * units.dt, flows.clone()));
        forces_hist.push(solver.forces().into_iter().map(|f| f.map(|x| units.force(x))).collect());
        // average the fields over the last third of the run
        if done as f64 >= 2.0 / 3.0 * steps as f64 || converged {
            if sum.is_empty() {
                sum = vec![[0.0; 4]; m.len()];
            }
            for (s, v) in sum.iter_mut().zip(&m) {
                for k in 0..4 {
                    s[k] += v[k] as f64;
                }
            }
            summed += 1;
        }
        progress("flow", done as f32 / steps as f32);
        if stopped() {
            warnings.push(format!("stopped after {:.3} s of {:.3} s", done as f64 * units.dt, t_end));
            break;
        }
        // settled: the flows' and forces' means over the last flow-through are within 1 % of the one before (only when no time is given)
        if flow.time.is_none() && done >= min_steps && !converged && settled(&history, &forces_hist) {
            converged = true;
            // keep going a little to average over
            let more = (flow_through as u64).max(every as u64 * 4);
            let target = (done + more).min(steps);
            sum.clear();
            summed = 0;
            while done < target {
                let n = (every as u64).min(target - done) as u32;
                solver.run(n);
                done += n as u64;
                let m = solver.moments();
                if sum.is_empty() {
                    sum = vec![[0.0; 4]; m.len()];
                }
                for (s, v) in sum.iter_mut().zip(&m) {
                    for k in 0..4 {
                        s[k] += v[k] as f64;
                    }
                }
                summed += 1;
                let mut flows = Vec::new();
                for p in &ports {
                    let q: f64 = p
                        .pairs
                        .iter()
                        .map(|(c, d)| -(m[*c as usize][1] as f64 * d[0] as f64 + m[*c as usize][2] as f64 * d[1] as f64 + m[*c as usize][3] as f64 * d[2] as f64))
                        .sum();
                    flows.push(q * units.dx.powi(3) / units.dt * 60_000.0);
                }
                history.push((done as f64 * units.dt, flows));
                forces_hist.push(solver.forces().into_iter().map(|f| f.map(|x| units.force(x))).collect());
                progress("averaging", 1.0);
            }
            break;
        }
    }
    if flow.time.is_none() && !converged {
        warnings.push("the flow hadn't settled by the end of the run (vortex shedding or a long duct): give a time, or read the results as a snapshot".into());
    }
    if lattice_speed > 0.15 {
        warnings.push(format!(
            "the flow reached {:.1} m/s, faster than its time step was chosen for ({:.1} m/s expected): results may be off by a few %; a faster inlet or narrower outlet than given?",
            units.speed_phys(lattice_speed),
            u_ref
        ));
    }
    // averaged fields in physical units
    let fields: Vec<[f64; 4]> =
        if summed > 0 { sum.iter().map(|s| s.map(|v| v / summed as f64)).collect() } else { solver.moments().iter().map(|v| v.map(|x| x as f64)).collect() };
    let mut vel = Vec::with_capacity(fields.len());
    let mut p = Vec::with_capacity(fields.len());
    let (mut vmax, mut at) = (0.0, 0usize);
    for (i, f) in fields.iter().enumerate() {
        if kind[i] != 0 {
            vel.push([0.0; 3]);
            p.push(0.0);
            continue;
        }
        let v = [units.speed_phys(f[1]), units.speed_phys(f[2]), units.speed_phys(f[3])];
        let s = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if s > vmax {
            vmax = s;
            at = i;
        }
        vel.push(v.map(|x| x as f32));
        p.push(units.pressure(f[0]) as f32);
    }
    // openings: flow averaged like the fields, mean pressure from the averaged field
    let tail = history.len().saturating_sub(summed.max(1));
    let ports_out = ports
        .iter_mut()
        .enumerate()
        .map(|(pi, port)| {
            let q = history[tail..].iter().map(|h| h.1[pi]).sum::<f64>() / (history.len() - tail).max(1) as f64;
            let mp = port.pairs.iter().map(|(c, _)| p[*c as usize] as f64).sum::<f64>() / port.pairs.len() as f64;
            PortResult {
                name: port.name.clone(),
                kind: port.kind.key().into(),
                flow_l_min: q,
                mean_speed_m_s: q.abs() / 60_000.0 / port.area_m2.max(1e-12),
                mean_pressure_pa: mp,
                area_mm2: port.area_m2 * 1e6,
            }
        })
        .collect();
    let ftail = forces_hist.len().saturating_sub(summed.max(1));
    let mut forces = Vec::new();
    for (bi, b) in bodies.iter().enumerate() {
        let mut f = [0.0; 3];
        let mut n = 0.0f64;
        for fh in &forces_hist[ftail..] {
            if let Some(x) = fh.get(bi) {
                for a in 0..3 {
                    f[a] += x[a];
                }
            }
            n += 1.0;
        }
        forces.push(BodyForce { body: *b, force_n: f.map(|x| x / n.max(1.0)) });
    }
    progress("done", 1.0);
    Ok(FlowResult {
        grid: Some(grid),
        units,
        kind,
        vel,
        p,
        ports: ports_out,
        forces,
        max_speed_m_s: vmax,
        max_speed_at: grid.centre(at).to_array(),
        steps: done,
        simulated_s: done as f64 * units.dt,
        seconds: start.elapsed().as_secs_f64(),
        device: solver.device(),
        converged,
        cells: grid.cells(),
        fluid_cells,
        lattice_speed,
        warnings,
        history,
        force_history: forces_hist.iter().map(|f| (0..bodies.len()).map(|b| f.get(b).copied().unwrap_or([0.0; 3])).collect()).collect(),
    })
}

/// Whether the monitored flows and forces settled: their means over the last `CHECKS` checks (about a
/// flow-through) are within 1 % of the means over the `CHECKS` before, so a flow that keeps shedding
/// vortices settles too once its average stops moving.
fn settled(history: &[(f64, Vec<f64>)], forces: &[Vec<[f64; 3]>]) -> bool {
    let n = CHECKS as usize;
    if history.len() < 2 * n {
        return false;
    }
    let len = history.len();
    // the change of a series' mean, against `size`
    let calm = |series: &dyn Fn(usize) -> f64, size: f64| {
        let a = (len - 2 * n..len - n).map(series).sum::<f64>() / n as f64;
        let b = (len - n..len).map(series).sum::<f64>() / n as f64;
        size < 1e-12 || (a - b).abs() < 0.01 * size
    };
    // openings against the largest flow through any of them
    let np = history.last().map(|h| h.1.len()).unwrap_or(0);
    let qsize = (len - 2 * n..len).flat_map(|i| history[i].1.iter().map(|q| q.abs())).fold(0.0, f64::max);
    for k in 0..np {
        if !calm(&|i| history[i].1[k], qsize) {
            return false;
        }
    }
    // a part's force components against its force's size (a lift near nothing is noise)
    let nb = forces.last().map(|f| f.len()).unwrap_or(0);
    for b in 0..nb {
        let at = |i: usize| forces[i].get(b).copied().unwrap_or([0.0; 3]);
        let fsize = (len - 2 * n..len).map(|i| DVec3::from(at(i)).length()).fold(0.0, f64::max);
        for a in 0..3 {
            if !calm(&|i| at(i)[a], fsize) {
                return false;
            }
        }
    }
    true
}

/// A slice through the result: values on the cells of one plane (`axis` 0-2 at `at` mm).
pub struct Slice {
    pub w: usize,
    pub h: usize,
    /// Row-major from the low corner; None where there is no fluid.
    pub vals: Vec<Option<f64>>,
    /// Kind of each cell (see `Prepared::kind`).
    pub kind: Vec<u8>,
    /// The axes across and up the picture.
    pub axes: (usize, usize),
}

/// Speed (m/s), pressure (Pa) or a velocity component on a plane through the result.
pub fn slice(r: &FlowResult, field: &str, axis: usize, at: f64) -> Slice {
    let g = r.grid();
    let (a, b) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let k = (((at - g.origin[axis]) / g.h).round().max(0.0) as usize).min(g.n[axis] - 1);
    let (w, hh) = (g.n[a], g.n[b]);
    let mut vals = Vec::with_capacity(w * hh);
    let mut kind = Vec::with_capacity(w * hh);
    for j in 0..hh {
        for i in 0..w {
            let mut c = [0usize; 3];
            c[axis] = k;
            c[a] = i;
            c[b] = j;
            let idx = g.idx(c[0], c[1], c[2]);
            kind.push(r.kind[idx]);
            if r.kind[idx] != 0 {
                vals.push(None);
                continue;
            }
            let v = r.vel[idx];
            vals.push(Some(match field {
                "pressure" => r.p[idx] as f64,
                "vx" => v[0] as f64,
                "vy" => v[1] as f64,
                "vz" => v[2] as f64,
                _ => ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) as f64).sqrt(),
            }));
        }
    }
    Slice { w, h: hh, vals, kind, axes: (a, b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed box as triangles, two per side; faces numbered from `face0` in the order -z, +z, -y, +y, -x, +x
    /// (outward normals; `inward` flips them, for a cavity).
    fn cuboid(lo: DVec3, hi: DVec3, face0: u32, inward: bool) -> (Vec<[DVec3; 3]>, Vec<u32>) {
        let c = |i: usize| DVec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let mut tris = Vec::new();
        let mut face = Vec::new();
        for (f, q) in quads.iter().enumerate() {
            for t in [[c(q[0]), c(q[1]), c(q[2])], [c(q[0]), c(q[2]), c(q[3])]] {
                tris.push(if inward { [t[0], t[2], t[1]] } else { t });
                face.push(face0 + f as u32);
            }
        }
        (tris, face)
    }

    /// A 12 × 12 × 40 mm cavity inside a box with 2 mm walls, along z.
    fn duct() -> Input {
        let (mut tris, mut face) = cuboid(DVec3::ZERO, DVec3::new(16.0, 16.0, 44.0), 0, false);
        let (t2, f2) = cuboid(DVec3::new(2.0, 2.0, 2.0), DVec3::new(14.0, 14.0, 42.0), 6, true);
        tris.extend(t2);
        face.extend(f2);
        let n = tris.len();
        Input { tris, face, body: vec![0; n], bodies: vec![(1, 0)], materials: vec![None], planar: vec![None; 12], ..Default::default() }
    }

    fn pick(p: [f64; 3], n: [f64; 3]) -> FacePick {
        FacePick { point: p, normal: n }
    }

    fn duct_flow() -> Flow {
        let mut f = Flow { domain: Domain::Internal, cell: Some(1.0), time: Some(0.08), ..Default::default() };
        let a = f.add_opening(OpeningKind::Velocity { speed: 1.0 });
        f.openings.iter_mut().find(|o| o.id == a).unwrap().faces = vec![pick([8.0, 8.0, 2.0], [0.0, 0.0, 1.0])];
        let b = f.add_opening(OpeningKind::Pressure { pressure: 0.0 });
        f.openings.iter_mut().find(|o| o.id == b).unwrap().faces = vec![pick([8.0, 8.0, 42.0], [0.0, 0.0, -1.0])];
        f
    }

    /// What flows in at the inlet flows out at the outlet, and the pressure falls along the duct.
    #[test]
    fn internal_duct_balances() {
        let input = duct();
        let r = run(&duct_flow(), &input, &|_, _| {}, &|| false).unwrap();
        let (inl, out) = (&r.ports[0], &r.ports[1]);
        // 1 m/s over 144 mm² is 8.64 l/min
        eprintln!(
            "duct: in {:.3} l/min, out {:.3} l/min, Δp {:.4} Pa, {} steps on {}",
            inl.flow_l_min,
            out.flow_l_min,
            inl.mean_pressure_pa - out.mean_pressure_pa,
            r.steps,
            r.device
        );
        assert!((inl.flow_l_min / 8.64 - 1.0).abs() < 0.05, "{}", inl.flow_l_min);
        assert!((inl.flow_l_min + out.flow_l_min).abs() < 0.02 * inl.flow_l_min);
        assert!(inl.mean_pressure_pa > out.mean_pressure_pa);
        assert!(r.max_speed_m_s > 1.0 && r.max_speed_m_s < 2.5);
    }

    /// A duct with an open end leaks: the error says where and what to do.
    #[test]
    fn internal_leak_is_named() {
        // a cup: the cavity runs up to the top, which is open
        let (mut tris, mut face) = cuboid(DVec3::ZERO, DVec3::new(16.0, 16.0, 44.0), 0, false);
        let (t2, f2) = cuboid(DVec3::new(2.0, 2.0, 2.0), DVec3::new(14.0, 14.0, 44.0), 6, true);
        tris.extend(t2);
        face.extend(f2);
        let keep: Vec<usize> = (0..tris.len()).filter(|&i| face[i] != 1 && face[i] != 7).collect();
        let mut input = duct();
        input.tris = keep.iter().map(|&i| tris[i]).collect();
        input.face = keep.iter().map(|&i| face[i]).collect();
        input.body = vec![0; keep.len()];
        let mut f = duct_flow();
        f.openings.truncate(1);
        let e = prepare(&f, &input, false).err().unwrap();
        assert!(e.contains("leaks out") && e.contains("lid"), "{e}");
    }

    #[test]
    #[ignore = "exploration"]
    fn external_block_try() {
        let e = |k: &str, d: f64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (side, cell, time, m) = (e("SIDE", 10.0), e("CELL", 1.0), e("TIME", 0.15), e("MARGIN", 1.5));
        let (tris, face) = cuboid(DVec3::ZERO, DVec3::splat(side), 0, false);
        let n = tris.len();
        let input = Input { tris, face, body: vec![0; n], bodies: vec![(1, 0)], materials: vec![None], planar: vec![None; 6], ..Default::default() };
        let tunnel = [[-m * side, -m * side, -m * side], [side * (1.0 + 2.0 * m), side * (1.0 + m), side * (1.0 + m)]];
        let flow = Flow { wind: [2.0, 0.0, 0.0], cell: Some(cell), time: Some(time), tunnel: Some(tunnel), turbulence: e("LES", 1.0) > 0.0, ..Default::default() };
        let r = run(&flow, &input, &|_, _| {}, &|| false).unwrap();
        let f = r.forces[0].force_n;
        let cd = f[0] / (0.5 * 1.204 * 4.0 * side * side * 1e-6);
        eprintln!(
            "cube {side} mm, cell {cell}, margin {m}: Cd {cd:.3}, lattice ν {:.2e}, dt {:.2e}, ({} cells, {} steps, settled {})",
            r.units.nu_lattice(),
            r.units.dt,
            r.cells,
            r.steps,
            r.converged
        );
        eprintln!("  lattice speed {:.3}", r.lattice_speed);
        for (h, f) in r.history.iter().zip(&r.force_history).step_by((r.history.len() / 20).max(1)) {
            eprintln!("  t {:.4} Fx {:.3e}", h.0, f[0][0]);
        }
    }

    /// A block in a wind tunnel is pushed downwind, with a drag coefficient of a bluff body.
    #[test]
    fn external_block_drag() {
        if !crate::cfd::tests::fast_enough() {
            return;
        }
        let (tris, face) = cuboid(DVec3::ZERO, DVec3::splat(10.0), 0, false);
        let n = tris.len();
        let input = Input { tris, face, body: vec![0; n], bodies: vec![(1, 0)], materials: vec![None], planar: vec![None; 6], ..Default::default() };
        let flow = Flow { wind: [2.0, 0.0, 0.0], cell: Some(1.0), time: Some(0.15), turbulence: true, ..Default::default() };
        let r = run(&flow, &input, &|_, _| {}, &|| false).unwrap();
        let f = r.forces[0].force_n;
        let cd = f[0] / (0.5 * 1.204 * 4.0 * 1e-4);
        eprintln!("cube in 2 m/s air: force {:?} N, Cd {cd:.2} ({} cells, {} steps on {})", f, r.cells, r.steps, r.device);
        assert!(f[0] > 0.0);
        // a cube face-on: about 1.05 in free air at high Re, 0.88 here when the tunnel is twice as wide
        assert!((0.7..1.3).contains(&cd), "Cd {cd}");
    }
}
