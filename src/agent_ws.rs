//! Agent tools for the rest of the document: more Part Studios, Assemblies and Drawings.

use glam::{DMat3, DVec3};
use serde_json::{json, Value};

use super::{id_arg, round, Session, R};
use crate::assembly::{self, Assembly, Connector, ExplodeStep, Instance, Mate, MateKind, Pose, Relation, RelationKind};
use crate::doc::{BodyId, Document};
use crate::drawing::{DimTol, DrawDim, DrawView, Drawing, Gdt, Note, GDT_KINDS};
use crate::drawing_ui::{self, DocCtx, Prim};
use crate::kernel::{BodyMesh, ProjView, RebuildResult};

impl DocCtx for Session {
    fn ws(&self) -> &crate::workspace::Workspace {
        &self.ws
    }
    fn bodies(&self, studio: usize) -> &[BodyMesh] {
        if studio == self.cur { &self.result.bodies } else { self.others.get(&studio).map(|r| r.bodies.as_slice()).unwrap_or(&[]) }
    }
    fn studio_doc(&self, studio: usize) -> Option<&Document> {
        if studio == self.cur { Some(&self.doc) } else { self.ws.studios.get(studio).map(|s| &s.doc) }
    }
    fn proj(&self, key: &drawing_ui::ProjKey) -> Option<&ProjView> {
        self.proj.get(key)
    }
}

const DIM_KINDS: [&str; 6] = ["aligned", "horizontal", "vertical", "radius", "diameter", "angle"];

fn arr3(v: &Value) -> Option<DVec3> {
    let a = v.as_array()?;
    Some(DVec3::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?))
}

fn arr2(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
}

fn mat_rows(m: DMat3) -> Value {
    let r = |v: DVec3| json!([round(v.x), round(v.y), round(v.z)]);
    json!([r(m.row(0)), r(m.row(1)), r(m.row(2))])
}

fn mate_kind(s: &str) -> R<MateKind> {
    MateKind::ALL.into_iter().find(|k| format!("{k:?}").eq_ignore_ascii_case(s)).ok_or_else(|| format!("unknown mate kind {s}: fastened, revolute, slider, cylindrical, planar or ball"))
}

/// Pose from {position:[x,y,z], rotate:{axis:[x,y,z], angle:deg}} on top of `base`.
fn pose_arg(a: &Value, base: Pose) -> Pose {
    let mut p = base;
    if let Some(r) = a.get("rotate") {
        let axis = r.get("axis").and_then(arr3).unwrap_or(DVec3::Z).normalize_or(DVec3::Z);
        let ang = r.get("angle").and_then(|v| v.as_f64()).unwrap_or(0.0).to_radians();
        p.r = (DMat3::from_axis_angle(axis, ang) * p.m()).to_cols_array();
    }
    if let Some(t) = a.get("position").and_then(arr3) {
        p.t = t.into();
    }
    p
}

impl Session {
    /// Copy the live Part Studio back into the workspace.
    pub(super) fn sync(&mut self) {
        if self.ws.studios.is_empty() {
            self.ws.studios.push(crate::workspace::Studio { name: "Part Studio 1".into(), doc: Document::default() });
        }
        let cur = self.cur.min(self.ws.studios.len() - 1);
        self.cur = cur;
        self.ws.studios[cur].doc = self.doc.clone();
    }

    pub(super) fn tabs_summary(&self) -> Value {
        json!({
            "part_studios": self.ws.studios.iter().enumerate().map(|(i, s)| json!({"index": i, "name": s.name, "active": i == self.cur})).collect::<Vec<_>>(),
            "assemblies": self.ws.assemblies.iter().enumerate().map(|(i, a)| json!({"index": i, "name": a.name, "instances": a.instances.len(), "mates": a.mates.len()})).collect::<Vec<_>>(),
            "drawings": self.ws.drawings.iter().enumerate().map(|(i, d)| json!({"index": i, "name": d.name, "sheets": d.sheet_count(), "views": d.views.len()})).collect::<Vec<_>>(),
            "manufacture": self.ws.cams.iter().enumerate().map(|(i, c)| json!({"index": i, "name": c.name, "studio": c.studio, "tools": c.tools.len(), "operations": c.ops.len()})).collect::<Vec<_>>(),
            "simulations": self.ws.sims.iter().enumerate().map(|(i, s)| json!({"index": i, "name": s.name, "studio": s.studio, "analysis": s.analysis.key()})).collect::<Vec<_>>(),
        })
    }

    /// Before another Part Studio becomes the active one: keep this one's build for `ensure_built`.
    /// Only a build of the document as it is now (its key says so), not one with changes still deferred
    /// or with features skipped after a timeout.
    fn keep_active_build(&mut self) {
        self.kernel.set_studios(self.ws.studios.iter().map(|s| s.doc.clone()).collect());
        if !self.dirty && self.result.key != 0 && self.result.key == self.kernel.cache_key(&self.doc) {
            self.built.insert(self.cur, self.result.clone());
        } else {
            self.built.remove(&self.cur);
        }
    }

    /// Make sure a Part Studio other than the active one has been built.
    pub(super) fn ensure_built(&mut self, studio: usize) -> R<()> {
        if studio == self.cur || self.others.contains_key(&studio) {
            return Ok(());
        }
        let doc = self.ws.studios.get(studio).ok_or_else(|| format!("no Part Studio {studio}"))?.doc.clone();
        // as it was built while it was the active one, when nothing it is built from changed since
        if self.built.contains_key(&studio) {
            self.kernel.set_studios(self.ws.studios.iter().map(|s| s.doc.clone()).collect());
            let key = self.kernel.cache_key(&doc);
            match self.built.get(&studio).filter(|r| r.key == key) {
                Some(r) => {
                    self.others.insert(studio, r.clone());
                    return Ok(());
                }
                None => {
                    self.built.remove(&studio);
                }
            }
        }
        let r: RebuildResult = self.kernel.rebuild_blocking(studio, &doc)?;
        self.keep_built(&r);
        self.others.insert(studio, r);
        Ok(())
    }

    pub(super) fn build_for_assembly(&mut self, ai: usize) -> R<()> {
        let a = self.ws.assemblies.get(ai).ok_or_else(|| format!("no assembly {ai}"))?;
        let mut studios: Vec<usize> = a.instances.iter().flat_map(|x| assembly::leaves(&self.ws.assemblies, x)).map(|l| l.studio).collect();
        let mut seen = std::collections::HashSet::new();
        studios.retain(|s| seen.insert(*s));
        // those still to build, with a progress line on stderr for each (the phone app shows the
        // last one while a big assembly builds: rCAD reads the built ones back from the build
        // cache, but the first time each Part Studio is built from scratch)
        let todo: Vec<usize> = studios.into_iter().filter(|&s| s != self.cur && !self.others.contains_key(&s)).collect();
        let n = todo.len();
        for (k, s) in todo.into_iter().enumerate() {
            if n > 1 {
                let name = self.ws.studios.get(s).map(|x| x.name.as_str()).unwrap_or("");
                eprintln!("Building Part Studio “{name}” ({} of {n})", k + 1);
            }
            self.ensure_built(s)?;
        }
        Ok(())
    }

    pub(super) fn mesh(&self, studio: usize, body: BodyId) -> Option<&BodyMesh> {
        self.bodies(studio).iter().find(|b| b.id == body)
    }

    fn centroid_local(&self, x: &Instance) -> DVec3 {
        let (mut sum, mut w) = (DVec3::ZERO, 0.0);
        for l in assembly::leaves(&self.ws.assemblies, x) {
            if let Some(m) = self.mesh(l.studio, l.body) {
                let v = m.volume.abs().max(1e-9);
                sum += l.pose.apply(m.centroid.into()) * v;
                w += v;
            }
        }
        if w > 0.0 { sum / w } else { DVec3::ZERO }
    }

    /// Move mate connectors onto the parts' current geometry, then solve. Failed mates include
    /// those whose geometry is gone.
    fn solve(&mut self, ai: usize, hold: &[u64]) -> Vec<u64> {
        let lost = self.refresh_connectors(ai);
        let centers: Vec<(u64, DVec3)> = self.ws.assemblies[ai].instances.iter().map(|x| (x.id, self.centroid_local(x))).collect();
        let r = assembly::solve(&mut self.ws.assemblies[ai], hold, &|x: &Instance| centers.iter().find(|c| c.0 == x.id).map(|c| c.1).unwrap_or(DVec3::ZERO));
        let mut failed = r.failed;
        for m in lost {
            if !failed.contains(&m) {
                failed.push(m);
            }
        }
        failed
    }

