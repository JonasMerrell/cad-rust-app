//! The high-detail simulation for agents (`simulate_cam` `detail`): what a setup and the setups before it
//! leave, in a box at micrometres, compared with the design.

use glam::DVec3;
use serde_json::{Value, json};

use super::super::{R, Session, round};
use crate::cam_hd::{Field, Job, NONE};
use crate::cam_hd_dev::PartRef;
use crate::cam_hd_mesh::{CAP, HdMesh};
use crate::cam_paths::{self, Part};
use crate::drawing_ui::DocCtx;

/// What `detail` asks for.
pub struct Ask {
    /// Box in the setup's work coordinates (None: the whole stock).
    pub bx: Option<(DVec3, DVec3)>,
    /// Grid spacing, mm (None: chosen for the box).
    pub cell: Option<f64>,
    /// Up to the start of this operation (None: all).
    pub upto_op: Option<u64>,
    /// Sample spacing on the design's faces, mm.
    pub spacing: Option<f64>,
    /// About how many triangles the chosen spacing gives the box.
    pub target: f64,
}

impl Ask {
    pub fn parse(v: &Value) -> R<Ask> {
        let v = if v.is_boolean() { &json!({}) } else { v };
        let pt = |x: &Value| -> R<DVec3> {
            let a: [f64; 3] = serde_json::from_value(x.clone()).map_err(|_| "detail.box: {min: [x, y, z], max: [x, y, z]} in work coordinates")?;
            Ok(DVec3::from(a))
        };
        let bx = match v.get("box") {
            Some(b) => {
                let (a, z) = (pt(b.get("min").ok_or("detail.box needs min")?)?, pt(b.get("max").ok_or("detail.box needs max")?)?);
                Some((a.min(z), a.max(z)))
            }
            None => None,
        };
        let cell = v.get("cell").and_then(|c| c.as_f64());
        if cell.is_some_and(|c| !(c >= 0.001)) {
            return Err("detail.cell: the grid spacing in mm, at least 0.001".into());
        }
        Ok(Ask { bx, cell, upto_op: v.get("upto_operation").and_then(|x| x.as_u64()), spacing: v.get("spacing").and_then(|x| x.as_f64()), target: 3e6 })
    }
}

/// A spacing that keeps the surface of the box to about `target` triangles.
pub fn auto_cell(lo: DVec3, hi: DVec3, target: f64) -> f64 {
    let e = hi - lo;
    // the box's own area, doubled for what is cut into it
    let area = 2.0 * (e.x * e.y + e.y * e.z + e.z * e.x) * 2.0;
    (area / (target / 2.0)).sqrt().clamp(0.002, 1.0)
}

/// The result of a high-detail run, kept for pictures and pages.
pub struct Detail {
    pub mesh: HdMesh,
    /// Deviation per vertex, mm (NaN: far from the design, or on the box's faces), once `deviations` worked it out.
    pub dev: Vec<f32>,
    pub part: PartRef,
    /// Part → setup rotation (pictures are drawn as the machine sees the part).
    pub rot: glam::DMat3,
    pub summary: Value,
    /// The operation of each move's toolpath, by global move index.
    pub op_of: Box<dyn Fn(u32) -> Option<u64> + Send + Sync>,
    /// The work zero in setup coordinates (work = rot · part − origin).
    pub origin: DVec3,
    /// "operation (setup)" of every operation in the chain, and each move's index into it.
    pub labels: Vec<String>,
    pub label_of: Box<dyn Fn(u32) -> Option<usize> + Send + Sync>,
    /// The job, the box (part coordinates), its spacing and the moves simulated, for playback.
    pub job: Job,
    pub lo: DVec3,
    pub hi: DVec3,
    pub cell: f64,
    pub upto: u32,
}

impl Session {
    /// The setups that make the part as `ci` leaves it, first to last.
    fn hd_chain(&mut self, ci: usize) -> R<Vec<usize>> {
        let mut chain = cam_paths::setup_chain(&self.ws.cams, ci)?;
        chain.push(ci);
        Ok(chain)
    }

    pub(super) fn cam_detail(&mut self, ci: usize, ask: &Ask) -> R<Detail> {
        self.cam_detail_from(ci, ask, None)
    }

