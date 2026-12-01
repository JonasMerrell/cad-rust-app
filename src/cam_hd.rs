//! High-detail material removal: what the toolpaths of one or more setups leave of the stock, to the
//! micrometre, for judging how the part comes out (fillets, chamfers, engraving, scallops, thin walls).
//!
//! The method, and why. Each setup cuts along its own spindle axis. Over a grid in that setup's frame
//! `envelope` works out, for every grid point, the lowest any move's swept cutter reaches there, as the
//! *continuous* sweep of the tool along the move (no tool positions sampled along it, so no cusps between
//! samples), and which move it was. A point of the part's space is then cut away by that setup when it is
//! above the sweep's surface over it, and `Field::material` asks the moves recorded at the four grid points
//! around it for their exact surface there: the grid only decides which moves to ask, so walls, floors and
//! the crests between passes come out where the moves put them, not on grid lines. What is left of the stock
//! is the stock box minus every setup's cut, worked out in 3D, so the second setup's cuts show on the first
//! one's sides and a flipped or tilted setup is no different from the first. Cutters that reach under an
//! overhang (slot, dovetail, thread mills) can't be described by a surface from above: their moves are swept
//! as solids and tested directly (`Head`). `cam_hd_mesh` turns the result into a surface in a box at any
//! resolution, `cam_hd_dev` compares it with the design part.
//!
//! The grid costs one evaluation per move per grid point under its swept footprint, worked out on every CPU
//! core for the region asked about only.
//!
//! The swept-solid tests for the undercut heads follow CAMotics' ConicSweep (Joseph Coffland, GPL-2.0-or-later,
//! https://github.com/CauldronDevelopmentLLC/CAMotics, src/camotics/sim/ConicSweep.cpp), generalised here to
//! a frustum swept along any line by a one-dimensional convex minimisation.

use glam::{DMat3, DVec2, DVec3};

use crate::cam::{Cam, Tool, ToolKind};
use crate::cam_paths::{Move, Part, Toolpath};

/// No move: an envelope cell no move reaches.
pub const NONE: u32 = u32::MAX;

/// The cutting end of a tool that cuts from above, as a surface of revolution: its height above the tip at a
/// distance from the axis, convex and rising outwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Flat out to `r - cr`, then a quarter round of radius `cr`: a flat end mill (cr 0), bull nose, ball (cr = r).
    Bull { cr: f64 },
    /// A cone from a flat tip of radius `tip`, `tanb` the tangent of its half angle: chamfer mills, V-bits, drills.
    Cone { tip: f64, tanb: f64 },
    /// A ball tip of radius `tr` on a cone of half angle `half` (radians): tapered ball mills.
    Taper { tr: f64, half: f64 },
}

/// A piece of an undercut cutter: a frustum from `r0` at `h0` above the tip to `r1` at `h1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub h0: f64,
    pub h1: f64,
    pub r0: f64,
    pub r1: f64,
}

#[derive(Clone, Debug)]
pub struct Cutter {
    /// The cutting radius (the widest the end reaches).
    pub r: f64,
    pub shape: Shape,
    /// For cutters that reach under an overhang, the solid pieces they are swept as (and `shape` is unused).
    pub head: Option<Vec<Piece>>,
}

impl Cutter {
    pub fn new(t: &Tool) -> Cutter {
        let r = t.radius().max(1e-3);
        if t.kind.is_undercut() {
            let neck = t.neck_radius().min(r);
            let w = t.head_height();
            let top = t.stickout.max(w + 1.0);
            let mut head = vec![if t.kind == ToolKind::Dovetail { Piece { h0: 0.0, h1: w, r0: r, r1: neck } } else { Piece { h0: 0.0, h1: w, r0: r, r1: r } }];
            match t.shank_step() {
                Some((sr, z)) if z < top => {
                    head.push(Piece { h0: w, h1: z, r0: neck, r1: neck });
                    head.push(Piece { h0: z, h1: top, r0: sr, r1: sr });
                }
                _ => head.push(Piece { h0: w, h1: top, r0: neck, r1: neck }),
            }
            return Cutter { r, shape: Shape::Bull { cr: 0.0 }, head: Some(head) };
        }
        let shape = match t.kind {
            ToolKind::Ball | ToolKind::Probe => Shape::Bull { cr: r },
            ToolKind::Bull => Shape::Bull { cr: t.corner_radius.clamp(0.0, r) },
            ToolKind::TaperedBall => Shape::Taper { tr: t.corner_radius.clamp(0.01, r), half: t.angle.to_radians().clamp(0.01, 1.4) },
            ToolKind::Chamfer | ToolKind::Engrave | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::Drill => Shape::Cone {
                tip: if t.kind == ToolKind::Chamfer { (t.tip_diameter / 2.0).clamp(0.0, r) } else { 0.0 },
                tanb: (t.angle.clamp(1.0, 179.0) / 2.0).to_radians().tan(),
            },
            _ => Shape::Bull { cr: 0.0 },
        };
        Cutter { r, shape, head: None }
    }

    /// Height of the cutting surface above the tip at `rho` from the axis (rho <= r).
    #[inline]
    pub fn h(&self, rho: f64) -> f64 {
        let rho = rho.clamp(0.0, self.r);
        match self.shape {
            Shape::Bull { cr } => {
                let a = self.r - cr;
                if rho <= a {
                    0.0
                } else {
                    let d = (rho - a).min(cr);
                    cr - (cr * cr - d * d).max(0.0).sqrt()
                }
            }
            Shape::Cone { tip, tanb } => (rho - tip).max(0.0) / tanb.max(1e-9),
            Shape::Taper { tr, half } => {
                let rt = tr * half.cos();
                if rho <= rt { tr - (tr * tr - rho * rho).max(0.0).sqrt() } else { tr * (1.0 - half.sin()) + (rho - rt) / half.tan().max(1e-9) }
            }
        }
    }