    /// Solve with mates held by `drives` (a simulation's motors); the mates that fail.
    pub(super) fn solve_driven(&mut self, ai: usize, drives: &[assembly::Drive]) -> Vec<u64> {
        let centers: Vec<(u64, DVec3)> = self.ws.assemblies[ai].instances.iter().map(|x| (x.id, self.centroid_local(x))).collect();
        assembly::solve_driven(&mut self.ws.assemblies[ai], &[], &|x: &Instance| centers.iter().find(|c| c.0 == x.id).map(|c| c.1).unwrap_or(DVec3::ZERO), drives).failed
    }

    fn refresh_connectors(&mut self, ai: usize) -> Vec<u64> {
        let meshes: std::collections::HashMap<(usize, BodyId), BodyMesh> = self.ws.assemblies[ai]
            .instances
            .iter()
            .flat_map(|x| assembly::leaves(&self.ws.assemblies, x))
            .filter_map(|l| self.mesh(l.studio, l.body).map(|m| ((l.studio, l.body), m.clone())))
            .collect();
        assembly::refresh_connectors(&mut self.ws.assemblies, ai, &|s, b| meshes.get(&(s, b)))
    }

    /// Bring an assembly up to date with its parts: connectors follow the geometry and the
    /// mates are solved again when anything moved.
    pub(super) fn settle(&mut self, ai: usize) -> Vec<u64> {
        let before = serde_json::to_string(&self.ws.assemblies[ai].mates).unwrap_or_default();
        let lost = self.refresh_connectors(ai);
        if serde_json::to_string(&self.ws.assemblies[ai].mates).unwrap_or_default() != before || !lost.is_empty() {
            return self.solve(ai, &[]);
        }
        assembly::failed_mates(&self.ws.assemblies[ai])
    }

    /// A mate connector from {instance, face:[x,y,z]} / {instance, edge:[x,y,z]} (points in the
    /// instance's own coordinates, as list_geometry reports them) or {instance, origin, z, x}.
    fn connector(&self, ai: usize, v: &Value) -> R<Connector> {
        let id = v.get("instance").and_then(|i| i.as_u64()).ok_or("each side needs an instance id")?;
        let a = &self.ws.assemblies[ai];
        let x = a.instance(id).ok_or_else(|| format!("no instance {id}"))?;
        if let (Some(o), Some(z)) = (v.get("origin").and_then(arr3), v.get("z").and_then(arr3)) {
            let z = z.normalize();
            let xx = v.get("x").and_then(arr3).map(|x| x.normalize()).unwrap_or_else(|| DVec3::from(crate::kernel::frame_from(o, z).x));
            return Ok(Connector { inst: id, origin: o.into(), z: z.into(), x: xx.into(), on: None });
        }
        let (pt, is_edge) = match (v.get("face").and_then(arr3), v.get("edge").and_then(arr3)) {
            (Some(p), _) => (p, false),
            (_, Some(p)) => (p, true),
            _ => return Err("give face:[x,y,z], edge:[x,y,z] or origin+z for each side".into()),
        };
        // nearest face or edge over the instance's parts
        let mut best: Option<(f64, usize, Option<usize>, Option<usize>, DVec3)> = None;
        // numbered like the connectors' leaf (hidden parts of a sub-assembly included)
        let leaves = assembly::leaves_with(&self.ws.assemblies, x, true);
        for (li, l) in leaves.iter().enumerate() {
            let Some(m) = self.mesh(l.studio, l.body) else { continue };
            let lp = l.pose.inverse_apply(pt);
            if is_edge {
                for (ei, e) in m.edges.iter().enumerate() {
                    let d = e.pts.windows(2).map(|s| seg_dist(lp, DVec3::from(s[0].map(|v| v as f64)), DVec3::from(s[1].map(|v| v as f64)))).fold(f64::INFINITY, f64::min);
                    if best.map(|b| d < b.0).unwrap_or(true) {
                        best = Some((d, li, None, Some(ei), lp));
                    }
                }
            } else {
                for (ti, t) in m.indices.chunks(3).enumerate() {
                    let p = |i: u32| DVec3::new(m.positions[3 * i as usize] as f64, m.positions[3 * i as usize + 1] as f64, m.positions[3 * i as usize + 2] as f64);
                    let d = tri_dist(lp, p(t[0]), p(t[1]), p(t[2]));
                    if best.map(|b| d < b.0).unwrap_or(true) {
                        best = Some((d, li, Some(m.tri_face[ti] as usize), None, lp));
                    }
                }
            }
        }
        let (d, li, face, edge, lp) = best.ok_or("that instance has no geometry yet")?;
        if d > 0.5 {
            return Err(format!("no {} of instance {id} within 0.5 mm of that point (nearest is {} mm away)", if is_edge { "edge" } else { "face" }, round(d)));
        }
        let l = leaves[li];
        let m = self.mesh(l.studio, l.body).unwrap();
        let c = assembly::infer_connector(id, li, m, face, edge, lp).ok_or("could not place a connector there")?;
        Ok(Connector { origin: l.pose.apply(c.origin.into()).into(), z: l.pose.dir(c.z.into()).into(), x: l.pose.dir(c.x.into()).into(), ..c })
    }

    fn asm_info(&mut self, ai: usize, interference: bool) -> R<Value> {
        self.build_for_assembly(ai)?;
        let failed = self.settle(ai);
        let a = &self.ws.assemblies[ai];
        let name_of = |s: usize, b: BodyId| {
            self.studio_doc(s).and_then(|d| d.parts.get(&crate::doc::body_key(b))).and_then(|p| p.name.clone()).or_else(|| self.mesh(s, b).map(|m| m.name.clone())).unwrap_or_default()
        };
        let insts: Vec<Value> = a
            .instances
            .iter()
            .map(|x| {
                let mut lo = DVec3::splat(f64::INFINITY);
                let mut hi = DVec3::splat(f64::NEG_INFINITY);
                for l in assembly::leaves(&self.ws.assemblies, x) {
                    if let Some(m) = self.mesh(l.studio, l.body) {
                        let p = x.pose.compose(&l.pose);
                        for c in 0..8 {
                            let w = p.apply(DVec3::new(m.bbox[c & 1][0], m.bbox[(c >> 1) & 1][1], m.bbox[(c >> 2) & 1][2]));
                            lo = lo.min(w);
                            hi = hi.max(w);
                        }
                    }
                }
                json!({
                    "id": x.id,
                    "name": x.name,
                    "part": if x.sub.is_none() { json!({"studio": x.studio, "body": [x.body.0, x.body.1], "name": name_of(x.studio, x.body)}) } else { Value::Null },
                    "sub_assembly": x.sub,
                    "position": x.pose.t.map(round),
                    "rotation_rows": mat_rows(x.pose.m()),
                    "fixed": x.fixed,
                    "hidden": x.hidden,
                    "world_bbox": if lo.x.is_finite() { json!([[round(lo.x), round(lo.y), round(lo.z)], [round(hi.x), round(hi.y), round(hi.z)]]) } else { Value::Null },
                })
            })
            .collect();
        let mates: Vec<Value> = a.mates.iter().map(|m| json!({"id": m.id, "name": m.name, "kind": format!("{:?}", m.kind).to_lowercase(), "a": m.a.map(|c| c.inst), "b": m.b.map(|c| c.inst), "offset": m.offset, "rotation": m.rotation, "flip": m.flip, "suppressed": m.suppressed})).collect();
        let bom: Vec<Value> = crate::asm_ui::bom(self, a)
            .into_iter()
            .map(|r| {
                let mut v = json!({"item": r.item, "part": r.name, "qty": r.qty, "material": r.material, "mass_g": r.mass.map(round)});
                if !r.stock.is_empty() {
                    v["stock"] = json!(r.stock);
                }
                v
            })
            .collect();
        let mut v = json!({"name": a.name, "instances": insts, "mates": mates, "bom": bom, "explode_steps": a.explode_steps, "failed_mates": failed});
        if !a.groups.is_empty() {
            v["groups"] = json!(a.groups.iter().map(|g| json!({"id": g.id, "name": g.name, "instances": g.members})).collect::<Vec<_>>());
        }
        if interference {
            let mut items = vec![];
            let mut ids = vec![];
            for x in a.instances.iter().filter(|x| !x.hidden) {
                for l in assembly::leaves(&self.ws.assemblies, x) {
                    let p = x.pose.compose(&l.pose);
                    let (m, t) = (p.m(), p.t);
                    items.push((l.studio, l.body, [m.x_axis.x, m.y_axis.x, m.z_axis.x, t[0], m.x_axis.y, m.y_axis.y, m.z_axis.y, t[1], m.x_axis.z, m.y_axis.z, m.z_axis.z, t[2]]));
                    ids.push(x.id);
                }
            }
            let pairs = self.kernel.interference_blocking(items)?;
            v["interference"] = json!(pairs.into_iter().filter(|(i, j, _)| ids[*i] != ids[*j]).map(|(i, j, vol)| json!({"a": ids[i], "b": ids[j], "volume_mm3": round(vol)})).collect::<Vec<_>>());
        }
        Ok(v)
    }