    /// A posted program's text for each setup it runs: a job's program (several stations) split at its
    /// station switches, else all of it for `ci`.
    pub(super) fn program_parts(&mut self, ci: usize, text: &str) -> R<Vec<(String, String)>> {
        let name = self.ws.cams[ci].name.clone();
        // the job this setup is a station of: one it leads, or one that lists it
        let lead = (0..self.ws.cams.len()).find(|&k| !self.ws.cams[k].with.is_empty() && (k == ci || self.ws.cams[k].with.contains(&name)));
        if let Some(l) = lead {
            if let Some(j) = self.cam_job(l, &json!({}))? {
                let mut parts: Vec<(String, String)> = vec![];
                for (si, t) in j.split_program(text) {
                    let n = j.stations[si].cam.name.clone();
                    // a station's stretches (first, cycle, last) together: cutting again what is cut changes nothing
                    match parts.iter_mut().find(|p| p.0 == n) {
                        Some(p) => p.1.push_str(&t),
                        None => parts.push((n, t)),
                    }
                }
                if !parts.is_empty() {
                    return Ok(parts);
                }
            }
        }
        Ok(vec![(name, text.to_string())])
    }

    /// The high-detail run with the moves of the setups a posted program runs read from it (`program`: the
    /// program's text for each setup, by name; see `program_parts`) instead of the toolpaths they make now.
    /// Arcs are cut into lines within `ARC_SAG` of them.
    pub(super) fn cam_detail_from(&mut self, ci: usize, ask: &Ask, program: Option<&[(String, String)]>) -> R<Detail> {
        let t0 = std::time::Instant::now();
        let chain = self.hd_chain(ci)?;
        let mut built: Vec<(crate::cam::Cam, Part, Vec<crate::cam_paths::Toolpath>)> = vec![];
        for &k in &chain {
            let (part, paths, _) = self.cam_build_from(k)?;
            built.push((self.ws.cams[k].clone(), part, paths));
        }
        if let Some(prog) = program {
            let name = &self.ws.cams[ci].name;
            if !prog.iter().any(|p| &p.0 == name) {
                return Err(format!("the program has no moves for {name}"));
            }
            for (c, part, paths) in built.iter_mut() {
                let Some((_, text)) = prog.iter().find(|p| p.0 == c.name) else { continue };
                let o = cam_paths::work_origin(c, part);
                let stock = cam_paths::stock_box(c, part);
                let safe = stock.1.z.max(part.hi.z) + 25.0;
                *paths = crate::cam_verify::parse_fine(text, c, o, safe, ARC_SAG)?;
                if paths.iter().all(|p| p.moves.is_empty()) {
                    return Err(format!("the program has no moves for {}", c.name));
                }
            }
        }
        let t_build = t0.elapsed().as_secs_f64();
        let studio = self.ws.cams[ci].studio;
        let sel = crate::cam_jaws::input_bodies(&self.ws.cams, ci);
        let doc = self.studio_doc(studio);
        let bodies = design_bodies(self.bodies(studio), doc, &sel);
        detail_of(&built, &bodies, ask, t_build)
    }
}

/// How far the lines a posted arc is read as may stray from it, mm: well under the finest grid.
pub const ARC_SAG: f64 = 0.0002;

/// The bodies a setup machines, as the design to compare with: those it picks, or every part not hidden.
pub fn design_bodies<'a>(bodies: &'a [crate::kernel::BodyMesh], doc: Option<&crate::doc::Document>, sel: &[crate::doc::BodyId]) -> Vec<&'a crate::kernel::BodyMesh> {
    bodies
        .iter()
        .filter(|b| {
            let hidden = doc.and_then(|d| d.parts.get(&crate::doc::body_key(b.id))).map(|p| p.hidden).unwrap_or(false);
            if sel.is_empty() { !hidden } else { sel.contains(&b.id) }
        })
        .collect()
}

