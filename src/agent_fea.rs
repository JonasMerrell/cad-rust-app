//! Agent tools for Simulation tabs: linear elastic static, modal and transient studies.

use glam::DVec3;
use serde_json::{Value, json};

use super::{R, Session, round};
use crate::cfd::study::{Domain, FLUIDS, Flow, FlowResult, OpeningKind};
use crate::drawing_ui::DocCtx;
use crate::fea::{self, Analysis, FacePick, Load, LoadKind, Outcome, ProfileKind, Solution, Study, Support, SupportKind};

fn face_arg(v: &Value) -> R<FacePick> {
    let p = v.get("point").and_then(|p| p.as_array()).ok_or("each face needs point [x,y,z] (and normal), e.g. a face ref from list_geometry")?;
    let get = |a: &Vec<Value>, i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let point = [get(p, 0), get(p, 1), get(p, 2)];
    let normal = v.get("normal").and_then(|n| n.as_array()).map(|n| [get(n, 0), get(n, 1), get(n, 2)]).unwrap_or([0.0; 3]);
    Ok(FacePick { point, normal })
}

fn faces_arg(v: &Value) -> R<Vec<FacePick>> {
    match v.get("faces") {
        None => Ok(vec![]),
        Some(Value::Array(a)) => a.iter().map(face_arg).collect(),
        Some(_) => Err("faces: a list of face refs".into()),
    }
}

fn dir_arg(v: &Value) -> Option<[f64; 3]> {
    let d = v.get("direction")?;
    if let Some(s) = d.as_str() {
        return Some(match s.trim() {
            "+x" | "x" => [1.0, 0.0, 0.0],
            "-x" => [-1.0, 0.0, 0.0],
            "+y" | "y" => [0.0, 1.0, 0.0],
            "-y" => [0.0, -1.0, 0.0],
            "+z" | "z" => [0.0, 0.0, 1.0],
            _ => [0.0, 0.0, -1.0],
        });
    }
    let a = d.as_array()?;
    let v = DVec3::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?).normalize_or_zero();
    (v != DVec3::ZERO).then(|| v.to_array())
}