    /// The box an assembly's visible parts fill as it stands.
    pub(super) fn assembly_bounds(&mut self, ai: usize) -> R<(DVec3, DVec3)> {
        self.build_for_assembly(ai)?;
        let asm = &self.ws.assemblies[ai];
        let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
        for x in asm.instances.iter().filter(|x| !x.hidden) {
            for l in assembly::leaves(&self.ws.assemblies, x) {
                if let Some(b) = self.mesh(l.studio, l.body) {
                    let pose = x.pose.compose(&l.pose);
                    for c in 0..8 {
                        let p = pose.apply(DVec3::new(b.bbox[c & 1][0], b.bbox[(c >> 1) & 1][1], b.bbox[(c >> 2) & 1][2]));
                        lo = lo.min(p);
                        hi = hi.max(p);
                    }
                }
            }
        }
        Ok((lo, hi))
    }

    pub(super) fn render_assembly(&mut self, ai: usize, a: &Value) -> R<Vec<u8>> {
        self.render_assembly_in(ai, a, None)
    }

    pub(super) fn render_assembly_in(&mut self, ai: usize, a: &Value, fit: Option<(DVec3, DVec3)>) -> R<Vec<u8>> {
        self.build_for_assembly(ai)?;
        let asm = &self.ws.assemblies[ai];
        let explode = a.get("explode").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let centers: Vec<DVec3> = asm.instances.iter().map(|x| x.pose.apply(self.centroid_local(x))).collect();
        let mid = centers.iter().fold(DVec3::ZERO, |s, p| s + *p) / centers.len().max(1) as f64;
        let mut items = vec![];
        for (k, x) in asm.instances.iter().enumerate().filter(|(_, x)| !x.hidden) {
            let mut pose = x.pose;
            if explode > 0.0 {
                if asm.explode_steps.is_empty() {
                    pose.t = (DVec3::from(pose.t) + (centers[k] - mid) * explode).into();
                } else {
                    let total = explode.clamp(0.0, 1.0) * asm.explode_steps.len() as f64;
                    for (i, st) in asm.explode_steps.iter().enumerate() {
                        if st.insts.contains(&x.id) {
                            pose.t = (DVec3::from(pose.t) + DVec3::from(st.dir).normalize_or_zero() * st.distance * (total - i as f64).clamp(0.0, 1.0)).into();
                        }
                    }
                }
            }
            for l in assembly::leaves(&self.ws.assemblies, x) {
                if let Some(m) = self.mesh(l.studio, l.body) {
                    let col = self.studio_doc(l.studio).and_then(|d| d.parts.get(&crate::doc::body_key(l.body))).and_then(|p| p.color).unwrap_or([0x9a, 0xa9, 0xba]);
                    items.push((m, pose.compose(&l.pose), col));
                }
            }
        }
        let view = a.get("view").and_then(|v| v.as_str()).unwrap_or("iso");
        let w = a.get("width").and_then(|v| v.as_u64()).unwrap_or(800).clamp(64, 4096) as u32;
        let h = a.get("height").and_then(|v| v.as_u64()).unwrap_or(600).clamp(64, 4096) as u32;
        let dir = super::direction_arg(a)?;
        super::raster_scene_in(&items, &[], view, dir, w, h, fit)
    }

    /// Fetch the projections a drawing needs, then let its dimensions follow the model.
    fn project_drawing(&mut self, di: usize) -> R<()> {
        let d = self.ws.drawings.get(di).ok_or_else(|| format!("no drawing {di}"))?.clone();
        for v in d.views.iter().filter(|v| v.detail.is_none()) {
            if let Some(ai) = v.assembly {
                if ai >= self.ws.assemblies.len() {
                    return Err(format!("view {} shows assembly {ai}, which does not exist", v.id));
                }
                self.build_for_assembly(ai)?;
                self.settle(ai);
            } else {
                self.ensure_built(v.studio)?;
            }
            let key = drawing_ui::view_key(&self.ws, &d, v);
            if self.proj.contains_key(&key) {
                continue;
            }
            let req = drawing_ui::view_req(&self.ws, v);
            let doc = if v.assembly.is_some() {
                self.kernel.set_studios(self.ws.studios.iter().map(|s| s.doc.clone()).collect());
                Document::default()
            } else {
                self.studio_doc(v.studio).cloned().ok_or("no such Part Studio")?
            };
            let pv = self.kernel.project_blocking(key.0, &key.1, &doc, vec![req])?;
            if let Some(p) = pv.into_iter().next() {
                self.proj.insert(key, p);
            }
        }
        // a BOM table needs its assembly's parts
        if let Some((ai, _)) = self.ws.drawings[di].bom {
            if ai < self.ws.assemblies.len() {
                self.build_for_assembly(ai)?;
            }
        }
        let mut d = self.ws.drawings[di].clone();
        if drawing_ui::refresh(self, &mut d) {
            self.ws.drawings[di] = d;
        }
        Ok(())
    }

    pub(super) fn export_drawing_tab(&mut self, di: usize, format: &str, a: &Value) -> R<Vec<u8>> {
        self.sync();
        self.project_drawing(di)?;
        let d = self.ws.drawings[di].clone();
        let size = drawing_ui::sheet_size(&d.sheet);
        let sheet = match a.get("sheet").and_then(|s| s.as_u64()) {
            Some(0) => return Err("sheet numbers start at 1".into()),
            Some(s) if s as usize > d.sheet_count() => return Err(format!("sheet {s}: the drawing has {} sheet(s)", d.sheet_count())),
            Some(s) => s as usize - 1,
            None => 0,
        };
        Ok(match format {
            "pdf" => {
                let pages: Vec<Vec<Prim>> = (0..d.sheet_count()).map(|i| drawing_ui::sheet_prims(self, &d, i)).collect();
                let refs: Vec<&[Prim]> = pages.iter().map(|p| p.as_slice()).collect();
                crate::drawing_export::pdf_pages(&refs, size)
            }
            "dxf" => crate::drawing_export::dxf(&drawing_ui::sheet_prims(self, &d, sheet)).into_bytes(),
            "svg" => crate::drawing_export::svg(&drawing_ui::sheet_prims(self, &d, sheet), size).into_bytes(),
            "png" => crate::drawing_export::png(&drawing_ui::sheet_prims(self, &d, sheet), size, a.get("width").and_then(|w| w.as_u64()).unwrap_or(1600).clamp(200, 6000) as u32)?,
            _ => return Err("format must be pdf, svg, dxf or png".into()),
        })
    }

    fn drawing_info(&mut self, di: usize) -> R<Value> {
        self.sync();
        self.project_drawing(di)?;
        let d = &self.ws.drawings[di];
        let views: Vec<Value> = d
            .views
            .iter()
            .map(|v| {
                let p = drawing_ui::view_proj(self, d, v);
                // corners and circles to dimension, in the view's own coordinates (model mm)
                let mut pts: Vec<[f64; 2]> = vec![];
                let mut circles: Vec<Value> = vec![];
                let mut lines: Vec<Value> = vec![];
                if let Some(p) = p {
                    for pl in &p.visible {
                        if let Some((c, r, full)) = drawing_ui::fit_circle(pl) {
                            let mut cv = json!({"center": c.map(round), "radius": round(r), "full": full});
                            if !full {
                                let (a0, a1) = drawing_ui::arc_span(pl, c);
                                cv["angles_deg"] = json!([round(a0.to_degrees()), round(a1.to_degrees())]);
                            }
                            circles.push(cv);
                            continue;
                        }
                        for q in [pl[0], pl[pl.len() - 1]] {
                            if !pts.iter().any(|x| (x[0] - q[0]).abs() + (x[1] - q[1]).abs() < 1e-6) {
                                pts.push(q);
                            }
                        }
                        if pl.len() == 2 && lines.len() < 60 {
                            lines.push(json!([pl[0].map(round), pl[1].map(round)]));
                        }
                    }
                }
                pts.truncate(80);
                let mut j = json!({
                    "id": v.id, "studio": v.studio, "dir": v.dir, "sheet": v.sheet + 1, "position": v.pos.map(round), "scale": v.scale,
                    "model_bbox_2d": p.map(|p| json!([p.bbox[0].map(round), p.bbox[1].map(round)])),
                    "points": pts.iter().map(|q| q.map(round)).collect::<Vec<_>>(), "circles": circles, "lines": lines,
                    "detail_of": v.detail.map(|x| x.0),
                    "hidden_lines": v.hidden_lines,
                });
                if let Some(b) = v.body {
                    j["body"] = json!([b.0, b.1]);
                }
                if let Some(a) = v.assembly {
                    j["assembly"] = json!(a);
                }
                if !v.letter.is_empty() {
                    j["letter"] = json!(v.letter);
                }
                if drawing_ui::is_section(v) {
                    j["cut"] = json!(v.cut.or(p.and_then(|p| p.cut)).map(round));
                }
                j
            })
            .collect();
        let warnings = drawing_ui::warnings(self, d);
        Ok(json!({
            "name": d.name, "sheet_size": d.sheet, "sheets": d.sheet_count(), "views": views,
            "dimensions": d.dims.iter().map(|x| {
                let mut j = json!({"id": x.id, "view": x.view, "kind": DIM_KINDS.get(x.kind as usize), "a": x.a.map(round), "b": x.b.map(round), "prefix": x.prefix});
                let u = d.views.iter().find(|v| v.id == x.view).and_then(|v| self.studio_doc(v.studio)).map(|doc| doc.units).unwrap_or_default();
                let value = match x.kind {
                    1 => Some((x.b[0] - x.a[0]).abs()),
                    2 => Some((x.b[1] - x.a[1]).abs()),
                    0 => Some(glam::DVec2::from(x.a).distance(x.b.into())),
                    3 => Some(glam::DVec2::from(x.a).distance(x.b.into())),
                    4 => Some(glam::DVec2::from(x.a).distance(x.b.into()) * 2.0),
                    _ => None,
                };
                if let Some(v) = value {
                    j["text"] = json!(format!("{}{}{}{}", x.prefix, match x.kind { 3 => "R", 4 => "Ø", _ => "" }, drawing_ui::fmt_len(d, u, v), x.suffix));
                }
                if !x.suffix.is_empty() {
                    j["suffix"] = json!(x.suffix);
                }
                if !x.auto.is_empty() {
                    j["auto"] = json!(x.auto);
                }
                if x.dangling {
                    j["dangling"] = json!(true);
                }
                if let Some(t) = x.tol {
                    j["tolerance"] = json!(t);
                }
                j
            }).collect::<Vec<_>>(),
            "notes": d.notes.iter().map(|n| json!({"id": n.id, "text": n.text, "position": n.pos, "sheet": n.sheet + 1})).collect::<Vec<_>>(),
            "gdt": d.gdts.iter().map(|g| json!({"id": g.id, "kind": g.kind, "tolerance": g.tol, "datums": g.datums, "position": g.pos, "sheet": g.sheet + 1})).collect::<Vec<_>>(),
            "title_block": d.title, "decimals": d.decimals,
            "warnings": warnings,
            "note": "Coordinates: view points/circles are in the view's model mm (pass them to dimension a/b); positions are sheet mm from the bottom-left. Dimensions are attached to the model's edges and follow model changes; 'dangling' ones lost their geometry.",
        }))
    }

