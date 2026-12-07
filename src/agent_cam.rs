//! Agent tools for Manufacture (CAM) tabs: setups, tools, operations, simulation and G-code.

use glam::{DVec2, DVec3};
use serde_json::{Map, Value, json};

use super::{R, Session, round};
use crate::cam::{self, Cam, OpKind, Operation, Tool, ToolKind};
use crate::cam_paths::{self, Move, Part, Toolpath};
use crate::cam_sim::Sim;
use crate::cam_stock::StockMap;
use crate::drawing_ui::DocCtx;

#[path = "agent_cam_hd.rs"]
pub(crate) mod hd;

/// Overlay JSON fields onto a serde value of `T`.
fn overlay<T: serde::Serialize + serde::de::DeserializeOwned>(base: &T, fields: &Map<String, Value>, skip: &[&str]) -> R<T> {
    let mut v = serde_json::to_value(base).map_err(|e| e.to_string())?;
    for (k, x) in fields {
        if skip.contains(&k.as_str()) {
            continue;
        }
        v[k] = x.clone();
    }
    serde_json::from_value(v).map_err(|e| format!("bad value: {e}"))
}

/// `axis` [x, y, z]: the part direction to point at the spindle (3+2), as orient top plus a tilt.
fn apply_axis(c: &mut Cam, a: &Value) -> R<()> {
    let Some(v) = a.get("axis") else { return Ok(()) };
    let v: [f64; 3] = serde_json::from_value(v.clone()).map_err(|_| "axis: [x, y, z]")?;
    if v.iter().map(|x| x * x).sum::<f64>() < 1e-12 {
        return Err("axis: [x, y, z], not zero".into());
    }
    c.orient = "top".into();
    c.tilt = cam::tilt_for_axis(v);
    Ok(())
}

fn tool_json(t: &Tool) -> Value {
    let mut v = json!({"id": t.id, "number": t.number, "name": t.name, "kind": t.kind.key(), "diameter": t.diameter, "description": t.describe(), "rpm": t.rpm, "feed": t.feed, "plunge_feed": t.plunge_feed, "stepdown": t.stepdown, "stepover": t.stepover, "flute_length": t.flute_length, "stickout": t.stickout, "coolant": t.coolant, "holder": if t.holder.len() >= 2 { json!(if t.holder_name.is_empty() { "custom" } else { t.holder_name.as_str() }) } else { json!(format!("Ø{} cylinder", crate::cam::fmt_mm(t.holder_diameter))) }});
    if t.kind.is_undercut() {
        v["neck_diameter"] = json!(2.0 * t.neck_radius());
        v["head_height"] = json!(t.head_height());
        if t.neck_length > 0.0 {
            v["neck_length"] = json!(t.neck_length);
        }
        if t.kind == ToolKind::Dovetail {
            v["angle"] = json!(t.dovetail_angle());
        }
    }
    if t.kind == ToolKind::Tap {
        v["tapping_head"] = json!(t.tapping_head);
        if t.tapping_head {
            v["reverse_ratio"] = json!(t.reverse_ratio);
        }
    }
    v
}

/// `machine`: a preset name, or an object of fields (name, travel [x,y,z], max_feed, rapid_z, tool_changer).
fn set_machine_arg(c: &mut Cam, a: &Value) -> R<()> {
    match a.get("machine") {
        None => Ok(()),
        Some(Value::String(n)) => {
            if cam::set_machine(c, n) {
                Ok(())
            } else {
                Err(format!("unknown machine '{n}'; presets: {}", cam::MACHINES.iter().map(|m| m.0).collect::<Vec<_>>().join(", ")))
            }
        }
        Some(Value::Object(m)) => {
            c.machine = overlay(&c.machine, m, &[])?;
            Ok(())
        }
        Some(_) => Err("machine: a preset name or an object".into()),
    }
}

/// `save_machine: true`: keep the setup's machine settings as the user's machine, for new setups.
fn save_machine_arg(c: &Cam, a: &Value) -> R<Option<String>> {
    if a.get("save_machine").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(None);
    }
    cam::save_machine(&cam::MachineSettings::of(c)).map(|p| Some(p.display().to_string())).map_err(|e| format!("could not save the machine: {e}"))
}

/// `holder`: a preset name, or an outline [[diameter, height], …] from the holder's bottom face up.
fn set_holder_arg(t: &mut Tool, a: &Value) -> R<()> {
    match a.get("holder") {
        None => Ok(()),
        Some(Value::String(n)) => {
            if cam::set_holder(t, n) {
                Ok(())
            } else {
                Err(format!("unknown holder '{n}'; presets: {}", cam::holder_presets().iter().map(|h| h.0).collect::<Vec<_>>().join(", ")))
            }
        }
        Some(v) => {
            t.holder = serde_json::from_value(v.clone()).map_err(|_| "holder: a preset name or [[diameter, height], …]")?;
            t.holder_name.clear();
            Ok(())
        }
    }
}

impl Session {
    fn cam_idx(&self, a: &Value) -> R<usize> {
        let i = a.get("cam").and_then(|v| v.as_u64()).ok_or("give cam (the Manufacture tab's index from create_cam)")? as usize;
        if i >= self.ws.cams.len() {
            return Err(format!("no Manufacture tab {i}"));
        }
        Ok(i)
    }

    /// Size the setup's stock to the smallest standard plate or bar its part fits in (stock {standard_size: true}).
    fn cam_standard_stock(&mut self, ci: usize) -> R<()> {
        self.sync();
        let c = self.ws.cams[ci].clone();
        self.ensure_built(c.studio)?;
        let input = crate::cam_ui::part_input(self.bodies(c.studio), self.studio_doc(c.studio), &crate::cam_jaws::input_bodies(&self.ws.cams, ci));
        let input = crate::cam_jaws::input_for(&self.ws.cams, ci, input)?;
        if input.tris.is_empty() {
            return Err(format!("Part Studio {} has no parts to machine", c.studio));
        }
        let part = Part::from_input(&input, &c);
        let doc = self.studio_doc(c.studio);
        let solids: Vec<crate::doc::BodyId> = self.bodies(c.studio).iter().filter(|b| !b.surface).map(|b| b.id).collect();
        let one = match &c.bodies[..] {
            [b] => Some(*b),
            [] if solids.len() == 1 => Some(solids[0]),
            _ => None,
        };
        let pref = one.and_then(|b| doc?.parts.get(&crate::doc::body_key(b))?.stock.clone()).unwrap_or_default();
        let imperial = crate::stock_parts::imperial_for(&pref, doc.map(|d| d.units).unwrap_or_default());
        let e = part.hi - part.lo;
        let (size, below) = crate::stock_size::for_setup([e.x, e.y, e.z], &pref, imperial);
        let st = &mut self.ws.cams[ci].stock;
        st.size = Some(size);
        st.bottom = below;
        Ok(())
    }

    /// Hold setup `ci`'s work in its vise station (`vise`): jaws and shims as fixtures, on_table, clearance and
    /// the rcnc vise side. Nothing without a vise. Gives what it worked out.
    fn cam_vise(&mut self, ci: usize) -> R<Option<Value>> {
        let Some(v) = self.ws.cams[ci].vise.clone() else { return Ok(None) };
        self.sync();
        let c = self.ws.cams[ci].clone();
        if c.machine.model.is_empty() {
            return Err(format!("vise: setup {} has no machine model (machine.model) to take the vise station {:?} from", c.name, v.station));
        }
        // built, for the part and for the stock an earlier setup leaves (its box is set by the build)
        let (part, _) = self.cam_build(ci)?;
        let m = crate::cam_machine::load(&c.machine.model)?;
        let mut c2 = self.ws.cams[ci].clone();
        let a = crate::cam_vise::apply(&mut c2, &part, &m.model)?;
        self.ws.cams[ci] = c2;
        Ok(Some(json!({
            "station": v.station, "width": round(a.width), "ledge_z": round(a.ledge), "jaw_top_z": round(a.jaw_top),
            "lowest_beside_jaws_z": round(a.lowest_beside), "held": round(a.held), "on_table": self.ws.cams[ci].on_table.map(round),
            "fixtures": self.ws.cams[ci].vise.as_ref().map(|v| v.made.clone()).unwrap_or_default(), "notes": a.notes,
        })))
    }

    /// The standard two-station part job (`cam_part_job`): plan it, then make it with the ordinary tool calls.
    fn plan_part_job(&mut self, a: &Value) -> R<Value> {
        self.sync();
        let studio = a.get("studio").and_then(|v| v.as_u64()).ok_or("plan_part_job: give studio (the Part Studio of the part)")? as usize;
        if studio >= self.ws.studios.len() {
            return Err(format!("no Part Studio {studio}"));
        }
        // the machine both setups get, as create_cam would make it
        let mut tmp = cam::new_setup("plan".into(), studio, &self.ws.cams, cam::load_machine());
        set_machine_arg(&mut tmp, a)?;
        if let Some(b) = a.get("bodies") {
            tmp.bodies = serde_json::from_value(b.clone()).map_err(|_| "bodies: [[feature, index], …]")?;
        }
        tmp.orient = a.get("op1").and_then(|o| o.get("orient")).and_then(|v| v.as_str()).unwrap_or("bottom").to_string();
        let (limits, _) = tmp.machine.cut_limits();
        if tmp.machine.model.is_empty() {
            return Err("plan_part_job: the machine needs a model with vise stations (machine.model, cam_machine vise)".into());
        }
        let model = crate::cam_machine::load(&tmp.machine.model)?;
        let station = |k: &str, d: &str| -> R<f64> {
            let n = a.get(k).and_then(|o| o.get("station")).and_then(|v| v.as_str()).unwrap_or(d);
            let s = model.model.vise.iter().find(|s| s.name.eq_ignore_ascii_case(n)).ok_or_else(|| format!("plan_part_job: machine {} has no vise station {n}", model.model.name))?;
            Ok(s.grip + s.clearance)
        };
        let jaw_limit = [station("op1", "left")?, station("op2", "right")?];
        // the part's thickness as op 1 sees it
        self.ensure_built(studio)?;
        self.ws.cams.push(tmp.clone());
        let ci = self.ws.cams.len() - 1;
        let input = crate::cam_ui::part_input(self.bodies(studio), self.studio_doc(studio), &crate::cam_jaws::input_bodies(&self.ws.cams, ci));
        self.ws.cams.pop();
        if input.tris.is_empty() {
            return Err(format!("Part Studio {studio} has no parts to machine"));
        }
        let part = Part::from_input(&input, &tmp);
        let facts = crate::cam_part_job::Facts {
            cams: self.ws.cams.len(),
            part_t: part.hi.z - part.lo.z,
            jaw_limit,
            caution: Box::new(move |rpm| limits.available(rpm) * limits.caution),
            machine: a.get("machine").cloned().unwrap_or(Value::Null),
        };
        let plan = crate::cam_part_job::plan(a, &facts)?;
        for (i, s) in plan.steps.iter().enumerate() {
            let tool = s["tool"].as_str().unwrap_or("");
            self.cam_call(tool, &s["args"]).map_err(|e| format!("plan_part_job: step {i} ({tool} {}): {e}", s["args"]["name"].as_str().unwrap_or("")))?;
        }
        let mut v = json!({"plan": plan.summary, "warnings": plan.warnings, "steps": plan.steps});
        // built once, now that every operation is in (unless asked not to)
        if a.get("build").and_then(|b| b.as_bool()).unwrap_or(true) {
            let mut infos = vec![];
            for k in [facts.cams, facts.cams + 1] {
                let info = self.cam_info(k)?;
                infos.push(json!({"cam": k, "name": info["name"], "cycle_time_s": info["cycle_time_s"], "warnings": info["warnings"], "errors": info["errors"],
                    "operations": info["operations"].as_array().map(|o| o.iter().map(|x| json!({"id": x["id"], "name": x["name"], "time_s": x["time_s"], "warnings": x["warnings"]})).collect::<Vec<_>>())}));
            }
            v["setups"] = json!(infos);
        }
        Ok(v)
    }

    /// The setup's parts and toolpaths.
    fn cam_build(&mut self, ci: usize) -> R<(Part, Vec<Toolpath>)> {
        self.cam_build_from(ci).map(|(p, t, _)| (p, t))
    }

    /// The setup's parts, toolpaths and the stock the setups before it leave.
    /// The job setup `ci` leads (its `with` setups, or `stations` in the call: names of the job's setups to
    /// keep, e.g. op 1 alone for the first cycle), built; None for a setup on its own.
    fn cam_job(&mut self, ci: usize, a: &Value) -> R<Option<crate::cam_job::Job>> {
        let lead = self.ws.cams[ci].clone();
        let keep: Option<Vec<String>> = a.get("stations").map(|v| serde_json::from_value(v.clone()).map_err(|_| "stations: names of the job's setups".to_string())).transpose()?;
        if lead.with.is_empty() && keep.is_none() {
            return Ok(None);
        }
        let mut idx = vec![ci];
        for n in &lead.with {
            // with stations given, only those have to exist yet (op 1 posted before op 2's setup is made)
            if keep.as_ref().is_some_and(|k| !k.contains(n)) {
                continue;
            }
            let i = self.ws.cams.iter().position(|c| &c.name == n).ok_or_else(|| format!("with: no setup called {n}"))?;
            if !idx.contains(&i) {
                idx.push(i);
            }
        }
        let mut stations = vec![];
        for &i in &idx {
            let (part, paths, left) = self.cam_build_from(i)?;
            stations.push(crate::cam_job::JobStation::new(self.ws.cams[i].clone(), part, paths, left));
        }
        let mut job = crate::cam_job::Job::new(stations);
        if let Some(k) = keep {
            let mut keep_idx = vec![];
            for n in &k {
                keep_idx.push(job.stations.iter().position(|s| &s.cam.name == n).ok_or_else(|| format!("stations: {n} isn't in {}'s job", lead.name))?);
            }
            job.only(&keep_idx);
        }
        Ok(Some(job))
    }