/// The high-detail run of a chain of built setups (each with its parts set up and toolpaths, first to last),
/// against the design `bodies`. `t_build` is the time the builds took, for the summary.
pub fn detail_of(built: &[(crate::cam::Cam, Part, Vec<crate::cam_paths::Toolpath>)], bodies: &[&crate::kernel::BodyMesh], ask: &Ask, t_build: f64) -> R<Detail> {
    let t0 = std::time::Instant::now();
    if built.is_empty() {
        return Err("no setups to simulate".into());
    }
    let setups: Vec<(&crate::cam::Cam, &Part, &[crate::cam_paths::Toolpath])> = built.iter().map(|(c, p, t)| (c, p, t.as_slice())).collect();
    let job = Job::new(&setups);
    let (c, part, _) = built.last().unwrap();
    let rot = part.rot;
    let o = cam_paths::work_origin(c, part);
    // the box in part coordinates
    let (lo, hi) = match ask.bx {
        Some((a, z)) => {
            let (mut l, mut h) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
            for k in 0..8 {
                let p = DVec3::new([a.x, z.x][k & 1], [a.y, z.y][(k >> 1) & 1], [a.z, z.z][(k >> 2) & 1]) + o;
                let q = part.to_part(p);
                l = l.min(q);
                h = h.max(q);
            }
            (l.max(job.stock.0), h.min(job.stock.1))
        }
        None => job.stock,
    };
    if !(hi.x > lo.x && hi.y > lo.y && hi.z > lo.z) {
        return Err("detail.box is outside the stock".into());
    }
    let cell = ask.cell.unwrap_or_else(|| auto_cell(lo, hi, ask.target));
    // the grid can't have more than ~2.5e9 points in the box
    let e = (hi - lo) / cell;
    if e.x * e.y * e.z > 2.5e9 && ask.cell.is_some() {
        return Err(format!(
            "detail.cell {cell} mm over that box is too fine: give a smaller box or a larger cell (about {} mm)",
            round(((hi - lo).x * (hi - lo).y * (hi - lo).z / 2.5e9).cbrt())
        ));
    }
    // up to the start of an operation of the last setup
    let upto = match ask.upto_op {
        Some(op) => {
            let s = job.setups.last().unwrap();
            let k = s.segs.iter().position(|g| s.path_ops[g.path as usize] == op).ok_or_else(|| format!("detail.upto_operation: no moves of operation {op} in {}", c.name))?;
            s.first + k as u32
        }
        None => job.total(),
    };
    let t1 = std::time::Instant::now();
    let field = Field::new(&job, upto, lo, hi, cell);
    let t_env = t1.elapsed().as_secs_f64();
    let t2 = std::time::Instant::now();
    let mesh = crate::cam_hd_mesh::surface(&field, lo, hi, cell);
    let t_mesh = t2.elapsed().as_secs_f64();
    // the design: the bodies this setup machines
    let t3 = std::time::Instant::now();
    let pref = PartRef::new(bodies);
    let spacing = ask.spacing.unwrap_or((cell * 2.0).max(0.02));
    let faces = crate::cam_hd_dev::faces_in(&field, &pref, spacing, 400_000, (lo, hi));
    let t_dev = t3.elapsed().as_secs_f64();
    let w = |p: DVec3| {
        let q = rot * p - o;
        [round(q.x), round(q.y), round(q.z)]
    };
    let um = |x: f64| (x * 1e4).round() / 10.0;
    // faces too small for a few samples (a faceted model's) don't make the list
    let mut rows: Vec<&crate::cam_hd_dev::FaceDev> = faces.iter().filter(|f| f.samples + f.beyond >= 5 || f.intended < 0.0).collect();
    let worst_gouge = rows.iter().filter(|f| f.samples > 0).min_by(|a, b| a.min.total_cmp(&b.min)).copied();
    let most_left = rows.iter().filter(|f| f.samples > 0).max_by(|a, b| a.max.total_cmp(&b.max)).copied();
    rows.sort_by(|a, b| (b.max - b.min.min(0.0) * 4.0).total_cmp(&(a.max - a.min.min(0.0) * 4.0)));
    let face_json = |f: &crate::cam_hd_dev::FaceDev| {
        let rf = &pref.faces[f.face as usize];
        let n = rot * rf.normal;
        json!({"body": rf.body, "face": rf.index, "kind": rf.surf.key(), "area_mm2": round(rf.area), "center": w(rf.center), "normal": [round(n.x), round(n.y), round(n.z)],
                "samples": f.samples, "intended_cut_um": (f.intended < 0.0).then(|| um(-f.intended)), "min_um": um(f.min), "max_um": um(f.max), "mean_um": um(f.mean), "rms_um": um(f.rms), "beyond_reach": f.beyond,
                "min_at": w(f.min_at), "max_at": w(f.max_at)})
    };
    let gouged = faces.iter().filter(|f| f.samples > 0 && f.min < -0.002).count();
    let ops: Vec<Vec<u64>> = job.setups.iter().map(|s| s.path_ops.clone()).collect();
    let firsts: Vec<(u32, usize)> = job.setups.iter().enumerate().map(|(i, s)| (s.first, i)).collect();
    let segs: Vec<Vec<u32>> = job.setups.iter().map(|s| s.segs.iter().map(|g| g.path).collect()).collect();
    let op_of = move |k: u32| -> Option<u64> {
        if k == NONE || k == CAP {
            return None;
        }
        let si = firsts.iter().rposition(|f| f.0 <= k)?;
        let p = *segs[si].get((k - firsts[si].0) as usize)?;
        ops[si].get(p as usize).copied()
    };
    let op_name = |k: u32| -> Option<String> {
        let si = job.setups.iter().rposition(|s| s.first <= k)?;
        let op = op_of(k)?;
        let cam = &built[si].0;
        Some(format!("{} ({})", cam.op(op).map(|o| o.name.clone()).unwrap_or_default(), cam.name))
    };
    // every operation of the chain once, as "name (setup)", and each toolpath's place in that list
    let mut labels: Vec<String> = vec![];
    let mut path_label: Vec<Vec<usize>> = vec![];
    for (si, s) in job.setups.iter().enumerate() {
        let cam = &built[si].0;
        let mut row = vec![];
        for &op in &s.path_ops {
            let l = format!("{} ({})", cam.op(op).map(|o| o.name.clone()).unwrap_or_default(), cam.name);
            let k = labels.iter().position(|x| *x == l).unwrap_or_else(|| {
                labels.push(l);
                labels.len() - 1
            });
            row.push(k);
        }
        path_label.push(row);
    }
    let firsts2: Vec<u32> = job.setups.iter().map(|s| s.first).collect();
    let segs2: Vec<Vec<u32>> = job.setups.iter().map(|s| s.segs.iter().map(|g| g.path).collect()).collect();
    let label_of = move |k: u32| -> Option<usize> {
        if k == NONE || k == CAP {
            return None;
        }
        let si = firsts2.iter().rposition(|f| *f <= k)?;
        let p = *segs2[si].get((k - firsts2[si]) as usize)?;
        path_label[si].get(p as usize).copied()
    };
    let overall = {
        let o = crate::cam_hd_dev::Overall::of(&faces);
        let pct = |n: usize| (n as f64 / o.samples.max(1) as f64 * 1000.0).round() / 10.0;
        json!({"samples": o.samples, "cut_in_pct": pct(o.cut_in), "within_10um_pct": pct(o.within_10), "within_50um_pct": pct(o.within_50), "over_50um_pct": pct(o.over_50), "over_5mm_pct": pct(o.beyond), "intended_cut_pct": pct(o.intended)})
    };
    let summary = json!({
        "setups": built.iter().map(|b| b.0.name.clone()).collect::<Vec<_>>(),
        "moves": upto, "cell_mm": round(cell), "box": {"min": w(lo), "max": w(hi)},
        "triangles": mesh.triangles(), "vertices": mesh.pos.len(),
        "largest_gouge": worst_gouge.filter(|f| f.min < 0.0).map(|f| json!({"um": um(-f.min), "at": w(f.min_at), "operation": op_name(f.min_by), "face": face_json(f)})),
        "most_stock_left": most_left.map(|f| json!({"um": um(f.max), "at": w(f.max_at), "face": face_json(f)})),
        "faces_cut_into": gouged,
        "overall": overall,
        "faces": rows.iter().take(40).map(|f| face_json(f)).collect::<Vec<_>>(),
        "faces_measured": rows.len(),
        "time_s": {"build": round(t_build), "envelope": round(t_env), "surface": round(t_mesh), "compare": round(t_dev), "total": round(t_build + t0.elapsed().as_secs_f64())},
        "note": "deviation from the design along each face's normal: + stock left on, - cut into the part, in micrometres; cuts by chamfer, deburr, trace, vcarve, tap and thread operations are intended_cut_um, not gouges; faces listed worst first (40 at most); beyond_reach counts samples with more than 5 mm on them (not machined there); positions in this setup's work coordinates",
    });
    drop(field);
    Ok(Detail { mesh, dev: vec![], part: pref, rot, summary, op_of: Box::new(op_of), origin: o, labels, label_of: Box::new(label_of), job, lo, hi, cell, upto })
}