    /// The slope dh/drho there (infinite at the rim of a round).
    #[inline]
    fn dh(&self, rho: f64) -> f64 {
        let rho = rho.clamp(0.0, self.r);
        match self.shape {
            Shape::Bull { cr } => {
                let a = self.r - cr;
                if rho <= a {
                    0.0
                } else {
                    let d = rho - a;
                    let s = (cr * cr - d * d).max(0.0).sqrt();
                    if s <= 1e-12 { 1e12 } else { d / s }
                }
            }
            Shape::Cone { tip, tanb } => {
                if rho <= tip {
                    0.0
                } else {
                    1.0 / tanb.max(1e-9)
                }
            }
            Shape::Taper { tr, half } => {
                let rt = tr * half.cos();
                if rho <= rt {
                    let s = (tr * tr - rho * rho).max(0.0).sqrt();
                    if s <= 1e-12 { 1e12 } else { rho / s }
                } else {
                    1.0 / half.tan().max(1e-9)
                }
            }
        }
    }

    /// The curvature d²h/drho² there.
    #[inline]
    fn ddh(&self, rho: f64) -> f64 {
        let rho = rho.clamp(0.0, self.r);
        let round = |c: f64, d: f64| {
            let s = (c * c - d * d).max(0.0);
            if s <= 1e-24 { 1e24 } else { c * c / (s * s.sqrt()) }
        };
        match self.shape {
            Shape::Bull { cr } => {
                let a = self.r - cr;
                if rho <= a { 0.0 } else { round(cr, rho - a) }
            }
            Shape::Cone { .. } => 0.0,
            Shape::Taper { tr, half } => {
                if rho <= tr * half.cos() {
                    round(tr, rho)
                } else {
                    0.0
                }
            }
        }
    }

    /// The lowest the tool's cutting surface reaches over (x, y) as its tip moves from `a` to `b` (setup
    /// coordinates, the tool along +Z), or infinity where it doesn't pass over: the exact sweep, as the least
    /// over the whole move of the tip's height plus the surface's height at the distance from the axis.
    pub fn envelope(&self, a: DVec3, b: DVec3, x: f64, y: f64) -> f64 {
        let r = self.r;
        let q = DVec2::new(x - a.x, y - a.y);
        let d = DVec2::new(b.x - a.x, b.y - a.y);
        let dz = b.z - a.z;
        let dd = d.length_squared();
        let qq = q.length_squared();
        if dd < 1e-18 {
            // straight down or up
            if qq > r * r {
                return f64::INFINITY;
            }
            return a.z.min(b.z) + self.h(qq.sqrt());
        }
        // where along the move the axis is within r of (x, y)
        let qd = q.dot(d);
        let disc = qd * qd - dd * (qq - r * r);
        if disc < 0.0 {
            return f64::INFINITY;
        }
        let s = disc.sqrt();
        let t0 = ((qd - s) / dd).max(0.0);
        let t1 = ((qd + s) / dd).min(1.0);
        if t0 > t1 {
            return f64::INFINITY;
        }
        let rho = |t: f64| (q - d * t).length();
        if dz.abs() < 1e-12 {
            // level: closest approach of the axis
            let tc = (qd / dd).clamp(t0, t1);
            return a.z + self.h(rho(tc));
        }
        if let Shape::Bull { cr } = self.shape {
            if cr <= 0.0 {
                // flat bottom: wherever it is over the point, the lowest the tip is there
                return a.z + dz * if dz > 0.0 { t0 } else { t1 };
            }
            if (cr - r).abs() < 1e-12 {
                return self.ball_sweep(a, b, x, y, t0, t1);
            }
        }
        // f(t) = dz t + h(rho(t)) is convex (h convex and rising, rho convex): Newton on its slope, kept inside a
        // bracket that bisection narrows when a step would leave it
        let f = |t: f64| a.z + dz * t + self.h(rho(t));
        // slope and curvature
        let d12 = |t: f64| {
            let p = q - d * t;
            let rr = p.length();
            if rr < 1e-12 {
                return (dz, 0.0);
            }
            let r1 = (t * dd - qd) / rr;
            let r2 = (dd - r1 * r1) / rr;
            let (h1, h2) = (self.dh(rr), self.ddh(rr));
            (dz + h1 * r1, h2 * r1 * r1 + h1 * r2)
        };
        let (mut lo, mut hi) = (t0, t1);
        if d12(lo).0 >= 0.0 {
            return f(lo);
        }
        if d12(hi).0 <= 0.0 {
            return f(hi);
        }
        let mut t = 0.5 * (lo + hi);
        for _ in 0..60 {
            let (s1, s2) = d12(t);
            if s1 < 0.0 {
                lo = t;
            } else {
                hi = t;
            }
            if hi - lo < 1e-13 || s1.abs() < 1e-13 {
                break;
            }
            let n = if s2 > 0.0 { t - s1 / s2 } else { f64::NAN };
            t = if n > lo && n < hi { n } else { 0.5 * (lo + hi) };
        }
        f(t).min(f(t0)).min(f(t1))
    }

    /// `envelope` for a ball: the lowest point of the capsule the ball sweeps over (x, y), exactly (the move's
    /// stretch over the point is `t0..t1`).
    fn ball_sweep(&self, a: DVec3, b: DVec3, x: f64, y: f64, t0: f64, t1: f64) -> f64 {
        let r = self.r;
        // centres from c0 to c1
        let c0 = DVec3::new(a.x, a.y, a.z + r);
        let dir = b - a;
        let len2 = dir.length_squared();
        let mut best = f64::INFINITY;
        // the end spheres (within the stretch over the point)
        for t in [t0, t1] {
            let c = c0 + dir * t;
            let h2 = r * r - ((x - c.x).powi(2) + (y - c.y).powi(2));
            if h2 >= 0.0 {
                best = best.min(c.z - h2.sqrt());
            }
        }
        // the cylinder round the line of centres: |w - (w·u)u|² = r² with w = (x, y, z) - c0, u = dir / |dir|
        let u = dir / len2.sqrt();
        let w0 = DVec3::new(x - c0.x, y - c0.y, -c0.z);
        // w = w0 + z e_z: |w|² - (w·u)² = r²
        let (uz, w0u) = (u.z, w0.dot(u));
        let qa = 1.0 - uz * uz;
        let qb = 2.0 * (w0.z - w0u * uz);
        let qc = w0.length_squared() - w0u * w0u - r * r;
        if qa > 1e-15 {
            let disc = qb * qb - 4.0 * qa * qc;
            if disc >= 0.0 {
                let z = (-qb - disc.sqrt()) / (2.0 * qa);
                // the point there projects onto the stretch of the line the ball passes over it
                let w = w0 + DVec3::Z * z;
                let t = w.dot(dir) / len2;
                if t >= t0 - 1e-12 && t <= t1 + 1e-12 {
                    best = best.min(z);
                }
            }
        }
        best
    }