/// Apply the fields of create/edit_simulation to a study.
fn apply(s: &mut Study, a: &Value) -> R<()> {
    if let Some(n) = a.get("name").and_then(|v| v.as_str()) {
        s.name = n.to_string();
    }
    if let Some(n) = a.get("studio").and_then(|v| v.as_u64()) {
        s.studio = n as usize;
    }
    if let Some(b) = a.get("bodies") {
        s.bodies = serde_json::from_value(b.clone()).map_err(|_| "bodies: [[feature, index], …]")?;
    }
    if let Some(k) = a.get("analysis").and_then(|v| v.as_str()) {
        s.analysis = Analysis::from_key(k).ok_or("analysis: static, modal, transient or flow")?;
    }
    if let Some(m) = a.get("material").and_then(|v| v.as_str()) {
        if !m.is_empty() && fea::elastic(m).is_none() {
            return Err(format!("material must be one of {} (or \"\" for the part's own)", fea::MATERIALS.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")));
        }
        s.material = fea::MATERIALS.iter().find(|x| x.0.eq_ignore_ascii_case(m)).map(|x| x.0.to_string()).unwrap_or_default();
    }
    match a.get("print") {
        Some(Value::Null) | Some(Value::Bool(false)) => s.print = None,
        Some(Value::Bool(true)) => s.print = Some(s.print.clone().unwrap_or_default()),
        Some(Value::Object(o)) => {
            let mut cur = serde_json::to_value(s.print.clone().unwrap_or_default()).map_err(|e| e.to_string())?;
            for (k, v) in o {
                if cur.get(k).is_none() {
                    return Err(format!("print: unknown field {k}"));
                }
                cur[k] = v.clone();
            }
            let p: crate::fea_print::Print = serde_json::from_value(cur).map_err(|e| format!("print: {e}"))?;
            if !(0.0..=100.0).contains(&p.infill) || p.line_width <= 0.0 || p.layer_height <= 0.0 || !(0.05..=1.5).contains(&p.layer_bond) {
                return Err("print: infill 0-100 %, line_width and layer_height above 0 mm, layer_bond 0.05-1.5".into());
            }
            s.print = Some(p);
        }
        Some(_) => return Err("print: {model, infill, pattern, walls, line_width, top_bottom, layer_height, build_dir, layer_bond}, true for the defaults, or null".into()),
        None => {}
    }
    match a.get("mesh_size") {
        Some(Value::Null) => s.mesh_size = None,
        Some(v) => s.mesh_size = Some(v.as_f64().filter(|x| *x > 0.0).ok_or("mesh_size: element size in mm (null for auto)")?),
        None => {}
    }
    if let Some(m) = a.get("mode").and_then(|v| v.as_str()) {
        s.mode = match m {
            "simple" => fea::SimMode::Simple,
            "advanced" => fea::SimMode::Advanced,
            _ => return Err("mode: simple or advanced".into()),
        };
        if s.mode == fea::SimMode::Advanced {
            s.analysis = Analysis::Static;
        }
    }
    if let Some(list) = a.get("bcs") {
        let list = list.as_array().ok_or("bcs: a list")?;
        s.advanced.bcs.clear();
        for x in list {
            let kind = x.get("type").and_then(|v| v.as_str()).ok_or("bcs: each needs a type")?;
            let bc: crate::fea_adv::BcType = serde_json::from_value(x.clone()).map_err(|e| format!("bcs ({kind}): {e}"))?;
            let id = s.add_adv_bc(kind).ok_or_else(|| format!("bcs: no type {kind}"))?;
            let b = s.advanced.bc_mut(id).unwrap();
            b.bc = bc;
            if x.get("faces").is_some() {
                b.faces = faces_arg(x)?;
            }
            if let Some(n) = x.get("name").and_then(|v| v.as_str()) {
                b.name = n.into();
            }
        }
    }
    if let Some(list) = a.get("periodic") {
        let list = list.as_array().ok_or("periodic: a list")?;
        s.advanced.periodic.clear();
        for x in list {
            let id = s.add_periodic();
            let p = s.advanced.periodic_mut(id).unwrap();
            let side = |k: &str| -> R<Vec<FacePick>> { x.get(k).map(|f| serde_json::from_value(f.clone()).map_err(|_| format!("periodic {k}: [face refs {{point, normal}}]"))).unwrap_or(Ok(vec![])) };
            p.a = side("a")?;
            p.b = side("b")?;
            if let Some(o) = x.get("offset").filter(|v| !v.is_null()) {
                p.offset = Some(serde_json::from_value(o.clone()).map_err(|_| "periodic offset: [x, y, z]")?);
            }
            if let Some(j) = x.get("jump") {
                p.jump = serde_json::from_value(j.clone()).map_err(|_| "periodic jump: [x, y, z]")?;
            }
            if let Some(n) = x.get("name").and_then(|v| v.as_str()) {
                p.name = n.into();
            }
        }
    }
    match a.get("gravity") {
        Some(Value::Null) => s.advanced.gravity = None,
        Some(v) => s.advanced.gravity = Some(serde_json::from_value(v.clone()).map_err(|_| "gravity: [x, y, z] in g (null for none)")?),
        None => {}
    }
    if let Some(v) = a.get("solver").and_then(|v| v.as_str()) {
        s.advanced.solver = match v {
            "iterative" => crate::fea_adv::SolverKind::Iterative,
            "direct" => crate::fea_adv::SolverKind::Direct,
            _ => return Err("solver: iterative or direct".into()),
        };
    }
    if let Some(r) = a.get("refine") {
        s.refine = r.as_bool().ok_or("refine: true or false")?;
    }
    if let Some(list) = a.get("mesh_controls") {
        let list = list.as_array().ok_or("mesh_controls: a list")?;
        s.mesh_controls.clear();
        for x in list {
            let size = x.get("size").and_then(|v| v.as_f64()).filter(|v| *v > 0.0).ok_or("mesh_controls: each needs size (element size in mm)")?;
            let id = s.add_mesh_control(size);
            let c = s.mesh_control_mut(id).unwrap();
            c.faces = faces_arg(x)?;
            if let Some(n) = x.get("name").and_then(|v| v.as_str()) {
                c.name = n.into();
            }
        }
    }
    if let Some(n) = a.get("modes").and_then(|v| v.as_u64()) {
        s.modes = (n as usize).clamp(1, 50);
    }
    if let Some(m) = a.get("loss_factors") {
        let m: std::collections::BTreeMap<String, f64> = serde_json::from_value(m.clone()).map_err(|_| "loss_factors: {material: η, …}")?;
        for k in m.keys() {
            if fea::elastic(k).is_none() {
                return Err(format!("loss_factors: no material {k}"));
            }
        }
        s.loss_factors = m;
    }
    if let Some(t) = a.get("transient") {
        let tr = &mut s.transient;
        if let Some(p) = t.get("profile").and_then(|v| v.as_str()) {
            tr.profile = ProfileKind::ALL.into_iter().find(|k| k.key() == p).ok_or("profile: step, ramp, pulse or sine")?;
        }
        if let Some(v) = t.get("time").and_then(|v| v.as_f64()) {
            tr.time = v.max(1e-9);
        }
        if let Some(v) = t.get("frequency").and_then(|v| v.as_f64()) {
            tr.frequency = v.max(1e-6);
        }
        match t.get("duration") {
            Some(Value::Null) => tr.duration = None,
            Some(v) => tr.duration = v.as_f64().filter(|x| *x > 0.0),
            None => {}
        }
        if let Some(v) = t.get("steps").and_then(|v| v.as_u64()) {
            tr.steps = (v as usize).clamp(10, 20000);
        }
        if let Some(v) = t.get("damping").and_then(|v| v.as_f64()) {
            tr.damping = v.clamp(0.0, 1.0);
        }
    }
    if let Some(list) = a.get("supports") {
        let list = list.as_array().ok_or("supports: a list")?;
        s.supports.clear();
        for x in list {
            let kind = match x.get("kind").and_then(|v| v.as_str()).unwrap_or("fixed") {
                "fixed" => SupportKind::Fixed,
                "roller" => SupportKind::Roller,
                k => return Err(format!("support kind {k}: fixed or roller")),
            };
            let id = s.add_support(kind);
            let sp: &mut Support = s.support_mut(id).unwrap();
            sp.faces = faces_arg(x)?;
            if let Some(n) = x.get("name").and_then(|v| v.as_str()) {
                sp.name = n.into();
            }
        }
    }
    if let Some(list) = a.get("loads") {
        let list = list.as_array().ok_or("loads: a list")?;
        s.loads.clear();
        for x in list {
            let kind = match x.get("kind").and_then(|v| v.as_str()).unwrap_or("force") {
                "force" => LoadKind::Force,
                "pressure" => LoadKind::Pressure,
                "gravity" => LoadKind::Gravity,
                k => return Err(format!("load kind {k}: force, pressure or gravity")),
            };
            let id = s.add_load(kind);
            let l: &mut Load = s.load_mut(id).unwrap();
            l.faces = faces_arg(x)?;
            if let Some(v) = x.get("value").and_then(|v| v.as_f64()) {
                l.value = v;
            }
            if let Some(d) = dir_arg(x) {
                l.direction = d;
            }
            if let Some(n) = x.get("normal").and_then(|v| v.as_bool()) {
                l.normal = n;
            }
            if let Some(p) = x.get("at") {
                l.at = Some(serde_json::from_value(p.clone()).map_err(|_| "at: [x, y, z]")?);
                l.radius = Some(x.get("radius").and_then(|v| v.as_f64()).filter(|r| *r > 0.0).ok_or("give radius (mm) with at")?);
            }
            if let Some(n) = x.get("name").and_then(|v| v.as_str()) {
                l.name = n.into();
            }
        }
    }
    if let Some(f) = a.get("flow") {
        apply_flow(&mut s.flow, f)?;
        if a.get("analysis").is_none() {
            s.analysis = Analysis::Flow;
        }
    }
    Ok(())
}

/// The `flow` object of create/edit_simulation: fields given replace the study's (openings: the whole list).
fn apply_flow(fl: &mut Flow, v: &Value) -> R<()> {
    let o = v.as_object().ok_or("flow: an object {domain, fluid, wind, openings, cell, time, …}")?;
    let num = |k: &str| -> R<Option<f64>> {
        match o.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(x) => x.as_f64().filter(|x| x.is_finite()).map(Some).ok_or_else(|| format!("flow.{k}: a number")),
        }
    };
    let xyz = |x: &Value, what: &str| -> R<[f64; 3]> { serde_json::from_value(x.clone()).map_err(|_| format!("{what}: [x, y, z]")) };
    if let Some(d) = o.get("domain").and_then(|v| v.as_str()) {
        fl.domain = match d {
            "external" => Domain::External,
            "internal" => Domain::Internal,
            _ => return Err("flow.domain: external (a wind tunnel round the parts) or internal (inside them, from the openings)".into()),
        };
    }
    if let Some(f) = o.get("fluid").and_then(|v| v.as_str()) {
        if !FLUIDS.iter().any(|x| x.0 == f) {
            return Err("flow.fluid: air or water".into());
        }
        fl.fluid = f.into();
    }
    if o.contains_key("density") {
        fl.density = num("density")?.filter(|x| *x > 0.0);
    }
    if o.contains_key("viscosity") {
        fl.viscosity = num("viscosity")?.filter(|x| *x > 0.0);
    }
    if let Some(w) = o.get("wind") {
        fl.wind = xyz(w, "flow.wind")?;
    }
    match o.get("tunnel") {
        Some(Value::Null) => fl.tunnel = None,
        Some(t) => fl.tunnel = Some(serde_json::from_value(t.clone()).map_err(|_| "flow.tunnel: [[x, y, z], [x, y, z]] (two corners, mm) or null")?),
        None => {}
    }
    if o.contains_key("cell") {
        fl.cell = num("cell")?.filter(|x| *x > 0.0);
    }
    if o.contains_key("time") {
        fl.time = num("time")?.filter(|x| *x > 0.0);
    }
    if let Some(t) = o.get("turbulence").and_then(|v| v.as_bool()) {
        fl.turbulence = t;
    }
    if let Some(list) = o.get("openings") {
        let list = list.as_array().ok_or("flow.openings: a list")?;
        fl.openings.clear();
        for (i, x) in list.iter().enumerate() {
            let what = format!("flow.openings[{i}]");
            let g = |k: &str| x.get(k).and_then(|v| v.as_f64());
            let ty = x.get("type").and_then(|v| v.as_str()).ok_or_else(|| format!("{what}: give type (velocity, flow_rate, pressure or fan)"))?;
            let kind = match ty {
                "velocity" => OpeningKind::Velocity { speed: g("speed").ok_or_else(|| format!("{what}: velocity needs speed (m/s into the fluid)"))? },
                "flow_rate" => OpeningKind::FlowRate { flow: g("flow").ok_or_else(|| format!("{what}: flow_rate needs flow (l/min)"))? },
                "pressure" => OpeningKind::Pressure { pressure: g("pressure").unwrap_or(0.0) },
                "fan" => OpeningKind::Fan {
                    flow: g("flow").filter(|q| *q > 0.0).ok_or_else(|| format!("{what}: fan needs flow (l/min with nothing in the way)"))?,
                    pressure: g("pressure").filter(|p| *p > 0.0).ok_or_else(|| format!("{what}: fan needs pressure (Pa it stalls at)"))?,
                },
                _ => return Err(format!("{what}: type is velocity, flow_rate, pressure or fan")),
            };
            let id = fl.add_opening(kind);
            let op = fl.openings.iter_mut().find(|p| p.id == id).unwrap();
            op.faces = faces_arg(x)?;
            if let Some(n) = x.get("name").and_then(|v| v.as_str()) {
                op.name = n.into();
            }
            op.suppressed = x.get("suppressed").and_then(|v| v.as_bool()).unwrap_or(false);
        }
    }
    Ok(())
}

fn flow_summary(s: &Study, r: &FlowResult, studio_names: &dyn Fn(crate::doc::BodyId) -> String) -> Value {
    let g = r.grid();
    let (rho, mu) = s.flow.fluid_props();
    let wind = DVec3::from(s.flow.wind);
    let forces: Vec<Value> = r
        .forces
        .iter()
        .map(|f| {
            let v = DVec3::from(f.force_n);
            let mut o = json!({"part": studio_names(f.body), "body": f.body, "force_n": [sig(v.x), sig(v.y), sig(v.z)]});
            if s.flow.domain == Domain::External && wind.length() > 0.0 {
                let d = wind.normalize();
                o["drag_n"] = json!(sig(v.dot(d)));
                o["lift_n"] = json!(sig((v - d * v.dot(d)).length()));
            }
            o
        })
        .collect();
    let mut v = json!({
        "analysis": "flow",
        "domain": s.flow.domain.key(),
        "fluid": {"name": s.flow.fluid, "density_kg_m3": rho, "viscosity_pa_s": mu},
        "grid": {"cells": r.cells, "fluid_cells": r.fluid_cells, "cell_mm": sig(g.h), "size": g.n, "box_mm": [v3(g.lo()), v3(g.hi())], "turbulence": if s.flow.turbulence { "Smagorinsky LES" } else { "none" }},
        "device": r.device,
        "steps": r.steps,
        "time_step_s": sig(r.units.dt),
        "simulated_s": sig(r.simulated_s),
        "solve_seconds": sig(r.seconds),
        "settled": r.converged,
        "max_speed_m_s": sig(r.max_speed_m_s),
        "max_speed_at": r.max_speed_at.map(round),
        "openings": r.ports.iter().map(|p| json!({"name": p.name, "type": p.kind, "flow_l_min": sig(p.flow_l_min), "mean_speed_m_s": sig(p.mean_speed_m_s), "mean_pressure_pa": sig(p.mean_pressure_pa), "area_mm2": sig(p.area_mm2)})).collect::<Vec<_>>(),
        "forces": forces,
        "warnings": r.warnings,
        "units": "mm, m/s, Pa above ambient, l/min (positive into the fluid), N",
    });
    // flow balance: what goes in comes out
    let net: f64 = r.ports.iter().map(|p| p.flow_l_min).sum();
    let inflow: f64 = r.ports.iter().map(|p| p.flow_l_min.max(0.0)).sum();
    if inflow > 0.0 {
        v["flow_balance"] = json!({"in_l_min": sig(inflow), "net_l_min": sig(net)});
        let outs: Vec<&crate::cfd::study::PortResult> = r.ports.iter().filter(|p| p.flow_l_min < 0.0).collect();
        if outs.len() > 1 {
            let q: Vec<f64> = outs.iter().map(|p| -p.flow_l_min).collect();
            let mean = q.iter().sum::<f64>() / q.len() as f64;
            let spread = q.iter().map(|x| (x - mean).abs()).fold(0.0, f64::max) / mean.max(1e-12);
            v["outlet_spread"] = json!({"mean_l_min": sig(mean), "largest_departure_pct": sig(spread * 100.0)});
        }
    }
    v
}

fn v3(v: DVec3) -> Value {
    json!([round(v.x), round(v.y), round(v.z)])
}

fn sig(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return 0.0;
    }
    let k = 10f64.powi(4 - v.abs().log10().ceil() as i32);
    (v * k).round() / k
}