impl Detail {
    /// Work out each vertex's deviation from the design (for colouring).
    pub fn deviations(&mut self) {
        if self.dev.len() == self.mesh.pos.len() {
            return;
        }
        self.dev = crate::cam_hd_dev::vertices(&self.part, &self.mesh.pos, crate::cam_hd_dev::REACH);
        // the box's own faces are sections, not surfaces the tools left
        for (d, b) in self.dev.iter_mut().zip(&self.mesh.by) {
            if *b == CAP {
                *d = f32::NAN;
            }
        }
    }
}

/// A PNG of the high-detail surface: coloured by deviation (`colour` "deviation", blue left on to red cut in,
/// `range` mm either way) or by the operation that cut it.
pub fn picture(d: &mut Detail, view: &str, colour: &str, range: f64, w: u32, h: u32) -> R<Vec<u8>> {
    if colour != "operation" {
        d.deviations();
    }
    let d = &*d;
    // one mesh per colour band, turned as on the machine (the setup's rotation), so `view` is as the machine sees it
    let bands = 21usize;
    let mut meshes: Vec<crate::kernel::BodyMesh> = vec![];
    let mut colours: Vec<[u8; 3]> = vec![];
    let mut slot: std::collections::HashMap<u32, usize> = Default::default();
    let by_dev = colour != "operation";
    let class = |v: usize| -> u32 {
        if by_dev {
            if d.mesh.by[v] == CAP {
                return bands as u32 + 1;
            }
            let x = d.dev[v];
            if x.is_nan() {
                return bands as u32;
            }
            (((x as f64 / range).clamp(-1.0, 1.0) + 1.0) * 0.5 * (bands - 1) as f64).round() as u32
        } else {
            match (d.op_of)(d.mesh.by[v]) {
                Some(op) => 1000 + op as u32,
                None => {
                    if d.mesh.by[v] == CAP {
                        999
                    } else {
                        998
                    }
                }
            }
        }
    };
    let rgb = |c: u32| -> [u8; 3] {
        if by_dev {
            if c as usize == bands + 1 {
                return [0x6a, 0x70, 0x78];
            }
            if c as usize >= bands {
                return [0xb8, 0xb0, 0xa0];
            }
            dev_rgb((c as f64 / (bands - 1) as f64) * 2.0 - 1.0)
        } else {
            match c {
                999 => [0x6a, 0x70, 0x78],
                998 => [0xd6, 0xcc, 0xb6],
                op => crate::cam_sim::PATH_COLOURS[(op - 1000) as usize % crate::cam_sim::PATH_COLOURS.len()],
            }
        }
    };
    let m = &d.mesh;
    for t in m.idx.chunks(3) {
        let c = class(t[0] as usize);
        let k = *slot.entry(c).or_insert_with(|| {
            meshes.push(crate::kernel::BodyMesh::default());
            colours.push(rgb(c));
            meshes.len() - 1
        });
        let mm = &mut meshes[k];
        for &v in t {
            let p = d.rot * DVec3::from(m.pos[v as usize].map(|x| x as f64));
            let n = d.rot * DVec3::from(m.nrm[v as usize].map(|x| x as f64));
            let i = mm.positions.len() as u32 / 3;
            mm.positions.extend([p.x as f32, p.y as f32, p.z as f32]);
            mm.normals.extend([n.x as f32, n.y as f32, n.z as f32]);
            mm.indices.push(i);
        }
        mm.tri_face.push(0);
    }
    for mm in meshes.iter_mut() {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in mm.positions.chunks(3) {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k] as f64);
                hi[k] = hi[k].max(p[k] as f64);
            }
        }
        mm.bbox = [lo, hi];
    }
    let items: Vec<(&crate::kernel::BodyMesh, crate::assembly::Pose, [u8; 3])> = meshes.iter().zip(&colours).map(|(m, c)| (m, crate::assembly::Pose::default(), *c)).collect();
    super::super::raster_scene(&items, &[], view, None, w, h)
}