    fn cam_build_from(&mut self, ci: usize) -> R<(Part, Vec<Toolpath>, Option<StockMap>)> {
        self.sync();
        let c = self.ws.cams[ci].clone();
        self.ensure_built(c.studio)?;
        let input = crate::cam_ui::part_input(self.bodies(c.studio), self.studio_doc(c.studio), &crate::cam_jaws::input_bodies(&self.ws.cams, ci));
        let input = crate::cam_jaws::input_for(&self.ws.cams, ci, input)?;
        if input.tris.is_empty() {
            return Err(format!("Part Studio {} has no parts to machine", c.studio));
        }
        // each setup in the chain machines its own bodies (op 1 may keep a carrier op 2 takes off)
        let mut inputs = std::collections::HashMap::new();
        for k in cam_paths::setup_chain(&self.ws.cams, ci)? {
            let ik = crate::cam_ui::part_input(self.bodies(c.studio), self.studio_doc(c.studio), &crate::cam_jaws::input_bodies(&self.ws.cams, k));
            inputs.insert(k, crate::cam_jaws::input_for(&self.ws.cams, k, ik)?);
        }
        // everything the build depends on: the setups of the chain (without the stock boxes the link itself
        // sets) and what each machines
        let chain = cam_paths::setup_chain(&self.ws.cams, ci)?;
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for &k in chain.iter().chain(std::iter::once(&ci)) {
                let mut ck = self.ws.cams[k].clone();
                ck.stock.carried = None;
                k.hash(&mut h);
                serde_json::to_string(&ck).unwrap_or_default().hash(&mut h);
                inputs.get(&k).unwrap_or(&input).hash_into(&mut h);
            }
            h.finish()
        };
        if let Some(b) = self.cam_cache.get(&ci).filter(|b| b.key == key) {
            for (k, carried) in &b.carried {
                self.ws.cams[*k].stock.carried = *carried;
            }
            return Ok((b.part.clone(), b.paths.clone(), b.stock.clone()));
        }
        // the stock this setup starts from: what the setup before it leaves (itself built once and cached, with
        // its own chain), turned into this setup's orientation, as cam_paths::link_setups_each does
        let stock = match chain.last() {
            Some(&p) => {
                self.cam_build_from(p)?;
                let b = self.cam_cache.get(&p).ok_or("the setup before this one didn't build")?;
                let (lo, hi) = cam_paths::stock_box(&self.ws.cams[p], &b.part);
                let (a, z) = (b.part.to_part(lo), b.part.to_part(hi));
                let start = b.after.reorient(b.part.rot, cam_paths::setup_matrix(&self.ws.cams[ci]));
                self.ws.cams[ci].stock.carried = Some([a.min(z).to_array(), a.max(z).to_array()]);
                Some(start)
            }
            None => {
                self.ws.cams[ci].stock.carried = None;
                None
            }
        };
        let c = &self.ws.cams[ci];
        let part = Part::from_input(&input, c);
        // built before, in an earlier session: the same setups machining the same parts from the same stock
        let disk = {
            use std::hash::{Hash, Hasher};
            let mut h = crate::cam_build_cache::Fnv::default();
            for &k in chain.iter().chain(std::iter::once(&ci)) {
                let mut ck = self.ws.cams[k].clone();
                if k != ci {
                    ck.stock.carried = None;
                }
                k.hash(&mut h);
                serde_json::to_string(&ck).unwrap_or_default().hash(&mut h);
                inputs.get(&k).unwrap_or(&input).hash_into(&mut h);
            }
            crate::cam_build_cache::hash_stock(&mut h, stock.as_ref());
            h.finish()
        };
        let dirs = crate::cam_build_cache::dirs_for(self.path.as_deref().map(std::path::Path::new));
        let (paths, after) = match crate::cam_build_cache::load(&dirs, disk) {
            Some(kept) => kept,
            None => {
                let (paths, after) = cam_paths::generate_with_stock(c, &part, stock.as_ref());
                crate::cam_build_cache::store(&dirs, disk, &paths, &after);
                (paths, after)
            }
        };
        let carried = chain.iter().chain(std::iter::once(&ci)).map(|&k| (k, self.ws.cams[k].stock.carried)).collect();
        self.cam_cache.insert(ci, super::CamBuild { key, part: part.clone(), paths: paths.clone(), stock: stock.clone(), after, carried });
        Ok((part, paths, stock))
    }

    fn cam_info(&mut self, ci: usize) -> R<Value> {
        let (part, paths) = self.cam_build(ci)?;
        let c = &self.ws.cams[ci];
        let o = cam_paths::work_origin(c, &part);
        let (lo, hi) = cam_paths::stock_box(c, &part);
        let w = |p: DVec3| [round(p.x - o.x), round(p.y - o.y), round(p.z - o.z)];
        let ctx = cam_paths::Ctx::new(c, &part);
        let holes: Vec<Value> = ctx.geo.holes().iter().map(|h| json!({"at": [round(h.x - o.x), round(h.y - o.y)], "diameter": round(h.r * 2.0), "top": round(h.top - o.z), "bottom": round(h.bottom - o.z), "through": h.through})).collect();
        let ops: Vec<Value> = c
            .ops
            .iter()
            .map(|op| {
                let tp = paths.iter().find(|p| p.op == op.id);
                let mut v = serde_json::to_value(op).unwrap_or_default();
                v["kind"] = json!(op.kind.key());
                v["tool_number"] = json!(c.tool(op.tool).map(|t| t.number));
                if let Some(tp) = tp {
                    v["time_s"] = json!(tp.time.round());
                    v["cut_length"] = json!(tp.cut_length.round());
                    v["moves"] = json!(tp.moves.len());
                    v["warnings"] = json!(tp.warnings);
                }
                v
            })
            .collect();
        let total = cam_paths::cycle_time(c, &paths);
        let time_split = {
            let t = crate::cam_sim::time_split(c, &paths, &[], total);
            let r1 = |x: f64| (x * 10.0).round() / 10.0;
            json!({"feed_pct": r1(t.pct(t.cut_s)), "rapid_pct": r1(t.pct(t.rapid_s)), "between_ops_pct": r1(t.pct(t.between_s)), "other_pct": r1(t.pct(t.other_s)),
                "note": "feed moves include air cutting: simulate_cam and export_gcode report air_time (air_cut_pct of the cycle time)"})
        };
        // what will likely break something, and what is likely not meant
        let errors: Vec<String> = c.tools.iter().filter(|t| paths.iter().any(|p| p.tool == t.id && !p.moves.is_empty())).filter_map(|t| cam_paths::tap_danger(c, t)).collect();
        let hints = cam_paths::hints(c, &part, &paths);
        let jaws = crate::cam_jaws::jaws(c, &part).map(|j| {
            let (plo, phi) = j.rects.iter().fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(l, h), (a, b)| (l.min(a.extend(j.bottom)), h.max(b.extend(j.top))));
            json!({
                "settings": c.soft_jaws,
                "blanks": j.rects.iter().map(|(a, b)| json!({"min": w(a.extend(j.bottom)), "max": w(b.extend(j.top))})).collect::<Vec<_>>(),
                "pocket_floor_z": round(j.floor - o.z), "jaw_top_z": round(j.top - o.z), "span": {"min": w(plo), "max": w(phi)},
                "machined_by": self.ws.cams.iter().position(|x| x.jaws_of == c.name),
            })
        });
        Ok(json!({
            "name": c.name, "studio": c.studio, "orient": c.orient, "tilt": c.tilt, "origin": c.origin.key(), "work_zero": cam_paths::work_zero_note(c, &part), "post": c.post,
            "follows": c.follows, "setup_notes": c.setup_notes(), "coolant": c.coolant,
            "machine": {"name": c.machine.name, "travel": c.machine.travel, "max_feed": c.machine.max_feed, "link_feed": c.machine.link_feed, "max_rpm": c.max_rpm, "min_rpm": c.min_rpm, "rapid_rate": c.rapid_rate, "rapid_z": c.machine.rapid_z, "tool_changer": c.machine.tool_changer, "spin_up": c.machine.spin_up, "spindle_power": c.machine.spindle_power, "spindle_efficiency": c.machine.spindle_efficiency, "spindle_rated_rpm": c.machine.spindle_rated_rpm, "max_cut_force": c.machine.max_cut_force, "max_chamfer_cut": c.machine.max_chamfer_cut},
            "errors": errors, "hints": hints,
            "stock": {"min": w(lo), "max": w(hi), "material": c.stock.material, "side": c.stock.side, "top": c.stock.top, "bottom": c.stock.bottom, "size": c.stock.size},
            "part": {"min": w(part.lo), "max": w(part.hi)},
            "note": "heights and points are in work coordinates (relative to the work zero)",
            "tools": c.tools.iter().map(tool_json).collect::<Vec<_>>(),
            "operations": ops,
            "holes": holes,
            "fixtures": c.fixtures, "probe": c.probe, "post_text": c.post_text, "rcnc": c.rcnc, "vise": c.vise,
            "soft_jaws": jaws, "jaws_of": c.jaws_of,
            "sketches": part.sketches.iter().map(|s| json!({"id": s.id, "name": s.name, "curves": s.paths.len(), "closed": s.paths.iter().filter(|p| p.1).count()})).collect::<Vec<_>>(),
            // an empty sum is -0.0
            "cycle_time_s": round(total.round()),
            "time_split": time_split,
        }))
    }

    /// Where finished simulations are kept (`cam_sim_cache`).
    fn sim_dirs(&self) -> Vec<std::path::PathBuf> {
        crate::cam_sim_cache::dirs_for(self.path.as_deref().map(std::path::Path::new))
    }

    fn cam_sim(&mut self, ci: usize, resolution: usize) -> R<(Part, Vec<Toolpath>, Sim)> {
        self.cam_sim_left(ci, resolution).map(|(p, t, s, _)| (p, t, s))
    }

    /// As `cam_sim`, with the stock the setups before this one leave.
    fn cam_sim_left(&mut self, ci: usize, resolution: usize) -> R<(Part, Vec<Toolpath>, Sim, Option<StockMap>)> {
        let (part, paths, left) = self.cam_build_from(ci)?;
        // the same build simulated at this resolution before: the same toolpaths on the same stock, so the same run
        let key = (self.cam_cache.get(&ci).map(|b| b.key).unwrap_or_default(), resolution);
        if let Some((_, _, _, sim)) = self.sim_cache.get(&key) {
            return Ok((part, paths, sim.clone(), left));
        }
        let c = &self.ws.cams[ci];
        let stock = cam_paths::stock_box(c, &part);
        let mut sim = Sim::new(c, &part, stock, &paths, resolution);
        if let Some(m) = &left {
            sim.start_from(m);
        }
        if !c.machine.model.is_empty() {
            let l = crate::cam_vise::machine_for(&c)?;
            let placed = std::sync::Arc::new(Sim::place_machine(c, &part, stock, l));
            sim.set_machine(c, &part, placed);
        }
        // simulated before, in this session or an earlier one: the run kept on disk, or picked up from where the
        // toolpaths it shares with an earlier run end
        crate::cam_sim_saves::keep_ops(&mut sim, c, &paths, 0);
        let disk = crate::cam_sim_cache::key(c, &part, stock, &paths, left.as_ref(), resolution, 0);
        crate::cam_sim_cache::run(&self.sim_dirs(), disk, &mut sim);
        self.sim_cache.insert(key, (c.clone(), part.clone(), paths.clone(), sim.clone()));
        Ok((part, paths, sim, left))
    }

    /// A job's combined simulation, run to the end, shared like `cam_sim_left` (keyed by its stations' builds
    /// and which of them it runs).
    fn job_sim(&mut self, j: &crate::cam_job::Job, resolution: usize) -> R<(Cam, Part, Vec<Toolpath>, Sim)> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut built = true;
        for s in &j.stations {
            let i = self.ws.cams.iter().position(|c| c.name == s.cam.name);
            let b = i.and_then(|i| self.cam_cache.get(&i)).map(|b| b.key);
            built &= b.is_some();
            (b, crate::cam_verify::toolpath_hash(&s.paths)).hash(&mut h);
        }
        j.order.hash(&mut h);
        let key = (h.finish(), resolution);
        if let Some((c, part, paths, sim)) = self.sim_cache.get(&key) {
            return Ok((c.clone(), part.clone(), paths.clone(), sim.clone()));
        }
        let (c, part, paths, mut sim) = j.sim(resolution)?;
        // on disk only when every station's build is known (they set the stock the job starts from)
        let disk = built.then(|| crate::cam_sim_cache::key(&c, &part, (DVec3::ZERO, DVec3::ZERO), &paths, None, resolution, key.0)).flatten();
        crate::cam_sim_cache::run(&self.sim_dirs(), disk, &mut sim);
        self.sim_cache.insert(key, (c.clone(), part.clone(), paths.clone(), sim.clone()));
        Ok((c, part, paths, sim))
    }

    /// rcnc's Find stock on a setup that follows another: the stock's outline where the probe touches its sides
    /// (its top less the probe's depth), from what the setups before left, when that differs from the box
    /// (op 1 cut into the sides, or left only part of the bar's length at that height).
    fn found_outline(c: &crate::cam::Cam, part: &Part, left: Option<&StockMap>) -> Option<(DVec2, DVec2)> {
        let m = left?;
        let p = c.ops.iter().filter(|o| !o.suppressed && o.kind == OpKind::Probe).filter_map(|o| o.probing.as_ref()).find(|p| !p.on_part && p.find_size.is_none())?;
        let (lo, hi) = cam_paths::stock_box(c, part);
        let at = (lo.truncate() + hi.truncate()) / 2.0;
        let (a, b) = m.outline_at(hi.z - p.depth.max(0.5), at)?;
        ((a - lo.truncate()).abs().max_element() > 0.05 || (b - hi.truncate()).abs().max_element() > 0.05).then_some((a, b))
    }

    /// `cam_machine`: list, import, edit the machine models; `cam` also sets that setup's machine.
    fn cam_machine_call(&mut self, a: &Value) -> R<Value> {
        use crate::cam_machine::{self as mm, Carrier};
        let carrier = |v: &Value| -> R<Carrier> { serde_json::from_value(v.clone()).map_err(|_| "a carrier: base, x, y or z".to_string()) };
        let mut model = if let Some(p) = a.get("import").and_then(|v| v.as_str()) {
            let path = std::path::Path::new(p);
            let name = a.get("name").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Machine".into()));
            mm::import_step(path, &name)?
        } else if let Some(n) = a.get("name").and_then(|v| v.as_str()) {
            mm::load(n)?.model.clone()
        } else {
            return Ok(json!({"machines": mm::list()}));
        };
        let before = model.clone();
        if let Some(m) = a.get("carriers").and_then(|v| v.as_object()) {
            // by part name (the start of its path): the most specific match wins, so a whole assembly can be
            // given first and some of its parts after
            let mut keys: Vec<(&String, &Value)> = m.iter().collect();
            keys.sort_by_key(|(k, _)| k.len());
            for (k, v) in keys {
                let c = carrier(v)?;
                let mut any = false;
                for p in model.parts.iter_mut().filter(|p| p.name == **k || p.name.starts_with(&format!("{k}/")) || mm::clean(p.name.split('/').next().unwrap_or("")) == **k) {
                    p.carrier = c;
                    any = true;
                }
                if !any {
                    return Err(format!("carriers: no part named {k}"));
                }
            }
        }
        if let Some(r) = a.get("rides") {
            let r: Vec<Value> = r.as_array().cloned().ok_or("rides: [x's, y's, z's]")?;
            for (k, v) in r.iter().take(3).enumerate() {
                model.rides[k] = carrier(v)?;
            }
        }
        for (key, slot) in [("spindle_on", &mut model.spindle_on), ("table_on", &mut model.table_on)] {
            if let Some(v) = a.get(key) {
                *slot = carrier(v)?;
            }
        }
        if let Some(v) = a.get("travel") {
            model.travel = serde_json::from_value(v.clone()).map_err(|_| "travel: [[x min, x max], [y min, y max], [z min, z max]]")?;
        }
        for (key, slot) in [("spindle", &mut model.spindle), ("table", &mut model.table)] {
            if let Some(v) = a.get(key) {
                *slot = serde_json::from_value(v.clone()).map_err(|_| format!("{key}: [x, y, z]"))?;
            }
        }
        if let Some(v) = a.get("holders").and_then(|v| v.as_bool()) {
            model.holders = v;
        }
        if let Some(v) = a.get("vise") {
            let st: Vec<crate::cam_vise::ViseStation> = serde_json::from_value(v.clone()).map_err(|e| format!("vise: a list of stations: {e}"))?;
            for s in &st {
                if s.name.trim().is_empty() {
                    return Err("vise: every station needs a name".into());
                }
                for mp in &s.moving {
                    if !model.parts.iter().any(|p| p.name == mp.part || p.name.starts_with(&format!("{}/", mp.part))) {
                        return Err(format!("vise: station {}: no part named {}", s.name, mp.part));
                    }
                }
            }
            model.vise = st;
        }
        // parts moved as modelled (a CAD that has them out of place): {part or assembly name: [dx, dy, dz]}
        if let Some(mv) = a.get("move").and_then(|v| v.as_object()) {
            for (k, v) in mv {
                let d: [f32; 3] = serde_json::from_value(v.clone()).map_err(|_| format!("move: {k}: [dx, dy, dz]"))?;
                let mut any = false;
                for p in model.parts.iter_mut().filter(|p| p.name == *k || p.name.starts_with(&format!("{k}/"))) {
                    let tris: Vec<_> = mm::unpack_tris(&p.mesh).into_iter().map(|t| t.map(|q| q + glam::Vec3::from(d))).collect();
                    p.mesh = mm::pack_tris(&tris);
                    any = true;
                }
                if !any {
                    return Err(format!("move: no part named {k}"));
                }
            }
        }
        if let Some(r) = a.get("remove").and_then(|v| v.as_array()) {
            for n in r.iter().filter_map(|v| v.as_str()) {
                if model.remove(n) == 0 {
                    return Err(format!("remove: no part named {n}"));
                }
            }
        }
        if let Some(adds) = a.get("add").and_then(|v| v.as_array()) {
            for x in adds {
                let name = x.get("name").and_then(|v| v.as_str()).ok_or("add: each needs a name")?;
                let at: [f64; 3] = match x.get("at") {
                    Some(v) => serde_json::from_value(v.clone()).map_err(|_| "add: at [x, y, z]")?,
                    None => [0.0; 3],
                };
                let num3 = |k: &str| -> R<Option<Vec<f64>>> { x.get(k).map(|v| serde_json::from_value(v.clone()).map_err(|_| format!("add: {k} must be numbers"))).transpose() };
                let parts = if let Some(p) = x.get("step").and_then(|v| v.as_str()) {
                    mm::read_step(std::path::Path::new(p))?
                } else if let Some(c) = num3("cylinder")? {
                    let [d, h] = c[..] else { return Err("add: cylinder [diameter, height]".into()) };
                    vec![(name.to_string(), [0x9a, 0x9f, 0xa8], mm::cylinder(d, h))]
                } else if let Some(b) = num3("box")? {
                    let [bx, by, bz] = b[..] else { return Err("add: box [x, y, z]".into()) };
                    vec![(name.to_string(), [0x9a, 0x9f, 0xa8], mm::cuboid([bx, by, bz]))]
                } else {
                    return Err("add: give step (a file), cylinder [d, h] or box [x, y, z]".into());
                };
                model.remove(name);
                model.add_on_table(name, parts, DVec3::from(at));
            }
        }
        // an edited machine goes back where it was read from (a library name or a path)
        let to = a.get("name").and_then(|v| v.as_str()).filter(|_| a.get("import").is_none()).unwrap_or(&model.name).to_string();
        if a.get("import").is_some() || model != before {
            mm::save_to(&model, &to)?;
            mm::update_cached(&to, std::sync::Arc::new(mm::Loaded::new(model.clone())));
        }
        if a.get("cam").is_some() {
            let ci = self.cam_idx(a)?;
            self.ws.cams[ci].machine.model = to.clone();
            if let Some(v) = a.get("on_table") {
                self.ws.cams[ci].on_table = serde_json::from_value(v.clone()).map_err(|_| "on_table: [x, y, z]")?;
            }
        }
        let mut groups: Vec<(String, Vec<String>)> = vec![];
        for p in &model.parts {
            let g = mm::clean(p.name.split('/').next().unwrap_or(""));
            let c = format!("{:?}", p.carrier).to_lowercase();
            match groups.iter_mut().find(|x| x.0 == g) {
                Some(x) if !x.1.contains(&c) => x.1.push(c),
                Some(_) => {}
                None => groups.push((g, vec![c])),
            }
        }
        let lc = |c: Carrier| format!("{c:?}").to_lowercase();
        Ok(json!({
            "name": model.name,
            "parts": model.parts.len(),
            "carriers": groups.iter().map(|(g, c)| (g.clone(), json!(if c.len() == 1 { c[0].clone() } else { c.join("+") }))).collect::<Map<String, Value>>(),
            "rides": model.rides.map(lc),
            "spindle_on": lc(model.spindle_on),
            "table_on": lc(model.table_on),
            "spindle": model.spindle.map(round),
            "table": model.table.map(round),
            "travel": model.travel,
            "holders": model.holders,
            "vise": model.vise,
            "problem": model.problem(),
        }))
    }

    /// The CAM tools. One that fails leaves the Manufacture tabs as they were (an operation
    /// added before a bad setting was found, a post changed before the export failed, …).
    pub(super) fn cam_call(&mut self, name: &str, a: &Value) -> R<(Value, Option<Vec<u8>>)> {
        const CHANGES_CAMS: [&str; 9] = ["create_cam", "edit_cam", "import_tool_library", "cam_tool", "cam_op", "cam_template", "export_gcode", "import_cutlog", "plan_part_job"];
        if !CHANGES_CAMS.contains(&name) {
            return self.cam_call_inner(name, a);
        }
        let before = self.ws.cams.clone();
        let r = self.cam_call_inner(name, a);
        if r.is_err() {
            self.ws.cams = before;
        }
        r
    }

    fn cam_call_inner(&mut self, name: &str, a: &Value) -> R<(Value, Option<Vec<u8>>)> {
        let empty = Map::new();
        let args = a.as_object().unwrap_or(&empty);
        let v = match name {
            "create_cam" => {
                self.sync();
                let n = self.ws.cams.len() + 1;
                // the machine settings of the document's last setup, else the saved machine
                let mut base = cam::new_setup(format!("Manufacture {n}"), self.cur, &self.ws.cams, cam::load_machine());
                // a later setup of the same part: start with the machine and tools of the one it follows
                let follows = a.get("follows").and_then(|f| f.as_str()).unwrap_or("");
                if let Some(prev) = self.ws.cams.iter().find(|p| !follows.is_empty() && p.name == follows) {
                    cam::MachineSettings::of(prev).apply(&mut base);
                    base.tools = prev.tools.clone();
                    base.next_id = prev.next_id;
                    base.studio = prev.studio;
                    base.stock.material = prev.stock.material.clone();
                }
                let mut c: Cam = overlay(&base, args, &["stock", "origin", "tools", "ops", "next_id", "machine", "save_machine"])?;
                set_machine_arg(&mut c, a)?;
                if let Some(s) = a.get("stock").and_then(|s| s.as_object()) {
                    c.stock = overlay(&c.stock, s, &[])?;
                }
                if let Some(o) = a.get("origin").and_then(|o| o.as_str()) {
                    c.origin = cam::Origin::parse(o).ok_or("origin: stock_top_corner, stock_top_center, stock_bottom_corner, part_top_corner or model")?;
                }
                apply_axis(&mut c, a)?;
                if !cam::ORIENTS.contains(&c.orient.as_str()) {
                    return Err("orient: top, bottom, front, back, left or right".into());
                }
                if c.studio >= self.ws.studios.len() {
                    return Err(format!("no Part Studio {}", c.studio));
                }
                self.ws.cams.push(c);
                let ci = self.ws.cams.len() - 1;
                if let Err(e) = cam_paths::setup_chain(&self.ws.cams, ci) {
                    self.ws.cams.pop();
                    return Err(e);
                }
                if wants_standard_stock(a) {
                    self.cam_standard_stock(ci)?;
                }
                let vise = self.cam_vise(ci)?;
                let saved = save_machine_arg(&self.ws.cams[ci], a)?;
                let mut v = self.cam_info(ci)?;
                v["cam"] = json!(ci);
                if let Some(x) = vise {
                    v["vise"] = x;
                }
                if let Some(p) = saved {
                    v["saved_machine"] = json!(p);
                }
                v
            }
            "edit_cam" => {
                let ci = self.cam_idx(a)?;
                let mut c: Cam = overlay(&self.ws.cams[ci], args, &["cam", "stock", "origin", "tools", "ops", "next_id", "machine", "save_machine"])?;
                set_machine_arg(&mut c, a)?;
                apply_axis(&mut c, a)?;
                let old = self.ws.cams[ci].clone();
                if let Some(ov) = &old.vise {
                    match &mut c.vise {
                        // a new vise block: the fixtures the old one made go when it's applied
                        Some(nv) if a.get("vise").is_some() => nv.made = ov.made.clone(),
                        Some(_) => {}
                        None => c.fixtures.retain(|f| !ov.made.contains(&f.name)),
                    }
                }
                if c.name != old.name {
                    for x in self.ws.cams.iter_mut().filter(|x| x.follows == old.name) {
                        x.follows = c.name.clone();
                    }
                    for x in self.ws.cams.iter_mut().filter(|x| x.jaws_of == old.name) {
                        x.jaws_of = c.name.clone();
                    }
                }
                if let Some(s) = a.get("stock").and_then(|s| s.as_object()) {
                    c.stock = overlay(&c.stock, s, &[])?;
                }
                if let Some(o) = a.get("origin").and_then(|o| o.as_str()) {
                    c.origin = cam::Origin::parse(o).ok_or("unknown origin")?;
                }
                self.ws.cams[ci] = c;
                if let Err(e) = cam_paths::setup_chain(&self.ws.cams, ci) {
                    self.ws.cams[ci] = old;
                    return Err(e);
                }
                if wants_standard_stock(a) {
                    self.cam_standard_stock(ci)?;
                }
                let vise = self.cam_vise(ci)?;
                let saved = save_machine_arg(&self.ws.cams[ci], a)?;
                let mut v = self.cam_info(ci)?;
                if let Some(x) = vise {
                    v["vise"] = x;
                }
                if let Some(p) = saved {
                    v["saved_machine"] = json!(p);
                }
                v
            }
            "import_tool_library" => {
                let path = self.input_path(a.get("path").and_then(|p| p.as_str()).ok_or("give path")?);
                let path = path.as_str();
                let mut r = crate::cam_tool_import::import_file(std::path::Path::new(path)).map_err(|e| if e.contains(path) { e } else { format!("can't import {path}: {e}") })?;
                // a library whose material column is wrong (all carbide, say): one material for every tool
                if let Some(m) = a.get("material").and_then(|m| m.as_str()).filter(|m| !m.is_empty()) {
                    for t in &mut r.tools {
                        t.material = m.to_lowercase();
                    }
                }
                let new = crate::cam_tool_import::add_to_library(&r.tools);
                let mut added = vec![];
                if a.get("cam").is_some() {
                    let ci = self.cam_idx(a)?;
                    let (material, max_rpm, min_rpm) = (self.ws.cams[ci].stock.material.clone(), self.ws.cams[ci].max_rpm, self.ws.cams[ci].min_rpm);
                    for t in &r.tools {
                        let mut t = t.clone();
                        if t.rpm <= 0.0 {
                            cam::suggest(&mut t, &material, max_rpm, min_rpm);
                        }
                        added.push(self.ws.cams[ci].add_tool(t));
                    }
                }
                json!({
                    "imported": r.tools.iter().map(|t| json!({"name": t.name, "kind": t.kind.key(), "diameter": t.diameter, "number": t.number})).collect::<Vec<_>>(),
                    "new_in_library": new, "skipped": r.skipped, "added_to_cam": added,
                })
            }
            "cam_tool_library" => {
                let kind = a.get("kind").and_then(|k| k.as_str()).map(|k| ToolKind::parse(k).ok_or(format!("unknown tool kind {k}"))).transpose()?;
                let q = a.get("search").and_then(|s| s.as_str()).unwrap_or("").to_lowercase();
                let mut all = cam::load_library();
                all.extend(cam::presets());
                let list: Vec<Value> = all
                    .iter()
                    .filter(|t| kind.map(|k| k == t.kind).unwrap_or(true))
                    .filter(|t| {
                        let hay = format!("{} {} {}", t.name.to_lowercase(), t.kind.key(), t.describe().to_lowercase());
                        q.split_whitespace().all(|w| hay.contains(w))
                    })
                    .map(|t| json!({"name": t.name, "kind": t.kind.key(), "diameter": t.diameter, "pitch": t.pitch, "angle": t.angle}))
                    .collect();
                json!({"tools": list, "kinds": ToolKind::ALL.iter().map(|k| k.key()).collect::<Vec<_>>()})
            }
            "cam_tool" => {
                let ci = self.cam_idx(a)?;
                if let Some(id) = a.get("id").and_then(|v| v.as_u64()) {
                    if a.get("delete").and_then(|v| v.as_bool()).unwrap_or(false) {
                        self.ws.cams[ci].tools.retain(|t| t.id != id);
                        json!({"deleted": id})
                    } else {
                        let c = &mut self.ws.cams[ci];
                        let i = c.tools.iter().position(|t| t.id == id).ok_or(format!("no tool {id}"))?;
                        let mut t: Tool = overlay(&c.tools[i], args, &["cam", "id", "kind", "preset", "holder"])?;
                        if let Some(k) = a.get("kind").and_then(|k| k.as_str()) {
                            t.kind = ToolKind::parse(k).ok_or(format!("unknown tool kind {k}"))?;
                        }
                        set_holder_arg(&mut t, a)?;
                        c.tools[i] = t.clone();
                        tool_json(&t)
                    }
                } else {
                    let (material, max_rpm, min_rpm) = (self.ws.cams[ci].stock.material.clone(), self.ws.cams[ci].max_rpm, self.ws.cams[ci].min_rpm);
                    let base = match a.get("preset").and_then(|p| p.as_str()) {
                        Some(q) => {
                            let q = q.to_lowercase();
                            let mut all = cam::load_library();
                            all.extend(cam::presets());
                            all.into_iter()
                                .find(|t| {
                                    let hay = format!("{} {} {}", t.name.to_lowercase(), t.kind.key(), t.describe().to_lowercase());
                                    t.name.to_lowercase() == q || q.split_whitespace().all(|w| hay.contains(w))
                                })
                                .ok_or(format!("no library tool matches '{q}' (see cam_tool_library)"))?
                        }
                        None => {
                            let k = a.get("kind").and_then(|k| k.as_str()).ok_or("give preset (a library search such as 'Ø6 flat') or kind")?;
                            let k = ToolKind::parse(k).ok_or(format!("unknown tool kind {k}"))?;
                            cam::presets().into_iter().find(|t| t.kind == k).unwrap_or(Tool { kind: k, ..Default::default() })
                        }
                    };
                    // the user's own tools keep their feeds and speeds when they have them
                    let skip = ["cam", "id", "kind", "preset", "name", "holder"];
                    let mut t: Tool = overlay(&base, args, &skip)?;
                    if let Some(k) = a.get("kind").and_then(|k| k.as_str()) {
                        t.kind = ToolKind::parse(k).ok_or(format!("unknown tool kind {k}"))?;
                    }
                    // suggest for the tool as given (its diameter, flutes and material), then keep the speeds given
                    if base.rpm <= 0.0 || cam::presets().iter().any(|p| p.name == base.name) {
                        cam::suggest(&mut t, &material, max_rpm, min_rpm);
                        let kind = t.kind;
                        t = overlay(&t, args, &skip)?;
                        t.kind = kind;
                    }
                    set_holder_arg(&mut t, a)?;
                    t.name = match a.get("name").and_then(|n| n.as_str()) {
                        Some(n) => n.to_string(),
                        None if a.get("preset").is_some() && args.keys().all(|k| ["cam", "preset", "number"].contains(&k.as_str())) => t.name,
                        None => t.describe(),
                    };
                    let id = self.ws.cams[ci].add_tool(t);
                    tool_json(self.ws.cams[ci].tool(id).unwrap())
                }
            }
            "cam_op" => {
                let ci = self.cam_idx(a)?;
                let tool_ref = |c: &Cam, v: &Value| -> R<u64> {
                    let n = v.as_u64().ok_or("tool: give the tool id (or number)")?;
                    c.tools.iter().find(|t| t.id == n).or_else(|| c.tools.iter().find(|t| t.number as u64 == n)).map(|t| t.id).ok_or(format!("no tool {n}"))
                };
                let id = match a.get("id").and_then(|v| v.as_u64()) {
                    Some(id) => {
                        if a.get("delete").and_then(|v| v.as_bool()).unwrap_or(false) {
                            self.ws.cams[ci].ops.retain(|o| o.id != id);
                            return Ok((json!({"deleted": id}), None));
                        }
                        id
                    }
                    None => {
                        let k = a.get("kind").and_then(|k| k.as_str()).ok_or("give kind: face, clear, pocket, contour, chamfer, drill, bore, thread, tap, adaptive, parallel, waterline, scallop, pencil, deburr, trace, vcarve or probe")?;
                        let k = OpKind::parse(k).ok_or(format!("unknown operation {k}"))?;
                        let tool = match a.get("tool") {
                            Some(t) => tool_ref(&self.ws.cams[ci], t)?,
                            None => 0,
                        };
                        self.ws.cams[ci].add_op(k, tool)
                    }
                };
                let c = &mut self.ws.cams[ci];
                let i = c.ops.iter().position(|o| o.id == id).ok_or(format!("no operation {id}"))?;
                let mut op: Operation = overlay(&c.ops[i], args, &["cam", "id", "kind", "tool", "delete", "side", "sketches", "boundary", "build"])?;
                if let Some(t) = a.get("tool") {
                    op.tool = tool_ref(c, t)?;
                }
                if let Some(s) = a.get("side").and_then(|s| s.as_str()) {
                    op.side = serde_json::from_value(json!(s)).map_err(|_| "side: outside, inside or both")?;
                }
                let studio = c.studio;
                let known = self.studio_doc(studio).map(crate::cam_ui::sketch_input).unwrap_or_default();
                let sketch_ids = |v: &Value| -> R<Vec<u64>> {
                    let list = if v.is_array() { v.as_array().cloned().unwrap_or_default() } else { vec![v.clone()] };
                    list.iter()
                        .map(|x| {
                            known
                                .iter()
                                .find(|s| x.as_u64() == Some(s.id) || x.as_str().map(|n| n.trim().eq_ignore_ascii_case(&s.name)).unwrap_or(false))
                                .map(|s| s.id)
                                .ok_or(format!("no sketch {x} (sketches: {})", known.iter().map(|s| format!("{} \"{}\"", s.id, s.name)).collect::<Vec<_>>().join(", ")))
                        })
                        .collect::<R<Vec<u64>>>()
                };
                if let Some(v) = a.get("boundary") {
                    if !matches!(op.kind, OpKind::Parallel | OpKind::Waterline | OpKind::Scallop | OpKind::Pencil) && !v.is_null() {
                        return Err("boundary is for the 3D finishing operations: parallel, waterline, scallop, pencil".into());
                    }
                    op.boundary = if v.is_null() { vec![] } else { sketch_ids(v)? };
                }
                if let Some(v) = a.get("sketches") {
                    op.sketches = sketch_ids(v)?;
                } else if matches!(op.kind, OpKind::Trace | OpKind::VCarve) && op.sketches.is_empty() {
                    // start on the latest sketch
                    op.sketches = known.iter().rev().find(|s| !s.paths.is_empty()).map(|s| vec![s.id]).unwrap_or_default();
                }
                let c = &mut self.ws.cams[ci];
                c.ops[i] = op;
                // build: false skips making the setup's toolpaths now (a script adding many operations to a
                // setup that follows a long one; cam_info or simulate_cam builds them once at the end)
                if a.get("build").and_then(|b| b.as_bool()) == Some(false) {
                    let c = &self.ws.cams[ci];
                    let mut v = serde_json::to_value(c.op(id).unwrap()).unwrap_or_default();
                    v["kind"] = json!(c.op(id).unwrap().kind.key());
                    return Ok((v, None));
                }
                let (_, paths) = self.cam_build(ci)?;
                let tp = paths.iter().find(|p| p.op == id);
                let c = &self.ws.cams[ci];
                let mut v = serde_json::to_value(c.op(id).unwrap()).unwrap_or_default();
                v["kind"] = json!(c.op(id).unwrap().kind.key());
                if let Some(tp) = tp {
                    v["time_s"] = json!(tp.time.round());
                    v["moves"] = json!(tp.moves.len());
                    v["warnings"] = json!(tp.warnings);
                }
                v
            }
            "cam_info" => {
                let ci = self.cam_idx(a)?;
                self.cam_info(ci)?
            }
            "plan_part_job" => self.plan_part_job(a)?,
            "compare_gcode" => {
                let read = |k: &str| -> R<crate::cam_compare::Program> {
                    let path = self.input_path(super::str_arg(a, k)?.as_str());
                    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
                    crate::cam_compare::read(&text).map_err(|e| format!("{path}: {e}"))
                };
                let (pa, pb) = (read("a")?, read("b")?);
                let tol = a.get("tolerance").and_then(|v| v.as_f64()).unwrap_or(0.01);
                if !(tol > 0.0) {
                    return Err("tolerance must be above 0".into());
                }
                let mut v = crate::cam_compare::compare(&pa, &pb, tol);
                // the full lists only when asked: a job's cycle has hundreds of control lines
                if !a.get("all").and_then(|v| v.as_bool()).unwrap_or(false) {
                    if let Some(ops) = v["operations"].as_array_mut() {
                        ops.retain(|o| o["verdict"] != "identical");
                    }
                }
                v
            }
            "import_cutlog" => {
                let ci = self.cam_idx(a)?;
                let path = self.input_path(a.get("path").and_then(|p| p.as_str()).ok_or("give path (a .cutlog.json rcnc wrote)")?);
                let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
                let log: Value = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
                let (_part, _paths, sim) = self.cam_sim(ci, 400)?;
                let c = &self.ws.cams[ci];
                let names = |id: u64| c.op(id).map(|o| o.name.clone()).unwrap_or_default();
                // what was heard, by operation (the program's "(Name - Kind)" comments are the op names)
                #[derive(Default)]
                struct Heard {
                    frames: f64,
                    heard: f64,
                    droop: f64,
                    chatter: f64,
                    hz: f64,
                }
                let mut by_op: std::collections::BTreeMap<String, Heard> = Default::default();
                for (_, l) in log.get("lines").and_then(|l| l.as_object()).into_iter().flatten() {
                    let f = |k: &str| l.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let op = l.get("op").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    if op.is_empty() || !l.get("cutting").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    let h = by_op.entry(op).or_default();
                    h.frames += f("frames");
                    h.heard += f("heard");
                    h.droop += f("droop_mean") * f("heard");
                    h.chatter += f("chatter");
                    if f("chatter") > 0.0 {
                        h.hz = f("chatter_hz");
                    }
                }
                let m = &c.machine;
                let (p_in, rated) = (if m.spindle_power > 0.0 { m.spindle_power } else { 1500.0 }, if m.spindle_rated_rpm > 0.0 { m.spindle_rated_rpm } else { 24000.0 });
                let slip = if m.spindle_rated_slip > 0.0 { m.spindle_rated_slip } else { 0.04 };
                let scale = if m.chatter_scale > 0.0 { m.chatter_scale } else { crate::cam_cutting::CHATTER_SCALE };
                let mut ops = vec![];
                let mut effs = vec![];
                let (mut chat_min, mut clean_max) = (f64::INFINITY, 0.0f64);
                for (op, h) in &by_op {
                    let load = sim.loads.iter().find(|l| &names(l.op) == op);
                    let ch = sim.chatter.iter().find(|x| &names(x.op) == op);
                    let droop = if h.heard > 0.0 { h.droop / h.heard } else { 0.0 };
                    let share = if h.frames > 0.0 { h.chatter / h.frames } else { 0.0 };
                    // a VFD spindle slows with torque: droop / slip at rated load = the share of its shaft power used
                    let eff = load.filter(|l| droop > 0.005 && l.cut.power > 50.0).map(|l| {
                        let avail_in = p_in * (l.rpm / rated).min(1.0);
                        l.cut.power / (droop / slip * avail_in)
                    });
                    if let Some(e) = eff {
                        effs.push(e);
                    }
                    if let Some(x) = ch {
                        if share > 0.3 {
                            chat_min = chat_min.min(x.margin);
                        } else if share < 0.05 {
                            clean_max = clean_max.max(x.margin);
                        }
                    }
                    ops.push(json!({"operation": op, "heard_droop_pct": (droop * 1000.0).round() / 10.0, "chatter_share_pct": (share * 100.0).round(), "chatter_hz": h.hz.round(),
                        "model_power_w": load.map(|l| l.cut.power.round()), "model_spindle_pct": load.map(|l| (l.uses.power * 100.0).round()), "model_chatter_margin": ch.map(|x| round(x.margin)), "efficiency_from_it": eff.map(round)}));
                }
                effs.sort_by(|x, y| x.total_cmp(y));
                let efficiency = effs.get(effs.len() / 2).copied().map(|e| e.clamp(0.3, 1.0));
                // chatter heard: those cuts should read 1; clean ones under 1
                let new_scale = if chat_min.is_finite() {
                    Some(scale / chat_min)
                } else if clean_max >= 0.9 {
                    Some(scale * 0.9 / clean_max)
                } else {
                    None
                };
                let conflict = chat_min.is_finite() && clean_max * (scale / chat_min) >= 1.0;
                let apply = a.get("apply").and_then(|v| v.as_bool()).unwrap_or(false);
                let eff_was = m.spindle_efficiency;
                if apply {
                    let m = &mut self.ws.cams[ci].machine;
                    if let Some(e) = efficiency {
                        m.spindle_efficiency = e;
                    }
                    if let Some(sc) = new_scale.filter(|_| !conflict) {
                        m.chatter_scale = sc;
                    }
                }
                json!({"operations": ops, "spindle_efficiency": efficiency.map(round), "spindle_efficiency_was": eff_was, "chatter_scale": new_scale.map(|x| (x * 10000.0).round() / 10000.0), "chatter_scale_was": scale,
                    "chatter_conflict": conflict, "applied": apply,
                    "note": "efficiency from speed droop assumes the spindle slows by spindle_rated_slip at full load; chatter scale makes the quietest chattering cut read 1"})
            }
            "simulate_cam" if a.get("detail").is_some_and(|d| d != &Value::Bool(false)) => {
                let ci = self.cam_idx(a)?;
                let d = &a["detail"];
                let ask = hd::Ask::parse(d)?;
                let mut det = self.cam_detail(ci, &ask)?;
                let mut v = det.summary.clone();
                if a.get("render").and_then(|r| r.as_bool()).unwrap_or(false) || a.get("path").is_some() {
                    let view = a.get("view").and_then(|v| v.as_str()).unwrap_or("iso");
                    let w = a.get("width").and_then(|v| v.as_u64()).unwrap_or(900).clamp(64, 4096) as u32;
                    let h = a.get("height").and_then(|v| v.as_u64()).unwrap_or(700).clamp(64, 4096) as u32;
                    let colour = d.get("colour").and_then(|c| c.as_str()).unwrap_or("deviation");
                    let range = d.get("range").and_then(|c| c.as_f64()).unwrap_or(0.05).max(1e-4);
                    let png = hd::picture(&mut det, view, colour, range, w, h)?;
                    if let Some(p) = a.get("path").and_then(|p| p.as_str()) {
                        super::write_out(p, &png)?;
                        v["saved"] = json!(p);
                    }
                    return Ok((v, Some(png)));
                }
                v
            }
            "simulate_cam" => {
                let ci = self.cam_idx(a)?;
                let res = a.get("resolution").and_then(|v| v.as_u64()).unwrap_or(500).clamp(50, 2000) as usize;
                let job = self.cam_job(ci, a)?;
                let (cam_owned, part, paths, sim) = match &job {
                    Some(j) => self.job_sim(j, res)?,
                    None => {
                        let (part, paths, sim) = self.cam_sim(ci, res)?;
                        (self.ws.cams[ci].clone(), part, paths, sim)
                    }
                };
                let c = &cam_owned;
                let o = cam_paths::work_origin(c, &part);
                let names = |id: u64| c.op(id).map(|o| o.name.clone()).unwrap_or_default();
                // what the feed schedule did, op by op
                let sched: Vec<Value> = paths
                    .iter()
                    .filter_map(|tp| tp.feed_report.map(|r| (tp, r)))
                    .map(|(tp, r)| {
                        json!({"operation": names(tp.op), "op_id": tp.op, "target_w": r.target_w.round(), "time_s": [r.time_before_s.round(), r.time_after_s.round()],
                            "cut_time_s": [r.cut_before_s.round(), r.cut_after_s.round()], "peak_w": [r.peak_before_w.round(), r.peak_after_w.round()], "mean_cutting_w": [r.mean_before_w.round(), r.mean_after_w.round()],
                            "at_feed_ceiling_pct": r.at_ceiling_pct.round(), "held_by_other_limits_pct": r.limited_pct.round(), "at_feed_floor_pct": r.at_floor_pct.round(), "moves": [r.moves_before, r.moves_after], "rounds": r.rounds})
                    })
                    .collect();
                let events: Vec<Value> = sim
                    .events
                    .iter()
                    .map(|e| json!({"kind": e.kind.key(), "what": if e.what.is_empty() { e.kind.label() } else { e.what.as_str() }, "operation": names(e.op), "op_id": e.op, "at": [round(e.at[0] - o.x), round(e.at[1] - o.y), round(e.at[2] - o.z)], "depth": round(e.depth)}))
                    .collect();
                let mut v = json!({"moves": sim.total(), "removed_mm3": sim.removed.round(), "problems": events, "ok": sim.events.is_empty(), "cell_mm": round(sim.cell)});
                // each operation's heaviest cut: width and depth against what the tool takes at that width
                let (lim, _) = c.machine.cut_limits();
                let (lim_ne, lim_ca) = (lim.never_exceed, lim.caution);
                let loads: Vec<Value> = sim
                    .loads
                    .iter()
                    .map(|l| {
                        let (c, u) = (&l.cut, &l.uses);
                        json!({"operation": names(l.op), "op_id": l.op, "load": round(l.ratio), "spindle_power_pct": (u.power * 100.0).round(), "power_w": c.power.round(), "power_rating": if u.power > lim_ne { "problem: over the spindle's never-exceed" } else if u.power > lim_ca { "caution" } else { "ok" }, "torque_nm": round(c.torque),
                            "force_n": c.force.round(), "deflection_mm": round(c.deflection), "stress_mpa": c.stress.round(), "chip_mm": round(c.h_max), "fz_mm": round(c.fz), "vc_m_min": c.vc.round(), "mrr_cm3_min": round(c.mrr),
                            "uses": {"power": round(u.power), "torque": round(u.torque), "force": round(u.force), "deflection": round(u.deflection), "stress": round(u.stress), "chip": round(u.chip)},
                            "width": round(l.width), "depth": round(l.depth), "area_mm2": round(l.area), "geometric": round(l.geometric), "feed": l.feed.round(), "rpm": l.rpm.round(),
                            "at": [round(l.at[0] - o.x), round(l.at[1] - o.y), round(l.at[2] - o.z)]})
                    })
                    .collect();
                v["loads"] = json!(loads);
                if !sched.is_empty() {
                    v["feed_schedule"] = json!({"ops": sched, "note": "pairs are [before, after] the schedule (power from the cutting model, W at the shaft); where much of the cut is at the feed ceiling a wider stepover, not a faster feed, is the next lever"});
                }
                v["limits"] = json!({"spindle_shaft_w": sim.limits.power.round(), "rated_rpm": sim.limits.rated_rpm, "max_force_n": sim.limits.force, "deflection_mm": sim.limits.deflection, "assumed": sim.limits_assumed});
                let total = match &job {
                    Some(j) => j.cycle_time(),
                    None => cam_paths::cycle_time(c, &paths),
                };
                let split = crate::cam_sim::time_split(c, &paths, &sim.air, total);
                let air: Vec<Value> = sim
                    .air
                    .iter()
                    .map(|a| {
                        let mut r = json!({"operation": names(a.op), "op_id": a.op, "feed_min": round(a.feed_s / 60.0), "air_pct": (a.air_s / a.feed_s.max(1e-9) * 100.0).round(), "light_pct": (a.light_s / a.feed_s.max(1e-9) * 100.0).round(), "air_mm": a.air_mm.round(), "feed_mm": a.feed_mm.round()});
                        if let Some(t) = split.ops.iter().find(|t| t.op == a.op) {
                            let of = |x: f64| (x / t.time_s.max(1e-9) * 1000.0).round() / 10.0;
                            r["op_time_s"] = json!(t.time_s.round());
                            r["air_s"] = json!(t.air_s.round());
                            r["rapid_s"] = json!(t.rapid_s.round());
                            r["air_pct_of_op"] = json!(of(t.air_s));
                            r["rapid_pct_of_op"] = json!(of(t.rapid_s));
                            r["air_pct_of_cycle"] = json!((split.pct(t.air_s) * 10.0).round() / 10.0);
                            if a.link_s > 0.0 {
                                r["link_s"] = json!(t.link_s.round());
                            }
                        }
                        r
                    })
                    .collect();
                v["air"] = json!(air);
                v["air_time"] = split.json();
                let chips: Vec<Value> = sim
                    .chip_ops
                    .iter()
                    .filter(|c| c.open_s + c.slot_s + c.pocket_s > 0.0)
                    .map(|c| {
                        let t = (c.open_s + c.slot_s + c.pocket_s).max(1e-9);
                        json!({"operation": names(c.op), "op_id": c.op, "chip_fill": round(c.max_fill), "at": [round(c.at[0] - o.x), round(c.at[1] - o.y), round(c.at[2] - o.z)],
                            "open_pct": (c.open_s / t * 100.0).round(), "slot_pct": (c.slot_s / t * 100.0).round(), "pocket_pct": (c.pocket_s / t * 100.0).round(),
                            "recut_mm": c.recut_mm.round(), "deep_slot_mm": c.deep_slot_mm.round(),
                            "rating": if c.max_fill > 1.0 { "problem: chips pack in" } else if c.max_fill > 0.5 { "caution" } else { "ok" }})
                    })
                    .collect();
                v["chips"] = json!(chips);
                let (holder_k, kr, top_rpm) = (c.machine.holder_stiffness, crate::cam_cutting::material(&c.stock.material).radial, if c.max_rpm > 0.0 { c.max_rpm } else { 24000.0 });
                let chatter: Vec<Value> = sim
                    .chatter
                    .iter()
                    .map(|ch| (ch, chatter_advice(ch, holder_k, kr, top_rpm)))
                    .map(|(c, advice)| json!({"advice": advice, "operation": names(c.op), "op_id": c.op, "margin": round(c.margin), "depth": round(c.depth), "width": round(c.width), "stable_depth": round(c.stable), "rpm": c.rpm.round(), "mode_hz": c.hz.round(), "mode_k": c.k.round(),
                        "at": [round(c.at[0] - o.x), round(c.at[1] - o.y), round(c.at[2] - o.z)], "rating": if c.margin > 1.0 { "chatter expected" } else if c.margin > 0.7 { "caution" } else { "ok" }}))
                    .collect();
                v["chatter"] = json!(chatter);
                // every surface this setup machines should end with a finishing pass
                if let Some(u) = sim.unfinished(0.1) {
                    v["unfinished"] = json!({"area_mm2": u.area_mm2.round(), "max": round(u.max), "at": [round(u.at[0] - o.x), round(u.at[1] - o.y), round(u.at[2] - o.z)],
                        "warning": format!("{} mm² of machined part surface still carries up to {} mm of stock: only roughing reached it, no finishing pass", u.area_mm2.round(), round(u.max))});
                }
                if let Some(j) = &job {
                    job_report(j, &mut v);
                }
                if let Some(m) = &sim.machine {
                    v["machine"] = json!(m.placed.machine.model.name);
                    let skipped: Vec<String> = m.placed.overlapping.iter().map(|(a, b)| format!("{} / {}", a.short(), b.short())).collect();
                    if !skipped.is_empty() {
                        v["not_checked"] = json!({"overlap_as_modelled": skipped});
                    }
                }
                if a.get("render").and_then(|r| r.as_bool()).unwrap_or(false) || a.get("path").is_some() {
                    let png = self.render_sim(&sim, a)?;
                    if let Some(p) = a.get("path").and_then(|p| p.as_str()) {
                        super::write_out(p, &png)?;
                        v["saved"] = json!(p);
                    }
                    return Ok((v, Some(png)));
                }
                v
            }
            "render_cam" => {
                let ci = self.cam_idx(a)?;
                let (part, paths) = self.cam_build(ci)?;
                let c = self.ws.cams[ci].clone();
                let only = a.get("operation").and_then(|v| v.as_u64());
                let mut lines: Vec<Vec<DVec3>> = vec![];
                for tp in paths.iter().filter(|p| only.map(|o| o == p.op).unwrap_or(true)) {
                    let mut cur: Vec<DVec3> = vec![];
                    let mut prev = DVec3::ZERO;
                    for m in &tp.moves {
                        let q = m.end(prev);
                        match m {
                            Move::Feed(..) => {
                                if cur.is_empty() {
                                    cur.push(prev);
                                }
                                cur.push(q);
                            }
                            _ => {
                                if cur.len() > 1 {
                                    lines.push(std::mem::take(&mut cur));
                                }
                                cur.clear();
                            }
                        }
                        prev = q;
                    }
                    if cur.len() > 1 {
                        lines.push(cur);
                    }
                }
                let (lo, hi) = cam_paths::stock_box(&c, &part);
                let corner = |k: usize| DVec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][(k >> 2) & 1]);
                for (p, q) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
                    lines.push(vec![corner(p), corner(q)]);
                }
                let doc = self.studio_doc(c.studio).cloned();
                // drawn as on the machine, spindle up: the parts turned by the setup's rotation
                let turned = crate::assembly::Pose { r: part.rot.to_cols_array(), t: [0.0; 3] };
                let items: Vec<(&crate::kernel::BodyMesh, crate::assembly::Pose, [u8; 3])> = self
                    .bodies(c.studio)
                    .iter()
                    .filter(|b| c.bodies.is_empty() || c.bodies.contains(&b.id))
                    .map(|b| {
                        (
                            b,
                            turned,
                            doc.as_ref().and_then(|d| d.parts.get(&crate::doc::body_key(b.id))).and_then(|p| p.color).unwrap_or([0x9a, 0xa9, 0xba]),
                        )
                    })
                    .collect();
                // soft jaws: the jaw tab shows the jaws instead of the parts, a holding setup shows them around the part
                let jaws = if !c.jaws_of.is_empty() {
                    Some(part.tris.clone())
                } else {
                    crate::cam_jaws::jaws(&c, &part).map(|j| crate::cam_jaws::jaw_tris(&j))
                }
                .map(|t| crate::cam_jaws::body_mesh("Soft jaws", &t));
                let mut items = if c.jaws_of.is_empty() { items } else { vec![] };
                if let Some(m) = &jaws {
                    items.push((m, crate::assembly::Pose::default(), [0x6f, 0x9f, 0xd8]));
                }
                let view = a.get("view").and_then(|v| v.as_str()).unwrap_or("iso");
                let w = a.get("width").and_then(|v| v.as_u64()).unwrap_or(900).clamp(64, 4096) as u32;
                let h = a.get("height").and_then(|v| v.as_u64()).unwrap_or(700).clamp(64, 4096) as u32;
                let png = super::raster_scene(&items, &lines, view, None, w, h)?;
                if let Some(p) = a.get("path").and_then(|p| p.as_str()) {
                    super::write_out(p, &png)?;
                }
                return Ok((json!({"cam": ci, "saved": a.get("path")}), Some(png)));
            }
            "cam_template" => {
                use crate::cam_template as tpl;
                if let Some(n) = a.get("delete").and_then(|v| v.as_str()) {
                    tpl::delete(n)?;
                    json!({"deleted": n})
                } else if let Some(n) = a.get("save").and_then(|v| v.as_str()) {
                    let ci = self.cam_idx(a)?;
                    let ids: Vec<u64> = a.get("operations").and_then(|v| v.as_array()).map(|v| v.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
                    let t = tpl::from_cam(&self.ws.cams[ci], n, &ids);
                    if t.ops.is_empty() {
                        return Err("no operations to save".into());
                    }
                    let p = tpl::save(&t)?;
                    json!({"saved": t.name, "file": p.display().to_string(), "operations": t.ops.iter().map(|o| &o.name).collect::<Vec<_>>(), "tools": t.tools.iter().map(|t| &t.name).collect::<Vec<_>>()})
                } else if let Some(n) = a.get("apply").and_then(|v| v.as_str()) {
                    let ci = self.cam_idx(a)?;
                    let t = tpl::find(n)?;
                    let studio = self.ws.cams[ci].studio;
                    let sketch = self.studio_doc(studio).map(crate::cam_ui::sketch_input).unwrap_or_default().into_iter().rev().find(|s| !s.paths.is_empty()).map(|s| s.id);
                    let ids = tpl::apply(&mut self.ws.cams[ci], &t, sketch);
                    let (_, paths) = self.cam_build(ci)?;
                    let c = &self.ws.cams[ci];
                    let ops: Vec<Value> = ids
                        .iter()
                        .filter_map(|id| c.op(*id))
                        .map(|o| {
                            let tp = paths.iter().find(|p| p.op == o.id);
                            json!({"id": o.id, "name": o.name, "kind": o.kind.key(), "tool": o.tool, "time_s": tp.map(|p| p.time.round()), "warnings": tp.map(|p| p.warnings.clone()).unwrap_or_default()})
                        })
                        .collect();
                    json!({"applied": t.name, "operations": ops, "tools": c.tools.len()})
                } else {
                    json!({"templates": tpl::list().iter().map(|t| json!({"name": t.name, "operations": t.ops.iter().map(|o| format!("{} ({})", o.name, o.kind.key())).collect::<Vec<_>>(), "tools": t.tools.iter().map(|t| &t.name).collect::<Vec<_>>()})).collect::<Vec<_>>()})
                }
            }
            "cam_machine" => self.cam_machine_call(a)?,
            "cam_soft_jaws" => {
                let ci = self.cam_idx(a)?;
                if !self.ws.cams[ci].jaws_of.is_empty() {
                    return Err("this Manufacture tab machines soft jaws; give the setup that holds the part".into());
                }
                if a.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                    self.ws.cams[ci].soft_jaws = None;
                    return Ok((self.cam_info(ci)?, None));
                }
                let mut base = self.ws.cams[ci].soft_jaws.clone().unwrap_or_default();
                // a mounting preset by name (with the blank it comes with), "none", or fields over the current one
                match a.get("mount") {
                    Some(Value::String(n)) if n.trim().eq_ignore_ascii_case("none") || n.trim().is_empty() => base.mount = None,
                    Some(Value::String(n)) => {
                        let (m, w, t) = cam::jaw_mount(n).ok_or_else(|| {
                            format!("no jaw mounting \"{n}\"; presets: {}", cam::JAW_MOUNTS.iter().map(|m| m.1).collect::<Vec<_>>().join(", "))
                        })?;
                        base.mount = Some(m);
                        base.width = w;
                        base.thickness = t;
                    }
                    Some(Value::Null) => base.mount = None,
                    Some(Value::Object(m)) => base.mount = Some(overlay(&base.mount.clone().unwrap_or_default(), m, &[])?),
                    Some(_) => return Err("mount: a preset name, \"none\" or an object of fields".into()),
                    None => {}
                }
                let sj: cam::SoftJaws = overlay(&base, args, &["cam", "enabled", "machine_jaws", "print_jaws", "export_step", "mount"])?;
                self.ws.cams[ci].soft_jaws = Some(sj);
                let mut v = json!({"cam": ci});
                if a.get("print_jaws").and_then(|v| v.as_bool()).unwrap_or(false) || a.get("export_step").is_some() {
                    let (part, _) = self.cam_build(ci)?;
                    let c = self.ws.cams[ci].clone();
                    let j = crate::cam_jaws::jaws(&c, &part).ok_or("no soft jaws")?;
                    let doc = crate::cam_jaws::print_doc(&j);
                    let name = format!("{} jaws (print)", c.name);
                    self.sync();
                    let si = match self.ws.studios.iter().position(|s| s.name == name) {
                        Some(i) => {
                            self.ws.studios[i].doc = doc.clone();
                            i
                        }
                        None => {
                            self.ws.studios.push(crate::workspace::Studio { name: name.clone(), doc: doc.clone() });
                            self.ws.studios.len() - 1
                        }
                    };
                    if si == self.cur {
                        self.doc = doc.clone();
                        self.rebuild()?;
                    }
                    v["print_studio"] = json!(si);
                    if let Some(path) = a.get("export_step").and_then(|p| p.as_str()) {
                        super::make_parent(path)?;
                        self.kernel.export_blocking(&doc, "step", path.to_string()).map_err(|e| format!("can't write {path}: {e}"))?;
                        v["exported"] = json!(path);
                    }
                }
                if a.get("machine_jaws").and_then(|v| v.as_bool()).unwrap_or(false) {
                    let held = self.ws.cams[ci].clone();
                    let ji = match self.ws.cams.iter().position(|x| x.jaws_of == held.name) {
                        Some(j) => j,
                        None => {
                            let mut j = crate::cam_jaws::jaw_setup(&held);
                            let base = j.name.clone();
                            let mut n = 2;
                            while self.ws.cams.iter().any(|x| x.name == j.name) {
                                j.name = format!("{base} {n}");
                                n += 1;
                            }
                            self.ws.cams.push(j);
                            self.ws.cams.len() - 1
                        }
                    };
                    let (jp, _) = self.cam_build(ji)?;
                    let (hp, _) = self.cam_build(ci)?;
                    let off = crate::cam_jaws::zero_offset(&self.ws.cams[ji], &jp, &self.ws.cams[ci], &hp);
                    v["jaw_cam"] = json!(ji);
                    v["jaw_setup"] = self.cam_info(ji)?;
                    v["held_zero_from_jaw_zero"] = json!([round(off.x), round(off.y), round(off.z)]);
                }
                v["setup"] = self.cam_info(ci)?;
                v
            }
            "export_setup_sheet" => {
                let ci = self.cam_idx(a)?;
                let path = super::str_arg(a, "path")?;
                if let Some(j) = self.cam_job(ci, a)? {
                    let (c, part, paths, sim) = j.sim(320)?;
                    let text = crate::cam_sheet::sheet(&c, &part, &paths, Some(sim));
                    super::write_out(&path, &text)?;
                    return Ok((json!({"exported": path, "bytes": text.len(), "stations": j.stations.len(), "operations": paths.iter().filter(|p| !p.moves.is_empty()).count(), "tool_changes": j.tool_changes(), "cycle_time_s": round(j.cycle_time().round())}), None));
                }
                let (part, paths, left) = self.cam_build_from(ci)?;
                let c = &self.ws.cams[ci];
                let sim = crate::cam_sheet::new_sim(c, &part, &paths, left.as_ref());
                let text = crate::cam_sheet::sheet(c, &part, &paths, Some(sim));
                super::write_out(&path, &text)?;
                json!({"exported": path, "bytes": text.len(), "tools": c.tools.len(), "operations": paths.iter().filter(|p| !p.moves.is_empty()).count(), "cycle_time_s": round(cam_paths::cycle_time(c, &paths).round())})
            }
            "export_cam_simulation" => {
                let ci = self.cam_idx(a)?;
                let path = super::str_arg(a, "path")?;
                if let Some(d) = a.get("detail").filter(|d| *d != &Value::Bool(false)) {
                    // the high-detail result as a page, at the same detail as the pictures (about 1.5 M triangles, ~10 MB)
                    let ask = hd::Ask::parse(d)?;
                    let mut det = self.cam_detail(ci, &ask)?;
                    let range = d.get("range").and_then(|c| c.as_f64()).unwrap_or(0.05).max(1e-4);
                    let title = format!("{} · high detail", self.ws.cams[ci].name);
                    let colour = d.get("colour").and_then(|c| c.as_str()).unwrap_or("deviation");
                    let text = hd::page(&mut det, &title, colour, range)?;
                    super::write_out(&path, &text)?;
                    let mut v = det.summary.clone();
                    v["exported"] = json!(path);
                    v["bytes"] = json!(text.len());
                    return Ok((v, None));
                }
                let res = a.get("resolution").and_then(|v| v.as_u64()).unwrap_or(500).clamp(50, 2000) as usize;
                if let Some(j) = self.cam_job(ci, a)? {
                    let (c, part, paths, sim) = j.sim(res)?;
                    let moves = sim.total();
                    let text = crate::cam_web::page(&c, &part, &paths, sim)?;
                    super::write_out(&path, &text)?;
                    return Ok((json!({"exported": path, "bytes": text.len(), "moves": moves, "stations": j.stations.len(), "operations": paths.iter().filter(|p| !p.moves.is_empty()).count(), "tool_changes": j.tool_changes(), "cycle_time_s": round(j.cycle_time().round())}), None));
                }
                let (part, paths, left) = self.cam_build_from(ci)?;
                let c = &self.ws.cams[ci];
                let sim = crate::cam_web::new_sim(c, &part, &paths, left.as_ref(), res)?;
                let moves = sim.total();
                let text = crate::cam_web::page(c, &part, &paths, sim)?;
                super::write_out(&path, &text)?;
                json!({"exported": path, "bytes": text.len(), "moves": moves, "operations": paths.iter().filter(|p| !p.moves.is_empty()).count(), "cycle_time_s": round(cam_paths::cycle_time(c, &paths).round())})
            }
            "export_gcode" => {
                let ci = self.cam_idx(a)?;
                if let Some(p) = a.get("post").and_then(|p| p.as_str()) {
                    if !cam::POSTS.iter().any(|x| x.0 == p) {
                        return Err("post: grbl, linuxcnc, fanuc or mach3".into());
                    }
                    self.ws.cams[ci].post = p.to_string();
                }
                let path = super::str_arg(a, "path")?;
                // the very toolpaths that are posted, simulated: a program goes out only when that is clean
                let res = a.get("resolution").and_then(|v| v.as_u64()).unwrap_or(500).clamp(50, 2000) as usize;
                if let Some(j) = self.cam_job(ci, a)? {
                    // a job: the whole program's combined simulation gates it the same way
                    let (jc, jpart, jpaths, sim) = self.job_sim(&j, res)?;
                    let o = cam_paths::work_origin(&jc, &jpart);
                    let names = |id: u64| jc.op(id).map(|o| o.name.clone()).unwrap_or_default();
                    let problems: Vec<Value> = sim
                        .events
                        .iter()
                        .map(|e| json!({"kind": e.kind.key(), "what": if e.what.is_empty() { e.kind.label() } else { e.what.as_str() }, "operation": names(e.op), "op_id": e.op, "at": [round(e.at[0] - o.x), round(e.at[1] - o.y), round(e.at[2] - o.z)], "depth": round(e.depth)}))
                        .collect();
                    let all: Vec<Toolpath> = j.stations.iter().flat_map(|s| s.paths.iter().cloned()).collect();
                    let hash = crate::cam_verify::toolpath_hash(&all);
                    let allow = a.get("allow_problems").and_then(|v| v.as_bool()).unwrap_or(false);
                    let first: Vec<String> = problems.iter().take(5).map(|p| format!("{} in '{}' at {} ({} mm)", p["what"].as_str().unwrap_or(""), p["operation"].as_str().unwrap_or(""), p["at"], p["depth"])).collect();
                    let (path, line) = crate::cam_verify::gate(problems.len(), &first, allow, &path, hash)?;
                    let text = crate::cam_verify::stamped(&j.gcode(), &line);
                    super::write_out(&path, &text)?;
                    let cams: Vec<&cam::Cam> = j.stations.iter().map(|s| &s.cam).collect();
                    let mut warnings = crate::cam_job::check(&cams);
                    for s in &j.stations {
                        warnings.extend(s.paths.iter().flat_map(|p| p.warnings.iter().map(move |w| format!("{}: {}: {w}", s.cam.name, s.cam.op(p.op).map(|o| o.name.as_str()).unwrap_or("?")))));
                    }
                    let stations: Vec<Value> = j.stations.iter().map(|s| json!({"setup": s.cam.name, "work_offset": format!("G{}", 53 + s.cam.wcs() as u32)})).collect();
                    let order: Vec<Value> = j.order.iter().map(|&(si, pi)| {
                        let s = &j.stations[si];
                        json!([s.cam.name, s.cam.op(s.paths[pi].op).map(|o| o.name.clone()).unwrap_or_default()])
                    }).collect();
                    let mut v = json!({"exported": path, "lines": text.lines().count(), "stations": stations, "order": order, "tool_changes": j.tool_changes(), "cycle_time_s": round(j.cycle_time().round()), "warnings": warnings,
                        "sim": {"ok": problems.is_empty(), "problems": problems.len(), "hash": format!("{hash:016x}")}});
                    v["air_time"] = crate::cam_sim::time_split(&jc, &jpaths, &sim.air, j.cycle_time()).json();
                    if !problems.is_empty() {
                        v["unsafe"] = json!(format!("written as {path} with an UNSAFE header: {} simulation problem(s); do not run it", problems.len()));
                        v["problems"] = json!(problems);
                    }
                    return Ok((v, None));
                }
                let (part, paths, sim, left) = self.cam_sim_left(ci, res)?;
                let c = &self.ws.cams[ci];
                let problems = self.sim_problems(ci, &part, &sim);
                let found = Self::found_outline(c, &part, left.as_ref());
                let hash = crate::cam_verify::toolpath_hash(&paths);
                let allow = a.get("allow_problems").and_then(|v| v.as_bool()).unwrap_or(false);
                let first: Vec<String> = problems.iter().take(5).map(|p| format!("{} in '{}' at {} ({} mm)", p["what"].as_str().unwrap_or(""), p["operation"].as_str().unwrap_or(""), p["at"], p["depth"])).collect();
                let (path, line) = crate::cam_verify::gate(problems.len(), &first, allow, &path, hash)?;
                let text = crate::cam_verify::stamped(&crate::cam_ui::gcode_found(c, &part, &paths, found), &line);
                super::write_out(&path, &text)?;
                let warnings: Vec<String> =
                    paths.iter().flat_map(|p| p.warnings.iter().map(move |w| format!("{}: {w}", c.op(p.op).map(|o| o.name.as_str()).unwrap_or("?")))).collect();
                let mut v = json!({"exported": path, "lines": text.lines().count(), "post": c.post, "cycle_time_s": round(cam_paths::cycle_time(c, &paths).round()), "warnings": warnings,
                    "sim": {"ok": problems.is_empty(), "problems": problems.len(), "hash": format!("{hash:016x}")}});
                v["air_time"] = crate::cam_sim::time_split(c, &paths, &sim.air, cam_paths::cycle_time(c, &paths)).json();
                if let Some((a, b)) = found {
                    v["find_stock"] = json!(format!("Find stock looks for {} x {}: the stock the setups before leave where the probe touches its sides (the setup's box is bigger or smaller there)", round(b.x - a.x), round(b.y - a.y)));
                }
                if !problems.is_empty() {
                    v["unsafe"] = json!(format!("written as {path} with an UNSAFE header: {} simulation problem(s); do not run it", problems.len()));
                    v["problems"] = json!(problems);
                }
                v
            }
            "verify_gcode" if a.get("detail").is_some_and(|d| d != &Value::Bool(false)) => {
                // the high-detail simulation of the program as posted: what it leaves, against the design
                if a.get("programs").is_some() {
                    return Err("detail reads one program: give cam and path, not programs".into());
                }
                let ci = self.cam_idx(a)?;
                let path = super::str_arg(a, "path")?;
                let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
                let d = &a["detail"];
                let ask = hd::Ask::parse(d)?;
                let parts = self.program_parts(ci, &text)?;
                let mut det = self.cam_detail_from(ci, &ask, Some(&parts))?;
                let mut v = det.summary.clone();
                v["program"] = json!(path);
                // which setups' moves came from the program (the others are their toolpaths)
                let setups: Vec<String> = v["setups"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                v["from_program"] = json!(setups.iter().filter(|n| parts.iter().any(|p| &p.0 == *n)).collect::<Vec<_>>());
                v["stamp_clean"] = json!(crate::cam_verify::read_stamp(&text).map(|s| s.0));
                let colour = d.get("colour").and_then(|c| c.as_str()).unwrap_or("deviation");
                let range = d.get("range").and_then(|c| c.as_f64()).unwrap_or(0.05).max(1e-4);
                if let Some(p) = a.get("page").and_then(|p| p.as_str()) {
                    let title = format!("{} · {} · high detail", self.ws.cams[ci].name, std::path::Path::new(&path).file_name().and_then(|f| f.to_str()).unwrap_or("program"));
                    let html = hd::page(&mut det, &title, colour, range)?;
                    super::write_out(p, &html)?;
                    v["page"] = json!(p);
                }
                if let Some(p) = a.get("picture").and_then(|p| p.as_str()) {
                    let view = a.get("view").and_then(|v| v.as_str()).unwrap_or("iso");
                    let w = a.get("width").and_then(|v| v.as_u64()).unwrap_or(900).clamp(64, 4096) as u32;
                    let h = a.get("height").and_then(|v| v.as_u64()).unwrap_or(700).clamp(64, 4096) as u32;
                    let png = hd::picture(&mut det, view, colour, range, w, h)?;
                    super::write_out(p, &png)?;
                    v["picture"] = json!(p);
                    return Ok((v, Some(png)));
                }
                v
            }
            "verify_gcode" => self.verify_call(a)?,
            _ => return self.fea_call(name, a),
        };
        Ok((v, None))
    }

    /// A simulation's problems, as `simulate_cam` lists them.
    /// `verify_gcode`: one program (`cam`, `path`, `stations`), or several (`programs`: a list of those, with the
    /// call's `resolution` unless one gives its own), their simulations run side by side.
    fn verify_call(&mut self, a: &Value) -> R<Value> {
        let Some(list) = a.get("programs") else {
            let mut v = self.verify_prepare(a)?;
            v.sim.run_to(usize::MAX, usize::MAX);
            return Ok(self.verify_finish(v));
        };
        let list = list.as_array().filter(|l| !l.is_empty()).ok_or("programs: a list of {cam, path, stations}")?;
        if a.get("path").is_some() || a.get("cam").is_some() {
            return Err("give either programs or one program's cam and path".into());
        }
        // read back and set up one after another (the setups are built once and shared), then simulated at the
        // same time: each simulation is the same as on its own
        let mut runs = vec![];
        for p in list {
            let mut p = p.as_object().cloned().ok_or("programs: each one {cam, path, stations}")?;
            if let (Some(r), false) = (a.get("resolution"), p.contains_key("resolution")) {
                p.insert("resolution".into(), r.clone());
            }
            runs.push(self.verify_prepare(&Value::Object(p))?);
        }
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(runs.len());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let cells: Vec<std::sync::Mutex<Option<VerifyRun>>> = runs.into_iter().map(|r| std::sync::Mutex::new(Some(r))).collect();
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(c) = cells.get(i) else { break };
                    let mut g = c.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(r) = g.as_mut() {
                        r.sim.run_to(usize::MAX, usize::MAX);
                    }
                });
            }
        });
        let results: Vec<Value> = cells.into_iter().filter_map(|c| c.into_inner().unwrap_or_else(|e| e.into_inner())).map(|r| self.verify_finish(r)).collect();
        let ok = results.iter().all(|r| r["ok"].as_bool().unwrap_or(false));
        Ok(json!({"ok": ok, "programs": results}))
    }

    /// A program read back with its setup (or its job's), and its simulation set up but not run.
    fn verify_prepare(&mut self, a: &Value) -> R<VerifyRun> {
        let ci = self.cam_idx(a)?;
        let path = super::str_arg(a, "path")?;
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
        let res = a.get("resolution").and_then(|v| v.as_u64()).unwrap_or(500).clamp(50, 2000) as usize;
        if let Some(j) = self.cam_job(ci, a)? {
            // a job's program: each station's stretch read back with that station's setup, then the
            // combined simulation (both stations on the machine), as export_gcode gated it
            let mut items: Vec<(usize, Toolpath)> = vec![];
            for (si, chunk) in j.split_program(&text) {
                let s = &j.stations[si];
                let o = cam_paths::work_origin(&s.cam, &s.part);
                let stock = cam_paths::stock_box(&s.cam, &s.part);
                let safe = stock.1.z.max(s.part.hi.z) + 25.0;
                items.extend(crate::cam_verify::parse(&chunk, &s.cam, o, safe)?.into_iter().map(|tp| (si, tp)));
            }
            let moves: usize = items.iter().map(|(_, p)| p.moves.len()).sum();
            let placed = j.place(items);
            let (jc, jpart, _, sim) = j.sim_with(placed, res)?;
            let all: Vec<Toolpath> = j.stations.iter().flat_map(|s| s.paths.iter().cloned()).collect();
            let now = crate::cam_verify::toolpath_hash(&all);
            return Ok(VerifyRun { ci, path, text, moves, now, sim, part: jpart, job: Some((jc, j.stations.len())), lines: vec![] });
        }
        let (part, paths, left) = self.cam_build_from(ci)?;
        let c = self.ws.cams[ci].clone();
        let o = cam_paths::work_origin(&c, &part);
        let stock = cam_paths::stock_box(&c, &part);
        let safe = stock.1.z.max(part.hi.z) + 25.0;
        let (read, lines) = crate::cam_verify::parse_lines(&text, &c, o, safe)?;
        let mut sim = Sim::new(&c, &part, stock, &read, res);
        if let Some(m) = &left {
            sim.start_from(m);
        }
        if !c.machine.model.is_empty() {
            let l = crate::cam_vise::machine_for(&c)?;
            let placed = std::sync::Arc::new(Sim::place_machine(&c, &part, stock, l));
            sim.set_machine(&c, &part, placed);
        }
        crate::cam_sim_saves::keep_ops(&mut sim, &c, &read, 0);
        let now = crate::cam_verify::toolpath_hash(&paths);
        let moves: usize = read.iter().map(|p| p.moves.len()).sum();
        Ok(VerifyRun { ci, path, text, moves, now, sim, part, job: None, lines })
    }

    /// The result of a program's check once its simulation has run.
    fn verify_finish(&self, v: VerifyRun) -> Value {
        let problems = match &v.job {
            Some((jc, _)) => {
                let o = cam_paths::work_origin(jc, &v.part);
                let names = |id: u64| jc.op(id).map(|o| o.name.clone()).unwrap_or_default();
                v.sim
                    .events
                    .iter()
                    .map(|e| json!({"kind": e.kind.key(), "what": if e.what.is_empty() { e.kind.label() } else { e.what.as_str() }, "operation": names(e.op), "op_id": e.op, "at": [round(e.at[0] - o.x), round(e.at[1] - o.y), round(e.at[2] - o.z)], "depth": round(e.depth)}))
                    .collect()
            }
            None => self.sim_problems(v.ci, &v.part, &v.sim),
        };
        // where in the program each problem is
        let mut problems = problems;
        for (p, e) in problems.iter_mut().zip(&v.sim.events) {
            if let Some(l) = v.lines.get(e.step) {
                p["line"] = json!(l);
            }
        }
        let stamp = crate::cam_verify::read_stamp(&v.text);
        let stamp_v = match stamp {
            None => json!("none: not posted through the checked export"),
            Some((ok, h)) => json!({"says_ok": ok, "hash": h.map(|h| format!("{h:016x}")), "matches_the_setup_now": h == Some(v.now)}),
        };
        let ok = problems.is_empty() && stamp.map(|s| s.0).unwrap_or(false);
        match v.job {
            Some((_, stations)) => json!({"ok": ok, "path": v.path, "stations": stations, "moves_read": v.moves, "problems": problems, "stamp": stamp_v,
                "note": "a job's program: each station's moves read back with its own setup and simulated together on the machine"}),
            None => json!({"ok": ok, "path": v.path, "moves_read": v.moves, "problems": problems, "stamp": stamp_v,
                "note": "the program's own moves simulated on the setup's stock (pauses, dwells and other edits included); the stamp's hash matches when the setup still makes the same toolpaths"}),
        }
    }

    fn sim_problems(&self, ci: usize, part: &Part, sim: &Sim) -> Vec<Value> {
        let c = &self.ws.cams[ci];
        let o = cam_paths::work_origin(c, part);
        let names = |id: u64| c.op(id).map(|o| o.name.clone()).unwrap_or_default();
        sim.events
            .iter()
            .map(|e| json!({"kind": e.kind.key(), "what": if e.what.is_empty() { e.kind.label() } else { e.what.as_str() }, "operation": names(e.op), "op_id": e.op, "at": [round(e.at[0] - o.x), round(e.at[1] - o.y), round(e.at[2] - o.z)], "depth": round(e.depth)}))
            .collect()
    }

    fn render_sim(&self, sim: &Sim, a: &Value) -> R<Vec<u8>> {
        let (tris, cls) = sim.mesh(300);
        let n = cls.iter().copied().max().unwrap_or(0) as usize + 1;
        let mut meshes: Vec<crate::kernel::BodyMesh> = (0..n).map(|_| crate::kernel::BodyMesh::default()).collect();
        for (t, cl) in tris.iter().zip(cls) {
            let m = &mut meshes[cl as usize];
            for p in t {
                // as the machine sees it: the side being cut faces up
                let q = *p;
                let i = m.positions.len() as u32 / 3;
                m.positions.extend([q.x as f32, q.y as f32, q.z as f32]);
                m.normals.extend([0.0, 0.0, 1.0]);
                m.indices.push(i);
            }
            m.tri_face.push(0);
        }
        for m in meshes.iter_mut() {
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for p in m.positions.chunks(3) {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k] as f64);
                    hi[k] = hi[k].max(p[k] as f64);
                }
            }
            m.bbox = [lo, hi];
        }
        let items: Vec<(&crate::kernel::BodyMesh, crate::assembly::Pose, [u8; 3])> = meshes
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.indices.is_empty())
            .map(|(k, m)| (m, crate::assembly::Pose::default(), crate::cam_sim::class_rgb(k as u8)))
            .collect();
        let view = a.get("view").and_then(|v| v.as_str()).unwrap_or("iso");
        let w = a.get("width").and_then(|v| v.as_u64()).unwrap_or(900).clamp(64, 4096) as u32;
        let h = a.get("height").and_then(|v| v.as_u64()).unwrap_or(700).clamp(64, 4096) as u32;
        let marks: Vec<Vec<DVec3>> = sim
            .events
            .iter()
            .map(|e| {
                let p = DVec3::from(e.at);
                vec![p - DVec3::X * 2.0, p + DVec3::X * 2.0, p, p - DVec3::Y * 2.0, p + DVec3::Y * 2.0]
            })
            .collect();
        super::raster_scene(&items, &marks, view, None, w, h)
    }
}