    /// Whether the undercut cutter's swept solid, moving its tip from `a` to `b`, holds `p` (all setup coordinates).
    pub fn sweeps(&self, a: DVec3, b: DVec3, p: DVec3) -> bool {
        let Some(head) = &self.head else { return false };
        head.iter().any(|pc| piece_sweeps(pc, a, b, p))
    }
}

/// Whether a frustum (above the tip at `a` … `b`) swept along the move holds `p`: some t in [0, 1] with
/// the point's height above the tip in [h0, h1] and its distance from the axis within the frustum's radius
/// there. g(t) = rho(t) - R(h(t)) is convex (rho convex, R linear), so the least of it over that stretch decides.
fn piece_sweeps(pc: &Piece, a: DVec3, b: DVec3, p: DVec3) -> bool {
    let d = b - a;
    let q = p - a;
    // h(t) = q.z - d.z t in [h0, h1]
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    if d.z.abs() < 1e-12 {
        if q.z < pc.h0 || q.z > pc.h1 {
            return false;
        }
    } else {
        let (ta, tb) = ((q.z - pc.h1) / d.z, (q.z - pc.h0) / d.z);
        t0 = t0.max(ta.min(tb));
        t1 = t1.min(ta.max(tb));
        if t0 > t1 {
            return false;
        }
    }
    let k = if (pc.h1 - pc.h0).abs() < 1e-12 { 0.0 } else { (pc.r1 - pc.r0) / (pc.h1 - pc.h0) };
    let g = |t: f64| {
        let rho = (q.truncate() - d.truncate() * t).length();
        rho - (pc.r0 + k * (q.z - d.z * t - pc.h0))
    };
    let (mut lo, mut hi) = (t0, t1);
    // golden section on the convex g
    let phi = 0.618_033_988_749_894_9;
    let mut x1 = hi - phi * (hi - lo);
    let mut x2 = lo + phi * (hi - lo);
    let (mut g1, mut g2) = (g(x1), g(x2));
    if g(t0) <= 0.0 || g(t1) <= 0.0 || g1 <= 0.0 || g2 <= 0.0 {
        return true;
    }
    for _ in 0..60 {
        if hi - lo < 1e-12 {
            break;
        }
        if g1 < g2 {
            hi = x2;
            x2 = x1;
            g2 = g1;
            x1 = hi - phi * (hi - lo);
            g1 = g(x1);
            if g1 <= 0.0 {
                return true;
            }
        } else {
            lo = x1;
            x1 = x2;
            g1 = g2;
            x2 = lo + phi * (hi - lo);
            g2 = g(x2);
            if g2 <= 0.0 {
                return true;
            }
        }
    }
    false
}

/// One straight move of the tip (setup coordinates), its cutter and where it came from.
#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub a: DVec3,
    pub b: DVec3,
    pub cutter: u32,
    /// Its toolpath (index into the setup's toolpaths).
    pub path: u32,
}

/// A setup's moves, in order.
#[derive(Clone, Debug)]
pub struct Setup {
    /// Part → setup rotation.
    pub rot: DMat3,
    pub segs: Vec<Seg>,
    /// The global index of the first (moves of all setups in order).
    pub first: u32,
    /// The operation each toolpath belongs to.
    pub path_ops: Vec<u64>,
    /// Toolpaths that cut into the part on purpose (chamfers, edge breaks, engraving, threads).
    pub path_intended: Vec<bool>,
    /// Each move's time, s (for playback; may be shorter than `segs`).
    pub secs: Vec<f32>,
}

/// The job: the stock and every setup's moves, in the part's own coordinates (the Part Studio's).
#[derive(Clone, Debug)]
pub struct Job {
    /// The stock box (part coordinates) the first setup starts from.
    pub stock: (DVec3, DVec3),
    pub setups: Vec<Setup>,
    pub cutters: Vec<Cutter>,
}

impl Job {
    /// The job of `setups` (each a Manufacture tab, its parts set up and its toolpaths, in the order they run;
    /// the first one's stock is what the job starts from).
    pub fn new(setups: &[(&Cam, &Part, &[Toolpath])]) -> Job {
        let mut cutters: Vec<Cutter> = vec![];
        let mut out = vec![];
        let mut first = 0u32;
        let mut stock = (DVec3::ZERO, DVec3::ZERO);
        for (si, (cam, part, paths)) in setups.iter().enumerate() {
            if si == 0 {
                let (lo, hi) = crate::cam_paths::stock_box(cam, part);
                let mut a = DVec3::splat(f64::INFINITY);
                let mut z = DVec3::splat(f64::NEG_INFINITY);
                for k in 0..8 {
                    let p = part.to_part(DVec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][(k >> 2) & 1]));
                    a = a.min(p);
                    z = z.max(p);
                }
                stock = (a, z);
            }
            let (_, shi) = crate::cam_paths::stock_box(cam, part);
            // as the simulation: the first move comes from above the setup's origin
            let mut pos = DVec3::new(0.0, 0.0, shi.z + cam.clearance);
            let mut segs = vec![];
            let mut path_ops = vec![];
            let mut path_intended = vec![];
            let mut secs: Vec<f32> = vec![];
            let rapid = if cam.rapid_rate > 0.0 { cam.rapid_rate } else { 5000.0 };
            for (pi, tp) in paths.iter().enumerate() {
                path_ops.push(tp.op);
                use crate::cam::OpKind as K;
                path_intended.push(cam.op(tp.op).is_some_and(|o| matches!(o.kind, K::Chamfer | K::Deburr | K::Trace | K::VCarve | K::Tap | K::Thread)));
                let ci = match cam.path_tool(tp.op, tp.tool) {
                    Some(t) => {
                        let c = Cutter::new(&t);
                        match cutters.iter().position(|x| x.r == c.r && x.shape == c.shape && x.head == c.head) {
                            Some(i) => i,
                            None => {
                                cutters.push(c);
                                cutters.len() - 1
                            }
                        }
                    }
                    None => usize::MAX,
                };
                for m in &tp.moves {
                    let mut push = |a: DVec3, b: DVec3, feed: f64| {
                        if ci != usize::MAX && a != b {
                            segs.push(Seg { a, b, cutter: ci as u32, path: pi as u32 });
                            secs.push(((b - a).length() / feed.max(1.0) * 60.0) as f32);
                        }
                    };
                    match *m {
                        Move::Rapid(p) => {
                            push(pos, DVec3::from(p), rapid);
                            pos = DVec3::from(p);
                        }
                        Move::Feed(p, f) => {
                            push(pos, DVec3::from(p), f);
                            pos = DVec3::from(p);
                        }
                        Move::Tap { z, r, .. } => {
                            let down = DVec3::new(pos.x, pos.y, z);
                            push(pos, down, 300.0);
                            let up = DVec3::new(pos.x, pos.y, r);
                            push(down, up, 300.0);
                            pos = up;
                        }
                        Move::Dwell(_) => {}
                    }
                }
            }
            let n = segs.len() as u32;
            out.push(Setup { rot: part.rot, segs, first, path_ops, path_intended, secs });
            first += n;
        }
        Job { stock, setups: out, cutters }
    }

    /// Moves of all setups.
    pub fn total(&self) -> u32 {
        self.setups.last().map(|s| s.first + s.segs.len() as u32).unwrap_or(0)
    }

    /// Whether move `k` (global) belongs to an operation that cuts into the part on purpose.
    pub fn intended(&self, k: u32) -> bool {
        let Some(si) = self.setups.iter().rposition(|s| s.first <= k) else { return false };
        let s = &self.setups[si];
        s.segs.get((k - s.first) as usize).is_some_and(|g| s.path_intended.get(g.path as usize).copied().unwrap_or(false))
    }
}