/// The printable plastics named in an outcome's material ("PLA-CF + Steel, printed: …"), matched by their
/// whole names so that PLA-CF doesn't also list PLA.
fn printed_solids(material: &str) -> Vec<&'static crate::fea_print::Printed> {
    let names = material.split(", printed:").next().unwrap_or("");
    let mut out: Vec<&'static crate::fea_print::Printed> = vec![];
    for n in names.split(" + ") {
        if let Some(p) = crate::fea_print::printed(n.trim()) {
            if !out.iter().any(|q| q.name == p.name) {
                out.push(p);
            }
        }
    }
    out
}

fn summary(s: &Study, o: &Outcome) -> Value {
    let m = &o.mesh;
    let mut v = json!({
        "analysis": s.analysis.key(),
        "material": o.material,
        "material_props": {"E_mpa": o.mat.e, "poisson": o.mat.nu, "density_g_cm3": o.mat.rho * 1e9, "yield_mpa": o.mat.yield_mpa, "loss_factor": o.mat.eta},
        "mass_kg": sig(o.mass * 1e3),
        "printed": s.print.as_ref().filter(|_| o.printed).map(|p| json!({"settings": p, "shell_wall_mm": p.wall(), "shell_top_bottom_mm": p.skin(), "solid": printed_solids(&o.material).into_iter().map(|x| json!({"material": x.name, "E_xy_mpa": x.e_xy, "E_z_mpa": x.e_z, "strength_xy_mpa": x.s_xy, "strength_z_mpa": x.s_z, "source": x.source})).collect::<Vec<_>>()})),
        "mesh": {"nodes": m.nodes.len(), "elements": m.tets.len(), "element": "10-node tetrahedron", "element_size_mm": round(if m.size > 0.0 { m.size } else { s.mesh_size.unwrap_or(0.0) }), "smallest_element_mm": round(if m.smallest > 0.0 { m.smallest } else { m.size }), "smallest_dihedral_deg": round(m.min_dihedral)},
        "warnings": o.warnings,
        "units": "mm, N, MPa, s",
    });
    match &o.solution {
        Solution::Static { u, stress, reactions } => {
            let vm: Vec<f32> = stress.iter().map(crate::fea_solve::von_mises).collect();
            let (k, max_vm) = vm.iter().enumerate().fold((0, 0.0f32), |a, (i, x)| if *x > a.1 { (i, *x) } else { a });
            let (kd, max_d) = u.chunks(3).enumerate().map(|(i, c)| (i, (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt())).fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
            v["max_von_mises_mpa"] = json!(sig(max_vm as f64));
            v["max_stress_at"] = v3(m.nodes[k]);
            v["max_displacement_mm"] = json!(sig(max_d));
            v["max_displacement_at"] = v3(m.nodes[kd]);
            v["displacement_there"] = v3(DVec3::new(u[3 * kd], u[3 * kd + 1], u[3 * kd + 2]));
            let sf = o.safety.map(|s| s.0).unwrap_or_else(|| fea::node_safety(o, u, stress).into_iter().fold(f64::INFINITY, f64::min));
            v["factor_of_safety"] = json!(sig(sf));
            if let Some((_, infill)) = o.safety {
                v["infill_factor_of_safety"] = json!(sig(infill));
            }
            // principal stresses: the largest tension and the largest compression
            let pr: Vec<[f32; 3]> = stress.iter().map(crate::fea_solve::principal).collect();
            let (k1, s1) = pr.iter().enumerate().fold((0, f32::NEG_INFINITY), |a, (i, p)| if p[0] > a.1 { (i, p[0]) } else { a });
            let (k3, s3) = pr.iter().enumerate().fold((0, f32::INFINITY), |a, (i, p)| if p[2] < a.1 { (i, p[2]) } else { a });
            v["max_principal_mpa"] = json!(sig(s1 as f64));
            v["max_principal_at"] = v3(m.nodes[k1]);
            v["min_principal_mpa"] = json!(sig(s3 as f64));
            v["min_principal_at"] = v3(m.nodes[k3]);
            v["reactions"] = json!(
                reactions
                    .iter()
                    .map(|(id, r)| json!({"support": s.supports.iter().find(|x| x.id == *id).map(|x| x.name.as_str()).or_else(|| s.advanced.name_of(*id)), "force_n": v3(*r), "magnitude_n": sig(r.length())}))
                    .collect::<Vec<_>>()
            );
        }
        Solution::Modal { modes } => {
            v["modes"] = json!(
                modes
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        let mut j = json!({"mode": i + 1, "frequency_hz": sig(m.freq), "mass_participation_xyz": m.participation.map(|x| round(x))});
                        if m.rigid {
                            j["rigid_body"] = json!(true);
                        }
                        // with damping: the modal loss factor and the time for the mode to die down to 1/1000 (−60 dB)
                        if m.loss > 0.0 && m.freq > 1.0 {
                            j["loss_factor"] = json!(sig(m.loss));
                            j["decay_60db_s"] = json!(sig(2.0 * 1000f64.ln() / (m.loss * std::f64::consts::TAU * m.freq)));
                        }
                        j
                    })
                    .collect::<Vec<_>>()
            );
            // the effective masses of all the modes found, as a share of the whole along x, y and z
            let sum = modes.iter().fold([0.0; 3], |a, m| [a[0] + m.participation[0], a[1] + m.participation[1], a[2] + m.participation[2]]);
            v["mass_participation_sum_xyz"] = json!(sum.map(round));
        }
        Solution::Transient(t) => {
            let (ip, peak) = t.max_disp.iter().copied().enumerate().fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
            v["lowest_frequency_hz"] = json!(sig(t.f1));
            v["duration_s"] = json!(sig(t.duration));
            v["time_step_s"] = json!(sig(t.dt));
            v["rayleigh_alpha_beta"] = json!([sig(t.rayleigh.0), sig(t.rayleigh.1)]);
            v["peak_displacement_mm"] = json!(sig(peak));
            v["peak_at_s"] = json!(sig(t.times[ip]));
            v["final_displacement_mm"] = json!(sig(t.max_disp.last().copied().unwrap_or(0.0)));
            v["decay_to_10pct_s"] = json!(t.decay.map(sig));
            if t.free {
                v["rigid_motion_removed"] = json!(true);
            }
            // a coarse history: 40 samples of the largest displacement
            let n = t.times.len();
            let step = (n / 40).max(1);
            v["history"] = json!((0..n).step_by(step).map(|i| [sig(t.times[i]), sig(t.max_disp[i])]).collect::<Vec<_>>());
            // peak stress over the kept frames
            let best = o.peak_stress.unwrap_or((0.0, 0.0));
            v["peak_von_mises_mpa"] = json!(sig(best.0));
            v["peak_stress_at_s"] = json!(sig(best.1));
        }
    }
    v
}