    fn drawing_item(&mut self, di: usize, it: &Value) -> R<Value> {
        let ty = it.get("type").and_then(|t| t.as_str()).ok_or("each item needs a type")?.to_string();
        let sheet = it.get("sheet").and_then(|s| s.as_u64()).map(|s| (s as usize).max(1) - 1).unwrap_or(0);
        let d = &mut self.ws.drawings[di];
        if sheet >= d.sheet_count() {
            d.sheets = sheet + 1;
        }
        d.next_id += 1;
        let id = d.next_id;
        let view_of = |d: &Drawing| -> R<DrawView> {
            let v = it.get("view").and_then(|v| v.as_u64()).ok_or("give view (a view id)")?;
            d.views.iter().find(|x| x.id == v).cloned().ok_or_else(|| format!("no view {v}"))
        };
        match ty.as_str() {
            "view" => {
                let assembly = it.get("assembly").and_then(|s| s.as_u64()).map(|a| a as usize);
                if let Some(ai) = assembly {
                    if ai >= self.ws.assemblies.len() {
                        return Err(format!("no assembly {ai}"));
                    }
                }
                let studio = it.get("studio").and_then(|s| s.as_u64()).unwrap_or(self.cur as u64) as usize;
                let dir = it.get("dir").and_then(|s| s.as_str()).unwrap_or("front").to_string();
                if !drawing_ui::DIRS.iter().any(|x| x.0 == dir) {
                    return Err(format!("dir must be one of {}", drawing_ui::DIRS.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")));
                }
                let body = match it.get("body").and_then(|b| b.as_array()) {
                    Some(b) => Some((b.first().and_then(|v| v.as_u64()).ok_or("body [f,i]")?, b.get(1).and_then(|v| v.as_u64()).ok_or("body [f,i]")? as u32)),
                    None => None,
                };
                let section = dir.starts_with("section:");
                // a section's cutting plane through a model point, or at a distance along the view direction
                let (dv, _) = drawing_ui::dir_vectors(&dir);
                let cut = it.get("through").and_then(arr3).map(|p| p.dot(DVec3::from(dv))).or_else(|| it.get("cut").and_then(|c| c.as_f64()));
                let scale = it.get("scale").and_then(|s| s.as_f64()).or_else(|| d.views.first().map(|v| v.scale)).unwrap_or(1.0);
                let size = drawing_ui::sheet_size(&d.sheet);
                let pos = it.get("position").and_then(arr2).unwrap_or([size[0] / 2.0, size[1] / 2.0]);
                let hidden_lines = it.get("hidden_lines").and_then(|h| h.as_bool()).unwrap_or(false);
                let letter = if section { it.get("letter").and_then(|l| l.as_str()).map(String::from).unwrap_or_else(|| drawing_ui::next_letter(d)) } else { String::new() };
                let parent = it.get("parent").and_then(|p| p.as_u64());
                let balloons = it.get("balloons").and_then(|b| b.as_bool()).unwrap_or(assembly.is_some());
                d.views.push(DrawView { id, studio, dir, pos, scale, hidden_lines, sheet, body, assembly, cut: if section { cut } else { None }, letter, parent, balloons, ..Default::default() });
                Ok(json!({"view": id}))
            }
            "section" => {
                // cut a view along a horizontal or vertical line through a point of it
                let src = view_of(d)?;
                let at = it.get("at").and_then(arr2).ok_or("give at:[x,y] (a point in the view's coordinates the cutting line goes through)")?;
                let horizontal = it.get("line").and_then(|l| l.as_str()).unwrap_or("horizontal") != "vertical";
                let (vx, vy, _) = view_axes_of(&src.dir);
                let n = if horizontal { vy } else { vx };
                let names = ["front", "top", "right"];
                let (name, ds) = names.iter().map(|k| (*k, DVec3::from(drawing_ui::dir_vectors(k).0))).max_by(|a, b| a.1.dot(n).abs().partial_cmp(&b.1.dot(n).abs()).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
                if ds.dot(n).abs() < 0.999 {
                    return Err("that view is not seen square on".into());
                }
                let cut = (vx * at[0] + vy * at[1]).dot(ds);
                let scale = it.get("scale").and_then(|s| s.as_f64()).unwrap_or(src.scale);
                let size = drawing_ui::sheet_size(&d.sheet);
                let pos = it.get("position").and_then(arr2).unwrap_or([size[0] / 2.0, size[1] / 2.0]);
                let letter = it.get("letter").and_then(|l| l.as_str()).map(String::from).unwrap_or_else(|| drawing_ui::next_letter(d));
                let hidden_lines = it.get("hidden_lines").and_then(|h| h.as_bool()).unwrap_or(false);
                d.views.push(DrawView { id, studio: src.studio, dir: format!("section:{name}"), pos, scale, hidden_lines, sheet: src.sheet, body: src.body, assembly: src.assembly, cut: Some(cut), letter: letter.clone(), parent: Some(src.id), ..Default::default() });
                Ok(json!({"view": id, "letter": letter}))
            }
            "detail" => {
                let src = view_of(d)?;
                let c = it.get("center").and_then(arr2).ok_or("give center (view model coordinates)")?;
                let r = it.get("radius").and_then(|r| r.as_f64()).ok_or("give radius")?;
                let scale = it.get("scale").and_then(|s| s.as_f64()).unwrap_or(src.scale * 2.0);
                let pos = it.get("position").and_then(arr2).ok_or("give position")?;
                let letter = it.get("letter").and_then(|l| l.as_str()).map(String::from).unwrap_or_else(|| drawing_ui::next_letter(d));
                let hidden_lines = it.get("hidden_lines").and_then(|h| h.as_bool()).unwrap_or(src.hidden_lines);
                d.views.push(DrawView { id, studio: src.studio, dir: src.dir.clone(), pos, scale, hidden_lines, detail: Some((src.id, c, r)), sheet: src.sheet, letter: letter.clone(), ..Default::default() });
                Ok(json!({"view": id, "letter": letter}))
            }
            "dimension" => {
                let v = view_of(d)?;
                let kind_s = it.get("kind").and_then(|k| k.as_str()).unwrap_or("aligned");
                let kind = DIM_KINDS.iter().position(|k| *k == kind_s).ok_or("kind: aligned, horizontal, vertical, radius, diameter or angle")? as u8;
                let a = it.get("a").and_then(arr2).ok_or("give a (or center for radius/diameter)").or_else(|_| it.get("center").and_then(arr2).ok_or("give a"))?;
                d.next_id -= 1;
                self.project_drawing(di)?;
                let p = drawing_ui::view_proj(self, &self.ws.drawings[di], &v).cloned();
                let d = &mut self.ws.drawings[di];
                d.next_id += 1;
                let b = match kind {
                    3 | 4 => match (it.get("b").and_then(arr2), it.get("radius").and_then(|r| r.as_f64())) {
                        (Some(b), _) => b,
                        // the leader goes through the middle of the arc the view shows
                        (None, Some(r)) => drawing_ui::arc_mid_point(p.as_ref(), a, r),
                        _ => return Err("give b (a point on the circle) or radius".into()),
                    },
                    _ => it.get("b").and_then(arr2).ok_or("give b")?,
                };
                let extra = if kind == 5 {
                    let l = it.get("line2").and_then(|l| l.as_array()).ok_or("angle needs line2: [[x,y],[x,y]]; a-b is the first line")?;
                    vec![l.first().and_then(arr2).ok_or("line2")?, l.get(1).and_then(arr2).ok_or("line2")?]
                } else {
                    vec![]
                };
                let offset = it.get("offset").and_then(|o| o.as_f64()).unwrap_or(match kind {
                    3 | 4 => 8.0,
                    5 => 12.0,
                    _ => 8.0,
                });
                let prefix = it.get("prefix").and_then(|p| p.as_str()).unwrap_or("").to_string();
                let suffix = it.get("suffix").and_then(|p| p.as_str()).unwrap_or("").to_string();
                let tol = match it.get("tolerance") {
                    None | Some(Value::Null) => None,
                    Some(Value::Number(n)) => Some(DimTol::Symmetric { value: n.as_f64().unwrap_or(0.0) }),
                    Some(t) => {
                        let f = |k: &str| t.get(k).and_then(|v| v.as_f64());
                        match (f("plus").or(f("upper")), f("minus").or(f("lower")), t.get("limits").and_then(|l| l.as_bool()).unwrap_or(false)) {
                            (Some(u), Some(l), true) => Some(DimTol::Limits { upper: u, lower: l.abs() }),
                            (Some(u), Some(l), false) => Some(DimTol::Deviation { upper: u, lower: l.abs() }),
                            _ => return Err("tolerance: a number (±), or {plus, minus} (deviations), with limits:true for limit sizes".into()),
                        }
                    }
                };
                let mut dm = DrawDim { id, view: v.id, a, b, kind, offset, extra, prefix, suffix, tol, ..Default::default() };
                let mut warn = None;
                match &p {
                    Some(p) => {
                        drawing_ui::anchor_dim(p, &mut dm);
                        if dm.anchors.is_empty() {
                            warn = Some("these points are not on the view's edges, so the dimension will not follow model changes (use points, circle centres or line ends from drawing_info)");
                        }
                    }
                    None => warn = Some("the view has no projection yet"),
                }
                d.dims.push(dm);
                Ok(match warn {
                    Some(w) => json!({"dimension": id, "warning": w}),
                    None => json!({"dimension": id}),
                })
            }
            "auto_dimensions" => {
                let v = view_of(d)?;
                d.next_id -= 1;
                if v.dir == "iso" || v.detail.is_some() {
                    return Err("auto-dimensions need an orthographic view".into());
                }
                if let Some(x) = d.views.iter_mut().find(|x| x.id == v.id) {
                    x.auto = true;
                    x.auto_off.clear();
                }
                self.project_drawing(di)?;
                let d = &self.ws.drawings[di];
                let ids: Vec<u64> = d.dims.iter().filter(|x| x.view == v.id && !x.auto.is_empty()).map(|x| x.id).collect();
                Ok(json!({"dimensions": ids, "note": "auto-dimensions are regenerated from the model whenever it changes"}))
            }
            "title" => {
                d.next_id -= 1;
                let t = &mut d.title;
                for (k, f) in [("part", &mut t.part), ("part_no", &mut t.part_no), ("material", &mut t.material), ("stock", &mut t.stock), ("revision", &mut t.revision), ("date", &mut t.date), ("drawn_by", &mut t.drawn_by), ("tolerance", &mut t.tolerance)] {
                    if let Some(v) = it.get(k).and_then(|v| v.as_str()) {
                        *f = v.to_string();
                    }
                }
                if let Some(p) = it.get("projection").and_then(|v| v.as_str()) {
                    let first = p.starts_with("first");
                    if first != t.first_angle {
                        t.first_angle = first;
                        // the views move to the other projection's places
                        drawing_ui::mirror_projection(d);
                    }
                }
                if let Some(n) = it.get("decimals") {
                    d.decimals = n.as_u64().map(|n| n.min(6) as u8);
                }
                if let Some(n) = it.get("name").and_then(|v| v.as_str()) {
                    d.name = n.to_string();
                }
                Ok(json!({"title_block": d.title, "decimals": d.decimals}))
            }
            "note" => {
                let text = it.get("text").and_then(|t| t.as_str()).ok_or("give text")?.to_string();
                let pos = it.get("position").and_then(arr2).ok_or("give position (sheet mm)")?;
                d.notes.push(Note { id, sheet, pos, text });
                Ok(json!({"note": id}))
            }
            "gdt" | "datum" => {
                let datum = ty == "datum";
                let kind = if datum { "datum".to_string() } else { it.get("kind").and_then(|k| k.as_str()).unwrap_or("position").to_string() };
                if !datum && !GDT_KINDS.iter().any(|k| k.0 == kind) {
                    return Err(format!("kind must be one of {}", GDT_KINDS.iter().map(|k| k.0).collect::<Vec<_>>().join(", ")));
                }
                let tol = if datum { it.get("letter").and_then(|t| t.as_str()).unwrap_or("A") } else { it.get("tolerance").and_then(|t| t.as_str()).unwrap_or("0.1") }.to_string();
                let datums = it.get("datums").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let pos = it.get("position").and_then(arr2).ok_or("give position (sheet mm)")?;
                let leader = it.get("leader").and_then(arr2);
                d.gdts.push(Gdt { id, sheet, pos, kind, tol, datums, leader });
                Ok(json!({"gdt": id}))
            }
            "bom" => {
                let ai = it.get("assembly").and_then(|a| a.as_u64()).ok_or("give assembly")? as usize;
                if ai >= self.ws.assemblies.len() {
                    return Err(if self.ws.assemblies.is_empty() { "this document has no assembly to list (create_assembly first)".to_string() } else { format!("no assembly {ai}; there are {}", self.ws.assemblies.len()) });
                }
                let size = drawing_ui::sheet_size(&d.sheet);
                let pos = it.get("position").and_then(arr2).unwrap_or([size[0] - 130.0, size[1] - 10.0]);
                d.bom = Some((ai, pos));
                d.bom_sheet = sheet;
                Ok(json!({"bom": ai}))
            }
            "sheet" => {
                d.sheets = d.sheet_count() + 1;
                Ok(json!({"sheets": d.sheets}))
            }
            _ => Err(format!("unknown drawing item {ty}")),
        }
    }

    pub(super) fn ws_call(&mut self, name: &str, a: &Value) -> R<(Value, Option<Vec<u8>>)> {
        let asm_idx = |a: &Value, s: &Session| -> R<usize> {
            let i = a.get("assembly").and_then(|v| v.as_u64()).ok_or("give assembly (its index)")? as usize;
            if i >= s.ws.assemblies.len() {
                return Err(format!("no assembly {i}"));
            }
            Ok(i)
        };
        let dwg_idx = |a: &Value, s: &Session| -> R<usize> {
            let i = a.get("drawing").and_then(|v| v.as_u64()).ok_or("give drawing (its index)")? as usize;
            if i >= s.ws.drawings.len() {
                return Err(format!("no drawing {i}"));
            }
            Ok(i)
        };
        let v = match name {
            "new_part_studio" => {
                self.sync();
                let name = a.get("name").and_then(|n| n.as_str()).map(String::from).unwrap_or_else(|| format!("Part Studio {}", self.ws.studios.len() + 1));
                self.ws.studios.push(crate::workspace::Studio { name, doc: Document { units: self.doc.units, ..Default::default() } });
                self.keep_active_build();
                self.cur = self.ws.studios.len() - 1;
                self.doc = self.ws.studios[self.cur].doc.clone();
                self.rebuild()?;
                json!({"part_studio": self.cur, "note": "Sketches and features now go into this Part Studio."})
            }
            "switch_part_studio" => {
                let i = id_arg(a, "index")? as usize;
                if i >= self.ws.studios.len() {
                    return Err(format!("no Part Studio {i}"));
                }
                self.sync();
                self.keep_active_build();
                self.cur = i;
                self.doc = self.ws.studios[i].doc.clone();
                self.rebuild()?;
                let mut v = self.status();
                v["part_studio"] = json!(i);
                v
            }
            "define_custom_feature" => {
                let def = crate::script::CustomDef {
                    name: a.get("name").and_then(|n| n.as_str()).ok_or("give name")?.to_string(),
                    params: a
                        .get("params")
                        .and_then(|p| p.as_array())
                        .map(|ps| {
                            ps.iter()
                                .map(|p| crate::script::ParamDef {
                                    name: p.get("name").and_then(|v| v.as_str()).unwrap_or("p").to_string(),
                                    kind: p.get("kind").and_then(|v| v.as_str()).unwrap_or("length").to_string(),
                                    default: p.get("default").map(super::val_str).unwrap_or_else(|| "0".into()),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    selection: a.get("selection").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    source: a.get("source").and_then(|v| v.as_str()).ok_or("give source")?.to_string(),
                };
                // a syntax error shows now, with its line, not when the feature is first built
                rhai::Engine::new().compile(&def.source).map_err(|e| format!("{}: syntax error in the source: {e}", def.name))?;
                match self.doc.custom_features.iter_mut().find(|d| d.name == def.name) {
                    Some(d) => *d = def,
                    None => self.doc.custom_features.push(def),
                }
                self.rebuild()?;
                let mut v = self.status();
                v["defined"] = json!(a.get("name"));
                v
            }
            "create_assembly" => {
                let name = a.get("name").and_then(|n| n.as_str()).map(String::from).unwrap_or_else(|| format!("Assembly {}", self.ws.assemblies.len() + 1));
                self.ws.assemblies.push(Assembly { name, ..Default::default() });
                json!({"assembly": self.ws.assemblies.len() - 1})
            }
            "list_standard_parts" => json!({
                "standards": crate::stdparts::catalogue_json(),
                "note": "insert_standard_part puts one in an assembly. Screws: the seating plane (under the head; the top of countersunk and set screws) is z = 0, shank down -Z. Nuts, washers, bearings, pins, shafts and extrusions stand on z = 0 along +Z. Motors: mounting face z = 0, shaft up +Z."
            }),
            "insert_standard_part" => {
                let std = crate::stdparts::find(a.get("standard").and_then(|s| s.as_str()).ok_or("give standard (from list_standard_parts, e.g. \"ISO 4762\")")?)
                    .ok_or("no such standard; list_standard_parts lists them")?;
                let size = match a.get("size") {
                    Some(Value::String(s)) => std.parse_size(s).ok_or_else(|| format!("no size {s} in {}", std.key))?,
                    Some(v) => v.as_f64().ok_or("size is a label like \"M5\" or a number")?,
                    None => std.default.0,
                };
                let length = a.get("length").and_then(|v| v.as_f64()).or(std.lengths.map(|_| std.default.1));
                if self.ws.assemblies.is_empty() && a.get("assembly").is_none() {
                    self.ws.assemblies.push(Assembly { name: "Assembly 1".into(), ..Default::default() });
                }
                self.sync();
                let si = crate::stdparts::studio_index(&mut self.ws);
                let (body, _, added) = if si == self.cur {
                    crate::stdparts::add_to_doc(&mut self.doc, std, size, length)?
                } else {
                    crate::stdparts::add_to_doc(&mut self.ws.studios[si].doc, std, size, length)?
                };
                if si == self.cur {
                    self.rebuild()?;
                } else if added {
                    self.others.remove(&si);
                }
                let mut b = a.clone();
                b["assembly"] = a.get("assembly").cloned().unwrap_or(json!(0));
                b["studio"] = json!(si);
                b["body"] = json!([body.0, body.1]);
                if let Some(e) = self.ensure_built(si).err().or_else(|| self.others.get(&si).and_then(|r| r.features.iter().find(|f| f.id == body.0)).and_then(|f| f.error.clone())) {
                    return Err(format!("{}: {e}", std.title(size, length)));
                }
                let (mut v, _) = self.ws_call("assembly_insert", &b)?;
                v["part"] = json!(std.title(size, length));
                v["part_studio"] = json!(si);
                v
            }
            "assembly_insert" => {
                let ai = asm_idx(a, self)?;
                self.sync();
                let (studio, body, sub) = match a.get("sub_assembly").and_then(|s| s.as_u64()) {
                    Some(k) => {
                        let k = k as usize;
                        if k >= self.ws.assemblies.len() || assembly::contains(&self.ws.assemblies, k, ai) {
                            return Err("that sub-assembly does not exist or contains this assembly".into());
                        }
                        (0, (0, 0), Some(k))
                    }
                    None => {
                        let studio = a.get("studio").and_then(|s| s.as_u64()).unwrap_or(self.cur as u64) as usize;
                        self.ensure_built(studio)?;
                        let body = match a.get("body").and_then(|b| b.as_array()) {
                            Some(b) => (b.first().and_then(|v| v.as_u64()).ok_or("body [f,i]")?, b.get(1).and_then(|v| v.as_u64()).ok_or("body [f,i]")? as u32),
                            None => self.bodies(studio).first().map(|b| b.id).ok_or("that Part Studio has no parts")?,
                        };
                        if self.mesh(studio, body).is_none() {
                            return Err(format!("no part {body:?} in Part Studio {studio}"));
                        }
                        (studio, body, None)
                    }
                };
                let base_name = match sub {
                    Some(k) => self.ws.assemblies[k].name.clone(),
                    // a named part, else the Part Studio's name when it holds one part
                    None => self
                        .studio_doc(studio)
                        .and_then(|d| d.parts.get(&crate::doc::body_key(body)))
                        .and_then(|p| p.name.clone())
                        .or_else(|| (self.bodies(studio).len() == 1 && self.ws.studios.len() > 1).then(|| self.ws.studios[studio].name.clone()))
                        .or_else(|| self.mesh(studio, body).map(|m| m.name.clone()))
                        .unwrap_or_default(),
                };
                let pose = pose_arg(a, Pose::default());
                let asm = &mut self.ws.assemblies[ai];
                let id = asm.new_id();
                let n = asm.instances.iter().filter(|x| x.sub == sub && (sub.is_some() || (x.studio == studio && x.body == body))).count() + 1;
                let fixed = a.get("fixed").and_then(|f| f.as_bool()).unwrap_or(asm.instances.is_empty());
                let name = a.get("name").and_then(|n| n.as_str()).map(String::from).unwrap_or(format!("{base_name} <{n}>"));
                asm.instances.push(Instance { id, name, studio, body, pose, fixed, hidden: false, sub });
                json!({"instance": id, "fixed": fixed})
            }
            "assembly_move" => {
                let ai = asm_idx(a, self)?;
                self.build_for_assembly(ai)?;
                let id = id_arg(a, "instance")?;
                let old = self.ws.assemblies[ai].instance(id).ok_or("no such instance")?.pose;
                // the rest of its group comes along
                self.ws.assemblies[ai].move_rigid(id, pose_arg(a, old));
                let x = self.ws.assemblies[ai].instances.iter_mut().find(|x| x.id == id).ok_or("no such instance")?;
                if let Some(f) = a.get("fixed").and_then(|f| f.as_bool()) {
                    x.fixed = f;
                }
                if let Some(h) = a.get("hidden").and_then(|f| f.as_bool()) {
                    x.hidden = h;
                }
                if a.get("delete").and_then(|d| d.as_bool()).unwrap_or(false) {
                    let asm = &mut self.ws.assemblies[ai];
                    asm.instances.retain(|x| x.id != id);
                    asm.mates.retain(|m| m.a.map(|c| c.inst != id).unwrap_or(true) && m.b.map(|c| c.inst != id).unwrap_or(true));
                    asm.prune_groups();
                }
                let failed = self.solve(ai, &[id]);
                let mut v = self.asm_info(ai, false)?;
                v["failed_mates"] = json!(failed);
                v
            }
            "assembly_mate" => {
                let ai = asm_idx(a, self)?;
                self.build_for_assembly(ai)?;
                let kind = mate_kind(a.get("kind").and_then(|k| k.as_str()).unwrap_or("fastened"))?;
                let ca = self.connector(ai, a.get("a").ok_or("give a")?)?;
                let cb = self.connector(ai, a.get("b").ok_or("give b")?)?;
                if ca.inst == cb.inst {
                    return Err("a mate joins two different instances".into());
                }
                let f = |k: &str| a.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                let limits = a.get("limits").and_then(arr2);
                let asm = &mut self.ws.assemblies[ai];
                let id = asm.new_id();
                let n = asm.mates.iter().filter(|m| m.kind == kind).count() + 1;
                let name = a.get("name").and_then(|n| n.as_str()).map(String::from).unwrap_or(format!("{} {n}", kind.label()));
                asm.mates.push(Mate {
                    id,
                    name,
                    kind,
                    a: Some(ca),
                    b: Some(cb),
                    flip: a.get("flip").and_then(|v| v.as_bool()).unwrap_or(false),
                    offset: f("offset"),
                    offset_xy: [f("offset_x"), f("offset_y")],
                    rotation: f("rotation"),
                    limits,
                    suppressed: false,
                });
                // the instance with fewer mates (or inserted later) moves to meet the other
                let hold = assembly::mate_anchor(&self.ws.assemblies[ai], id);
                let failed = self.solve(ai, &hold);
                let mut v = self.asm_info(ai, false)?;
                v["mate"] = json!(id);
                v["failed_mates"] = json!(failed);
                v
            }
            "assembly_relation" => {
                let ai = asm_idx(a, self)?;
                let kind = match a.get("kind").and_then(|k| k.as_str()).unwrap_or("gear") {
                    "gear" => RelationKind::Gear,
                    "rack" => RelationKind::Rack,
                    "screw" => RelationKind::Screw,
                    "belt" => RelationKind::Belt,
                    _ => return Err("kind: gear, rack, screw or belt".into()),
                };
                let ma = id_arg(a, "mate_a")?;
                let mb = a.get("mate_b").and_then(|v| v.as_u64());
                let mc = a.get("mate_c").and_then(|v| v.as_u64());
                let reverse_c = a.get("reverse_c").and_then(|v| v.as_bool()).unwrap_or(false);
                {
                    let asm = &self.ws.assemblies[ai];
                    let kind_of = |id: u64| asm.mates.iter().find(|m| m.id == id).map(|m| m.kind).ok_or_else(|| format!("there is no mate {id}"));
                    for id in std::iter::once(ma).chain(mb).chain(mc) {
                        kind_of(id)?;
                    }
                    if kind == RelationKind::Belt {
                        if !matches!(kind_of(ma)?, MateKind::Revolute | MateKind::Cylindrical) {
                            return Err("belt: mate_a is the pulley, a revolute or cylindrical mate".into());
                        }
                        for id in mb.into_iter().chain(mc) {
                            if !matches!(kind_of(id)?, MateKind::Slider | MateKind::Cylindrical) {
                                return Err(format!("belt: mate {id} must be a slider or cylindrical mate"));
                            }
                        }
                        if mb.is_none() {
                            return Err("belt: give mate_b, the slider the belt moves (and mate_c for a second one)".into());
                        }
                    } else if mc.is_some() {
                        return Err("mate_c is for belt relations".into());
                    }
                }
                let ratio = a.get("ratio").and_then(|v| v.as_f64()).unwrap_or(1.0);
                let reverse = a.get("reverse").and_then(|v| v.as_bool()).unwrap_or(false);
                let asm = &mut self.ws.assemblies[ai];
                let id = asm.new_id();
                let n = asm.relations.iter().filter(|r| r.kind == kind).count() + 1;
                let mut r = Relation { id, name: format!("{} {n}", kind.label()), kind, a: ma, b: mb, ratio, reverse, phase: 0.0, c: mc, reverse_c };
                r.phase = assembly::relation_phase(asm, &r);
                asm.relations.push(r);
                json!({"relation": id})
            }
            "assembly_group" => {
                let ai = asm_idx(a, self)?;
                let ids = |k: &str| -> Option<Vec<u64>> { a.get(k).and_then(|v| v.as_array()).map(|v| v.iter().filter_map(|x| x.as_u64()).collect()) };
                let asm = &mut self.ws.assemblies[ai];
                let mut out = json!({});
                if let Some(g) = a.get("ungroup").and_then(|v| v.as_u64()) {
                    if !asm.groups.iter().any(|x| x.id == g) {
                        return Err(format!("no group {g}"));
                    }
                    asm.groups.retain(|x| x.id != g);
                    out["ungrouped"] = json!(g);
                }
                if let Some(r) = ids("remove") {
                    asm.ungroup_instances(&r);
                    out["removed"] = json!(r);
                }
                if let Some(m) = ids("instances") {
                    if let Some(bad) = m.iter().find(|i| asm.instance(**i).is_none()) {
                        return Err(format!("no instance {bad}"));
                    }
                    let name = a.get("name").and_then(|n| n.as_str()).map(String::from);
                    let g = asm.group(&m, name).ok_or("a group needs two or more instances")?;
                    out["group"] = json!(g);
                }
                if out.as_object().is_some_and(|o| o.is_empty()) {
                    return Err("give instances (to group), ungroup (a group id) or remove (instance ids)".into());
                }
                out["groups"] = json!(self.ws.assemblies[ai].groups.iter().map(|g| json!({"id": g.id, "name": g.name, "instances": g.members})).collect::<Vec<_>>());
                out
            }
            "assembly_explode" => {
                let ai = asm_idx(a, self)?;
                let steps = a.get("steps").and_then(|s| s.as_array()).ok_or("give steps: [{instances, direction, distance}]")?;
                let mut out = vec![];
                for st in steps {
                    let insts: Vec<u64> = st.get("instances").and_then(|i| i.as_array()).ok_or("each step needs instances")?.iter().filter_map(|v| v.as_u64()).collect();
                    let dir = st.get("direction").and_then(arr3).unwrap_or(DVec3::Z);
                    let distance = st.get("distance").and_then(|d| d.as_f64()).unwrap_or(50.0);
                    out.push(ExplodeStep { insts, dir: dir.into(), distance });
                }
                self.ws.assemblies[ai].explode_steps = out;
                json!({"steps": self.ws.assemblies[ai].explode_steps.len()})
            }
            "assembly_animation" => return self.anim_call(a),
            "simulate_gcode" => return self.gsim_call(a),
            "assembly_info" => {
                let ai = asm_idx(a, self)?;
                self.sync();
                self.asm_info(ai, a.get("interference").and_then(|v| v.as_bool()).unwrap_or(false))?
            }
            "note" => {
                // notes pinned to faces: Claude sees them with every request (describe lists them)
                let studio = a.get("studio").and_then(|v| v.as_u64()).map(|s| s as usize).unwrap_or(self.cur);
                if studio >= self.ws.studios.len().max(1) {
                    return Err(format!("no Part Studio {studio}"));
                }
                let action = a.get("action").and_then(|v| v.as_str()).unwrap_or("add");
                let text = a.get("text").and_then(|v| v.as_str()).map(|t| t.trim().to_string()).unwrap_or_default();
                let xyz = |k: &str| -> Option<[f64; 3]> {
                    let v: Vec<f64> = a.get(k)?.as_array()?.iter().filter_map(|x| x.as_f64()).collect();
                    (v.len() == 3).then(|| [v[0], v[1], v[2]])
                };
                self.sync();
                let face = if action == "add" {
                    let at = xyz("at").ok_or("give at: [x, y, z], a point on a face")?;
                    self.ensure_built(studio)?;
                    // the face under the point, so the pin follows it when a rebuild moves it
                    let p = DVec3::from(at);
                    let hit = self.bodies(studio).iter().find_map(|b| {
                        b.indices.chunks(3).enumerate().find_map(|(ti, tri)| {
                            let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
                            (crate::kernel::point_triangle_distance(p, v(tri[0]), v(tri[1]), v(tri[2])) < 1e-3 * (1.0 + p.length())).then(|| b.faces[b.tri_face[ti] as usize].name.clone())
                        })
                    });
                    Some((at, crate::doc::TopoName(hit.flatten().into_iter().collect())))
                } else {
                    None
                };
                let doc = if studio == self.cur { &mut self.doc } else { &mut self.ws.studios[studio].doc };
                let out = match (action, face) {
                    ("add", Some((at, face))) => {
                        if text.is_empty() {
                            return Err("give the note's text".into());
                        }
                        let normal = xyz("normal").unwrap_or([0.0, 0.0, 1.0]);
                        let id = doc.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
                        doc.notes.push(crate::doc::Note { id, text, at, normal, face });
                        json!({"added": id})
                    }
                    ("edit", _) | ("delete", _) => {
                        let id = a.get("id").and_then(|v| v.as_u64()).ok_or("give the note's id")?;
                        let i = doc.notes.iter().position(|n| n.id == id).ok_or_else(|| format!("no note {id}"))?;
                        if action == "delete" || text.is_empty() {
                            doc.notes.remove(i);
                            json!({"deleted": id})
                        } else {
                            doc.notes[i].text = text;
                            json!({"edited": id})
                        }
                    }
                    _ => return Err("action is add, edit or delete".into()),
                };
                let list: Vec<Value> = doc.notes.iter().map(|n| json!({"id": n.id, "text": n.text, "at": n.at})).collect();
                if studio == self.cur {
                    self.sync();
                }
                let mut out = out;
                out["notes"] = json!(list);
                out
            }
            "export_web" => {
                let path = std::path::PathBuf::from(super::str_arg(a, "path")?);
                let inline = a.get("inline").and_then(|v| v.as_bool()).unwrap_or(true);
                let (scene, meshes, notes) = match a.get("assembly").and_then(|v| v.as_u64()) {
                    Some(ai) => {
                        let ai = ai as usize;
                        self.build_for_assembly(ai)?;
                        self.sync();
                        crate::web_asm::assembly_scene(self, ai)?
                    }
                    None => {
                        let studio = a.get("studio").and_then(|s| s.as_u64()).map(|s| s as usize).unwrap_or(self.cur);
                        self.ensure_built(studio)?;
                        let (s, m) = crate::web_asm::studio_scene(self, studio);
                        (s, m, vec![])
                    }
                };
                let mut meshes = meshes;
                let full: usize = meshes.iter().map(|m| m.indices.len() / 3).sum();
                let thinned = match a.get("max_triangles").and_then(|v| v.as_u64()) {
                    Some(max) if (max as usize) < full => {
                        crate::web_export::thin(&mut meshes, (max as usize).max(1000));
                        Some(full)
                    }
                    _ => None,
                };
                let joints = scene.nodes.iter().filter(|n| n.joint.is_some()).count();
                super::make_parent(&path.to_string_lossy())?;
                let w = crate::web_export::write(&scene, &meshes, &path, inline).map_err(|e| format!("can't write {}: {e}", path.display()))?;
                let mut r = json!({"exported": path, "bytes": w.bytes, "parts": scene.parts.len(), "meshes": w.meshes, "triangles": w.triangles, "joints": joints, "notes": notes});
                if let Some(full) = thinned {
                    r["thinned_from_triangles"] = json!(full);
                }
                r
            }
            "render_assembly" => {
                let ai = asm_idx(a, self)?;
                self.sync();
                let fit = match a.get("fit_box").and_then(|v| v.as_array()) {
                    Some(b) => {
                        let c: Vec<Vec<f64>> = b.iter().map(|p| p.as_array().map(|p| p.iter().filter_map(|x| x.as_f64()).collect()).unwrap_or_default()).collect();
                        let [lo, hi] = &c[..] else { return Err("fit_box: [[x, y, z], [x, y, z]]".into()) };
                        if lo.len() != 3 || hi.len() != 3 {
                            return Err("fit_box: [[x, y, z], [x, y, z]]".into());
                        }
                        Some((DVec3::new(lo[0], lo[1], lo[2]), DVec3::new(hi[0], hi[1], hi[2])))
                    }
                    None => None,
                };
                let png = self.render_assembly_in(ai, a, fit)?;
                if let Some(p) = a.get("path").and_then(|p| p.as_str()) {
                    super::write_out(p, &png)?;
                }
                return Ok((json!({"assembly": ai, "saved": a.get("path")}), Some(png)));
            }
            "create_drawing" => {
                self.sync();
                let name = a.get("name").and_then(|n| n.as_str()).map(String::from).unwrap_or_else(|| format!("Drawing {}", self.ws.drawings.len() + 1));
                let sheet = a.get("sheet").and_then(|n| n.as_str()).unwrap_or("A3").to_string();
                let mut d = Drawing { name, sheet, ..Default::default() };
                if a.get("standard_views").and_then(|v| v.as_bool()).unwrap_or(true) {
                    let studio = a.get("studio").and_then(|s| s.as_u64()).unwrap_or(self.cur as u64) as usize;
                    self.ensure_built(studio)?;
                    standard_views(&mut d, studio, self.bodies(studio));
                }
                self.ws.drawings.push(d);
                let di = self.ws.drawings.len() - 1;
                let mut v = self.drawing_info(di)?;
                v["drawing"] = json!(di);
                v
            }
            "drawing_add" => {
                let di = dwg_idx(a, self)?;
                self.sync();
                let items = a.get("items").and_then(|i| i.as_array()).ok_or("give items")?.clone();
                // all or nothing: a bad item leaves the drawing as it was
                let before = self.ws.drawings[di].clone();
                let mut created = vec![];
                for (i, it) in items.iter().enumerate() {
                    match self.drawing_item(di, it) {
                        Ok(c) => created.push(c),
                        Err(e) => {
                            self.ws.drawings[di] = before;
                            return Err(format!("items[{i}]: {e} (nothing was added)"));
                        }
                    }
                }
                json!({"created": created})
            }
            "drawing_info" => {
                let di = dwg_idx(a, self)?;
                self.drawing_info(di)?
            }
            "render_drawing" => {
                let di = dwg_idx(a, self)?;
                let png = self.export_drawing_tab(di, "png", a)?;
                if let Some(p) = a.get("path").and_then(|p| p.as_str()) {
                    super::write_out(p, &png)?;
                }
                return Ok((json!({"drawing": di, "saved": a.get("path")}), Some(png)));
            }
            _ => return self.cam_call(name, a),
        };
        Ok((v, None))
    }
}

/// Front, top, right and iso views laid out third-angle and scaled to the sheet.
fn standard_views(d: &mut Drawing, studio: usize, bodies: &[BodyMesh]) {
    let sheet = drawing_ui::sheet_size(&d.sheet);
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for b in bodies {
        lo = lo.min(b.bbox[0].into());
        hi = hi.max(b.bbox[1].into());
    }
    let size = if lo.x.is_finite() { hi - lo } else { DVec3::splat(50.0) };
    let raw = ((sheet[0] - 60.0) / (size.x + size.y * 1.8).max(1.0)).min((sheet[1] - 80.0) / (size.z + size.y * 1.6).max(1.0));
    let scale = [100.0, 50.0, 20.0, 10.0, 5.0, 4.0, 2.0, 1.0, 0.5, 0.25, 0.2, 0.1, 0.05, 0.02, 0.01].into_iter().find(|s| *s <= raw).unwrap_or(0.005);
    let (fw, fh) = (size.x * scale, size.z * scale);
    let front = [40.0 + fw / 2.0, 60.0 + fh / 2.0];
    for (dir, pos) in [
        ("front", front),
        ("top", [front[0], front[1] + fh / 2.0 + 25.0 + size.y * scale / 2.0]),
        ("right", [front[0] + fw / 2.0 + 25.0 + size.y * scale / 2.0, front[1]]),
        ("iso", [sheet[0] - 30.0 - (size.x + size.y) * scale * 0.45, sheet[1] - 30.0 - (size.z + size.y) * scale * 0.45]),
    ] {
        d.next_id += 1;
        d.views.push(DrawView { id: d.next_id, studio, dir: dir.into(), pos, scale, ..Default::default() });
    }
}

/// A view's 2D x and y axes in model space.
fn view_axes_of(dir: &str) -> (DVec3, DVec3, DVec3) {
    let (d, u) = drawing_ui::dir_vectors(dir);
    let (d, u) = (DVec3::from(d), DVec3::from(u));
    let x = u.cross(d).normalize();
    (x, d.cross(x), d)
}

fn seg_dist(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let d = b - a;
    let t = if d.length_squared() < 1e-18 { 0.0 } else { ((p - a).dot(d) / d.length_squared()).clamp(0.0, 1.0) };
    (a + d * t - p).length()
}

fn tri_dist(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> f64 {
    let n = (b - a).cross(c - a);
    if n.length_squared() < 1e-24 {
        return seg_dist(p, a, b).min(seg_dist(p, b, c)).min(seg_dist(p, c, a));
    }
    let n = n.normalize();
    let q = p - n * (p - a).dot(n);
    let inside = [(a, b), (b, c), (c, a)].iter().all(|(u, v)| (*v - *u).cross(q - *u).dot(n) >= -1e-12);
    if inside { (p - q).length() } else { seg_dist(p, a, b).min(seg_dist(p, b, c)).min(seg_dist(p, c, a)) }
}

#[cfg(test)]
mod tests {
    use super::super::Session;
    use crate::drawing::Drawing;
    use serde_json::json;

    /// drawing_add adds every item or none, and sheet numbers start at 1.
    #[test]
    fn drawing_add_is_all_or_nothing() {
        let mut s = Session::new();
        s.ws.drawings.push(Drawing { name: "D".into(), sheet: "A3".into(), ..Default::default() });
        let bad = json!({"drawing": 0, "items": [{"type": "note", "text": "kept?", "position": [20, 20]}, {"type": "note", "text": "no position", "sheet": 4}]});
        let e = s.call("drawing_add", &bad).unwrap_err();
        assert!(e.contains("items[1]") && e.contains("nothing was added"), "{e}");
        assert!(s.ws.drawings[0].notes.is_empty());
        assert_eq!(s.ws.drawings[0].sheet_count(), 1);
        let ok = json!({"drawing": 0, "items": [{"type": "note", "text": "a", "position": [20, 20]}, {"type": "note", "text": "b", "position": [20, 30]}]});
        s.call("drawing_add", &ok).unwrap();
        assert_eq!(s.ws.drawings[0].notes.len(), 2);

        let e = s.export_drawing_tab(0, "svg", &json!({"sheet": 0})).unwrap_err();
        assert!(e.contains("start at 1"), "{e}");
        assert!(s.export_drawing_tab(0, "svg", &json!({"sheet": 3})).is_err());
        assert!(s.export_drawing_tab(0, "svg", &json!({"sheet": 1})).is_ok());
    }
}