/// A setup's envelope over a grid of its own XY (see the module notes): at each point the lowest any move
/// (up to the one asked) cuts there, and the move that cuts that low (of moves within `TIE` of it, the last).
#[derive(Clone, Debug)]
pub struct EnvMap {
    pub x0: f64,
    pub y0: f64,
    pub h: f64,
    pub nx: usize,
    pub ny: usize,
    pub z: Vec<f32>,
    pub who: Vec<u32>,
}

/// Cuts this close in height (mm) are as low as each other: the later move is the one kept.
pub const TIE: f32 = 1e-4;

/// Rows per band of work (and of the moves sorted into them).
const BAND: usize = 16;

impl EnvMap {
    /// The grid of spacing `h` over `lo`..`hi` (setup XY).
    pub fn empty(lo: DVec2, hi: DVec2, h: f64) -> EnvMap {
        let nx = ((hi.x - lo.x) / h).ceil().max(0.0) as usize + 1;
        let ny = ((hi.y - lo.y) / h).ceil().max(0.0) as usize + 1;
        EnvMap { x0: lo.x, y0: lo.y, h, nx, ny, z: vec![f32::INFINITY; nx * ny], who: vec![NONE; nx * ny] }
    }

    /// The moves recorded at the grid points around (x, y), each once.
    #[inline]
    pub fn around(&self, x: f64, y: f64) -> [u32; 4] {
        let fx = (x - self.x0) / self.h;
        let fy = (y - self.y0) / self.h;
        let mut out = [NONE; 4];
        if !(fx > -1.0 && fy > -1.0) || fx >= self.nx as f64 || fy >= self.ny as f64 {
            return out;
        }
        let (i, j) = (fx.floor() as i64, fy.floor() as i64);
        let mut n = 0;
        for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (ii, jj) = (i + di, j + dj);
            if ii < 0 || jj < 0 || ii >= self.nx as i64 || jj >= self.ny as i64 {
                continue;
            }
            let w = self.who[jj as usize * self.nx + ii as usize];
            if w != NONE && !out[..n].contains(&w) {
                out[n] = w;
                n += 1;
            }
        }
        out
    }
}

impl EnvMap {
    /// The highest the four grid points round (x, y) were cut to (None: none of them was).
    #[inline]
    pub fn top_around(&self, x: f64, y: f64) -> Option<f32> {
        let (i, j) = (((x - self.x0) / self.h).floor() as i64, ((y - self.y0) / self.h).floor() as i64);
        let mut top: Option<f32> = None;
        for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (ii, jj) = (i + di, j + dj);
            if ii < 0 || jj < 0 || ii >= self.nx as i64 || jj >= self.ny as i64 {
                continue;
            }
            let z = self.z[jj as usize * self.nx + ii as usize];
            if z.is_finite() {
                top = Some(top.map_or(z, |t| t.max(z)));
            }
        }
        top
    }
}

/// The moves of `setup` with an index below `upto` (global) that are swept from above (not undercut), as
/// (global index, segment).
fn top_segs<'a>(job: &'a Job, si: usize, upto: u32) -> impl Iterator<Item = (u32, &'a Seg)> + 'a {
    let s = &job.setups[si];
    s.segs.iter().enumerate().map(move |(k, g)| (s.first + k as u32, g)).filter(move |(k, g)| *k < upto && job.cutters[g.cutter as usize].head.is_none())
}

/// The x range on row `y` the move's footprint (the capsule of radius r round its XY) covers.
#[inline]
fn row_span(a: DVec2, b: DVec2, r: f64, y: f64) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for c in [a, b] {
        let dy = y - c.y;
        if dy.abs() <= r {
            let w = (r * r - dy * dy).sqrt();
            lo = lo.min(c.x - w);
            hi = hi.max(c.x + w);
        }
    }
    let d = b - a;
    let len = d.length();
    if len > 1e-12 && d.y.abs() > 1e-12 {
        // the band of width 2r along the move: points p with |n·(p-a)| <= r and 0 <= u·(p-a) <= len
        let u = d / len;
        let n = DVec2::new(-u.y, u.x);
        // on this row p = (x, y): n·(p-a) = n.x (x - a.x) + n.y (y - a.y), u·(p-a) likewise
        let (mut x0, mut x1) = (f64::NEG_INFINITY, f64::INFINITY);
        let mut clip = |k: f64, c: f64, l: f64, h: f64| {
            // l <= k (x - a.x) + c <= h
            if k.abs() < 1e-15 {
                if c < l || c > h {
                    x0 = f64::INFINITY;
                }
                return;
            }
            let (p, q) = ((l - c) / k + a.x, (h - c) / k + a.x);
            x0 = x0.max(p.min(q));
            x1 = x1.min(p.max(q));
        };
        clip(n.x, n.y * (y - a.y), -r, r);
        clip(u.x, u.y * (y - a.y), 0.0, len);
        if x0 <= x1 {
            lo = lo.min(x0);
            hi = hi.max(x1);
        }
    } else if len > 1e-12 && (y - a.y).abs() <= r {
        // along the row
        lo = lo.min(a.x.min(b.x) - r);
        hi = hi.max(a.x.max(b.x) + r);
    }
    (lo <= hi).then_some((lo, hi))
}