impl Session {
    fn sim_idx(&self, a: &Value) -> R<usize> {
        let i = a.get("simulation").and_then(|v| v.as_u64()).ok_or("give simulation (the Simulation tab's index from create_simulation)")? as usize;
        if i >= self.ws.sims.len() {
            return Err(format!("no Simulation tab {i}"));
        }
        Ok(i)
    }

    fn sim_solve(&mut self, si: usize) -> R<(Study, std::sync::Arc<Outcome>)> {
        self.sync();
        let s = self.ws.sims[si].clone();
        self.ensure_built(s.studio)?;
        // the same study on the same Part Studio solved before in this session: the same result
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            serde_json::to_string(&s).unwrap_or_default().hash(&mut h);
            self.studio_doc(s.studio).map(|d| serde_json::to_string(d).unwrap_or_default()).hash(&mut h);
            h.finish()
        };
        if let Some((k, st, o)) = &self.fea_cache {
            if *k == key {
                return Ok((st.clone(), o.clone()));
            }
        }
        let input = fea::input(self.bodies(s.studio), self.studio_doc(s.studio), &s.bodies);
        if input.tris.is_empty() {
            return Err(format!("Part Studio {} has no parts to analyse", s.studio));
        }
        let mut st = s.clone();
        st.mesh_size = Some(s.element_size(&input));
        // long solves report how far they are on stderr (stdout carries the results)
        let start = std::time::Instant::now();
        let last = std::cell::RefCell::new((String::new(), -1));
        let progress = |stage: &str, f: f32| {
            let step = (f * 10.0).floor() as i32;
            let mut l = last.borrow_mut();
            if l.0 != stage || l.1 != step {
                eprintln!("{}: {stage} {}% ({:.0} s)", s.name, (f * 100.0).round(), start.elapsed().as_secs_f64());
                *l = (stage.to_string(), step);
            }
        };
        // the chat's Stop button ends a long solve
        let cancel = self.cancel.clone();
        let stopped = || cancel.as_ref().is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
        let o = std::sync::Arc::new(fea::run(&st, &input, None, &progress, &stopped)?);
        self.fea_cache = Some((key, st.clone(), o.clone()));
        Ok((st, o))
    }

    /// Solve a flow study, or take it from this session's last solve or the disk cache.
    fn flow_solve(&mut self, si: usize) -> R<(Study, std::sync::Arc<FlowResult>)> {
        self.sync();
        let s = self.ws.sims[si].clone();
        self.ensure_built(s.studio)?;
        let input = fea::input(self.bodies(s.studio), self.studio_doc(s.studio), &s.bodies);
        if input.tris.is_empty() {
            return Err(format!("Part Studio {} has no parts to simulate the flow round", s.studio));
        }
        let gpu = crate::cfd::study::gpu_name().is_some();
        let key = crate::cfd::cache::key(&s.flow, &input, gpu);
        if let Some((k, r)) = &self.flow_cache {
            if *k == key {
                return Ok((s, r.clone()));
            }
        }
        let dirs = crate::cfd::cache::dirs_for(self.path.as_deref().map(std::path::Path::new));
        if let Some(r) = crate::cfd::cache::load(&dirs, key) {
            let r = std::sync::Arc::new(r);
            self.flow_cache = Some((key, r.clone()));
            return Ok((s, r));
        }
        let start = std::time::Instant::now();
        let last = std::cell::RefCell::new((String::new(), -1));
        let progress = |stage: &str, f: f32| {
            let step = (f * 10.0).floor() as i32;
            let mut l = last.borrow_mut();
            if l.0 != stage || l.1 != step {
                eprintln!("{}: {stage} {}% ({:.0} s)", s.name, (f * 100.0).round(), start.elapsed().as_secs_f64());
                *l = (stage.to_string(), step);
            }
        };
        let cancel = self.cancel.clone();
        let stopped = || cancel.as_ref().is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
        let r = crate::cfd::study::run(&s.flow, &input, &progress, &stopped)?;
        if r.warnings.iter().all(|w| !w.starts_with("stopped")) {
            crate::cfd::cache::store(&dirs, key, &r);
        }
        let r = std::sync::Arc::new(r);
        self.flow_cache = Some((key, r.clone()));
        Ok((s, r))
    }

    /// What solving a flow study will take: cells, memory, steps and time on this computer's device.
    fn flow_estimate(&mut self, s: &Study) -> Value {
        let input = fea::input(self.bodies(s.studio), self.studio_doc(s.studio), &s.bodies);
        if input.tris.is_empty() {
            return Value::Null;
        }
        let c = crate::cfd::study::estimate(&s.flow, &input);
        json!({"cells": c.cells, "cell_mm": sig(c.cell_mm), "memory_mb": c.bytes >> 20, "steps_at_most": c.steps, "seconds_at_most": sig(c.secs), "device": crate::cfd::study::gpu_name().map(|g| format!("GPU: {g}")).unwrap_or_else(|| "CPU".into()), "note": "a run without a time stops when the flow settles, often well before the most"})
    }

    /// A flow study's openings must be on the study's parts.
    fn check_flow(&mut self, s: &Study) -> R<()> {
        if s.studio >= self.ws.studios.len() {
            return Err(format!("no Part Studio {}", s.studio));
        }
        self.ensure_built(s.studio)?;
        let input = fea::input(self.bodies(s.studio), self.studio_doc(s.studio), &s.bodies);
        if input.tris.is_empty() {
            return Ok(());
        }
        for o in s.flow.openings.iter().filter(|o| !o.suppressed) {
            if o.faces.is_empty() {
                return Err(format!("opening {:?} has no faces: give faces [{{point, normal}}] from list_geometry", o.name));
            }
            for (i, f) in o.faces.iter().enumerate() {
                if input.resolve(f).is_none() {
                    return Err(format!(
                        "opening {:?}: faces[{i}] at [{}, {}, {}] is not on a face of the parts in Part Studio {} (list_geometry gives face refs)",
                        o.name,
                        round(f.point[0]),
                        round(f.point[1]),
                        round(f.point[2]),
                        s.studio
                    ));
                }
            }
        }
        if s.flow.domain == Domain::Internal && !s.flow.openings.iter().any(|o| !o.suppressed) {
            return Err("an internal flow needs openings: close the duct's ends with lids and give their inner faces as inlets, outlets or fans".into());
        }
        Ok(())
    }

    fn part_label(&self, studio: usize) -> impl Fn(crate::doc::BodyId) -> String + '_ {
        move |b| {
            self.studio_doc(studio)
                .and_then(|d| d.parts.get(&crate::doc::body_key(b)))
                .and_then(|p| p.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("part {:?}", b))
        }
    }

    /// Supports' and loads' faces must be on the study's parts: a face ref that matches no face is
    /// named here instead of failing at solve time.
    fn check_faces(&mut self, s: &Study) -> R<()> {
        if s.studio >= self.ws.studios.len() {
            return Err(format!("no Part Studio {}", s.studio));
        }
        self.ensure_built(s.studio)?;
        let input = fea::input(self.bodies(s.studio), self.studio_doc(s.studio), &s.bodies);
        if input.tris.is_empty() {
            return Ok(());
        }
        let resolve = |what: &str, faces: &[FacePick]| -> R<Vec<u32>> {
            faces
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    input.resolve(f).ok_or_else(|| {
                        format!("{what}: faces[{i}] at [{}, {}, {}] is not on a face of the parts in Part Studio {} (list_geometry gives face refs)", round(f.point[0]), round(f.point[1]), round(f.point[2]), s.studio)
                    })
                })
                .collect()
        };
        // advanced mode: its boundary conditions and periodic pairs (supports and loads are ignored there)
        if s.mode == fea::SimMode::Advanced {
            for b in s.advanced.bcs.iter().filter(|x| !x.suppressed && x.bc.on_faces()) {
                let what = format!("bc {:?}", b.name);
                if b.faces.is_empty() {
                    return Err(format!("{what} has no faces: give faces [{{point, normal}}] from list_geometry"));
                }
                resolve(&what, &b.faces)?;
            }
            for p in s.advanced.periodic.iter().filter(|x| !x.suppressed) {
                for (side, faces) in [("a", &p.a), ("b", &p.b)] {
                    let what = format!("periodic {:?} side {side}", p.name);
                    if faces.is_empty() {
                        return Err(format!("{what} has no faces: give {side} [{{point, normal}}] from list_geometry"));
                    }
                    resolve(&what, faces)?;
                }
            }
            return Ok(());
        }
        for sp in s.supports.iter().filter(|x| !x.suppressed) {
            let what = format!("support {:?}", sp.name);
            if sp.faces.is_empty() {
                return Err(format!("{what} has no faces: give faces [{{point, normal}}] from list_geometry"));
            }
            resolve(&what, &sp.faces)?;
        }
        for l in s.loads.iter().filter(|x| !x.suppressed && x.kind != LoadKind::Gravity) {
            let what = format!("load {:?}", l.name);
            if l.faces.is_empty() {
                return Err(format!("{what} has no faces: give faces [{{point, normal}}] from list_geometry"));
            }
            let ids = resolve(&what, &l.faces)?;
            if let (Some(at), Some(r)) = (l.at, l.radius) {
                let at = DVec3::from(at);
                let near = input.tris.iter().zip(&input.face).any(|(t, f)| ids.contains(f) && crate::fea_mesh::closest_on_tri(at, t[0], t[1], t[2]).distance(at) <= r);
                if !near {
                    return Err(format!("{what}: none of its faces comes within radius {r} mm of at [{}, {}, {}]", round(at.x), round(at.y), round(at.z)));
                }
            }
        }
        Ok(())
    }

    pub(super) fn fea_call(&mut self, name: &str, a: &Value) -> R<(Value, Option<Vec<u8>>)> {
        let v = match name {
            "create_simulation" => {
                self.sync();
                let n = self.ws.sims.len() + 1;
                let mut s = Study { name: format!("Simulation {n}"), studio: self.cur, ..Default::default() };
                apply(&mut s, a)?;
                if s.analysis == Analysis::Flow {
                    self.check_flow(&s)?
                } else {
                    self.check_faces(&s)?
                }
                self.ws.sims.push(s.clone());
                let mut v = json!({"simulation": self.ws.sims.len() - 1, "study": s, "hint": "run solve_simulation for results"});
                if s.analysis == Analysis::Flow {
                    v["estimate"] = self.flow_estimate(&s);
                }
                v
            }
            "edit_simulation" => {
                let si = self.sim_idx(a)?;
                let mut s = self.ws.sims[si].clone();
                apply(&mut s, a)?;
                if s.analysis == Analysis::Flow {
                    self.check_flow(&s)?
                } else {
                    self.check_faces(&s)?
                }
                self.ws.sims[si] = s.clone();
                let mut v = json!({"simulation": si, "study": s});
                if s.analysis == Analysis::Flow {
                    v["estimate"] = self.flow_estimate(&s);
                }
                v
            }
            "solve_simulation" | "render_simulation" | "export_simulation_web" if self.sim_idx(a).is_ok_and(|si| self.ws.sims[si].analysis == Analysis::Flow) => {
                let si = self.sim_idx(a)?;
                let (s, r) = self.flow_solve(si)?;
                let mut v = flow_summary(&s, &r, &self.part_label(s.studio));
                v["simulation"] = json!(si);
                if name == "export_simulation_web" {
                    return Err("a flow study's web page comes with the Simulation tab's flow view (next step): use render_simulation for slices".into());
                }
                if name == "render_simulation" || a.get("render").and_then(|v| v.as_bool()).unwrap_or(false) {
                    let png = render_flow(&s, &r, a)?;
                    if name == "render_simulation" {
                        if let Some(p) = a.get("path").and_then(|p| p.as_str()) {
                            super::write_out(p, &png)?;
                        }
                        return Ok((json!({"simulation": si, "saved": a.get("path")}), Some(png)));
                    }
                    return Ok((v, Some(png)));
                }
                v
            }
            "solve_simulation" => {
                let si = self.sim_idx(a)?;
                let (s, o) = self.sim_solve(si)?;
                let mut v = summary(&s, &o);
                v["simulation"] = json!(si);
                if a.get("render").and_then(|v| v.as_bool()).unwrap_or(false) {
                    let png = self.render_outcome(&o, a)?;
                    return Ok((v, Some(png)));
                }
                v
            }
            "render_simulation" => {
                let si = self.sim_idx(a)?;
                let (_, o) = self.sim_solve(si)?;
                let png = self.render_outcome(&o, a)?;
                if let Some(p) = a.get("path").and_then(|p| p.as_str()) {
                    super::write_out(p, &png)?;
                }
                return Ok((json!({"simulation": si, "saved": a.get("path")}), Some(png)));
            }
            "export_simulation_web" => {
                let si = self.sim_idx(a)?;
                let path = super::str_arg(a, "path")?;
                let (s, o) = self.sim_solve(si)?;
                let text = crate::fea_web::page(&s, &o)?;
                super::write_out(&path, &text)?;
                let mut v = summary(&s, &o);
                v["simulation"] = json!(si);
                v["exported"] = json!(path);
                v["bytes"] = json!(text.len());
                v
            }
            _ => return self.pcb_call(name, a),
        };
        Ok((v, None))
    }

    /// Colour map on the deformed mesh: field (stress, displacement, safety), mode (1-based), time (s), deform (× auto).
    fn render_outcome(&self, o: &Outcome, a: &Value) -> R<Vec<u8>> {
        let field = a.get("field").and_then(|v| v.as_str()).unwrap_or("stress");
        let deform = a.get("deform").and_then(|v| v.as_f64()).unwrap_or(1.0);
        let (u, stress): (Vec<f64>, Option<Vec<[f32; 6]>>) = match &o.solution {
            Solution::Static { u, stress, .. } => (u.clone(), Some(stress.clone())),
            Solution::Modal { modes } => {
                let k = a.get("mode").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize - 1;
                let m = modes.get(k).ok_or_else(|| format!("only {} modes", modes.len()))?;
                let peak = fea::max_mag(&m.shape).max(1e-300);
                (m.shape.iter().map(|x| x / peak).collect(), None)
            }
            Solution::Transient(t) => {
                let at = a.get("time").and_then(|v| v.as_f64());
                let fr = match at {
                    Some(tt) => t.frames.iter().min_by(|x, y| (x.0 - tt).abs().total_cmp(&(y.0 - tt).abs())).unwrap(),
                    // the frame with the largest displacement
                    None => t.frames.iter().max_by(|x, y| fea::max_mag(&x.1).total_cmp(&fea::max_mag(&y.1))).unwrap(),
                };
                (fr.1.clone(), Some(crate::fea_solve::nodal_stress(&o.mesh, &o.mat, &o.body_mats, &fr.1)))
            }
        };
        let m = &o.mesh;
        let disp: Vec<DVec3> = u.chunks(3).map(|c| DVec3::new(c[0], c[1], c[2])).collect();
        let vals: Vec<f64> = match (field, &stress) {
            ("stress", Some(s)) => s.iter().map(|x| crate::fea_solve::von_mises(x) as f64).collect(),
            ("max_principal", Some(s)) => s.iter().map(|x| crate::fea_solve::principal(x)[0] as f64).collect(),
            ("min_principal", Some(s)) => s.iter().map(|x| crate::fea_solve::principal(x)[2] as f64).collect(),
            ("safety", Some(s)) => {
                fea::node_safety(o, &u, s).into_iter().map(|v| v.min(10.0)).collect()
            }
            _ => disp.iter().map(|d| d.length()).collect(),
        };
        let field = if stress.is_none() || !matches!(field, "stress" | "max_principal" | "min_principal" | "safety") { "displacement" } else { field };
        let (lo, hi) = vals.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
        // safety on a fixed scale (red at 1 or below, blue at 10 or more), so a part that is safe everywhere
        // doesn't come out red; principal stresses keep their sign
        let (lo, hi) = match field {
            "safety" => (1.0, 10.0),
            "max_principal" | "min_principal" => (lo, hi),
            _ => (lo.min(0.0), hi),
        };
        let (blo, bhi) = m.nodes.iter().fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(a, b), p| (a.min(*p), b.max(*p)));
        let peak = fea::max_mag(&u).max(1e-300);
        let k = deform * (bhi - blo).length() * 0.05 / peak;
        // one mesh per colour band
        const BANDS: usize = 32;
        let mut meshes: Vec<crate::kernel::BodyMesh> = (0..BANDS).map(|_| Default::default()).collect();
        for (f, _) in &m.faces {
            for st in [[0, 3, 5], [3, 1, 4], [5, 4, 2], [3, 4, 5]] {
                let ids = st.map(|i| f[i] as usize);
                let p = ids.map(|i| m.nodes[i] + disp[i] * k);
                let val = ids.iter().map(|i| vals[*i]).sum::<f64>() / 3.0;
                let mut t = ((val - lo) / (hi - lo).max(1e-300)).clamp(0.0, 1.0);
                if field == "safety" {
                    t = 1.0 - t;
                }
                let band = ((t * BANDS as f64) as usize).min(BANDS - 1);
                let mm = &mut meshes[band];
                let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
                for q in p {
                    let i = mm.positions.len() as u32 / 3;
                    mm.positions.extend([q.x as f32, q.y as f32, q.z as f32]);
                    mm.normals.extend([n.x as f32, n.y as f32, n.z as f32]);
                    mm.indices.push(i);
                }
                mm.tri_face.push(0);
            }
        }
        for mm in meshes.iter_mut() {
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            for p in mm.positions.chunks(3) {
                for c in 0..3 {
                    lo[c] = lo[c].min(p[c] as f64);
                    hi[c] = hi[c].max(p[c] as f64);
                }
            }
            mm.bbox = [lo, hi];
        }
        let items: Vec<(&crate::kernel::BodyMesh, crate::assembly::Pose, [u8; 3])> = meshes
            .iter()
            .enumerate()
            .filter(|(_, mm)| !mm.indices.is_empty())
            .map(|(b, mm)| {
                let c = crate::fea_ui::colormap((b as f32 + 0.5) / BANDS as f32);
                (mm, crate::assembly::Pose::default(), [c.r(), c.g(), c.b()])
            })
            .collect();
        let view = a.get("view").and_then(|v| v.as_str()).unwrap_or("iso");
        let w = a.get("width").and_then(|v| v.as_u64()).unwrap_or(900).clamp(64, 4096) as u32;
        let h = a.get("height").and_then(|v| v.as_u64()).unwrap_or(700).clamp(64, 4096) as u32;
        let dir = super::direction_arg(a)?;
        let png = super::raster_scene(&items, &[], view, dir, w, h)?;
        // what the picture shows, its colour scale and how much the shape is exaggerated
        let (name, unit) = match field {
            "stress" => ("Von Mises stress", "MPa"),
            "max_principal" => ("Max principal stress", "MPa"),
            "min_principal" => ("Min principal stress", "MPa"),
            "safety" => ("Factor of safety", ""),
            _ if matches!(o.solution, Solution::Modal { .. }) => ("Displacement", "relative"),
            _ => ("Displacement", "mm"),
        };
        let what = match &o.solution {
            Solution::Static { .. } => "Static".to_string(),
            Solution::Modal { modes } => {
                let k = a.get("mode").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
                format!("Mode {k} · {} Hz", sig(modes[k - 1].freq))
            }
            Solution::Transient(t) => {
                let at = a.get("time").and_then(|v| v.as_f64());
                let tt = match at {
                    Some(tt) => t.frames.iter().min_by(|x, y| (x.0 - tt).abs().total_cmp(&(y.0 - tt).abs())).map(|f| f.0),
                    None => t.frames.iter().max_by(|x, y| fea::max_mag(&x.1).total_cmp(&fea::max_mag(&y.1))).map(|f| f.0),
                };
                format!("Transient · t = {}", fea::fmt_time(tt.unwrap_or(0.0)))
            }
        };
        let title = format!("{what} · {name}{}", if unit.is_empty() { String::new() } else { format!(" ({unit})") });
        let scale = if deform == 0.0 || matches!(o.solution, Solution::Modal { .. }) {
            if deform == 0.0 { "Undeformed shape".to_string() } else { "Mode shape exaggerated".to_string() }
        } else {
            format!("Deformation × {}", sig(k))
        };
        let size = bhi - blo;
        let foot = format!("{scale} · part {} × {} × {} mm · {}", sig(size.x), sig(size.y), sig(size.z), o.material);
        annotate(&png, &title, &foot, lo, hi, field == "safety", |t| crate::fea_ui::colormap(t)).map_err(|e| e.to_string())
    }
}