pub fn tools() -> Vec<Value> {
    let obj = |props: Value, req: &[&str]| json!({"type": "object", "properties": props, "required": req});
    vec![
        json!({"name": "create_cam", "description": "Add a Manufacture (CAM) tab (a setup) for 2.5D and 3D milling of a Part Studio's parts. Optional: name, studio (default the active one), bodies [[f,i],…] (default every visible part), orient (which part side faces the spindle: top, bottom, front, back, left, right), tilt [about X, about Y] (degrees, 3+2 positioning after orient: an angle block, a tilting vise or a compound-angle bore), axis [x, y, z] (instead of orient and tilt: the part direction that points up at the spindle, e.g. a bore's axis), origin (work zero: stock_top_corner (default), stock_top_center, stock_bottom_corner, part_top_corner, model), stock {side, top, bottom (margins mm), size [x,y,z] (fixed size instead), standard_size (true: size it from the part's stock settings: the smallest standard plate or bar, or its bounding box plus allowances), material (Aluminium, Brass, Mild steel, Stainless steel, Plastic, Hardwood, Softwood / MDF, Foam)}, post (grbl, linuxcnc, fanuc, mach3), clearance, retract, max_rpm, min_rpm (slowest useful spindle speed, e.g. 12000 for a high-speed spindle that loses torque below it: suggested speeds stay above it and slower tools get a warning), rapid_rate, machine (a preset name: \"Desktop router (3018 class)\", \"Hobby router, 600 × 400\", \"Large router, 1200 × 1200\", \"Shapeoko 4 XXL\", \"Carbide 3D Nomad 3\", \"Tormach PCNC 440\", \"Tormach 770M\", \"Haas Mini Mill\", \"Haas VF-2\", \"Generic VMC\"; or {travel [x,y,z], max_feed, rapid_z, tool_changer (default false), spin_up (seconds to wait after M3, default 5 for a VFD spindle), model (a machine from cam_machine: the simulation shows and checks the machine itself)}: toolpaths are checked against travel and feed, and without a tool changer the G-code stops with M0 and an operator message at tool changes), coolant (auto (default: flood for metal stock, off for wood, plastic and foam), off, flood, mist: for the tools that don't set their own), arcs (default true: write G2/G3 arcs where the toolpath runs along circles; false = only straight G1 lines), fixtures ([{name, min [x,y,z], max [x,y,z]}, …]: clamps, vise jaws and screws as boxes in work coordinates; every toolpath lifts over them with clearance and the simulation reports any hit; replaces the whole list), fixture_clearance (mm over a fixture's top the toolpaths lift to, default the retract (at least 1): e.g. 0.3 lets walls be cut down to just over low vise jaws), probe {mode: off | plate (after each tool is loaded, probe a touch plate on the work and set the work Z zero: plate_at [x,y,z] work coordinates with z the surface under it, plate_thickness) | setter (measure each tool on a fixed tool setter and set its length offset against the first tool; LinuxCNC, Mach3, Fanuc only: setter [x,y,z] machine coordinates, z where probing starts), travel, fast, slow (mm/min)}, post_text {header, tool_change (replaces the standard tool change), footer}: your own G-code lines with placeholders {tool} {name} {desc} {diameter} {rpm} {program} {setup}, rcnc {require_guard (an (RCNC REQUIRE_GUARD) line: rcnc refuses Cycle Start unless its bog guard is armed), record_audio, speed_dwell (seconds in air after each spindle start or speed change, default 3, 0 none), stock_note (a (STOCK ...) line under the title: the measured stock it is for), vise (left | right: Find stock from the vise location rcnc saved, VISE=1 / -1; X from the saved jaw, no jog), jaw_at (work X of the fixed jaw face, JAWAT=; default from the fixtures, written only where it is not the stock side)}: requests only the rcnc post writes, vise {station (a vise station of the machine model, cam_machine vise), width (what the jaws close on; default the stock box X for fresh stock, the part X for a setup that follows), shim (mm), shims [{name, min [x,y], max [x,y]}] (strips under the work, work X/Y)}: the jaws and shims become fixtures, the fixture clearance and on_table come from the station, rcnc Find stock uses the saved vise location (VISE=, JAWAT=), and the simulation closes the model's moving jaw on the work (null: none), follows (name of an earlier Manufacture tab: this setup starts from the stock that one leaves, e.g. orient bottom to machine the back after flipping; it takes that setup's stock, tools and machine), with ([setup names]: machine these setups in the same program as this one, each at its own station on the machine with its own on_table and work_offset: this setup leads the job; export_gcode, simulate_cam, export_setup_sheet and export_cam_simulation on it do the whole job, tools grouped across stations), save_machine (true: also keep this setup's machine settings (post, spindle, machine, coolant, probing, custom G-code) in ~/.config/cad-rust-app/machine.json as the user's machine). The machine settings not given come from the document's last setup, else from the saved machine. Returns the cam index and cam_info. Heights and points in CAM tools are work coordinates (relative to the work zero).", "inputSchema": obj(json!({"name": {"type": "string"}, "studio": {"type": "integer"}, "bodies": {"type": "array"}, "orient": {"type": "string"}, "tilt": {"type": "array"}, "axis": {"type": "array"}, "origin": {"type": "string"}, "stock": {"type": "object"}, "post": {"type": "string"}, "clearance": {"type": "number"}, "retract": {"type": "number"}, "fixture_clearance": {"type": "number"}, "work_offset": {"type": "integer"}, "with": {"type": "array"}, "max_rpm": {"type": "number"}, "min_rpm": {"type": "number"}, "rapid_rate": {"type": "number"}, "machine": {}, "arcs": {"type": "boolean"}, "fixtures": {"type": "array"}, "probe": {"type": "object"}, "post_text": {"type": "object"}, "rcnc": {"type": "object"}, "vise": {}, "follows": {"type": "string"}, "coolant": {"type": "string"}, "save_machine": {"type": "boolean"}, "on_table": {"type": "array"}}), &[])}),
        json!({"name": "edit_cam", "description": "Change a Manufacture tab's setup (same fields as create_cam).", "inputSchema": obj(json!({"cam": {"type": "integer"}, "name": {"type": "string"}, "studio": {"type": "integer"}, "bodies": {"type": "array"}, "orient": {"type": "string"}, "tilt": {"type": "array"}, "axis": {"type": "array"}, "origin": {"type": "string"}, "stock": {"type": "object"}, "post": {"type": "string"}, "clearance": {"type": "number"}, "retract": {"type": "number"}, "fixture_clearance": {"type": "number"}, "work_offset": {"type": "integer"}, "with": {"type": "array"}, "max_rpm": {"type": "number"}, "min_rpm": {"type": "number"}, "machine": {}, "rcnc": {"type": "object"}, "vise": {}, "follows": {"type": "string"}, "coolant": {"type": "string"}, "save_machine": {"type": "boolean"}, "on_table": {"type": "array"}}), &["cam"])}),
        json!({"name": "import_tool_library", "description": "Import a tool library file into the user's library (My tools): a Fusion 360 tool library (.json export or .tools) or a tools.json from this app. Tools keep their geometry, holder, tool number and the first feeds-and-speeds preset; entries of the same name are replaced; holders, probes and unsupported types are skipped. With cam, also add every imported tool to that Manufacture tab. Returns the imported tools.", "inputSchema": obj(json!({"path": {"type": "string"}, "cam": {"type": "integer"}, "material": {"type": "string"}}), &["path"])}),
        json!({"name": "cam_tool_library", "description": "List the tool library (the user's tools and built-in presets): flat, ball, bull, tapered_ball, chamfer, engrave, slot, thread_mill, face_mill, drill, spot_drill, center_drill, tap, reamer. Filter by kind and/or search words (e.g. '6 flat', 'M5').", "inputSchema": obj(json!({"kind": {"type": "string"}, "search": {"type": "string"}}), &[])}),
        json!({"name": "cam_tool", "description": "Add a tool to a Manufacture tab: preset (a library search such as 'Ø6 flat end mill' or 'M5 × 0.8 tap'; 'touch probe' for probe operations: diameter = the stylus ball, feed = the search feed, plunge_feed = the slow second touch) and/or kind plus any fields to override: number, name, diameter, corner_radius, tip_diameter, angle (included; per side for tapered_ball; for dovetail the flank's angle from the bottom face, e.g. 45 or 60), flute_length, stickout, shank_diameter, holder_diameter, holder (a preset: \"ER11 collet, router spindle Ø52\", \"ER11 collet chuck\", \"ER16 collet chuck\", \"ER20 collet, router spindle Ø80\", \"ER20 collet chuck\", \"ER25 collet chuck\", \"ER32 collet chuck\", \"Shrink-fit holder Ø6\", \"Shrink-fit holder Ø12\", \"Side-lock (Weldon) holder\"; or an outline [[diameter, height], …] from the holder's bottom face up, for collision checks), flutes, pitch, cutting_width, neck_diameter, neck_length (how far the neck reaches up from the tip before the full shank; 0 = up to the holder), material (carbide/hss/cobalt), coolant (auto = the setup's (default), off, flood, mist; true = flood), tapping_head (taps: held in a self-reversing tapping head, so the G-code feeds in and out with the spindle running forward, no G84 or spindle reversal: the way to tap on a high-speed spindle), reverse_ratio (the head's reverse ratio, default 1.75: it pulls out that much faster), rpm (capped at the setup's max_rpm when posted, with the feeds scaled to match), feed, plunge_feed (mm/min), stepdown, stepover (fraction of Ø). Feeds and speeds are suggested for the stock material. With id: edit that tool, or delete:true. Returns the tool with its id.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "preset": {"type": "string"}, "kind": {"type": "string"}, "id": {"type": "integer"}, "delete": {"type": "boolean"}, "diameter": {"type": "number"}}), &["cam"])}),
        json!({"name": "cam_op", "description": "Add (kind) or edit (id) an operation; delete:true removes it. kind: face (top of stock down to the part top; passes along X, or along Y with angle 90), clear (rough all stock around the part, level by level), pocket (closed pockets with floors, spiral out), contour (outline; side outside/inside/both; tabs, tab_width, tab_height; breakthrough for cut-outs; lead = radius of arcs onto and off the wall instead of ramping, 0 = ramp (default half the tool's Ø; smaller arcs are tried where it doesn't fit; the tool comes down on the far half of the arc, clear of the wall); overlap = mm the pass runs on past its start before leading off, default 1.5; finish_lap = with leave 0, the lap before the last stays this far out so the last takes almost nothing, default 0.03, 0 = none; spring_pass true = the last lap once more; seam [x,y] = start and end on the side nearest this work point, default the middle of the longest straight side; max_engagement = most any pass takes radially, fraction of Ø, default 0.25: where the stock (what earlier ops left, else the block) reaches further out, extra passes outside the wall take it down first, skipping air, and the op warns when it can't keep under it (rough with adaptive then); slot mills cut at bottom with slot_depth; dovetail: with chamfer > 0 (default 0.5) a back chamfer of that width under the edge at bottom (e.g. the underside of a through hole or of the part's bottom edge), the tip below it so the chamfer sits mid-flank, the head coming in from the side; chamfer 0 cuts a dovetail slot_depth into the wall at bottom), chamfer (top edges; chamfer width; tip_offset = how far the tip goes below the chamfer so it cuts higher up the cone, default 1 mm, less if the cone is too narrow; chamfer mill/V-bit/spot drill), drill (drill/spot/center drill/reamer; peck, dwell), bore (helical with an end mill), thread (thread mill; thread_diameter, pitch, left_hand), tap; 3D: adaptive (roughing at constant engagement: passes follow the cleared area out a stepover at a time, links at depth through cleared ground at max feed; stepover = optimal load, fraction of Ø, default 0.1, narrowed on deep levels to keep within what the tool takes (the op warns); trochoid = radius of the helix into material that can't be reached from the side, mm, 0 = 40% of Ø; big stepdown; chip_thinning true raises the cutting feed for radial chip thinning at that thin cut, at most ×1.5), parallel (finishing along lines at angle degrees), waterline (finishing at constant Z; stepdown), scallop (finishing with constant 3D stepover), pencil (clean up inside corners and fillets a bigger tool left material in, with a small ball mill; ref_diameter = that bigger tool as a ball, default the smallest bigger tool used before), trace (follow the curves of sketches depth mm below the part's surface, in passes of stepdown: engraved lines or cutting along a drawing; closed shapes on the line (side both, default) or beside them (outside/inside, offset by the tool radius + leave)), vcarve (carve the closed shapes of sketches, e.g. text, with a V-bit or chamfer mill, deeper where they are wider so walls meet in sharp corners; depth = deepest cut, 0 = as deep as the cone goes; stepover fraction of Ø, default 0.02). trace and vcarve take sketches: [sketch feature id or name, …] (default the latest sketch; cam_info lists them). deburr (chamfer every sharp convex edge in 3D with a chamfer mill/V-bit; chamfer width; edge_angle; edges [[x,y,z],…] work-coordinate points on the edges to do, default all). probe (with a touch probe tool, kind probe: find the stock or the part and set the work zero (G54) from it; probing {cycle: z (the top; sets Z) | edge (side: left, right, front, back; sets X or Y) | corner (side: front_left, front_right, back_left, back_right; sets X and Y, with_z true also touches the top for Z; inset = mm from the corner the sides are touched) | bore (middle of a round hole: the part's hole nearest at [x,y], else the biggest; or size = its diameter with at its middle; sets X Y) | boss (middle from four outside touches: the stock block, or with on_part the part's round boss nearest at (else its outline), or size + at), on_part (false: the stock's faces, true: the part's), depth (mm below the top the ball touches walls), clearance (start gap mm), overtravel (mm past the expected surface)}; the setup's work zero decides the values set, e.g. corner front_left on a stock_top_corner setup sets X0 Y0; the post writes G31 (Mach3, rcnc, Fanuc) or G38.2 (LinuxCNC, GRBL) touches, fast then slow at the probe's feed and plunge_feed, and G10 L2 P1 with the readings; GRBL can only do z, edge and corner). rest:true makes clear, pocket, adaptive and finishing ops cut only the material the operations before them (and earlier setups) left, skipping air; it is on by default for roughing after roughing, and in a setup that follows another every such op starts from that setup's leftover stock. Finishing ops take slope_min/slope_max (degrees from horizontal) to split steep and shallow areas, leave, bottom (lowest Z) and top (highest Z the tool tip cuts at), and boundary: [sketch id or name, …] whose closed shapes the tool centre stays inside, seen from above (null or [] = the whole part); give one to finish a single feature, or every face in the slope range anywhere on the part is cut too (a 45° chamfer, the edges of holes and pockets). tool: id or tool number (default: the first suitable tool). Optional: top, bottom (work Z; default from the part), stepdown, stepover (fraction of Ø), leave, leave_floor, climb, ramp_angle, rpm / feed / plunge_feed (this operation's own spindle speed and feeds in place of the tool's, e.g. calibration passes that change one thing at a time with one tool; null = the tool's), at [x,y] (only that pocket/hole), points [[x,y],…] (explicit hole positions; need bottom), hole_min, hole_max (diameter range), breakthrough, coolant, suppressed, name, pause (a stop for the operator before the operation with this message: tool up, spindle and coolant off, M0; e.g. blow the chips out before a finish or before Find bores). Returns the op with time and warnings.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "kind": {"type": "string"}, "id": {"type": "integer"}, "tool": {"type": "integer"}, "delete": {"type": "boolean"}}), &["cam"])}),
        json!({"name": "cam_info", "description": "A Manufacture tab's setup, stock and part extents (work coordinates), the work zero and what the operator does before running (setup_notes), tools, operations with times and warnings, the holes found in the part, the cycle time, errors (things likely to break a tool, e.g. tapping below the spindle's min_rpm) and hints (operation order and work holding).", "inputSchema": obj(json!({"cam": {"type": "integer"}}), &["cam"])}),
        json!({"name": "simulate_cam", "description": "For a setup that leads a job (create_cam with), the whole job: every station in one run/program/page/sheet, results per station; stations [names] keeps only those (e.g. op 1 alone for the first cycle). Run all toolpaths on a height map of the stock and report problems: rapid moves into stock, shank or holder hitting material, cuts into the part (gouges), overloads, and chamfer cuts (chamfer and deburr ops, chamfer mills) that take a wider chamfer in one pass than the machine's max_chamfer_cut (default 0.75 mm; kind chamfer_overload, one per operation at its biggest cut, depth = that chamfer width), with where and how deep. render:true (or path) returns a PNG of the machined stock (view as in render; red = gouge, crosses mark problems). resolution: cells along the longer stock side (default 500).", "inputSchema": obj(json!({"cam": {"type": "integer"}, "stations": {"type": "array"}, "render": {"type": "boolean"}, "path": {"type": "string"}, "view": {"type": "string"}, "resolution": {"type": "integer"}, "width": {"type": "integer"}, "height": {"type": "integer"}, "detail": {"type": "object"}}), &["cam"])}),
        json!({"name": "render_cam", "description": "PNG of the part with the stock box and the cutting moves (blue) of all operations, or of one (operation: id).", "inputSchema": obj(json!({"cam": {"type": "integer"}, "operation": {"type": "integer"}, "view": {"type": "string"}, "width": {"type": "integer"}, "height": {"type": "integer"}, "path": {"type": "string"}}), &["cam"])}),
        json!({"name": "cam_template", "description": "Operation templates, kept for the user across documents. No arguments: list them. save: name (with cam; operations [ids], default every operation that isn't suppressed) saves the operations and their tools, leaving out what belongs to the part (top/bottom heights, at, points, edges, sketches). apply: name (with cam) adds the template's operations to that setup, reusing its tools where one is the same cutter and adding the others; trace/vcarve follow the latest sketch. delete: name.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "save": {"type": "string"}, "apply": {"type": "string"}, "delete": {"type": "string"}, "operations": {"type": "array"}}), &[])}),
        json!({"name": "cam_soft_jaws", "description": "Hold a setup's part in soft jaws: vise jaw blanks with a pocket machined to the part's outline below the jaw tops (plus clearance, with reliefs in corners the cutter can't reach), usually for the flipped second setup (follows). The vise closes along Y. The jaws act as fixtures (toolpaths lift over them, the simulation reports hits) and the setup warns when the part is narrower than the gap, the jaws are too thin, or the stock the earlier setup leaves doesn't fit the pocket. Fields (mm, any subset): width, thickness, height (each blank: along the vise, front to back, height; default 150 × 25 × 40), grip (how deep the part sits, default 6), gap (between the jaw faces while the pocket is cut, default 4), clearance (default 0.05), cutter (end mill diameter for the pocket and its reliefs, default 6), material (jaw material), printed (true: 3D printed jaws, no cutter reliefs; use about 0.15 clearance), one_piece (printed only: one block in between the vise jaws, sitting on the vise bed and squeezed round the part, instead of two jaws, no screw holes; gap is then the slit down its middle (about 1), web how far above the bottom the slit stops (default 1.5, 0 for two halves) and flare the radius of the rounds where it opens at the ends (default 5); height is from the vise bed to the block top). mount: how the jaws bolt into the vise, as a preset name (\"gen3_insert_bar\": in place of the Gen3 Smooth Insert Bars of an M12 dual-station vise, 95.5 × 12.7 jaws with four counterbored screws on a 25.4 pitch, the vise's lip and jaw around them as fixtures; \"top_jaw\": in place of its Top Jaws, 95.5 × 48 with two M8 screws), which also sets width and thickness, \"none\", or an object of fields {holes (X from the jaw middle), inset (from the grip face), drill, cbore, seat (under the head), head, fit (thickness the vise takes, 0 any), lip, lip_height, back, back_height}; the holes go in the jaw meshes and the printed solids (machined blanks get them before the pocket is cut). enabled false removes them. print_jaws true puts both jaws in a Part Studio named after the setup plus \" jaws (print)\" (standing on their bases, pocket up, solids built from extrudes) and returns print_studio; export_step (a path) also writes them as STEP for the slicer. machine_jaws true also makes (or finds) the Manufacture tab that machines the jaws: both blanks on a spacer in the vise, work zero top centre, a skim of the tops and a rough and finish of the pocket with a flat end mill no bigger than cutter; returns jaw_cam, its info and held_zero_from_jaw_zero (where the holding setup's work zero is from the jaws').", "inputSchema": obj(json!({"cam": {"type": "integer"}, "enabled": {"type": "boolean"}, "width": {"type": "number"}, "thickness": {"type": "number"}, "height": {"type": "number"}, "grip": {"type": "number"}, "gap": {"type": "number"}, "clearance": {"type": "number"}, "cutter": {"type": "number"}, "material": {"type": "string"}, "printed": {"type": "boolean"}, "one_piece": {"type": "boolean"}, "web": {"type": "number"}, "flare": {"type": "number"}, "mount": {}, "machine_jaws": {"type": "boolean"}, "print_jaws": {"type": "boolean"}, "export_step": {"type": "string"}}), &["cam"])}),
        json!({"name": "cam_machine", "description": "The milling machine's own geometry for the simulation, kept in the user's machine library (~/.config/cad-rust-app/machines). No arguments: list the machines. import (a STEP assembly of the machine; name, default the file name) reads its parts and guesses which axis carries each (from names such as \"X axis\", \"Base\", \"spindle\"; unnamed parts standing on the table ride with it), what rides on what, the spindle (the middle of the lowest face of the spindle's carrier, where the tool comes out) and the table top, and the travel (how far each axis's guides reach). name (an existing machine, or a path to a machine .json file) with fields changes it: carriers {part or assembly name: base | x | y | z, …}, rides [what X, Y and Z ride on], spindle_on, table_on (the work's carrier; base on a gantry router), travel [[min, max] ×3] (mm from where each axis is in the model; equal ends: not checked), spindle [x,y,z], table [x,y,z] (model coordinates), holders (true: the model ends at the spindle face and each tool's holder hangs below it; false (default): the model has the collet nut and tools stick out of it by their stickout), remove [part or assembly names] (things the machine doesn't have), add [{name, step (a file) | cylinder [diameter, height] | box [x, y, z], at [x, y, z]}] (things standing on the table and riding with it, such as a vise or a tool setter: at is where the middle of their bottom goes from the table point; adding a name again replaces it). vise [{name, fixed_face (machine X of the fixed jaw face), fixed_side (1: the fixed jaw is on the work's +X side, -1: on its -X side), y (the jaws' middle), ledge_z (the parallels the work sits on), grip (4.7), jaw_length (95.5), jaw_thickness (12.7), clearance (over the jaws beside them, 0.3), fixed_name, moving [{part, grid (moves in whole steps of this, e.g. a base on 25 mm holes)}], moving_face (machine X of the moving jaw face as modelled)}, …] (the vise's stations, model coordinates; setups then say create_cam vise {station}), move {part or assembly: [dx, dy, dz]} (parts out of place in the CAD). cam: also make it that setup's machine (machine.model), with on_table [x,y,z] (where the stock's middle, at the bottom of the stock or of the lowest fixture, sits from the table point). simulate_cam then moves the machine with the toolpath and reports machine crashes (head, spindle, column or table into each other, the stock, the part or a fixture; the tool into the table) and moves beyond the travel. Returns the machine's kinematics and any problem with them.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "import": {"type": "string"}, "name": {"type": "string"}, "carriers": {"type": "object"}, "rides": {"type": "array"}, "spindle_on": {"type": "string"}, "table_on": {"type": "string"}, "travel": {"type": "array"}, "spindle": {"type": "array"}, "table": {"type": "array"}, "holders": {"type": "boolean"}, "on_table": {"type": "array"}, "remove": {"type": "array"}, "add": {"type": "array"}, "vise": {"type": "array"}, "move": {"type": "object"}}), &[])}),
        json!({"name": "import_cutlog", "description": "Calibrate the cutting model from what rcnc heard while running this setup's program (a <program>.cutlog.json): per operation the spindle's speed droop and chatter heard against the model's power and chatter margin; suggests the spindle efficiency (from droop, with the machine's spindle_rated_slip) and the chatter scale (the chattering cuts read 1). apply: true writes them into the setup's machine.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "path": {"type": "string"}, "apply": {"type": "boolean"}}), &["cam", "path"])}),
        json!({"name": "export_cam_simulation", "description": "For a setup that leads a job (create_cam with), the whole job: every station in one run/program/page/sheet, results per station; stations [names] keeps only those (e.g. op 1 alone for the first cycle). Save the setup's simulation as a self-contained HTML page (path ending .html; three.js comes from a CDN) that plays the toolpaths back in a web browser: the stock being cut (coloured by operation, gouges red), the tool and holder, the toolpath, fixtures, the finished part and the machine model moving with the axes, with play/pause, speed, a time line with the operations and problems, and stepping move by move. It runs the simulation, so it takes a moment. resolution: cells along the longer stock side (default 500, as in the app). detail {box, cell, upto_operation, spacing, range} (as simulate_cam detail): instead, the high-detail simulation as a page: the surface the setup and those before it leave, shaded to read the finish, coloured by deviation from the design (range mm at full colour, default 0.05) or by operation, tap a spot for its deviation in µm and the operation that cut it, and the summary with the worst faces to go to; returns the same summary as simulate_cam detail.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "stations": {"type": "array"}, "path": {"type": "string"}, "resolution": {"type": "integer"}, "detail": {"type": "object"}}), &["cam", "path"])}),
        json!({"name": "export_setup_sheet", "description": "For a setup that leads a job (create_cam with), the whole job: every station in one run/program/page/sheet, results per station; stations [names] keeps only those (e.g. op 1 alone for the first cycle). Save a setup sheet for the machine operator as a self-contained HTML page (path ending .html): stock size and position, work zero, part orientation, fixtures, pictures of the part on the machine (iso with the vise from the machine model, top and front with the stock sizes), the tools with to-scale drawings (number, size, holder, speeds and feeds), the operations in order (tool, Z range, stepdown/stepover, time, warnings) each with a picture of its toolpath on the simulated stock, and the simulation result with any problems found. It runs the simulation, so it takes a moment.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "stations": {"type": "array"}, "path": {"type": "string"}}), &["cam", "path"])}),
        json!({"name": "export_gcode", "description": "For a setup that leads a job (create_cam with), the whole job: every station in one run/program/page/sheet, results per station; stations [names] keeps only those (e.g. op 1 alone for the first cycle). Write the G-code of a Manufacture tab (post: grbl, linuxcnc, fanuc, mach3; default the tab's). It simulates the exact toolpaths it posts first and refuses (an error, nothing written) when the simulation finds any problem: a rapid into stock, a gouge, a shank, holder or fixture hit, an overload (a chamfer pass over max_chamfer_cut too). A clean program gets a \"(SIM OK: 0 problems ..., hash ...)\" line under its title. allow_problems: true writes it anyway, only to look at, as <name>.UNSAFE.<ext> with an UNSAFE header. Reports line count, cycle time, toolpath warnings and the simulation result.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "stations": {"type": "array"}, "path": {"type": "string"}, "post": {"type": "string"}, "allow_problems": {"type": "boolean"}, "resolution": {"type": "integer"}}), &["cam", "path"])}),
        json!({"name": "plan_part_job", "description": "The standard two-station part job for a vise with two stations (op 1 from the raw blank in one, op 2 flipped in the other, one rCAD job): from the part (studio, bodies: one part or a pair on one blank), the measured blank (stock {size [x, y, z], material}), the vise stations (op1/op2 {station, shim, shims, orient (op 1, default bottom), origin (op 2), z_reference, work_offset}) and the machine (machine: as create_cam; its model needs cam_machine vise stations), it makes both setups (rcnc post, bog guard, stay-down links, Find stock from the saved vise location) with the chamfer mill, the 1/4 end mill and the probe (tools {chamfer | flat | probe: cam_tool overrides}), and the standard operations, each with a key: op 1 probe_top, probe_centre, face (face, default 0.2), rough (adaptive in laps to just over the jaws, rough_levels (default levels of up to 6 mm), power target from the material's speeds, rough_cap default the spindle's caution at that speed), walls (one full-height climb finish pass with arc leads), carrier_bores (carrier {points [[x,y],[x,y]], diameter 7.5, probe_depth 1}), edge_break; op 2 probe_top, probe_centre, bore_a (with a stop to blow the bores out), bore_b (Find bores), face (to the part's top, face2_levels, default levels of up to 2 mm), band (a light rough of what is above op 1's walls: it separates the parts), seam_chamfer (seam_chamfer: its size; warns when the op 1 / op 2 seam would show), edge_break. speeds overrides the material's (aluminium: rough 9000 rpm at 650 W, face and finish 12000, chamfer 24000; brass: 18000, 300 W). ops {\"op2.face\": {cam_op arguments}} changes any of them (null removes an argument), skip [\"op1.edge_break\"] leaves some out, extra [{setup: op1 | op2, before | after: key (default before edge_break), key, op: {kind, …cam_op arguments}}] adds the part's own (pockets, channels, 3D finishing, engraving); with [setup names] adds more setups to the job. Operations go in with build: false and both setups build once at the end (build: false skips that). Returns the plan's numbers (the walls' reach, levels, power), warnings, the setups' times and warnings, and steps: the exact tool calls, to keep as a script.", "inputSchema": obj(json!({"name": {"type": "string"}, "studio": {"type": "integer"}, "bodies": {"type": "array"}, "stock": {"type": "object"}, "machine": {}, "op1": {"type": "object"}, "op2": {"type": "object"}, "face": {"type": "number"}, "carrier": {"type": "object"}, "seam_chamfer": {"type": "number"}, "rough_levels": {"type": "number"}, "rough_cap": {"type": "number"}, "face2_levels": {"type": "number"}, "speeds": {"type": "object"}, "tools": {"type": "object"}, "ops": {"type": "object"}, "skip": {"type": "array"}, "extra": {"type": "array"}, "with": {"type": "array"}, "require_guard": {"type": "boolean"}, "build": {"type": "boolean"}}), &["studio", "stock"])}),
        json!({"name": "compare_gcode", "description": "Compare two G-code programs (a and b, files) operation by operation: e.g. a re-post against the program that was cut. Operations are read from their (name - Kind) comments and paired by work offset (station) and name, then the rest by station, tool and kind (renamed: true). For each: verdict (identical, same path with moves or feeds differing, path differs, different tool, only in a / b), tool, rpm, moves, feed and rapid lengths, minutes at the programmed feeds, retracts, the feeds whose lengths differ, and how far each one's cutting path strays from the other's (a_from_b, b_from_a with where, capped at 20 x tolerance, and the share within tolerance). The control lines (tool changes, S/M words, dwells, stops, (MSG,...) and (RCNC ...) lines such as FIND_STOCK, FIND_BORES, Z_REFERENCE, REQUIRE_GUARD) are compared as sequences per station and listed where they differ, with the operation they sit in; header comments (tools with stick-outs, stations, setup notes) likewise. same is true when every operation is identical and no control line differs. tolerance (mm, default 0.01); all: true also lists the identical operations.", "inputSchema": obj(json!({"a": {"type": "string"}, "b": {"type": "string"}, "tolerance": {"type": "number"}, "all": {"type": "boolean"}}), &["a", "b"])}),
        json!({"name": "verify_gcode", "description": "For a setup that leads a job (create_cam with), the job's program: each station's stretch (by its G54…G59) read back with that station's setup and simulated together; stations [names] for a program posted with only some. Check a G-code file against a Manufacture tab: read its moves back (as posted or edited since: pauses, dwells, tool changes), simulate them on the setup's stock and list the problems, and each with the program line it is on, and check its SIM OK stamp (whether it was posted clean, and whether its toolpath hash matches what the setup makes now). ok is true only for a stamped clean program whose moves simulate without problems. programs [{cam, path, stations}] checks several programs in one call, their simulations side by side on the CPU's cores (each the same as on its own): results in programs, ok when every one is. detail (as simulate_cam detail) instead runs the high-detail simulation of the program as posted: the moves of the setups it runs (a job's program split by station; arcs cut into lines within 0.2 µm) swept exactly, after what the setups before leave, and compared with the design in µm (largest cut-in, most stock left, faces worst first; from_program lists the setups read from it); picture saves a PNG (view, width, height), page the high-detail web page; the stamp isn't checked there beyond stamp_clean.", "inputSchema": obj(json!({"cam": {"type": "integer"}, "stations": {"type": "array"}, "path": {"type": "string"}, "resolution": {"type": "integer"}, "programs": {"type": "array"}, "detail": {"type": "object"}, "picture": {"type": "string"}, "page": {"type": "string"}, "view": {"type": "string"}, "width": {"type": "integer"}, "height": {"type": "integer"}}), &[])}),
    ]
}

fn wants_standard_stock(a: &Value) -> bool {
    a.get("stock").and_then(|s| s.get("standard_size")).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// For a cut near or past chatter: the spindle speed (up to the machine's top) with the lowest margin,
/// and what 5 mm less stick-out would do.
fn chatter_advice(c: &crate::cam_sim::OpChatter, holder_k: f64, kr: f64, top_rpm: f64) -> Value {
    if c.margin <= 0.7 {
        return Value::Null;
    }
    let mut best = (c.rpm, c.margin);
    let mut n = (top_rpm * 0.4 / 250.0).round() * 250.0;
    while n <= top_rpm + 1.0 {
        let m = c.margin_at(n, None, holder_k, kr);
        if m < best.1 - 1e-9 {
            best = (n, m);
        }
        n += 250.0;
    }
    let shorter = c.geom.map(|g| c.margin_at(c.rpm, Some((g.stickout - 5.0).max(g.flute_length + 1.0)), holder_k, kr));
    json!({"best_rpm": best.0.round(), "margin_there": (best.1 * 100.0).round() / 100.0, "margin_5mm_shorter_stickout": shorter.map(|m| (m * 100.0).round() / 100.0)})
}

/// A job's simulation report: each problem, load, chip and chatter entry gets its station and the operation's
/// own id and name, with `at` in that station's work coordinates; plus the job's stations, tool changes and time.
fn job_report(j: &crate::cam_job::Job, v: &mut Value) {
    for key in ["problems", "loads", "chips", "chatter"] {
        if let Some(items) = v.get_mut(key).and_then(|x| x.as_array_mut()) {
            for it in items.iter_mut() {
                let Some(id) = it.get("op_id").and_then(|x| x.as_u64()) else { continue };
                let (s, own) = j.station_of(id);
                let Some(st) = j.stations.get(s) else { continue };
                it["station"] = json!(st.cam.name);
                it["op_id"] = json!(own);
                if let Some(o) = st.cam.op(own) {
                    it["operation"] = json!(o.name);
                }
                if let Some(at) = it.get("at").and_then(|x| serde_json::from_value::<[f64; 3]>(x.clone()).ok()) {
                    let w = j.work_point(s, DVec3::from(at));
                    it["at"] = json!([round(w.x), round(w.y), round(w.z)]);
                }
            }
        }
    }
    let stations: Vec<Value> = j.stations.iter().map(|s| json!({"setup": s.cam.name, "work_offset": format!("G{}", 53 + s.cam.wcs() as u32), "offset": [round(s.offset.x), round(s.offset.y), round(s.offset.z)]})).collect();
    v["job"] = json!({"stations": stations, "tool_changes": j.tool_changes(), "cycle_time_s": round(j.cycle_time().round())});
}

/// A program `verify_gcode` checks: read back, its simulation set up (run in between), what it is checked
/// against (`now`: the hash of the toolpaths its setup makes now), and for a job's program the combined setup
/// and how many stations it has.
struct VerifyRun {
    ci: usize,
    path: String,
    text: String,
    moves: usize,
    now: u64,
    sim: Sim,
    part: Part,
    job: Option<(Cam, usize)>,
    /// The program line each simulated move was read from (one setup's program; empty for a job's).
    lines: Vec<usize>,
}