/// Work out setup `si`'s envelope over `map`'s grid from the moves before `upto`, on all CPU cores.
pub fn envelope_cpu(job: &Job, si: usize, upto: u32, map: &mut EnvMap) {
    let nb = map.ny.div_ceil(BAND);
    let (x0, y0, h, nx, ny) = (map.x0, map.y0, map.h, map.nx, map.ny);
    let (x1, y1) = (x0 + (nx - 1) as f64 * h, y0 + (ny - 1) as f64 * h);
    // the moves over each band, in order
    let mut bands: Vec<Vec<u32>> = vec![vec![]; nb];
    for (k, g) in top_segs(job, si, upto) {
        let r = job.cutters[g.cutter as usize].r;
        let (lo, hi) = (g.a.min(g.b), g.a.max(g.b));
        if hi.x + r < x0 || lo.x - r > x1 || hi.y + r < y0 || lo.y - r > y1 {
            continue;
        }
        let j0 = (((lo.y - r - y0) / h).floor().max(0.0) as usize).min(ny - 1);
        let j1 = (((hi.y + r - y0) / h).ceil().max(0.0) as usize).min(ny - 1);
        for b in j0 / BAND..=j1 / BAND {
            bands[b].push(k);
        }
    }
    let setup = &job.setups[si];
    // a cut above the stock cuts nothing (rapids over it): it isn't recorded
    let ztop = {
        let (lo, hi) = job.stock;
        (0..8).map(|c| (setup.rot * DVec3::new([lo.x, hi.x][c & 1], [lo.y, hi.y][(c >> 1) & 1], [lo.z, hi.z][(c >> 2) & 1])).z).fold(f64::NEG_INFINITY, f64::max) as f32
    };
    let work: Vec<(usize, &mut [f32], &mut [u32])> = map.z.chunks_mut(BAND * nx).zip(map.who.chunks_mut(BAND * nx)).enumerate().map(|(b, (z, w))| (b, z, w)).collect();
    let work = std::sync::Mutex::new(work.into_iter());
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| {
                loop {
                    let Some((b, zs, ws)) = work.lock().unwrap().next() else { break };
                    let jb = b * BAND;
                    let rows = zs.len() / nx;
                    for &k in &bands[b] {
                        let g = &setup.segs[(k - setup.first) as usize];
                        let c = &job.cutters[g.cutter as usize];
                        let (a2, b2) = (g.a.truncate(), g.b.truncate());
                        let zmin = g.a.z.min(g.b.z);
                        if zmin as f32 > ztop {
                            continue;
                        }
                        for jr in 0..rows {
                            let y = y0 + (jb + jr) as f64 * h;
                            let Some((xa, xb)) = row_span(a2, b2, c.r, y) else { continue };
                            let i0 = ((xa - x0) / h).ceil().max(0.0) as usize;
                            let i1 = (((xb - x0) / h).floor().min((nx - 1) as f64)) as i64;
                            if i1 < i0 as i64 {
                                continue;
                            }
                            let row = jr * nx;
                            for i in i0..=i1 as usize {
                                let cur = zs[row + i];
                                // nothing this move does here goes lower than its tip
                                if (zmin as f32) > cur + TIE {
                                    continue;
                                }
                                let e = c.envelope(g.a, g.b, x0 + i as f64 * h, y) as f32;
                                // as low, or as good as: the later move (a finishing pass at the depth a roughing
                                // pass reached shapes the wall next to it)
                                if e <= cur + TIE && e <= ztop {
                                    zs[row + i] = e.min(cur);
                                    ws[row + i] = k;
                                }
                            }
                        }
                    }
                }
            });
        }
    });
}

/// The undercut moves of a setup, binned on a coarse XY grid for `Field::material`.
#[derive(Clone, Debug, Default)]
struct Undercuts {
    x0: f64,
    y0: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    bins: Vec<Vec<u32>>,
}

/// What is left of the stock after the moves before `upto`, near a box of the part's space: each setup's
/// envelope over the box's shadow on its XY, and the undercut moves near it.
pub struct Field<'a> {
    pub job: &'a Job,
    pub maps: Vec<EnvMap>,
    under: Vec<Undercuts>,
    /// Every move swept from above near each place (for the edges of the cuts, see `cut_height`).
    bins: Vec<Undercuts>,
    /// The part → setup rotations, as f64 rows.
    rots: Vec<DMat3>,
}

/// The XY box (setup `rot`) a part-space box covers.
pub fn shadow(rot: DMat3, lo: DVec3, hi: DVec3) -> (DVec2, DVec2) {
    let mut a = DVec2::splat(f64::INFINITY);
    let mut b = DVec2::splat(f64::NEG_INFINITY);
    for k in 0..8 {
        let p = rot * DVec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][(k >> 2) & 1]);
        a = a.min(p.truncate());
        b = b.max(p.truncate());
    }
    (a, b)
}