/// PNG of a slice through a flow result: field speed (default), pressure, vx, vy or vz on the plane
/// `plane` (x, y or z; default across the smallest extent's axis… the middle of the box) at `at` mm.
fn render_flow(s: &Study, r: &FlowResult, a: &Value) -> R<Vec<u8>> {
    let field = a.get("field").and_then(|v| v.as_str()).unwrap_or("speed");
    let field = if matches!(field, "pressure" | "vx" | "vy" | "vz") { field } else { "speed" };
    let g = r.grid();
    let axis = match a.get("plane").and_then(|v| v.as_str()) {
        Some("x") => 0,
        Some("y") => 1,
        Some("z") => 2,
        Some(p) => return Err(format!("plane: x, y or z (not {p})")),
        // the axis the box is thinnest along (a 2D-looking slice through a duct or round a part)
        None => (0..3).min_by_key(|&k| g.n[k]).unwrap_or(2),
    };
    let mid = (g.lo()[axis] + g.hi()[axis]) / 2.0;
    let at = a.get("at").and_then(|v| v.as_f64()).unwrap_or(mid);
    let sl = crate::cfd::study::slice(r, field, axis, at);
    let vals: Vec<f64> = sl.vals.iter().flatten().copied().collect();
    if vals.is_empty() {
        return Err(format!("no fluid on the {} = {at} mm plane", ["x", "y", "z"][axis]));
    }
    let (lo, hi) = vals.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
    let (lo, hi) = if field == "speed" { (0.0, hi.max(1e-12)) } else { (lo, hi.max(lo + 1e-12)) };
    let w = a.get("width").and_then(|v| v.as_u64()).unwrap_or(900).clamp(64, 4096) as u32;
    let h = a.get("height").and_then(|v| v.as_u64()).unwrap_or(700).clamp(64, 4096) as u32;
    // fit the slice into the picture between the title, the colour bar (left) and the footnote
    let (top, bottom, left, right) = (40.0, 34.0, 120.0, 16.0);
    let scale = ((w as f64 - left - right) / sl.w as f64).min((h as f64 - top - bottom) / sl.h as f64);
    let (ox, oy) = (left + (w as f64 - left - right - sl.w as f64 * scale) / 2.0, top + (h as f64 - top - bottom - sl.h as f64 * scale) / 2.0);
    let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    for py in 0..h {
        for px in 0..w {
            let fx = (px as f64 + 0.5 - ox) / scale;
            let fy = (oy + sl.h as f64 * scale - (py as f64 + 0.5)) / scale;
            if fx < 0.0 || fy < 0.0 || fx >= sl.w as f64 || fy >= sl.h as f64 {
                continue;
            }
            let k = fx as usize + sl.w * fy as usize;
            let c = match (sl.vals[k], sl.kind[k]) {
                (Some(v), _) => {
                    let c = crate::fea_ui::colormap(((v - lo) / (hi - lo)) as f32);
                    [c.r(), c.g(), c.b()]
                }
                (None, 1) => [70, 70, 75],
                (None, 2) => [150, 60, 200],
                (None, 4) => [225, 225, 230],
                _ => [245, 245, 245],
            };
            img.put_pixel(px, py, image::Rgba([c[0], c[1], c[2], 255]));
        }
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let (name, unit) = match field {
        "pressure" => ("Pressure", "Pa above ambient"),
        "vx" => ("Velocity x", "m/s"),
        "vy" => ("Velocity y", "m/s"),
        "vz" => ("Velocity z", "m/s"),
        _ => ("Speed", "m/s"),
    };
    let ax = ["x", "y", "z"];
    let k = (((at - g.origin[axis]) / g.h).round().max(0.0) as usize).min(g.n[axis] - 1);
    let title = format!("{} · {name} ({unit}) · {} = {} mm", s.name, ax[axis], sig(g.origin[axis] + k as f64 * g.h));
    let foot = format!(
        "{} across, {} up · {} mm cells · {} · {}{}",
        ax[sl.axes.0],
        ax[sl.axes.1],
        sig(g.h),
        s.flow.fluid,
        if r.converged { "settled" } else { "snapshot" },
        if r.ports.is_empty() {
            String::new()
        } else {
            format!(" · {}", r.ports.iter().map(|p| format!("{} {} l/min", p.name, sig(p.flow_l_min))).collect::<Vec<_>>().join(", "))
        }
    );
    annotate(&png, &title, &foot, lo, hi, false, |t| crate::fea_ui::colormap(t)).map_err(|e| e.to_string())
}

/// Draw a title, a colour bar with its scale (`lo` to `hi`; `rev`: low values red) and a footnote on a
/// rendered PNG.
fn annotate(png: &[u8], title: &str, foot: &str, lo: f64, hi: f64, rev: bool, colormap: impl Fn(f32) -> egui::Color32) -> Result<Vec<u8>, String> {
    use tiny_skia::{Paint, PathBuilder, Pixmap, Rect, Transform};
    let img = image::load_from_memory(png).map_err(|e| e.to_string())?.to_rgba8();
    let (w, h) = img.dimensions();
    let mut pm = Pixmap::from_vec(img.into_raw(), tiny_skia::IntSize::from_wh(w, h).ok_or("bad image size")?).ok_or("bad image")?;
    let face = ttf_parser::Face::parse(epaint_default_fonts::UBUNTU_LIGHT, 0).map_err(|e| e.to_string())?;
    let rect = |pm: &mut Pixmap, x: f32, y: f32, rw: f32, rh: f32, c: [u8; 4]| {
        if let Some(r) = Rect::from_xywh(x, y, rw, rh) {
            let mut paint = Paint::default();
            paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
            pm.fill_rect(r, &paint, Transform::identity(), None);
        }
    };
    // text with its baseline at (x, y), `px` pixels high; returns its width
    let text = |pm: &mut Pixmap, x: f32, y: f32, px: f32, t: &str, c: [u8; 4]| -> f32 {
        struct Out<'a> {
            pb: &'a mut PathBuilder,
            x: f32,
            y: f32,
            s: f32,
        }
        impl ttf_parser::OutlineBuilder for Out<'_> {
            fn move_to(&mut self, x: f32, y: f32) {
                self.pb.move_to(self.x + x * self.s, self.y - y * self.s);
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.pb.line_to(self.x + x * self.s, self.y - y * self.s);
            }
            fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
                self.pb.quad_to(self.x + x1 * self.s, self.y - y1 * self.s, self.x + x * self.s, self.y - y * self.s);
            }
            fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
                self.pb.cubic_to(self.x + x1 * self.s, self.y - y1 * self.s, self.x + x2 * self.s, self.y - y2 * self.s, self.x + x * self.s, self.y - y * self.s);
            }
            fn close(&mut self) {
                self.pb.close();
            }
        }
        let s = px / face.units_per_em() as f32;
        let mut pb = PathBuilder::new();
        let mut cx = x;
        for ch in t.chars() {
            let Some(g) = face.glyph_index(ch) else {
                cx += 500.0 * s;
                continue;
            };
            face.outline_glyph(g, &mut Out { pb: &mut pb, x: cx, y, s });
            cx += face.glyph_hor_advance(g).unwrap_or(500) as f32 * s;
        }
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
            paint.anti_alias = true;
            pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
        }
        cx - x
    };
    let fg = [0xe8, 0xea, 0xee, 0xff];
    let muted = [0xa8, 0xae, 0xb8, 0xff];
    let k = (h as f32 / 700.0).clamp(0.6, 3.0);
    // title along the top
    rect(&mut pm, 0.0, 0.0, w as f32, 30.0 * k, [0x16, 0x1a, 0x20, 0xe0]);
    text(&mut pm, 12.0 * k, 20.0 * k, 15.0 * k, title, fg);
    // colour bar on the left, high values at the top
    let (bx, by, bw, bh) = (16.0 * k, 52.0 * k, 16.0 * k, (h as f32 * 0.45).min(320.0 * k));
    rect(&mut pm, bx - 8.0 * k, by - 10.0 * k, 100.0 * k, bh + 20.0 * k, [0x16, 0x1a, 0x20, 0xc8]);
    let n = 48;
    for i in 0..n {
        let t = (i as f32 + 0.5) / n as f32;
        let c = colormap(if rev { 1.0 - t } else { t });
        rect(&mut pm, bx, by + bh * (1.0 - (i + 1) as f32 / n as f32), bw, bh / n as f32 + 0.6, [c.r(), c.g(), c.b(), 0xff]);
    }
    for i in 0..=4 {
        let t = i as f64 / 4.0;
        let v = lo + (hi - lo) * t;
        let y = by + bh * (1.0 - t as f32);
        rect(&mut pm, bx + bw, y - 0.5, 4.0 * k, 1.0, fg);
        let label = if rev && i == 4 && hi >= 10.0 { "≥ 10".to_string() } else { sig(v).to_string() };
        text(&mut pm, bx + bw + 7.0 * k, y + 4.0 * k, 12.0 * k, &label, fg);
    }
    // footnote along the bottom
    rect(&mut pm, 0.0, h as f32 - 24.0 * k, w as f32, 24.0 * k, [0x16, 0x1a, 0x20, 0xc8]);
    text(&mut pm, 12.0 * k, h as f32 - 8.0 * k, 12.0 * k, foot, muted);
    pm.encode_png().map_err(|e| e.to_string())
}