/// Blue (stock left on, +1) through white (on size) to red (cut in, −1).
pub fn dev_rgb(x: f64) -> [u8; 3] {
    let x = x.clamp(-1.0, 1.0);
    let mix = |a: [f64; 3], b: [f64; 3], t: f64| [0, 1, 2].map(|k| (a[k] + (b[k] - a[k]) * t).round() as u8);
    let (white, blue, red) = ([235.0, 235.0, 230.0], [40.0, 110.0, 230.0], [225.0, 40.0, 40.0]);
    if x >= 0.0 { mix(white, blue, x) } else { mix(white, red, -x) }
}

/// The high-detail result as a web page (`export_cam_simulation` `detail`): one self-contained .html with
/// the surface shaded for reading the finish, coloured by deviation or by operation, tap to read a spot,
/// and the summary with the worst faces to go to. Positions are in the setup's work coordinates.
pub fn page(d: &mut Detail, title: &str, colour: &str, range: f64) -> R<String> {
    use std::io::Write;
    d.deviations();
    let m = &d.mesh;
    let mut blob: Vec<u8> = vec![];
    let mut put = |bytes: Vec<u8>, n: usize| -> Value {
        while blob.len() % 4 != 0 {
            blob.push(0);
        }
        let o = blob.len();
        blob.extend(bytes);
        json!([o, n])
    };
    let mut pos = Vec::with_capacity(m.pos.len() * 12);
    let mut nrm = Vec::with_capacity(m.pos.len() * 3);
    for (p, n) in m.pos.iter().zip(&m.nrm) {
        let w = d.rot * DVec3::from(p.map(|x| x as f64)) - d.origin;
        let n = (d.rot * DVec3::from(n.map(|x| x as f64))).normalize_or_zero();
        pos.extend([w.x as f32, w.y as f32, w.z as f32].iter().flat_map(|x| x.to_le_bytes()));
        nrm.extend([n.x, n.y, n.z].map(|x| (x * 127.0).round().clamp(-127.0, 127.0) as i8 as u8));
    }
    let lab: Vec<u8> =
        m.by.iter().map(|&b| if b == CAP { 65534u16 } else { (d.label_of)(b).map(|k| k.min(65533) as u16).unwrap_or(65535) }).flat_map(|x| x.to_le_bytes()).collect();
    let dev: Vec<u8> = d.dev.iter().flat_map(|x| x.to_le_bytes()).collect();
    // each triangle wound to face the way its vertices' normals do (the browser lights a triangle's front side)
    let mut tri = m.idx.clone();
    let mut flipped = 0usize;
    for t in tri.chunks_mut(3) {
        let v = |i: u32| DVec3::from(m.pos[i as usize].map(|x| x as f64));
        let g = (v(t[1]) - v(t[0])).cross(v(t[2]) - v(t[0]));
        let n: DVec3 = t.iter().map(|&i| DVec3::from(m.nrm[i as usize].map(|x| x as f64))).sum();
        if g.dot(n) < 0.0 {
            t.swap(1, 2);
            flipped += 1;
        }
    }
    if std::env::var_os("CAD_TIME").is_some() {
        eprintln!("hd page: {flipped} of {} triangles turned to face their normals", tri.len() / 3);
    }
    let idx: Vec<u8> = tri.iter().flat_map(|x| x.to_le_bytes()).collect();
    let n = m.pos.len();
    let spec_pos = put(pos, 3 * n);
    let spec_nrm = put(nrm, 3 * n);
    let spec_dev = put(dev, n);
    let spec_lab = put(lab, n);
    let spec_idx = put(idx, m.idx.len());
    let play = playback(d, &mut put)?;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&blob).map_err(|e| e.to_string())?;
    let packed = gz.finish().map_err(|e| e.to_string())?;
    let s = &d.summary;
    let note = format!(
        "{} · {} triangles at a {} mm grid · {} · positions in work coordinates",
        title,
        s["triangles"],
        s["cell_mm"],
        s["setups"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" → ")).unwrap_or_default()
    );
    let spec = json!({
        "pos": spec_pos, "nrm": spec_nrm, "dev": spec_dev, "lab": spec_lab, "idx": spec_idx,
        "labels": d.labels, "colours": crate::cam_sim::PATH_COLOURS, "range": range, "colour": colour,
        "cell": s["cell_mm"], "summary": s, "note": note, "play": play,
    });
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&packed);
    let data = format!("window.HD = {}; window.BLOB64 = \"{b64}\";", serde_json::to_string(&spec).map_err(|e| e.to_string())?.replace("</", "<\\/"));
    let esc = title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    Ok(include_str!("cam_hd_web.html").replacen("__TITLE__", &esc, 1).replacen("/*__DATA__*/", &data, 1))
}