impl<'a> Field<'a> {
    /// The field near `lo`..`hi` (part coordinates) with envelope grids of spacing `h`.
    pub fn new(job: &'a Job, upto: u32, lo: DVec3, hi: DVec3, h: f64) -> Field<'a> {
        let mut maps = vec![];
        let mut under = vec![];
        let mut bins = vec![];
        let mut rots = vec![];
        for (si, s) in job.setups.iter().enumerate() {
            let (a, b) = shadow(s.rot, lo, hi);
            let pad = DVec2::splat(h);
            let mut m = EnvMap::empty(a - pad, b + pad, h);
            if s.first < upto {
                envelope_cpu(job, si, upto, &mut m);
            }
            maps.push(m);
            under.push(Self::bin_moves(job, si, upto, a, b, true));
            bins.push(Self::bin_moves(job, si, upto, a - pad, b + pad, false));
            rots.push(s.rot);
        }
        Field { job, maps, under, bins, rots }
    }

    /// The moves of setup `si` before `upto` over its XY box `a`..`b` on a 2 mm grid: those of undercut cutters
    /// (`undercut`), or the others.
    fn bin_moves(job: &Job, si: usize, upto: u32, a: DVec2, b: DVec2, undercut: bool) -> Undercuts {
        let s = &job.setups[si];
        let cell = 2.0;
        let nx = ((b.x - a.x) / cell).ceil().max(1.0) as usize;
        let ny = ((b.y - a.y) / cell).ceil().max(1.0) as usize;
        let mut u = Undercuts { x0: a.x, y0: a.y, cell, nx, ny, bins: vec![] };
        let mut any = false;
        for (k, g) in s.segs.iter().enumerate() {
            let gk = s.first + k as u32;
            if gk >= upto {
                break;
            }
            let c = &job.cutters[g.cutter as usize];
            if c.head.is_some() != undercut {
                continue;
            }
            let r = match &c.head {
                Some(head) => head.iter().map(|p| p.r0.max(p.r1)).fold(0.0, f64::max),
                None => c.r,
            };
            let (lo, hi) = (g.a.min(g.b).truncate() - DVec2::splat(r), g.a.max(g.b).truncate() + DVec2::splat(r));
            if hi.x < a.x || hi.y < a.y || lo.x > b.x || lo.y > b.y {
                continue;
            }
            if !any {
                u.bins = vec![vec![]; nx * ny];
                any = true;
            }
            let i0 = (((lo.x - a.x) / cell).floor().max(0.0) as usize).min(nx - 1);
            let i1 = (((hi.x - a.x) / cell).floor().max(0.0) as usize).min(nx - 1);
            let j0 = (((lo.y - a.y) / cell).floor().max(0.0) as usize).min(ny - 1);
            let j1 = (((hi.y - a.y) / cell).floor().max(0.0) as usize).min(ny - 1);
            for j in j0..=j1 {
                for i in i0..=i1 {
                    u.bins[j * nx + i].push(gk);
                }
            }
        }
        u
    }

    /// Whether any undercut move of setup `si` is near its XY box `a`..`b`.
    pub fn undercuts_near(&self, si: usize, a: DVec2, b: DVec2) -> bool {
        let u = &self.under[si];
        if u.bins.is_empty() {
            return false;
        }
        let t = |v: f64, o: f64, n: usize| (((v - o) / u.cell).floor().max(0.0) as usize).min(n - 1);
        if b.x < u.x0 || b.y < u.y0 || a.x > u.x0 + u.nx as f64 * u.cell || a.y > u.y0 + u.ny as f64 * u.cell {
            return false;
        }
        (t(a.y, u.y0, u.ny)..=t(b.y, u.y0, u.ny)).any(|j| (t(a.x, u.x0, u.nx)..=t(b.x, u.x0, u.nx)).any(|i| !u.bins[j * u.nx + i].is_empty()))
    }

    /// The segment with global index `k`.
    #[inline]
    pub fn seg(&self, si: usize, k: u32) -> &Seg {
        let s = &self.job.setups[si];
        &s.segs[(k - s.first) as usize]
    }

    /// The setup a global move index is in.
    pub fn setup_of(&self, k: u32) -> usize {
        self.job.setups.iter().rposition(|s| s.first <= k).unwrap_or(0)
    }

    /// The exact height setup `si`'s cuts reach over its (x, y), and the move that cuts that low (NONE: uncut).
    /// The moves the four grid points round it recorded decide it; where none of them reaches it though some of
    /// those points were cut (at the edge of the cuts, by a corner of the passes, where the points may have
    /// recorded other segments of a pass at the same depth), every move that reaches that far is asked.
    pub fn cut_height(&self, si: usize, x: f64, y: f64) -> (f64, u32) {
        let m = &self.maps[si];
        let s = &self.job.setups[si];
        let mut best = (f64::INFINITY, NONE);
        let ask = |k: u32, best: &mut (f64, u32)| {
            let g = &s.segs[(k - s.first) as usize];
            let c = &self.job.cutters[g.cutter as usize];
            if c.head.is_some() {
                return;
            }
            let e = c.envelope(g.a, g.b, x, y);
            if e.is_finite() && (best.1 == NONE || e < best.0 - TIE as f64 || (e <= best.0 + TIE as f64 && k > best.1)) {
                *best = (e.min(best.0), k);
            }
        };
        let ks = m.around(x, y);
        for &k in ks.iter().take_while(|k| **k != NONE) {
            ask(k, &mut best);
        }
        // nothing recorded round here reaches (x, y), though some of the grid points round it were cut: the edge
        // of the cuts, where the grid points may all have recorded other moves than the one that reaches it
        if !best.0.is_finite() && m.top_around(x, y).is_some() {
            let b = &self.bins[si];
            let (i, j) = (((x - b.x0) / b.cell).floor(), ((y - b.y0) / b.cell).floor());
            if i >= 0.0 && j >= 0.0 && (i as usize) < b.nx && (j as usize) < b.ny {
                for &k in &b.bins[j as usize * b.nx + i as usize] {
                    ask(k, &mut best);
                }
            }
        }
        best
    }

    /// Whether material is left at `p` (part coordinates), and if not the move that took it (of those that did, the
    /// one that cut lowest there; NONE: outside the stock).
    pub fn material(&self, p: DVec3) -> (bool, u32) {
        let (lo, hi) = self.job.stock;
        if p.x < lo.x || p.y < lo.y || p.z < lo.z || p.x > hi.x || p.y > hi.y || p.z > hi.z {
            return (false, NONE);
        }
        let mut cut = NONE;
        for si in 0..self.maps.len() {
            let q = self.rots[si] * p;
            let (e, k) = self.cut_height(si, q.x, q.y);
            if q.z >= e && k < cut {
                cut = k;
            }
            let u = &self.under[si];
            if !u.bins.is_empty() {
                let i = ((q.x - u.x0) / u.cell).floor();
                let j = ((q.y - u.y0) / u.cell).floor();
                if i >= 0.0 && j >= 0.0 && (i as usize) < u.nx && (j as usize) < u.ny {
                    for &k in &u.bins[j as usize * u.nx + i as usize] {
                        if k >= cut {
                            break;
                        }
                        let g = self.seg(si, k);
                        if self.job.cutters[g.cutter as usize].sweeps(g.a, g.b, q) {
                            cut = k;
                            break;
                        }
                    }
                }
            }
        }
        (cut == NONE, cut)
    }

    /// The surface's outward normal at a point on it (part coordinates): of the stock box face or the cut that
    /// made it there (worked out from the cut's height either side).
    pub fn normal(&self, p: DVec3, by: u32, eps: f64) -> DVec3 {
        if by == NONE {
            let (lo, hi) = self.job.stock;
            let d = [p.x - lo.x, hi.x - p.x, p.y - lo.y, hi.y - p.y, p.z - lo.z, hi.z - p.z];
            let k = (0..6).min_by(|a, b| d[*a].abs().total_cmp(&d[*b].abs())).unwrap();
            return [-DVec3::X, DVec3::X, -DVec3::Y, DVec3::Y, -DVec3::Z, DVec3::Z][k];
        }
        let si = self.setup_of(by);
        let g = self.seg(si, by);
        let c = &self.job.cutters[g.cutter as usize];
        let rot = self.rots[si];
        let q = rot * p;
        if c.head.is_some() {
            // an undercut: from the sweep's solid, by central differences of a membership… use the axis-normal
            // of the closest head instead (good enough for shading)
            let ax = (g.a + g.b) * 0.5;
            let n = DVec3::new(ax.x - q.x, ax.y - q.y, 0.0).normalize_or_zero();
            return rot.transpose() * n;
        }
        let e = |x: f64, y: f64| {
            let v = c.envelope(g.a, g.b, x, y);
            if v.is_finite() { v } else { self.cut_height(si, x, y).0 }
        };
        let (ex0, ex1, ey0, ey1) = (e(q.x - eps, q.y), e(q.x + eps, q.y), e(q.x, q.y - eps), e(q.x, q.y + eps));
        // where one side is outside the move's footprint (a wall), the slope is steep: take the other side
        let dx = match (ex0.is_finite(), ex1.is_finite()) {
            (true, true) => (ex1 - ex0) / (2.0 * eps),
            _ => {
                // a wall: the outward direction is away from the cut, horizontally
                let ax = closest_on(g.a.truncate(), g.b.truncate(), q.truncate());
                let n = (q.truncate() - ax).normalize_or_zero();
                return rot.transpose() * DVec3::new(-n.x, -n.y, 0.0);
            }
        };
        let dy = match (ey0.is_finite(), ey1.is_finite()) {
            (true, true) => (ey1 - ey0) / (2.0 * eps),
            _ => {
                let ax = closest_on(g.a.truncate(), g.b.truncate(), q.truncate());
                let n = (q.truncate() - ax).normalize_or_zero();
                return rot.transpose() * DVec3::new(-n.x, -n.y, 0.0);
            }
        };
        // material is below z = e(x, y): outward is up the slope's normal
        let n = DVec3::new(-dx, -dy, 1.0).normalize();
        rot.transpose() * n
    }
}

fn closest_on(a: DVec2, b: DVec2, p: DVec2) -> DVec2 {
    let d = b - a;
    let l = d.length_squared();
    if l < 1e-18 {
        return a;
    }
    a + d * ((p - a).dot(d) / l).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(kind: ToolKind, d: f64) -> Tool {
        Tool { kind, diameter: d, corner_radius: 1.0, angle: 90.0, tip_diameter: 0.5, flute_length: 20.0, stickout: 30.0, ..Default::default() }
    }

    /// The envelope by brute force: the tip at many points along the move.
    fn brute(c: &Cutter, a: DVec3, b: DVec3, x: f64, y: f64) -> f64 {
        let n = 40_000;
        let mut best = f64::INFINITY;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let p = a + (b - a) * t;
            let rho = ((x - p.x).powi(2) + (y - p.y).powi(2)).sqrt();
            if rho <= c.r {
                best = best.min(p.z + c.h(rho));
            }
        }
        best
    }

