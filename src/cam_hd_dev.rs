//! How what the toolpaths leave (`cam_hd::Field`) compares with the design part: stock left on (+) and cut
//! into the part (−), per vertex of the simulated surface for colouring, and over every face of the design
//! for a summary.
//!
//! The design is the kernel's mesh, which is only within its meshing tolerance of the real surface (tenths
//! of a millimetre on a large part): so each point found on a face is measured to that face's own surface
//! where it is a plane, cylinder, sphere, cone or torus (the cones' and tori's sizes fitted to the mesh's
//! vertices, which lie on the real surface), and to its triangles only on free-form faces.

use glam::DVec3;

use crate::cam_hd::Field;

/// The surface of a design face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surf {
    Plane {
        p: DVec3,
        n: DVec3,
    },
    Cylinder {
        c: DVec3,
        a: DVec3,
        r: f64,
    },
    Sphere {
        c: DVec3,
        r: f64,
    },
    /// Radius r0 at `c`, growing by k per mm along `a`.
    Cone {
        c: DVec3,
        a: DVec3,
        r0: f64,
        k: f64,
    },
    Torus {
        c: DVec3,
        a: DVec3,
        big: f64,
        r: f64,
    },
    /// Free-form: its triangles.
    Mesh,
}

impl Surf {
    pub fn key(&self) -> &'static str {
        match self {
            Surf::Plane { .. } => "plane",
            Surf::Cylinder { .. } => "cylinder",
            Surf::Sphere { .. } => "sphere",
            Surf::Cone { .. } => "cone",
            Surf::Torus { .. } => "torus",
            Surf::Mesh => "freeform",
        }
    }

    /// Distance from the surface (positive on the side `away` points to) and the direction away from it there.
    fn signed(&self, x: DVec3) -> Option<(f64, DVec3)> {
        let radial = |c: DVec3, a: DVec3| {
            let w = x - c;
            let h = w.dot(a);
            let r = w - a * h;
            (h, r.length(), r.normalize_or_zero())
        };
        Some(match *self {
            Surf::Plane { p, n } => ((x - p).dot(n), n),
            Surf::Cylinder { c, a, r } => {
                let (_, rho, u) = radial(c, a);
                (rho - r, u)
            }
            Surf::Sphere { c, r } => ((x - c).length() - r, (x - c).normalize_or_zero()),
            Surf::Cone { c, a, r0, k } => {
                let (h, rho, u) = radial(c, a);
                let s = (1.0 + k * k).sqrt();
                ((rho - (r0 + k * h)) / s, (u - a * k).normalize_or_zero())
            }
            Surf::Torus { c, a, big, r } => {
                let (h, rho, u) = radial(c, a);
                let v = DVec3::new(rho - big, h, 0.0);
                let l = v.truncate().length();
                (l - r, (u * (rho - big) + a * h).normalize_or_zero())
            }
            Surf::Mesh => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct RefFace {
    pub surf: Surf,
    /// +1 when the surface's own "away" side is out of the part, −1 when it is into it (a hole's cylinder).
    pub sign: f64,
    pub area: f64,
    /// The body's index in the input and the face's index in the body (as the editor numbers them).
    pub body: usize,
    pub index: usize,
    pub center: DVec3,
    pub normal: DVec3,
}

/// The design part, part coordinates.
pub struct PartRef {
    pub tris: Vec<[DVec3; 3]>,
    pub tri_face: Vec<u32>,
    pub faces: Vec<RefFace>,
    bvh: Bvh,
}

impl PartRef {
    /// From the bodies' meshes (positions, triangles, the face of each triangle, the faces' kinds).
    pub fn new(bodies: &[&crate::kernel::BodyMesh]) -> PartRef {
        let mut tris = vec![];
        let mut tri_face = vec![];
        let mut faces = vec![];
        for (bi, b) in bodies.iter().enumerate() {
            let p = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
            let base = faces.len() as u32;
            // each face's triangles and vertices
            let mut ftris: Vec<Vec<[DVec3; 3]>> = vec![vec![]; b.faces.len()];
            for (t, tri) in b.indices.chunks(3).enumerate() {
                let f = b.tri_face.get(t).copied().unwrap_or(0) as usize;
                let tr = [p(tri[0]), p(tri[1]), p(tri[2])];
                if f < ftris.len() {
                    ftris[f].push(tr);
                }
                tris.push(tr);
                tri_face.push(base + f as u32);
            }
            for (fi, fc) in b.faces.iter().enumerate() {
                let ts = &ftris[fi];
                let surf = fit(fc, ts);
                // orient: the mesh is wound out of the material
                let mut s = 0.0;
                for t in ts {
                    let n = (t[1] - t[0]).cross(t[2] - t[0]);
                    let c = (t[0] + t[1] + t[2]) / 3.0;
                    if let Some((_, away)) = surf.signed(c) {
                        s += n.dot(away);
                    }
                }
                faces.push(RefFace {
                    surf,
                    sign: if s < 0.0 { -1.0 } else { 1.0 },
                    area: fc.area,
                    body: bi,
                    index: fi,
                    center: DVec3::from(fc.center),
                    normal: DVec3::from(fc.normal),
                });
            }
        }
        let bvh = Bvh::new(&tris);
        PartRef { tris, tri_face, faces, bvh }
    }

    /// Signed distance of `x` from the design (positive outside the part), the face it is nearest, and the
    /// part's outward normal there; None when the part is further than `within`.
    pub fn distance(&self, x: DVec3, within: f64) -> Option<(f64, u32, DVec3)> {
        let (t, d, cp) = self.bvh.closest(&self.tris, x, within)?;
        let f = self.tri_face[t as usize];
        let face = &self.faces[f as usize];
        let tr = &self.tris[t as usize];
        let tn = (tr[1] - tr[0]).cross(tr[2] - tr[0]).normalize_or_zero();
        if let Some((s, away)) = face.surf.signed(x) {
            return Some((s * face.sign, f, away * face.sign));
        }
        // free-form: the triangles, the side from the nearest point
        let v = x - cp;
        let sign = if v.dot(tn) >= 0.0 { 1.0 } else { -1.0 };
        Some((d * sign, f, tn))
    }
}

/// A face's surface from what the kernel says about it, sized from its vertices where it says only part.
fn fit(fc: &crate::kernel::FaceInfo, tris: &[[DVec3; 3]]) -> Surf {
    if fc.planar {
        return Surf::Plane { p: DVec3::from(fc.center), n: DVec3::from(fc.normal).normalize_or_zero() };
    }
    let Some((kind, axis)) = fc.surf else { return Surf::Mesh };
    let Some((c, a, r)) = axis else { return Surf::Mesh };
    let (c, a) = (DVec3::from(c), DVec3::from(a).normalize_or_zero());
    let verts: Vec<DVec3> = tris.iter().flat_map(|t| t.iter().copied()).collect();
    let hr = |v: DVec3| {
        let w = v - c;
        let h = w.dot(a);
        (h, (w - a * h).length())
    };
    match kind {
        1 => Surf::Cylinder { c, a, r },
        3 => Surf::Sphere { c, r },
        2 if verts.len() >= 3 => {
            // rho = r0 + k h by least squares
            let n = verts.len() as f64;
            let (mut sh, mut sr, mut shh, mut shr) = (0.0, 0.0, 0.0, 0.0);
            for v in &verts {
                let (h, rho) = hr(*v);
                sh += h;
                sr += rho;
                shh += h * h;
                shr += h * rho;
            }
            let den = n * shh - sh * sh;
            if den.abs() < 1e-12 {
                return Surf::Mesh;
            }
            let k = (n * shr - sh * sr) / den;
            Surf::Cone { c, a, r0: (sr - k * sh) / n, k }
        }
        4 if !verts.is_empty() => {
            // the given radius is the major one or the minor one: whichever fits the vertices
            let spread = |big: f64| {
                let ds: Vec<f64> = verts
                    .iter()
                    .map(|v| {
                        let (h, rho) = hr(*v);
                        (rho - big).hypot(h)
                    })
                    .collect();
                let m = ds.iter().sum::<f64>() / ds.len() as f64;
                (m, ds.iter().map(|d| (d - m).abs()).fold(0.0, f64::max))
            };
            let (m, e) = spread(r);
            if e < 1e-3 {
                return Surf::Torus { c, a, big: r, r: m };
            }
            // as the minor radius: the major one is the mean distance of the tube's centre circle
            let big = verts.iter().map(|v| hr(*v).1).sum::<f64>() / verts.len() as f64;
            let (m2, e2) = spread(big);
            if e2 < e && e2 < 1e-3 { Surf::Torus { c, a, big, r: m2 } } else { Surf::Mesh }
        }
        _ => Surf::Mesh,
    }
}

/// A bounding volume tree over triangles, for the nearest one to a point.
struct Bvh {
    nodes: Vec<Node>,
    order: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Node {
    lo: DVec3,
    hi: DVec3,
    /// Leaf: first and count in `order`; inner: the left child (right is left + 1) and count 0.
    first: u32,
    count: u32,
}

impl Bvh {
    fn new(tris: &[[DVec3; 3]]) -> Bvh {
        let mut order: Vec<u32> = (0..tris.len() as u32).collect();
        let cent: Vec<DVec3> = tris.iter().map(|t| (t[0] + t[1] + t[2]) / 3.0).collect();
        let mut nodes = vec![Node { lo: DVec3::ZERO, hi: DVec3::ZERO, first: 0, count: 0 }];
        let mut stack = vec![(0usize, 0usize, tris.len())];
        while let Some((ni, a, b)) = stack.pop() {
            let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
            for &t in &order[a..b] {
                for p in tris[t as usize] {
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
            if b - a <= 4 {
                nodes[ni] = Node { lo, hi, first: a as u32, count: (b - a) as u32 };
                continue;
            }
            let ext = hi - lo;
            let axis = if ext.x >= ext.y && ext.x >= ext.z {
                0
            } else if ext.y >= ext.z {
                1
            } else {
                2
            };
            let mid = (a + b) / 2;
            order[a..b].select_nth_unstable_by(mid - a, |p, q| cent[*p as usize][axis].total_cmp(&cent[*q as usize][axis]));
            let l = nodes.len();
            nodes.push(Node { lo, hi, first: 0, count: 0 });
            nodes.push(Node { lo, hi, first: 0, count: 0 });
            nodes[ni] = Node { lo, hi, first: l as u32, count: 0 };
            stack.push((l, a, mid));
            stack.push((l + 1, mid, b));
        }
        Bvh { nodes, order }
    }

    /// The nearest triangle within `within`: its index, the distance and the nearest point.
    fn closest(&self, tris: &[[DVec3; 3]], x: DVec3, within: f64) -> Option<(u32, f64, DVec3)> {
        if self.order.is_empty() {
            return None;
        }
        let mut best = (u32::MAX, within * within, DVec3::ZERO);
        let d2 = |n: &Node| (n.lo - x).max(x - n.hi).max(DVec3::ZERO).length_squared();
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni];
            if d2(n) > best.1 {
                continue;
            }
            if n.count > 0 {
                for &t in &self.order[n.first as usize..(n.first + n.count) as usize] {
                    let tr = &tris[t as usize];
                    let p = closest_on_triangle(x, tr[0], tr[1], tr[2]);
                    let d = (p - x).length_squared();
                    if d < best.1 {
                        best = (t, d, p);
                    }
                }
            } else {
                let (l, r) = (n.first as usize, n.first as usize + 1);
                // nearer child last, so it is looked at first
                if d2(&self.nodes[l]) < d2(&self.nodes[r]) {
                    stack.push(r);
                    stack.push(l);
                } else {
                    stack.push(l);
                    stack.push(r);
                }
            }
        }
        (best.0 != u32::MAX).then(|| (best.0, best.1.sqrt(), best.2))
    }
}

/// Ericson, Real-Time Collision Detection 5.1.5.
fn closest_on_triangle(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let den = 1.0 / (va + vb + vc);
    a + ab * (vb * den) + ac * (vc * den)
}

/// How far the summary looks either side of a face for the stock's surface (mm).
pub const REACH: f64 = 5.0;

/// One face's deviations, in mm: + stock left on, − cut into the part.
#[derive(Clone, Debug, Default)]
pub struct FaceDev {
    pub face: u32,
    pub samples: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub rms: f64,
    /// Samples with more than REACH of stock on them (not machined there).
    pub beyond: usize,
    /// The deepest cut into the face by operations that cut into the part on purpose (chamfers, edge breaks,
    /// engraving, threads: not counted in `min`), mm (0: none), and where.
    pub intended: f64,
    pub intended_at: DVec3,
    pub intended_n: usize,
    /// Samples cut in (beyond 2 µm), within 10 µm, within 50 µm, over 50 µm.
    pub bands: [usize; 4],
    /// Where the least and the most are (part coordinates).
    pub min_at: DVec3,
    pub max_at: DVec3,
    /// The move that cut deepest into the face (global index; NONE when it wasn't cut into).
    pub min_by: u32,
}

/// All the samples together: how many, and how many of them in each band of deviation.
#[derive(Clone, Debug, Default)]
pub struct Overall {
    pub samples: usize,
    /// Cut in more than 2 µm (not on purpose).
    pub cut_in: usize,
    /// Within 10 µm either way, within 50 µm, more stock than that (up to REACH), more than REACH.
    pub within_10: usize,
    pub within_50: usize,
    pub over_50: usize,
    pub beyond: usize,
    /// Cut in on purpose (chamfers, engraving).
    pub intended: usize,
}

impl Overall {
    pub fn of(faces: &[FaceDev]) -> Overall {
        let mut o = Overall::default();
        for f in faces {
            o.samples += f.samples + f.beyond + f.intended_n;
            o.cut_in += f.bands[0];
            o.within_10 += f.bands[1];
            o.within_50 += f.bands[2];
            o.over_50 += f.bands[3];
            o.beyond += f.beyond;
            o.intended += f.intended_n;
        }
        o
    }
}

/// The deviation at points on the design's faces: stock left over each face (+) or cut into it (−),
/// measured along the face's normal, every `spacing` mm or so (at most `max_samples` in all).
#[cfg(test)]
pub fn faces(f: &Field, part: &PartRef, spacing: f64, max_samples: usize) -> Vec<FaceDev> {
    faces_in(f, part, spacing, max_samples, (DVec3::splat(f64::NEG_INFINITY), DVec3::splat(f64::INFINITY)))
}

/// `faces`, for the design inside the box `bx` only (where `f` knows the stock).
pub fn faces_in(f: &Field, part: &PartRef, spacing: f64, max_samples: usize, bx: (DVec3, DVec3)) -> Vec<FaceDev> {
    let within = |p: DVec3| p.cmpge(bx.0).all() && p.cmple(bx.1).all();
    let tri_in = |t: &[DVec3; 3]| {
        let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
        hi.cmpge(bx.0).all() && lo.cmple(bx.1).all()
    };
    // the design's area in the box, to space the samples
    let area: f64 = part.tris.iter().filter(|t| tri_in(t)).map(|t| (t[1] - t[0]).cross(t[2] - t[0]).length() * 0.5).sum();
    let spacing = spacing.max((area / max_samples.max(1) as f64).sqrt());
    // samples: a triangular grid on each triangle, snapped to the face's surface
    let mut samples: Vec<(u32, DVec3, DVec3)> = vec![];
    for (t, tr) in part.tris.iter().enumerate() {
        if !tri_in(tr) {
            continue;
        }
        let fi = part.tri_face[t];
        let face = &part.faces[fi as usize];
        let tn = (tr[1] - tr[0]).cross(tr[2] - tr[0]).normalize_or_zero();
        // a grid of m × m / 2 samples, about one per spacing² of the triangle's area (long thin triangles, as
        // along a fillet, get few)
        let a = (tr[1] - tr[0]).cross(tr[2] - tr[0]).length() * 0.5;
        let m = ((2.0 * a).sqrt() / spacing).round().max(1.0) as usize;
        // a triangle smaller than that: one sample in the middle, if it falls to it (so small triangles don't
        // crowd the samples)
        if m == 1 {
            let h = (t as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40;
            if (h as f64 / (1u64 << 24) as f64) > a / (spacing * spacing * 0.5) {
                continue;
            }
        }
        for i in 0..m {
            for j in 0..m - i {
                // the centre of each small triangle of the grid
                let (u, v) = ((i as f64 + 1.0 / 3.0) / m as f64, (j as f64 + 1.0 / 3.0) / m as f64);
                let p = tr[0] + (tr[1] - tr[0]) * u + (tr[2] - tr[0]) * v;
                let (q, n) = match face.surf.signed(p) {
                    Some((d, away)) => (p - away * d, away * face.sign),
                    None => (p, tn),
                };
                if within(q) {
                    samples.push((fi, q, n.normalize_or_zero()));
                }
            }
        }
    }
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let chunk = samples.len().div_ceil(threads).max(1);
    let devs: Vec<(u32, (f64, u32), DVec3)> = std::thread::scope(|sc| {
        let hs: Vec<_> = samples
            .chunks(chunk)
            .map(|ss| {
                sc.spawn(move || {
                    ss.iter()
                        .filter_map(|&(fi, q, n)| {
                            let r = along(f, q, n);
                            plain(part, q, n, r.0).then_some((fi, r, q))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let mut out: Vec<FaceDev> =
        (0..part.faces.len() as u32).map(|face| FaceDev { face, min: f64::INFINITY, max: f64::NEG_INFINITY, min_by: crate::cam_hd::NONE, ..Default::default() }).collect();
    for (fi, (d, by), q) in devs {
        let o = &mut out[fi as usize];
        if d < 0.0 && f.job.intended(by) {
            o.intended_n += 1;
            if d < o.intended {
                o.intended = d;
                o.intended_at = q;
            }
            continue;
        }
        if d > REACH {
            o.beyond += 1;
            continue;
        }
        o.samples += 1;
        o.bands[if d < -0.002 {
            0
        } else if d.abs() <= 0.010 {
            1
        } else if d.abs() <= 0.050 {
            2
        } else {
            3
        }] += 1;
        o.mean += d;
        o.rms += d * d;
        if d < o.min {
            o.min = d;
            o.min_at = q;
            o.min_by = by;
        }
        if d > o.max {
            o.max = d;
            o.max_at = q;
        }
    }
    for o in &mut out {
        if o.samples > 0 {
            o.mean /= o.samples as f64;
            o.rms = (o.rms / o.samples as f64).sqrt();
        } else {
            o.min = 0.0;
            o.max = 0.0;
        }
    }
    out
}

/// Whether a reading `d` along the normal `n` at `q` is about the face itself: the way along the normal to the
/// stock's surface leaves the part as far as it goes (a cut in) or stays clear of it (stock left on). At a face's
/// edge the normal runs along the next face, and what it finds there is that face's business.
fn plain(part: &PartRef, q: DVec3, n: DVec3, d: f64) -> bool {
    if d.abs() <= 0.002 || d > REACH {
        return true;
    }
    let half = q + n * (d * 0.5);
    match part.distance(half, d.abs()) {
        // cut in: half way in is inside the part by about that much; stock: half way out is clear of it
        Some((s, _, _)) => {
            if d < 0.0 {
                s < d * 0.25
            } else {
                s > d * 0.25
            }
        }
        None => d > 0.0,
    }
}

/// The deviation at `q` on the design, its outward normal `n`: how far out the stock's surface is (+), or how far
/// in (−) when it was cut into; more than REACH when there is more stock than that. With it, the move that cut
/// into the part there (when it was).
pub fn along(f: &Field, q: DVec3, n: DVec3) -> (f64, u32) {
    // just inside the design surface is material unless it was cut into: look outwards then
    let eps = 1e-4;
    if !f.material(q - n * eps).0 {
        // what cut in: the move that took the material deepest down
        return cut_in(f, q, n);
    }
    (stock_on(f, q, n), crate::cam_hd::NONE)
}

/// How much stock there is over `q` (material just under it).
fn stock_on(f: &Field, q: DVec3, n: DVec3) -> f64 {
    let solid = |d: f64| f.material(q + n * d).0;
    let eps = 1e-4;
    {
        // the stock's surface: the first air going out
        let (mut a, mut b) = (-eps, 0.0005);
        while solid(b) {
            if b > REACH {
                return REACH * 2.0;
            }
            a = b;
            b *= 2.0;
        }
        for _ in 0..30 {
            let m = 0.5 * (a + b);
            if solid(m) {
                a = m;
            } else {
                b = m;
            }
            if b - a < 2e-5 {
                break;
            }
        }
        0.5 * (a + b)
    }
}

/// How deep the part was cut into under `q` (no material just under it): the first material going in.
fn cut_in(f: &Field, q: DVec3, n: DVec3) -> (f64, u32) {
    let at = |d: f64| f.material(q + n * d);
    let eps = 1e-4;
    let (mut a, mut b) = (-eps, -0.0005);
    let mut by = at(a).1;
    loop {
        let r = at(b);
        if r.0 {
            break;
        }
        by = r.1;
        if b < -REACH {
            return (-REACH, by);
        }
        a = b;
        b *= 2.0;
    }
    for _ in 0..30 {
        let m = 0.5 * (a + b);
        let r = at(m);
        if r.0 {
            b = m;
        } else {
            a = m;
            by = r.1;
        }
        if a - b < 2e-5 {
            break;
        }
    }
    (0.5 * (a + b), by)
}

/// The deviation at each vertex of a simulated surface (+ stock left on, − cut into the part), NaN where the
/// design is further than `reach` away.
pub fn vertices(part: &PartRef, pos: &[[f32; 3]], reach: f64) -> Vec<f32> {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let chunk = pos.len().div_ceil(threads).max(1);
    std::thread::scope(|sc| {
        let hs: Vec<_> = pos
            .chunks(chunk)
            .map(|ps| sc.spawn(move || ps.iter().map(|p| part.distance(DVec3::from(p.map(|v| v as f64)), reach).map(|d| d.0 as f32).unwrap_or(f32::NAN)).collect::<Vec<_>>()))
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cam::{Tool, ToolKind};
    use crate::cam_hd::{Cutter, Job, Seg, Setup};
    use glam::DMat3;

    fn body(tris: &[[DVec3; 3]], faces: Vec<crate::kernel::FaceInfo>, tri_face: Vec<u32>) -> crate::kernel::BodyMesh {
        let mut b = crate::kernel::BodyMesh::default();
        for t in tris {
            for p in t {
                b.indices.push((b.positions.len() / 3) as u32);
                b.positions.extend([p.x as f32, p.y as f32, p.z as f32]);
            }
        }
        b.faces = faces;
        b.tri_face = tri_face;
        b
    }

    #[test]
    fn a_floor_left_high_and_a_gouge_read_in_micrometres() {
        // design: the top face of a block at z = 8 (one plane face, two triangles)
        let tris = [
            [DVec3::new(0.0, 0.0, 8.0), DVec3::new(40.0, 0.0, 8.0), DVec3::new(40.0, 20.0, 8.0)],
            [DVec3::new(0.0, 0.0, 8.0), DVec3::new(40.0, 20.0, 8.0), DVec3::new(0.0, 20.0, 8.0)],
        ];
        let face = crate::kernel::FaceInfo { center: [20.0, 10.0, 8.0], normal: [0.0, 0.0, 1.0], planar: true, area: 800.0, name: None, surf: None };
        let b = body(&tris, vec![face], vec![0, 0]);
        let part = PartRef::new(&[&b]);
        // a 10 mm flat facing at z = 8.012 across, then a ball dipping 30 µm into it at x = 20
        let flat = Tool { id: 1, kind: ToolKind::Flat, diameter: 10.0, flute_length: 20.0, stickout: 30.0, ..Default::default() };
        let ball = Tool { id: 2, kind: ToolKind::Ball, diameter: 4.0, flute_length: 20.0, stickout: 30.0, ..Default::default() };
        let mut s = Setup { rot: DMat3::IDENTITY, segs: vec![], first: 0, path_ops: vec![1, 2], path_intended: vec![false, false], secs: vec![] };
        let mut add = |a: DVec3, b: DVec3, c: u32| s.segs.push(Seg { a, b, cutter: c, path: c });
        for k in 0..6 {
            let y = -2.0 + k as f64 * 4.5;
            add(DVec3::new(-6.0, y, 8.012), DVec3::new(46.0, y, 8.012), 0);
        }
        add(DVec3::new(20.0, -5.0, 7.97), DVec3::new(20.0, 25.0, 7.97), 1);
        let job = Job { stock: (DVec3::ZERO, DVec3::new(40.0, 20.0, 10.0)), setups: vec![s], cutters: vec![Cutter::new(&flat), Cutter::new(&ball)] };
        let f = Field::new(&job, job.total(), job.stock.0, job.stock.1, 0.1);
        let d = faces(&f, &part, 0.25, 1_000_000);
        let o = &d[0];
        assert!(o.samples > 1000, "{}", o.samples);
        assert!((o.max - 0.012).abs() < 2e-4, "{}", o.max);
        // (the samples are 0.25 apart: the nearest to the ball's lowest line reads a hair less)
        assert!(o.min < -0.0285 && o.min > -0.0301, "{}", o.min);
        assert!((o.min_at.x - 20.0).abs() < 0.3, "{}", o.min_at);
        // a vertex of the cut surface reads the same
        let v = vertices(&part, &[[10.0, 10.0, 8.012]], 1.0);
        assert!((v[0] - 0.012).abs() < 1e-5, "{}", v[0]);
    }

    #[test]
    fn cylinder_faces_measure_to_the_real_surface() {
        // a hole of r 5 along Z about (0, 0), meshed coarsely as an octagon: the mesh is up to 0.38 mm inside the circle
        let r = 5.0f64;
        let mut tris = vec![];
        for k in 0..8 {
            let (a0, a1) = (k as f64 * std::f64::consts::FRAC_PI_4, (k + 1) as f64 * std::f64::consts::FRAC_PI_4);
            let (p0, p1) = (DVec3::new(r * a0.cos(), r * a0.sin(), 0.0), DVec3::new(r * a1.cos(), r * a1.sin(), 0.0));
            // wound so the normal points into the hole (out of the material)
            tris.push([p0, p0 + DVec3::Z * 10.0, p1]);
            tris.push([p1, p0 + DVec3::Z * 10.0, p1 + DVec3::Z * 10.0]);
        }
        let face = crate::kernel::FaceInfo {
            center: [r, 0.0, 5.0],
            normal: [-1.0, 0.0, 0.0],
            planar: false,
            area: 314.0,
            name: None,
            surf: Some((1, Some(([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], r)))),
        };
        let b = body(&tris, vec![face], vec![0; 16]);
        let part = PartRef::new(&[&b]);
        // a point 0.1 into the hole from the real circle is 0.1 out of the material
        let (d, _, n) = part.distance(DVec3::new(4.9 * 0.3826834, 4.9 * 0.9238795, 5.0), 2.0).unwrap();
        assert!((d - 0.1).abs() < 1e-6, "{d}");
        assert!(n.dot(DVec3::new(-0.3826834, -0.9238795, 0.0)) > 0.999);
    }
}