/// Long side of the starting-stock height map in the page: at least this, finer (up to `H0_MAX`) where the
/// simulation's grid is.
const H0_RES: usize = 1024;
const H0_MAX: usize = 2048;

/// The playback of the whole job for the page: every setup's moves in order, each setup in its own frame (as the
/// spindle sees it, relative to its box's centre) with their cutters, operations and times, and the height map of
/// the stock it starts from (the stock box for the first, what the setups before leave for the others, worked out
/// by the simulation). The page sweeps the moves on the GPU, with the same envelope as `Cutter::envelope`, into a
/// fine height map as it plays, and goes on to the next setup's map when one ends.
fn playback(d: &Detail, put: &mut dyn FnMut(Vec<u8>, usize) -> Value) -> R<Value> {
    use crate::cam_hd::Shape;
    let job = &d.job;
    let last = job.setups.last().ok_or("no setups")?;
    // every setup is shown where the last one's box is, in its work coordinates
    let (_, _, c_last) = setup_box(d, last.rot);
    let names = d.summary["setups"].as_array().cloned().unwrap_or_default();
    let mut setups = vec![];
    let mut total = 0usize;
    for (si, s) in job.setups.iter().enumerate() {
        let n = (d.upto.saturating_sub(s.first) as usize).min(s.segs.len());
        if n == 0 && si > 0 {
            break;
        }
        total += n;
        setups.push(playback_setup(d, s, n, names.get(si).cloned().unwrap_or(json!("")), put)?);
    }
    let cutters: Vec<Value> = job
        .cutters
        .iter()
        .map(|t| match t.shape {
            Shape::Bull { cr } => json!([t.r, 0, cr, 0]),
            Shape::Cone { tip, tanb } => json!([t.r, 1, tip, tanb]),
            Shape::Taper { tr, half } => json!([t.r, 2, tr, half]),
        })
        .collect();
    Ok(json!({
        "setups": setups, "n": total, "cutters": cutters,
        // work coordinates = positions relative to a setup's box centre + work
        "work": [c_last.x - d.origin.x, c_last.y - d.origin.y, c_last.z - d.origin.z],
    }))
}