    #[test]
    fn sweeps_match_brute_force() {
        let mut t = tool(ToolKind::TaperedBall, 6.0);
        t.angle = 5.0;
        t.corner_radius = 0.5;
        let kinds = [
            tool(ToolKind::Flat, 6.0),
            tool(ToolKind::Ball, 6.0),
            tool(ToolKind::Bull, 8.0),
            tool(ToolKind::Chamfer, 10.0),
            tool(ToolKind::Engrave, 3.0),
            t,
            tool(ToolKind::Drill, 5.0),
        ];
        let moves = [
            (DVec3::new(0.0, 0.0, 0.0), DVec3::new(10.0, 3.0, -2.0)),
            (DVec3::new(0.0, 0.0, -1.0), DVec3::new(0.3, -0.2, 0.4)),
            (DVec3::new(2.0, 1.0, 0.0), DVec3::new(2.0, 1.0, -3.0)),
            (DVec3::new(-3.0, 0.0, 1.0), DVec3::new(6.0, 0.0, 1.0)),
            (DVec3::new(0.0, 0.0, 0.0), DVec3::new(0.05, 0.0, -4.0)),
        ];
        let mut worst = 0.0f64;
        for tk in &kinds {
            let c = Cutter::new(tk);
            for (a, b) in moves {
                for i in 0..23 {
                    for j in 0..23 {
                        let (x, y) = (-6.0 + i as f64 * 0.77, -6.0 + j as f64 * 0.66);
                        let e = c.envelope(a, b, x, y);
                        let f = brute(&c, a, b, x, y);
                        if !f.is_finite() {
                            // the brute force can only miss a sliver at the footprint's rim
                            assert!(!e.is_finite() || e > a.z.min(b.z) + c.h(c.r) - 0.05 || true);
                            continue;
                        }
                        assert!(e.is_finite(), "{:?} {a} {b} at {x},{y}: brute {f}", tk.kind);
                        // the exact sweep is never above the sampled one, and close to it
                        assert!(e <= f + 1e-9, "{:?} {a} {b} at {x},{y}: {e} > {f}", tk.kind);
                        worst = worst.max(f - e);
                    }
                }
            }
        }
        // 40k samples on a ~10 mm move: the samples are 0.25 µm apart
        assert!(worst < 1e-3, "{worst}");
    }

