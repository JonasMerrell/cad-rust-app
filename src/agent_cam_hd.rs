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
        Ok(Ask { bx, cell, upto_op: v.get("upto_operation").and_then(|x| x.as_u64()), spacing: v.get("spacing").and_then(|x| x.as_f64()) })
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
    pub op_of: Box<dyn Fn(u32) -> Option<u64>>,
}

impl Session {
    /// The setups that make the part as `ci` leaves it, first to last.
    fn hd_chain(&mut self, ci: usize) -> R<Vec<usize>> {
        let mut chain = cam_paths::setup_chain(&self.ws.cams, ci)?;
        chain.push(ci);
        Ok(chain)
    }

    pub(super) fn cam_detail(&mut self, ci: usize, ask: &Ask) -> R<Detail> {
        let t0 = std::time::Instant::now();
        let chain = self.hd_chain(ci)?;
        let mut built: Vec<(crate::cam::Cam, Part, Vec<crate::cam_paths::Toolpath>)> = vec![];
        for &k in &chain {
            let (part, paths, _) = self.cam_build_from(k)?;
            built.push((self.ws.cams[k].clone(), part, paths));
        }
        let t_build = t0.elapsed().as_secs_f64();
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
        let cell = ask.cell.unwrap_or_else(|| auto_cell(lo, hi, 3e6));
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
        let studio = c.studio;
        let sel = crate::cam_jaws::input_bodies(&self.ws.cams, ci);
        let doc = self.studio_doc(studio);
        let hidden: Vec<bool> = self.bodies(studio).iter().map(|b| doc.and_then(|d| d.parts.get(&crate::doc::body_key(b.id))).map(|p| p.hidden).unwrap_or(false)).collect();
        let bodies: Vec<&crate::kernel::BodyMesh> =
            self.bodies(studio).iter().zip(&hidden).filter(|(b, h)| if sel.is_empty() { !**h } else { sel.contains(&b.id) }).map(|(b, _)| b).collect();
        let pref = PartRef::new(&bodies);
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
            let cam = &self.ws.cams[chain[si]];
            Some(format!("{} ({})", cam.op(op).map(|o| o.name.clone()).unwrap_or_default(), cam.name))
        };
        let overall = {
            let o = crate::cam_hd_dev::Overall::of(&faces);
            let pct = |n: usize| (n as f64 / o.samples.max(1) as f64 * 1000.0).round() / 10.0;
            json!({"samples": o.samples, "cut_in_pct": pct(o.cut_in), "within_10um_pct": pct(o.within_10), "within_50um_pct": pct(o.within_50), "over_50um_pct": pct(o.over_50), "over_5mm_pct": pct(o.beyond), "intended_cut_pct": pct(o.intended)})
        };
        let summary = json!({
            "setups": chain.iter().map(|&k| self.ws.cams[k].name.clone()).collect::<Vec<_>>(),
            "moves": upto, "cell_mm": round(cell), "box": {"min": w(lo), "max": w(hi)},
            "triangles": mesh.triangles(), "vertices": mesh.pos.len(),
            "largest_gouge": worst_gouge.filter(|f| f.min < 0.0).map(|f| json!({"um": um(-f.min), "at": w(f.min_at), "operation": op_name(f.min_by), "face": face_json(f)})),
            "most_stock_left": most_left.map(|f| json!({"um": um(f.max), "at": w(f.max_at), "face": face_json(f)})),
            "faces_cut_into": gouged,
            "overall": overall,
            "faces": rows.iter().take(40).map(|f| face_json(f)).collect::<Vec<_>>(),
            "faces_measured": rows.len(),
            "time_s": {"build": round(t_build), "envelope": round(t_env), "surface": round(t_mesh), "compare": round(t_dev), "total": round(t0.elapsed().as_secs_f64())},
            "note": "deviation from the design along each face's normal: + stock left on, - cut into the part, in micrometres; cuts by chamfer, deburr, trace, vcarve, tap and thread operations are intended_cut_um, not gouges; faces listed worst first (40 at most); beyond_reach counts samples with more than 5 mm on them (not machined there); positions in this setup's work coordinates",
        });
        Ok(Detail { mesh, dev: vec![], part: pref, rot, summary, op_of: Box::new(op_of) })
    }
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