pub fn tools() -> Vec<Value> {
    let obj = |props: Value, req: &[&str]| json!({"type": "object", "properties": props, "required": req});
    let fields = json!({
        "simulation": {"type": "integer"}, "name": {"type": "string"}, "studio": {"type": "integer"}, "bodies": {"type": "array"},
        "analysis": {"type": "string"}, "material": {"type": "string"}, "print": {}, "loss_factors": {"type": "object"}, "mesh_size": {}, "refine": {"type": "boolean"}, "mesh_controls": {"type": "array"}, "mode": {"type": "string"}, "bcs": {"type": "array"}, "periodic": {"type": "array"}, "gravity": {}, "solver": {"type": "string"}, "modes": {"type": "integer"},
        "transient": {"type": "object"}, "supports": {"type": "array"}, "loads": {"type": "array"}, "flow": {"type": "object"}
    });
    vec![
        json!({"name": "create_simulation", "description": "Add a Simulation tab: linear elastic finite element analysis of a Part Studio's parts, or (analysis flow, settings in flow) a CFD flow study of air or water through or round them (auto-meshed with 10-node tetrahedra; parts that touch are bonded). Units mm, N, MPa, s. Fields: name, studio (default the active one), bodies [[f,i],…] (default every visible part), analysis (static: deflection and stress; modal: natural frequencies and mode shapes; transient: response over time), material (applies to every part; \"\" = each part's own material from set_part, and parts of different materials are meshed separately and bonded where they touch: Steel, Stainless steel, Stainless steel 303, Aluminium 6061, Aluminium 7075, Brass, Copper, Titanium, Tungsten alloy, Urethane foam, PLA, ABS, PETG, Nylon, Nylon (humid), ASA, PC, PLA-CF, PETG-CF, ASA-CF, PET-CF, PPS-CF, PA6-CF, PA6-CF (humid), PA12-CF, PA12-CF (humid), Oak, Pine; \"\" = the part's material, steel when unset), print (3D-printed plastic parts, FDM: null = solid isotropic; true = defaults; or {model: layered (default: transversely isotropic about build_dir, maker X-Y/Z data, failure by pressure-modified von Mises (1.3x stronger in compression) plus interlayer tension/shear) | isotropic (average modulus, weakest Z strength), infill (% sparse density, default 20), pattern: grid | triangles | honeycomb | gyroid (Gibson-Ashby scaling), walls (default 2), line_width (mm, 0.45), top_bottom (solid layers, 4), layer_height (mm, 0.2), build_dir ([x,y,z], default [0,0,1]), layer_bond (layer bond over the data sheet's Z strength, default 1; 0.5-0.8 for cool, fast or tall prints)}; applies to parts of PLA, PETG, ABS, ASA, PC, Nylon, Nylon (humid), PLA-CF, PETG-CF, ASA-CF, PET-CF, PPS-CF, PA6-CF, PA6-CF (humid), PA12-CF, PA12-CF (humid): walls and top/bottom skin are solid, the inside is infill, so mesh at or below the wall thickness on faces that matter), mesh_size (element size mm, null = auto), refine (default true: smaller elements at small holes and fillets, about a third of their radius, grading back to mesh_size), mesh_controls [{faces, size (element size mm on those faces), name}] (finer mesh where you expect the peak stress), mode (simple (default): supports and loads below; advanced: a static study with crackh3d's boundary conditions and solver, set with bcs, periodic, gravity and solver, and supports/loads ignored), bcs (advanced) [{type: fixed | displacement {u: [x|null, y|null, z|null] mm} | symmetry | pressure {p MPa} | traction {t: [x,y,z] MPa} | force {f: [x,y,z] N total} | spring {k: [x,y,z] N/mm³ per area} | remote_rigid {point, force, moment N·mm, u: [..|null], rot: [..|null] rad (null = free)} | remote_distributing {point, force, moment} | point_force {at: [x,y,z], f}, faces, name}], periodic (advanced) [{a: [face refs] (leads), b: [face refs] (follows), offset ([x,y,z] from A to B, default from face centres), jump ([x,y,z] mm: u_B - u_A, e.g. mean strain × offset), name}], gravity (advanced: [x,y,z] in g or null), solver (advanced: iterative (CG+AMG, default) | direct), modes (modal: how many, default 6), transient {profile: step | ramp | pulse (half-sine impact) | sine (shaking), time (ramp/pulse length s), frequency (sine Hz), duration (s, null = five periods of the lowest natural frequency), steps (default 400), damping (fraction of critical, default 0.02)}, loss_factors {material: η} (replace the library's structural loss factors; each material's η damps transient runs and modal results report each mode's loss factor and −60 dB decay time), supports [{kind: fixed | roller (slides on its faces, also symmetry planes), faces: [face refs {point, normal} from list_geometry], name}], loads [{kind: force (total N spread over the faces) | pressure (MPa into the faces) | gravity (value in g on the whole part), value, direction ([x,y,z] or \"-z\" etc., default -z), normal (force pushes into the faces instead), faces, at [x,y,z] + radius (only the part of the faces within radius of that point, e.g. an impact at the face centre), name}]. Static needs at least one support and one load; modal and transient work with or without supports (a free transient reports the vibration with the rigid motion taken out). Flow (CFD: lattice Boltzmann on a voxel grid, on the GPU when there is one): flow {domain: external (wind tunnel box round the parts at wind [x,y,z] m/s; tunnel [[x,y,z],[x,y,z]] mm or auto) | internal (the space inside the parts reached from the openings: close every opening of the duct with a lid part, ~1 mm thick, and pick the lid's inner face), fluid: air | water (density kg/m³, viscosity Pa·s override), openings [{type: velocity {speed m/s into the fluid} | flow_rate {flow l/min} | pressure {pressure Pa above ambient, default 0: an outlet} | fan {flow l/min free-air, pressure Pa stall: straight fan curve}, faces, name}], cell (mm, null = auto), time (s, null = until settled), turbulence (LES, default true)}; supports, loads and material are ignored. Returns the simulation index.", "inputSchema": obj(fields.clone(), &[])}),
        json!({"name": "edit_simulation", "description": "Change a Simulation tab (same fields as create_simulation; supports and loads replace the whole lists).", "inputSchema": obj(fields, &["simulation"])}),
        json!({"name": "solve_simulation", "description": "Mesh and solve a Simulation tab. Static: largest von Mises stress and where, largest displacement, factor of safety (yield / max stress; 3D-printed parts: the walls' margin by the layered criterion (the infill's when nothing is wall), plus infill_factor_of_safety), reaction force of each support. Modal: natural frequencies with effective mass shares along x, y, z. Transient: lowest natural frequency, time step, peak displacement and when, peak stress, and a displacement history. Flow: flow through each opening (l/min, positive in) with mean speed and pressure, the flow balance and how evenly several outlets share it (outlet_spread), force on each part (drag and lift in a wind tunnel), the fastest speed and where, cells, device, steps and whether the flow settled; results are kept on disk, so a solved study isn't solved again. render:true also returns a PNG (as render_simulation).", "inputSchema": obj(json!({"simulation": {"type": "integer"}, "render": {"type": "boolean"}, "field": {"type": "string"}, "mode": {"type": "integer"}, "time": {"type": "number"}, "deform": {"type": "number"}, "plane": {"type": "string"}, "at": {"type": "number"}, "view": {"type": "string"}, "direction": {"type": "array"}, "width": {"type": "integer"}, "height": {"type": "integer"}}), &["simulation"])}),
        json!({"name": "export_simulation_web", "description": "Save a Simulation tab's result as a self-contained HTML page (opens in a browser, three.js from a CDN): the part's surface coloured by a field (static: von Mises, displacement, factor of safety, principal stresses; transient: stress or displacement), a deformation scale slider, each mode's shape swinging (modal) or the response playing over time (transient), and tap to read the value at a point. Solves first unless this study was just solved.", "inputSchema": obj(json!({"simulation": {"type": "integer"}, "path": {"type": "string"}}), &["simulation", "path"])}),
        json!({"name": "render_simulation", "description": "PNG of a Simulation tab's result as a colour map (blue low → red high). Flow studies: a slice through the flow (field speed, pressure, vx, vy, vz; plane x | y | z at at mm, default the box's thinnest axis through its middle; parts dark grey, openings purple). Structural studies: on the exaggerated deformed shape: field stress (von Mises, default), max_principal, min_principal, displacement, or safety (red where the factor of safety is low); the picture carries a title, a colour scale and the deformation scale; mode (modal, 1-based), time (transient s; default the moment of largest displacement), deform (× the automatic exaggeration, 0 = undeformed), view/direction/width/height/path as in render.", "inputSchema": obj(json!({"simulation": {"type": "integer"}, "field": {"type": "string"}, "mode": {"type": "integer"}, "time": {"type": "number"}, "deform": {"type": "number"}, "plane": {"type": "string"}, "at": {"type": "number"}, "view": {"type": "string"}, "direction": {"type": "array"}, "width": {"type": "integer"}, "height": {"type": "integer"}, "path": {"type": "string"}}), &["simulation"])}),
    ]
}