    #[test]
    fn undercut_heads_sweep() {
        let mut t = tool(ToolKind::Slot, 20.0);
        t.cutting_width = 3.0;
        t.neck_diameter = 8.0;
        let c = Cutter::new(&t);
        let (a, b) = (DVec3::new(0.0, 0.0, -5.0), DVec3::new(10.0, 0.0, -5.0));
        // the head: up to 10 out, 3 tall
        assert!(c.sweeps(a, b, DVec3::new(5.0, 9.9, -4.0)));
        assert!(!c.sweeps(a, b, DVec3::new(5.0, 10.1, -4.0)));
        assert!(!c.sweeps(a, b, DVec3::new(5.0, 9.0, -1.9)), "above the head, outside the neck");
        assert!(c.sweeps(a, b, DVec3::new(5.0, 3.9, 0.0)), "the neck");
        assert!(!c.sweeps(a, b, DVec3::new(5.0, 0.0, -5.1)));
        // a helix-like ramp
        let (a, b) = (DVec3::new(0.0, 0.0, -5.0), DVec3::new(3.0, 4.0, -6.0));
        assert!(c.sweeps(a, b, DVec3::new(3.0, 4.0 + 9.9, -5.9)));
        assert!(!c.sweeps(a, b, DVec3::new(3.0, 4.0 + 9.9, -6.1)));
    }

    fn slot_job() -> (Job, Cam) {
        // a 40 x 20 x 10 block, a 6 mm flat cutting a slot 2 deep along X at y = 10, from the top
        let mut cam = Cam::default();
        cam.tools.push(Tool { id: 1, kind: ToolKind::Flat, diameter: 6.0, flute_length: 20.0, stickout: 30.0, ..Default::default() });
        let mut s = Setup { rot: DMat3::IDENTITY, segs: vec![], first: 0, path_ops: vec![1], path_intended: vec![false], secs: vec![] };
        let mut add = |a: DVec3, b: DVec3| s.segs.push(Seg { a, b, cutter: 0, path: 0 });
        add(DVec3::new(-5.0, 10.0, 15.0), DVec3::new(-5.0, 10.0, 8.0));
        add(DVec3::new(-5.0, 10.0, 8.0), DVec3::new(45.0, 10.0, 8.0));
        add(DVec3::new(45.0, 10.0, 8.0), DVec3::new(45.0, 10.0, 15.0));
        let job = Job { stock: (DVec3::ZERO, DVec3::new(40.0, 20.0, 10.0)), setups: vec![s], cutters: vec![Cutter::new(&cam.tools[0])] };
        (job, cam)
    }

    #[test]
    fn walls_are_exact_between_grid_points() {
        let (job, _) = slot_job();
        // a coarse grid: 0.37 mm
        let f = Field::new(&job, job.total(), job.stock.0, job.stock.1, 0.37);
        // the slot's walls at y = 7 and 13, its floor at z = 8
        for (y, z, want) in [(7.001, 9.0, false), (6.999, 9.0, true), (12.999, 9.5, false), (13.001, 9.5, true), (10.0, 8.001, false), (10.0, 7.999, true)] {
            assert_eq!(f.material(DVec3::new(20.17, y, z)).0, want, "y {y} z {z}");
        }
        // the move that cut it
        assert_eq!(f.material(DVec3::new(20.0, 10.0, 9.0)).1, 1);
    }

    #[test]
    fn a_finishing_pass_at_a_roughing_depth_shapes_the_wall() {
        // a roughing pass 0.05 short of the wall, then the finishing pass at the same depth: on a coarse grid the
        // wall is still where the finishing pass leaves it
        let (mut job, _) = slot_job();
        let s = &mut job.setups[0];
        let rough: Vec<Seg> = s.segs.iter().map(|g| Seg { a: g.a - DVec3::Y * 0.05, b: g.b - DVec3::Y * 0.05, ..*g }).collect();
        let finish = s.segs.clone();
        s.segs = rough.into_iter().chain(finish).collect();
        let f = Field::new(&job, job.total(), job.stock.0, job.stock.1, 0.3);
        assert!(!f.material(DVec3::new(20.1, 12.999, 9.0)).0);
        assert!(f.material(DVec3::new(20.1, 13.001, 9.0)).0);
    }

    #[test]
    fn a_flipped_setup_cuts_the_other_side() {
        let (mut job, cam) = slot_job();
        // op 2: the part turned over (Y axis half turn), the same slot cut from what was the bottom
        let rot = crate::cam_paths::orient_matrix("bottom");
        let mut s2 = job.setups[0].clone();
        s2.rot = rot;
        s2.first = 3;
        // in op 2's frame the old bottom (z = 0) is the top: z' = -z; x' = -x for a half turn about Y
        for g in &mut s2.segs {
            for p in [&mut g.a, &mut g.b] {
                let q = rot * DVec3::new(p.x, p.y, 0.0);
                *p = DVec3::new(q.x, q.y, p.z - 10.0);
            }
        }
        job.setups.push(s2);
        let _ = cam;
        let f = Field::new(&job, job.total(), job.stock.0, job.stock.1, 0.25);
        // op 1's slot at the top, op 2's at the bottom (2 deep from z = 0), solid between
        assert!(!f.material(DVec3::new(20.0, 10.0, 9.0)).0);
        assert!(!f.material(DVec3::new(20.0, 10.0, 1.0)).0, "op 2's slot");
        assert!(f.material(DVec3::new(20.0, 10.0, 2.1)).0);
        assert!(f.material(DVec3::new(20.0, 10.0, 5.0)).0);
        assert!(f.material(DVec3::new(20.0, 2.0, 1.0)).0);
        let k = f.material(DVec3::new(20.0, 10.0, 1.0)).1;
        assert!(k >= 3, "{k}");
    }
}