/// The box in a setup's frame (`rot`: part → setup): its corners and centre.
fn setup_box(d: &Detail, rot: glam::DMat3) -> (DVec3, DVec3, DVec3) {
    let (mut blo, mut bhi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for k in 0..8 {
        let p = rot * DVec3::new([d.lo.x, d.hi.x][k & 1], [d.lo.y, d.hi.y][(k >> 1) & 1], [d.lo.z, d.hi.z][(k >> 2) & 1]);
        blo = blo.min(p);
        bhi = bhi.max(p);
    }
    (blo, bhi, (blo + bhi) / 2.0)
}

/// One setup's playback: its first `n` moves and the stock it starts from.
fn playback_setup(d: &Detail, s: &crate::cam_hd::Setup, n: usize, name: Value, put: &mut dyn FnMut(Vec<u8>, usize) -> Value) -> R<Value> {
    let job = &d.job;
    let rot = s.rot;
    // the box in the setup's frame
    let (blo, bhi, c) = setup_box(d, rot);
    let ext = bhi - blo;
    let res = ((ext.x.max(ext.y) / d.cell.max(1e-6)).ceil() as usize).clamp(H0_RES, H0_MAX);
    let step = ext.x.max(ext.y) / res as f64;
    let nx = ((ext.x / step).ceil() as usize).clamp(1, res);
    let ny = ((ext.y / step).ceil() as usize).clamp(1, res);
    // the top of the stock the setup starts from, as the spindle sees it
    let mut top = vec![f32::NAN; nx * ny];
    let mut raster = |t: [DVec3; 3]| {
        let (x0, x1) = (t[0].x.min(t[1].x).min(t[2].x), t[0].x.max(t[1].x).max(t[2].x));
        let (y0, y1) = (t[0].y.min(t[1].y).min(t[2].y), t[0].y.max(t[1].y).max(t[2].y));
        let i0 = (((x0 - blo.x) / step - 0.5).ceil().max(0.0)) as usize;
        let i1 = (((x1 - blo.x) / step - 0.5).floor().min(nx as f64 - 1.0)) as i64;
        let j0 = (((y0 - blo.y) / step - 0.5).ceil().max(0.0)) as usize;
        let j1 = (((y1 - blo.y) / step - 0.5).floor().min(ny as f64 - 1.0)) as i64;
        let (a, b, cc) = (t[0], t[1], t[2]);
        let den = (b.y - cc.y) * (a.x - cc.x) + (cc.x - b.x) * (a.y - cc.y);
        if den.abs() < 1e-18 {
            return;
        }
        for j in j0 as i64..=j1 {
            for i in i0 as i64..=i1 {
                let (x, y) = (blo.x + (i as f64 + 0.5) * step, blo.y + (j as f64 + 0.5) * step);
                let l0 = ((b.y - cc.y) * (x - cc.x) + (cc.x - b.x) * (y - cc.y)) / den;
                let l1 = ((cc.y - a.y) * (x - cc.x) + (a.x - cc.x) * (y - cc.y)) / den;
                let l2 = 1.0 - l0 - l1;
                if l0 < -1e-9 || l1 < -1e-9 || l2 < -1e-9 {
                    continue;
                }
                let z = (l0 * a.z + l1 * b.z + l2 * cc.z) as f32;
                let o = &mut top[j as usize * nx + i as usize];
                if !(o.is_finite() && *o >= z) {
                    *o = z;
                }
            }
        }
    };
    if s.first == 0 {
        // the stock box
        let (a, z) = job.stock;
        let v = |k: usize| rot * DVec3::new([a.x, z.x][k & 1], [a.y, z.y][(k >> 1) & 1], [a.z, z.z][(k >> 2) & 1]);
        for f in [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]] {
            raster([v(f[0]), v(f[1]), v(f[2])]);
            raster([v(f[0]), v(f[2]), v(f[3])]);
        }
    } else {
        // what the setups before leave, at a spacing of the map's
        let field = Field::new(job, s.first, d.lo, d.hi, step.max(d.cell));
        let mesh = crate::cam_hd_mesh::surface(&field, d.lo, d.hi, step.max(d.cell));
        let p = |i: u32| rot * DVec3::from(mesh.pos[i as usize].map(|x| x as f64));
        for t in mesh.idx.chunks(3) {
            raster([p(t[0]), p(t[1]), p(t[2])]);
        }
    }
    let zr = (bhi.z - blo.z).max(1e-6);
    let h0: Vec<u8> = top
        .iter()
        .map(|z| if z.is_finite() { ((((*z as f64).min(bhi.z) - blo.z) / zr).clamp(0.0, 1.0) * 65534.0).round() as u16 } else { 65535 })
        .flat_map(|x| x.to_le_bytes())
        .collect();
    // the moves
    let rel = |p: DVec3| [(p.x - c.x) as f32, (p.y - c.y) as f32, (p.z - c.z) as f32];
    let mut a = Vec::with_capacity(n * 12);
    let mut b = Vec::with_capacity(n * 12);
    let mut cut = Vec::with_capacity(n * 2);
    let mut lab = Vec::with_capacity(n * 2);
    let mut secs = Vec::with_capacity(n * 4);
    for (k, g) in s.segs[..n].iter().enumerate() {
        a.extend(rel(g.a).iter().flat_map(|x| x.to_le_bytes()));
        b.extend(rel(g.b).iter().flat_map(|x| x.to_le_bytes()));
        cut.extend((g.cutter as u16).to_le_bytes());
        lab.extend(((d.label_of)(s.first + k as u32).map(|l| l.min(65534)).unwrap_or(65535) as u16).to_le_bytes());
        secs.extend(s.secs.get(k).copied().unwrap_or(0.0).to_le_bytes());
    }
    Ok(json!({
        "setup": name, "earlier": s.first > 0, "n": n,
        "lo": [blo.x - c.x, blo.y - c.y, blo.z - c.z], "hi": [bhi.x - c.x, bhi.y - c.y, bhi.z - c.z],
        "h0": {"nx": nx, "ny": ny, "data": put(h0, nx * ny)},
        "a": put(a, 3 * n), "b": put(b, 3 * n), "cut": put(cut, n), "lab": put(lab, n), "secs": put(secs, n),
    }))
}
