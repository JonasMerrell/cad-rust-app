//! Assembly tab: insert parts, mate them, drag them around.

use std::sync::Arc;

use egui::{Color32, Margin, Pos2, RichText, Sense, Stroke, Ui};
use glam::{DMat3, DVec3, Vec2, Vec3};

use crate::app::{App, ToastKind};
use crate::assembly::{self, Assembly, Connector, Instance, Mate, MateKind, Pose, Relation, RelationKind};
use crate::drawing::Drawing;
use crate::icons;
use crate::render::{ObjDraw, ObjMesh, SceneData, ViewportCallback};
use crate::theme::{self, vp};
use crate::workspace::Tab;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub inst: u64,
    /// Which part of the instance (for sub-assemblies).
    pub leaf: usize,
    pub face: Option<usize>,
    pub edge: Option<usize>,
    /// Hit point in the part's own coordinates.
    pub local: [f64; 3],
}

pub struct MateDialog {
    pub mate: u64,
    /// The assembly it edits (its index), so it never acts on another tab's assembly.
    pub asm: usize,
    pub before: Assembly,
    pub active: usize,
}

pub struct Drag {
    pub inst: u64,
    pub start: Pose,
    pub rotate: bool,
    pub moved: Vec2,
    /// Moving: the plane the grabbed point slides in (point, normal), world coordinates.
    pub plane: (DVec3, DVec3),
    /// The grabbed point in the instance's own coordinates.
    pub grab: DVec3,
}

pub type Snap = (Vec<Assembly>, Vec<Drawing>);

/// The measure tool in an assembly: picked faces/edges and the numbers made from them (made again
/// when the picks or the parts' poses change).
#[derive(Default)]
pub struct AsmMeasure {
    pub picks: Vec<Hit>,
    pub cache: Option<crate::measure::Cache<Vec<(Hit, Pose)>>>,
}

#[derive(Default)]
pub struct AsmUi {
    pub scene_dirty: bool,
    pub hover: Option<Hit>,
    pub sel: Vec<u64>,
    pub sel_mate: Option<u64>,
    pub dialog: Option<MateDialog>,
    pub insert_open: bool,
    pub drag: Option<Drag>,
    pub undo: Vec<Snap>,
    pub redo: Vec<Snap>,
    pub failed: Vec<u64>,
    /// Mates whose geometry could not be found after the parts changed.
    pub lost: Vec<u64>,
    /// Relation being made: (kind, first mate, second mate, ratio, reverse).
    /// The relation being made: kind, driving mate, driven mate, ratio, reverse, and for a belt
    /// the second slider and whether it counts negative.
    pub relation: Option<(RelationKind, Option<u64>, Option<u64>, f64, bool, Option<u64>, bool)>,
    /// Last interference check: instance id pairs and overlap volume; None while running.
    pub clashes: Option<Vec<(u64, u64, f64)>>,
    pub clash_ids: Vec<u64>,
    pub checking: bool,
    /// Something moved or changed since the last interference check.
    pub clash_stale: bool,
    /// Fingerprint of the parts' geometry the mate connectors were last placed on.
    pub geom_sig: u64,
    /// Exploded view distance factor (0 = assembled); with explode steps, 0..1 runs through them.
    pub explode: f32,
    /// Measure tool picks and their numbers.
    pub measure: Option<AsmMeasure>,
    /// Standard parts and GrabCAD window.
    pub lib: crate::stdparts_ui::Lib,
    /// Playing back the mates a PCB simulation moved.
    pub motion: Option<Motion>,
    /// Viewport right-click menu: where it opened and the instance under the pointer.
    pub ctx: Option<(Pos2, Option<(u64, usize)>)>,
    /// Motion sliders and animation playback.
    pub anim: crate::asm_anim_ui::AnimUi,
    /// The group being renamed (its first change took the undo step).
    pub renaming: Option<u64>,
    /// GPU-ready copies of the part meshes drawn, by (studio, body), with the fingerprint of the
    /// mesh they were made from.
    pub meshes: std::cell::RefCell<std::collections::HashMap<(usize, crate::doc::BodyId), (MeshSig, Arc<ObjMesh>)>>,
    /// Last hover pick: pointer, camera and scene it was made for, and its result.
    pick_cache: Option<(Vec2, (Vec3, Vec3, Vec3, f32, Vec2), u64, Option<Hit>)>,
    /// Realistic lighting and dark theme as last drawn (their colours are in the scene).
    look: Option<(bool, bool)>,
    /// The side panel's page (the rail beside it picks it).
    pub page: AsmPage,
    /// Filter over the Structure page's instances and mates.
    pub filter: String,
    /// Sub-assembly instances unfolded in the tree: (assembly index, instance id).
    pub open_subs: std::collections::HashSet<(usize, u64)>,
    /// Folded sections of the side panel.
    pub folded: std::collections::HashSet<&'static str>,
}

/// The pages of the Assembly side panel, picked on the rail like the Part Studio's.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum AsmPage {
    /// Instances, mates, relations.
    #[default]
    Structure,
    /// Motions, animations, exploded view.
    Motion,
    /// Bill of materials.
    Bom,
}

impl AsmPage {
    pub const ALL: [AsmPage; 3] = [AsmPage::Structure, AsmPage::Motion, AsmPage::Bom];
    pub fn icon(self) -> &'static str {
        match self {
            AsmPage::Structure => "features",
            AsmPage::Motion => "play",
            AsmPage::Bom => "properties",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            AsmPage::Structure => "Structure",
            AsmPage::Motion => "Motion",
            AsmPage::Bom => "Bill of materials",
        }
    }
}

/// Fingerprint of a part mesh: where its data lives plus its sizes and exact mass properties.
pub type MeshSig = (usize, usize, usize, usize, u64, u64, [u64; 6]);

fn mesh_sig(m: &crate::kernel::BodyMesh) -> MeshSig {
    let b = m.bbox;
    (m.positions.as_ptr() as usize, m.positions.len(), m.indices.len(), m.edges.len(), m.volume.to_bits(), m.area.to_bits(), [b[0][0], b[0][1], b[0][2], b[1][0], b[1][1], b[1][2]].map(f64::to_bits))
}

/// Playback of a circuit simulation's motors and servos in an assembly.
pub struct Motion {
    pub asm: usize,
    /// The simulated time shown (s), and the time last solved for.
    pub t: f64,
    shown: Option<f64>,
    pub playing: bool,
    /// Simulated seconds per real second.
    pub rate: f64,
    /// The poses from before, to go back to.
    rest: Vec<(u64, Pose)>,
    last: Option<std::time::Instant>,
}

/// The simulation results' mate traces for assembly `ai`, with their times.
fn motion_data(app: &App, ai: usize) -> Option<(&[f64], Vec<&crate::circuit_mech::MateTrace>)> {
    let out = app.pcb.sim.out.as_ref()?;
    let tr: Vec<_> = out.mates.iter().filter(|m| m.assembly == ai).collect();
    (!tr.is_empty() && out.x.len() > 1).then_some((&out.x[..], tr))
}

/// Start playing the last simulation in assembly `ai` (from the start).
pub fn play_motion(app: &mut App, ai: usize) {
    let Some((x, _)) = motion_data(app, ai) else { return };
    let stop = *x.last().unwrap();
    let rest = match &app.asm.motion {
        Some(m) if m.asm == ai => m.rest.clone(),
        _ => app.ws.assemblies[ai].instances.iter().map(|i| (i.id, i.pose)).collect(),
    };
    // a run over a few seconds plays in real time; a short one slows down to about 4 s
    let rate = if stop > 4.0 { 1.0 } else { [1.0, 0.5, 0.25, 0.1, 0.05, 0.01].into_iter().find(|r| stop / r >= 2.0).unwrap_or(0.01) };
    app.asm.motion = Some(Motion { asm: ai, t: 0.0, shown: None, playing: true, rate, rest, last: None });
}

/// Advance the playback and move the parts to it.
fn motion_tick(app: &mut App, ctx: &egui::Context) {
    let Some(ai) = asm_index(app) else { return };
    if app.asm.motion.as_ref().map(|m| m.asm != ai).unwrap_or(true) {
        return;
    }
    let Some(end) = motion_data(app, ai).map(|(x, _)| *x.last().unwrap()) else { return };
    let now = std::time::Instant::now();
    let m = app.asm.motion.as_mut().unwrap();
    if m.playing {
        if let Some(l) = m.last {
            m.t += now.duration_since(l).as_secs_f64() * m.rate;
        }
        m.last = Some(now);
        if m.t >= end {
            m.t = end;
            m.playing = false;
            m.last = None;
        }
        ctx.request_repaint();
    } else {
        m.last = None;
    }
    if m.shown == Some(m.t) {
        return;
    }
    m.shown = Some(m.t);
    let t = m.t;
    let drives: Vec<assembly::Drive> = {
        let (x, tr) = motion_data(app, ai).unwrap();
        let k = x.partition_point(|v| *v <= t).saturating_sub(1).min(x.len() - 1);
        let f = if k + 1 < x.len() && x[k + 1] > x[k] { ((t - x[k]) / (x[k + 1] - x[k])).clamp(0.0, 1.0) } else { 0.0 };
        tr.iter().map(|m| m.drive(k, f)).collect()
    };
    let centers: Vec<(u64, DVec3)> = app.ws.assemblies[ai].instances.iter().map(|x| (x.id, centroid_local(app, x))).collect();
    let r = assembly::solve_driven(&mut app.ws.assemblies[ai], &[], &|x: &Instance| centers.iter().find(|c| c.0 == x.id).map(|c| c.1).unwrap_or(DVec3::ZERO), &drives);
    app.asm.failed = r.failed;
    app.asm.clash_stale = true;
    app.asm.scene_dirty = true;
}

fn motion_ui(app: &mut App, ui: &mut Ui, ai: usize) {
    let Some((end, names)) = motion_data(app, ai).map(|(x, tr)| (*x.last().unwrap(), tr.iter().map(|m| m.name.clone()).collect::<Vec<_>>())) else { return };
    let movers: Vec<String> = app.pcb.sim.out.as_ref().map(|o| o.mech.iter().filter(|p| p.role.map(|r| r.drives()).unwrap_or(false)).map(|p| p.reference.clone()).collect()).unwrap_or_default();
    let pcb_name = app.pcb.sim.ran_name().unwrap_or_default();
    ui.label(RichText::new(format!("{} from the {pcb_name} simulation moves {}.", movers.join(", "), names.join(", "))).size(12.0).color(theme::muted()));
    if app.asm.motion.as_ref().map(|m| m.asm != ai).unwrap_or(true) {
        if ui.button("Play").clicked() {
            checkpoint(app);
            play_motion(app, ai);
        }
        return;
    }
    let m = app.asm.motion.as_mut().unwrap();
    let mut reset = false;
    ui.horizontal(|ui| {
        let label = if m.playing { "Pause" } else { "Play" };
        if ui.button(label).clicked() {
            if !m.playing && m.t >= end {
                m.t = 0.0;
            }
            m.playing = !m.playing;
        }
        if ui.button("Back to start").on_hover_text("Put the parts back where they were before playing").clicked() {
            reset = true;
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = ui.available_width() - 70.0;
        if ui.add(egui::Slider::new(&mut m.t, 0.0..=end).show_value(false)).changed() {
            m.playing = false;
        }
        ui.label(RichText::new(crate::circuit::si(m.t, "s")).size(11.5).monospace());
    });
    row_label(ui, "Speed", |ui| {
        egui::ComboBox::from_id_salt("motion_rate").width(90.0).selected_text(format!("{}×", m.rate)).show_ui(ui, |ui| {
            for r in [1.0, 0.5, 0.25, 0.1, 0.05, 0.01] {
                ui.selectable_value(&mut m.rate, r, format!("{r}×"));
            }
        });
    });
    if reset {
        let rest = m.rest.clone();
        app.asm.motion = None;
        if let Some(a) = app.ws.assemblies.get_mut(ai) {
            for (id, p) in rest {
                if let Some(i) = a.instances.iter_mut().find(|i| i.id == id) {
                    i.pose = p;
                }
            }
        }
        app.asm.failed = assembly::failed_mates(&app.ws.assemblies[ai]);
        app.asm.scene_dirty = true;
        app.asm.clash_stale = true;
    }
}

pub(crate) fn row_label(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.0).color(theme::muted()));
        add(ui);
    });
}

pub fn asm_index(app: &App) -> Option<usize> {
    match app.tab {
        Tab::Assembly(i) => Some(i),
        _ => None,
    }
}

pub fn asm(app: &App) -> Option<&Assembly> {
    asm_index(app).and_then(|i| app.ws.assemblies.get(i))
}

pub fn asm_mut(app: &mut App) -> Option<&mut Assembly> {
    let i = asm_index(app)?;
    app.ws.assemblies.get_mut(i)
}

/// Record an undo step for assembly/drawing edits.
pub fn checkpoint(app: &mut App) {
    app.asm.clash_stale = true;
    let snap = (app.ws.assemblies.clone(), app.ws.drawings.clone());
    app.asm.undo.push(snap);
    if app.asm.undo.len() > 200 {
        app.asm.undo.remove(0);
    }
    app.asm.redo.clear();
}

pub fn undo(app: &mut App) {
    if let Some(s) = app.asm.undo.pop() {
        let cur = (std::mem::replace(&mut app.ws.assemblies, s.0), std::mem::replace(&mut app.ws.drawings, s.1));
        app.asm.redo.push(cur);
        app.asm.dialog = None;
        app.asm.scene_dirty = true;
        app.dwg.dirty = true;
        prune_isolation(app);
        refresh_failed(app);
    }
}

pub fn redo(app: &mut App) {
    if let Some(s) = app.asm.redo.pop() {
        let cur = (std::mem::replace(&mut app.ws.assemblies, s.0), std::mem::replace(&mut app.ws.drawings, s.1));
        app.asm.undo.push(cur);
        app.asm.dialog = None;
        app.asm.scene_dirty = true;
        app.dwg.dirty = true;
        prune_isolation(app);
        refresh_failed(app);
    }
}

/// The pose an instance is drawn and picked at (moved outwards in an exploded view).
fn display_pose(app: &App, a: &Assembly, inst: &Instance) -> Pose {
    display_pose_in(app, a, inst, explode_centre(app, a))
}

/// The centre a plain exploded view pushes the instances away from (None when not needed).
fn explode_centre(app: &App, a: &Assembly) -> Option<DVec3> {
    if app.asm.explode <= 0.0 || !a.explode_steps.is_empty() {
        return None;
    }
    let cs: Vec<DVec3> = a.instances.iter().map(|x| x.pose.apply(centroid_local(app, x))).collect();
    Some(cs.iter().fold(DVec3::ZERO, |s, p| s + *p) / cs.len().max(1) as f64)
}

/// `display_pose` with the explode centre worked out once for all instances.
fn display_pose_in(app: &App, a: &Assembly, inst: &Instance, centre: Option<DVec3>) -> Pose {
    if app.asm.explode <= 0.0 {
        return inst.pose;
    }
    if !a.explode_steps.is_empty() {
        let total = app.asm.explode.clamp(0.0, 1.0) as f64 * a.explode_steps.len() as f64;
        let mut p = inst.pose;
        for (i, st) in a.explode_steps.iter().enumerate() {
            if st.insts.contains(&inst.id) {
                let f = (total - i as f64).clamp(0.0, 1.0);
                p.t = (DVec3::from(p.t) + DVec3::from(st.dir).normalize_or_zero() * st.distance * f).into();
            }
        }
        return p;
    }
    let c = centre.unwrap_or(DVec3::ZERO);
    let mine = inst.pose.apply(centroid_local(app, inst));
    let mut p = inst.pose;
    p.t = (DVec3::from(p.t) + (mine - c) * app.asm.explode as f64).into();
    p
}

/// A part in sight in the assembly, at its displayed world pose.
struct Placed<'a> {
    studio: usize,
    inst: u64,
    leaf: usize,
    pose: Pose,
    mesh: &'a crate::kernel::BodyMesh,
    color: Color32,
}

/// Every part in sight of assembly `a` at its displayed pose (worked out once per pick or
/// scene, not again for every part).
fn placed<'a>(app: &'a App, a: &Assembly) -> Vec<Placed<'a>> {
    let centre = explode_centre(app, a);
    let mut out = vec![];
    for x in a.instances.iter().filter(|x| shown(app, x)) {
        let dp = display_pose_in(app, a, x, centre);
        for (leaf, part) in parts_of(app, x).into_iter().enumerate() {
            let Some(part) = part else { continue };
            out.push(Placed { studio: part.studio, inst: x.id, leaf, pose: dp.compose(&part.local), mesh: part.mesh, color: part.color });
        }
    }
    out
}

/// Where a ray (in the part's coordinates) enters its mesh's bounding box, if it does.
fn ray_box(o: DVec3, d: DVec3, m: &crate::kernel::BodyMesh) -> Option<f64> {
    let pad = 1e-3 + 1e-6 * (DVec3::from(m.bbox[1]) - DVec3::from(m.bbox[0])).length();
    let (lo, hi) = (DVec3::from(m.bbox[0]) - pad, DVec3::from(m.bbox[1]) + pad);
    let (mut t0, mut t1) = (f64::NEG_INFINITY, f64::INFINITY);
    for k in 0..3 {
        if d[k].abs() < 1e-15 {
            if o[k] < lo[k] || o[k] > hi[k] {
                return None;
            }
        } else {
            let (a, b) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
    }
    (t1 >= t0.max(0.0)).then_some(t0.max(0.0))
}

/// Whether screen point `s` comes within `r` pixels of a part's bounding box on screen.
fn near_on_screen(cam: &crate::camera::Camera, p: &Placed, s: Vec2, r: f32) -> bool {
    let b = p.mesh.bbox;
    let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    for c in 0..8 {
        let w = p.pose.apply(DVec3::new(b[c & 1][0], b[(c >> 1) & 1][1], b[(c >> 2) & 1][2]));
        let q = cam.project(w.as_vec3());
        lo = lo.min(q);
        hi = hi.max(q);
    }
    s.x >= lo.x - r && s.x <= hi.x + r && s.y >= lo.y - r && s.y <= hi.y + r
}

/// A part drawn for an instance: its mesh, pose inside the instance and colour.
struct Part<'a> {
    studio: usize,
    local: Pose,
    mesh: &'a crate::kernel::BodyMesh,
    color: Color32,
}

/// The parts of an instance (one, or all of a sub-assembly's), indexed by `Hit::leaf`.
fn parts_of<'a>(app: &'a App, inst: &Instance) -> Vec<Option<Part<'a>>> {
    // numbered over every part (hidden ones inside sub-assemblies are None), so `Hit::leaf` and
    // the mate connectors' leaf numbers don't shift when something is hidden or shown
    assembly::leaves_shown(&app.ws.assemblies, inst)
        .into_iter()
        .map(|(l, shown)| {
            if !shown {
                return None;
            }
            let mesh = app.studio_bodies(l.studio).iter().find(|b| b.id == l.body)?;
            let color = app.studio_doc(l.studio).and_then(|d| d.parts.get(&crate::doc::body_key(l.body))).and_then(|p| p.color).map(|c| Color32::from_rgb(c[0], c[1], c[2])).unwrap_or(vp::body());
            Some(Part { studio: l.studio, local: l.pose, mesh, color })
        })
        .collect()
}

pub(crate) fn centroid_local(app: &App, inst: &Instance) -> DVec3 {
    let (mut sum, mut w) = (DVec3::ZERO, 0.0);
    for p in parts_of(app, inst).into_iter().flatten() {
        let v = p.mesh.volume.abs().max(1e-9);
        sum += p.local.apply(DVec3::from(p.mesh.centroid)) * v;
        w += v;
    }
    if w > 0.0 { sum / w } else { DVec3::ZERO }
}

/// Bounds of the instances shown, for placing the section handles.
fn section_bounds(app: &App) -> Option<(DVec3, DVec3)> {
    app.section?;
    let a = asm(app)?;
    let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for x in a.instances.iter().filter(|x| !x.hidden) {
        if let Some((l, h)) = world_bbox(app, x) {
            lo = lo.min(l);
            hi = hi.max(h);
        }
    }
    lo.x.is_finite().then_some((lo, hi))
}

/// World bounding box of an instance at its assembled pose.
fn world_bbox(app: &App, x: &Instance) -> Option<(DVec3, DVec3)> {
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for p in parts_of(app, x).into_iter().flatten() {
        let pose = x.pose.compose(&p.local);
        let m = p.mesh;
        for c in 0..8 {
            let w = pose.apply(DVec3::new(m.bbox[c & 1][0], m.bbox[(c >> 1) & 1][1], m.bbox[(c >> 2) & 1][2]));
            lo = lo.min(w);
            hi = hi.max(w);
        }
    }
    lo.x.is_finite().then_some((lo, hi))
}

/// Solve the mates of the open assembly, holding `hold` still.
pub fn solve(app: &mut App, hold: &[u64]) {
    let suspects: Vec<u64> = app.asm.dialog.as_ref().map(|d| d.mate).into_iter().collect();
    solve_suspect(app, hold, &suspects);
}

/// `solve`, where a conflict is first blamed on the mates in `suspects` (the one just made,
/// edited or unsuppressed), which are then left unmet rather than pulling every part askew.
pub fn solve_suspect(app: &mut App, hold: &[u64], suspects: &[u64]) {
    let Some(i) = asm_index(app) else { return };
    let centers: Vec<(u64, DVec3)> = app.ws.assemblies[i].instances.iter().map(|x| (x.id, centroid_local(app, x))).collect();
    let r = assembly::solve_suspect(&mut app.ws.assemblies[i], hold, &|x: &Instance| centers.iter().find(|c| c.0 == x.id).map(|c| c.1).unwrap_or(DVec3::ZERO), &[], suspects);
    // mates whose geometry went away in a Part Studio edit stay failed
    let lost: Vec<u64> = app.asm.failed.iter().copied().filter(|m| app.asm.lost.contains(m)).collect();
    app.asm.failed = r.failed;
    for m in lost {
        if !app.asm.failed.contains(&m) {
            app.asm.failed.push(m);
        }
    }
    app.asm.clash_stale = true;
    app.asm.scene_dirty = true;
}

/// Solve while an instance is dragged by a point of it (see `assembly::solve_drag`).
fn solve_drag(app: &mut App, inst: u64, grab: DVec3) {
    let Some(i) = asm_index(app) else { return };
    let centers: Vec<(u64, DVec3)> = app.ws.assemblies[i].instances.iter().map(|x| (x.id, centroid_local(app, x))).collect();
    let r = assembly::solve_drag(&mut app.ws.assemblies[i], &|x: &Instance| centers.iter().find(|c| c.0 == x.id).map(|c| c.1).unwrap_or(DVec3::ZERO), inst, grab);
    app.asm.failed = r.failed;
    for m in app.asm.lost.clone() {
        if !app.asm.failed.contains(&m) {
            app.asm.failed.push(m);
        }
    }
    app.asm.clash_stale = true;
    app.asm.scene_dirty = true;
}

/// Mark the mates that don't hold at the current poses (after an undo, a cancel or a load,
/// which put poses back without solving), plus those whose geometry is gone.
pub fn refresh_failed(app: &mut App) {
    let Some(a) = asm(app) else { return };
    let mut failed = assembly::failed_mates(a);
    for m in app.asm.lost.iter().copied().filter(|m| a.mates.iter().any(|x| x.id == *m && !x.suppressed)) {
        if !failed.contains(&m) {
            failed.push(m);
        }
    }
    app.asm.failed = failed;
}

/// After the parts change (a Part Studio rebuilt), move the mate connectors onto the new
/// geometry and solve again.
fn follow_parts(app: &mut App) {
    let Some(i) = asm_index(app) else { return };
    // a cheap fingerprint of the geometry the instances use
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let leaves: Vec<assembly::Leaf> = app.ws.assemblies[i].instances.iter().flat_map(|x| assembly::leaves_with(&app.ws.assemblies, x, true)).collect();
    for l in &leaves {
        if let Some(m) = app.studio_bodies(l.studio).iter().find(|b| b.id == l.body) {
            (l.studio, l.body, m.volume.to_bits(), m.area.to_bits(), m.faces.len(), m.edges.len()).hash(&mut h);
        } else {
            (l.studio, l.body).hash(&mut h);
        }
    }
    let sig = h.finish();
    if sig == app.asm.geom_sig {
        return;
    }
    // a Part Studio still building (just opened): its connectors would all look lost
    if leaves.iter().any(|l| !app.studio_bodies(l.studio).iter().any(|b| b.id == l.body)) {
        return;
    }
    let first = app.asm.geom_sig == 0;
    app.asm.geom_sig = sig;
    let meshes: std::collections::HashMap<(usize, crate::doc::BodyId), crate::kernel::BodyMesh> =
        leaves.iter().filter_map(|l| app.studio_bodies(l.studio).iter().find(|b| b.id == l.body).map(|m| ((l.studio, l.body), m.clone()))).collect();
    let before = serde_json::to_string(&app.ws.assemblies[i].mates).unwrap_or_default();
    let lost = assembly::refresh_connectors(&mut app.ws.assemblies, i, &|s, b| meshes.get(&(s, b)));
    let moved = serde_json::to_string(&app.ws.assemblies[i].mates).unwrap_or_default() != before;
    app.asm.lost = lost.clone();
    if moved || !lost.is_empty() {
        solve(app, &[]);
        for m in lost {
            if !app.asm.failed.contains(&m) {
                app.asm.failed.push(m);
            }
        }
        if !first {
            app.asm.clash_stale = true;
        }
    } else {
        refresh_failed(app);
    }
}

// ---------------------------------------------------------------- toolbar

pub fn toolbar(app: &mut App, ui: &mut Ui) {
    App::group(ui, |ui| {
        if app.tool_button(ui, "import", "Insert", "Insert parts from Part Studios", true, app.asm.insert_open, true).clicked() {
            app.asm.insert_open = !app.asm.insert_open;
        }
        if app.tool_button(ui, "library", "Library", "Standard parts (screws, nuts, bearings, motors…), models downloaded from GrabCAD and McMaster-Carr parts", true, app.asm.lib.open, true).clicked() {
            crate::stdparts_ui::toggle(app);
        }
    });
    App::group(ui, |ui| {
        for k in MateKind::ALL {
            let tip = format!("{} mate: pick a face, edge or circle on each of two parts", k.label());
            if app.tool_button(ui, k.icon(), k.label(), &tip, matches!(k, MateKind::Fastened | MateKind::Revolute), false, true).clicked() {
                start_mate(app, k);
            }
        }
    });
    App::group(ui, |ui| {
        for k in RelationKind::ALL {
            let tip = match k {
                RelationKind::Gear => "Gear relation between two revolute mates",
                RelationKind::Rack => "Rack and pinion: a revolute mate drives a slider",
                RelationKind::Screw => "Screw: a cylindrical mate's turning drives its travel",
                RelationKind::Belt => "Belt: a pulley's revolute mate drives one slider, or two (X ± Y) for CoreXY",
            };
            let icon = match k {
                RelationKind::Gear => "relGear",
                RelationKind::Rack => "relRack",
                RelationKind::Screw => "relScrew",
                RelationKind::Belt => "relRack",
            };
            if app.tool_button(ui, icon, k.label(), tip, false, app.asm.relation.map(|r| r.0 == k).unwrap_or(false), true).clicked() {
                app.asm.relation = Some((k, None, None, if k == RelationKind::Screw { 2.0 } else { 1.0 }, false, None, false));
            }
        }
    });
    App::group(ui, |ui| {
        if app.tool_button(ui, "clash", "Interference", "Check whether any parts overlap", false, app.asm.checking, !app.asm.checking).clicked() {
            check_interference(app);
        }
    });
    App::group(ui, |ui| {
        let has = !app.asm.sel.is_empty();
        if app.tool_button(ui, "fix", "Fix", "Fix or free the selected instances", false, false, has).clicked() {
            checkpoint(app);
            let sel = app.asm.sel.clone();
            if let Some(a) = asm_mut(app) {
                for x in &mut a.instances {
                    if sel.contains(&x.id) {
                        x.fixed = !x.fixed;
                    }
                }
            }
            app.asm.scene_dirty = true;
        }
        if app.tool_button(ui, "delete", "Delete", "Delete the selected instances (Del)", false, false, has || app.asm.sel_mate.is_some()).clicked() {
            delete_selection(app);
        }
        let regroup = selection_is_group(app);
        let (icon, label, tip) = if regroup.is_some() {
            ("ungroup", "Ungroup", "Ungroup: the selected group's instances move on their own again (Ctrl+Shift+G)")
        } else {
            ("group", "Group", "Group the selected instances: they move as one rigid body (Ctrl+G)")
        };
        if app.tool_button(ui, icon, label, tip, false, false, regroup.is_some() || app.asm.sel.len() > 1).clicked() {
            toggle_group(app);
        }
    });
    App::group(ui, |ui| {
        let before = app.section;
        app.section_ui(ui);
        if before != app.section {
            app.asm.scene_dirty = true;
        }
    });
    App::group(ui, |ui| {
        let on = app.asm.explode > 0.0;
        let stepped = asm(app).map(|a| !a.explode_steps.is_empty()).unwrap_or(false);
        if app.tool_button(ui, "transform", "Explode", "Exploded view (add steps in the sidebar)", false, on, true).clicked() {
            app.asm.explode = if on { 0.0 } else if stepped { 1.0 } else { 0.8 };
            app.asm.scene_dirty = true;
        }
        let range = if stepped { 0.0..=1.0 } else { 0.05..=3.0 };
        if on && ui.add(egui::Slider::new(&mut app.asm.explode, range).show_value(false)).on_hover_text(if stepped { "Play through the explode steps" } else { "Explode distance" }).changed() {
            app.asm.scene_dirty = true;
        }
        let measuring = app.asm.measure.is_some();
        if app.tool_button(ui, "measure", "Measure", "Measure faces and edges: sizes, distances and angles", false, measuring, true).clicked() {
            app.asm.measure = if measuring { None } else { Some(AsmMeasure::default()) };
            app.asm.scene_dirty = true;
        }
        let tip = "Isolate: show only the selected instances (I); again, or Esc, shows the rest";
        if app.tool_button(ui, "isolate", "Isolate", tip, false, app.isolation.is_some(), app.isolation.is_some() || !app.asm.sel.is_empty()).clicked() {
            toggle_isolate(app);
        }
    });
}

/// Fix or free instances (undoable).
fn set_fixed(app: &mut App, ids: &[u64], fixed: bool) {
    checkpoint(app);
    if let Some(a) = asm_mut(app) {
        for x in a.instances.iter_mut().filter(|x| ids.contains(&x.id)) {
            x.fixed = fixed;
        }
    }
    app.asm.scene_dirty = true;
}

fn start_mate(app: &mut App, kind: MateKind) {
    if app.asm.dialog.is_some() {
        mate_ok(app);
    }
    app.asm.insert_open = false;
    let Some(i) = asm_index(app) else { return };
    let before = app.ws.assemblies[i].clone();
    checkpoint(app);
    let a = &mut app.ws.assemblies[i];
    let id = a.new_id();
    let n = a.mates.iter().filter(|m| m.kind == kind).count() + 1;
    a.mates.push(Mate { id, name: format!("{} {n}", kind.label()), kind, a: None, b: None, flip: false, offset: 0.0, offset_xy: [0.0; 2], rotation: 0.0, limits: None, suppressed: false });
    app.asm.dialog = Some(MateDialog { mate: id, asm: i, before, active: 0 });
    app.asm.sel.clear();
}

fn mate_ok(app: &mut App) {
    if let Some(d) = app.asm.dialog.take().filter(|d| asm_index(app) == Some(d.asm)) {
        let incomplete = asm(app).and_then(|a| a.mates.iter().find(|m| m.id == d.mate)).map(|m| m.a.is_none() || m.b.is_none()).unwrap_or(false);
        if incomplete {
            if let Some(a) = asm_mut(app) {
                a.mates.retain(|m| m.id != d.mate);
            }
            app.flash("The mate needs a pick on each of two parts", ToastKind::Info);
        }
    }
    app.asm.scene_dirty = true;
}

fn mate_cancel(app: &mut App) {
    if let Some(d) = app.asm.dialog.take() {
        if asm_index(app) == Some(d.asm) && d.asm < app.ws.assemblies.len() {
            app.ws.assemblies[d.asm] = d.before;
            app.asm.undo.pop();
            refresh_failed(app);
        }
    }
    app.asm.scene_dirty = true;
}

/// Leaving this Assembly tab: finish the mate being made, and drop the selection and other
/// state that names this assembly's instances and mates (ids are per assembly, so they would
/// pick out different ones in the next assembly).
pub fn leave(app: &mut App) {
    if app.asm.dialog.is_some() {
        mate_ok(app);
    }
    app.asm.sel.clear();
    app.asm.sel_mate = None;
    app.asm.hover = None;
    app.asm.ctx = None;
    app.asm.drag = None;
    app.asm.measure = None;
    app.asm.relation = None;
    if app.asm.clashes.is_some() || app.asm.checking {
        app.asm.clashes = None;
        app.asm.clash_ids.clear();
        app.asm.checking = false;
    }
    app.asm.scene_dirty = true;
}

/// Drop isolated instances that are gone (deleted, or undone away); end the isolation when
/// none are left.
pub fn prune_isolation(app: &mut App) {
    let Some(keep) = isolated(app) else { return };
    let ids: Vec<u64> = asm(app).map(|a| keep.iter().copied().filter(|id| a.instance(*id).is_some()).collect()).unwrap_or_default();
    if ids.is_empty() {
        app.end_isolation();
    } else if let Some(i) = app.isolation.as_mut() {
        i.instances = ids;
    }
}

fn delete_selection(app: &mut App) {
    checkpoint(app);
    let sel = app.asm.sel.clone();
    let sel_mate = app.asm.sel_mate.take();
    if let Some(a) = asm_mut(app) {
        a.instances.retain(|x| !sel.contains(&x.id));
        a.mates.retain(|m| Some(m.id) != sel_mate && !m.a.map(|c| sel.contains(&c.inst)).unwrap_or(false) && !m.b.map(|c| sel.contains(&c.inst)).unwrap_or(false));
        a.prune_groups();
    }
    app.asm.sel.clear();
    prune_isolation(app);
    // the parts a deleted mate pulled askew settle again
    solve(app, &[]);
    app.asm.scene_dirty = true;
}

pub fn shortcuts(app: &mut App, ctx: &egui::Context) {
    let pressed = |k: egui::Key| ctx.input(|i| i.key_pressed(k));
    if crate::app::key_mods(ctx).0 {
        // Ctrl+A selects every instance; other Ctrl keys are not the letters' tools
        if pressed(egui::Key::A) && app.asm.dialog.is_none() {
            // the instances in sight, as Ctrl+A in a Part Studio
            app.asm.sel = asm(app).map(|a| a.instances.iter().filter(|x| shown(app, x)).map(|x| x.id).collect()).unwrap_or_default();
            app.asm.scene_dirty = true;
        }
        if pressed(egui::Key::G) && app.asm.dialog.is_none() {
            if crate::app::key_mods(ctx).1 {
                ungroup_selected(app);
            } else {
                group_selected(app);
            }
        }
        return;
    }
    if pressed(egui::Key::Escape) && app.asm.ctx.is_some() {
        // Esc closes the right-click menu and does nothing else
        app.asm.ctx = None;
        return;
    }
    if pressed(egui::Key::Escape) {
        if app.asm.dialog.is_some() {
            mate_cancel(app);
        } else if let Some(m) = &mut app.asm.measure {
            // once clears the picks, again ends measuring
            if m.picks.is_empty() {
                app.asm.measure = None;
            } else {
                m.picks.clear();
            }
            app.asm.scene_dirty = true;
        } else if app.asm.sel.is_empty() && app.asm.sel_mate.is_none() && app.isolation.is_some() {
            // a second Esc (nothing left to clear) ends the isolation
            app.end_isolation();
        } else {
            app.asm.sel.clear();
            app.asm.sel_mate = None;
            app.asm.insert_open = false;
            app.asm.scene_dirty = true;
        }
    }
    if pressed(egui::Key::Enter) && app.asm.dialog.is_some() {
        mate_ok(app);
    }
    if pressed(egui::Key::Delete) && app.asm.dialog.is_none() {
        delete_selection(app);
    }
    for (k, v) in [
        (egui::Key::Num0, crate::camera::StdView::Iso),
        (egui::Key::Num1, crate::camera::StdView::Front),
        (egui::Key::Num2, crate::camera::StdView::Top),
        (egui::Key::Num3, crate::camera::StdView::Right),
    ] {
        if pressed(k) {
            app.camera.set_view(v);
            app.asm.scene_dirty = true;
        }
    }
    if pressed(egui::Key::F) {
        fit(app);
    }
    if pressed(egui::Key::I) && app.asm.dialog.is_none() {
        toggle_isolate(app);
    }
    if pressed(egui::Key::H) && app.asm.dialog.is_none() {
        if crate::app::key_mods(ctx).1 {
            show_all(app);
        } else {
            toggle_hide_selected(app);
        }
    }
}

/// The group whose members are exactly the selection (what Ungroup would undo).
pub fn selection_is_group(app: &App) -> Option<u64> {
    let a = asm(app)?;
    let sel = &app.asm.sel;
    a.groups.iter().find(|g| !sel.is_empty() && g.members.len() == sel.len() && g.members.iter().all(|m| sel.contains(m))).map(|g| g.id)
}

/// Group the selected instances (Ctrl+G): they then move as one rigid body.
pub fn group_selected(app: &mut App) {
    let sel = app.asm.sel.clone();
    group_ids(app, &sel);
}

/// Whether instances `ids` are all in one group already (so Group would change nothing).
fn same_group(app: &App, ids: &[u64]) -> bool {
    !ids.is_empty() && asm(app).is_some_and(|a| a.group_of(ids[0]).is_some_and(|g| ids.iter().all(|i| g.members.contains(i))))
}

pub fn group_ids(app: &mut App, ids: &[u64]) {
    if ids.len() < 2 {
        app.flash("Select two or more instances to group", ToastKind::Info);
        return;
    }
    if app.asm.dialog.is_some() {
        app.flash("Finish the mate first", ToastKind::Info);
        return;
    }
    if same_group(app, ids) && asm(app).and_then(|a| a.group_of(ids[0])).is_some_and(|g| g.members.len() == ids.len()) {
        app.flash("These instances are a group already", ToastKind::Info);
        return;
    }
    checkpoint(app);
    let made = asm_mut(app).and_then(|a| a.group(ids, None).map(|g| (g, a.groups.iter().find(|x| x.id == g).map(|x| x.name.clone()).unwrap_or_default())));
    if let Some((_, name)) = made {
        app.flash(format!("{name}: {} instances now move as one", ids.len()), ToastKind::Info);
    }
    // a member mated elsewhere may have to move with the rest now
    solve(app, &[]);
    app.asm.scene_dirty = true;
}

/// Ctrl+Shift+G: dissolve the groups the selected instances are in.
pub fn ungroup_selected(app: &mut App) {
    let sel = app.asm.sel.clone();
    let gids: Vec<u64> = asm(app).map(|a| a.groups.iter().filter(|g| g.members.iter().any(|m| sel.contains(m))).map(|g| g.id).collect()).unwrap_or_default();
    if gids.is_empty() {
        app.flash("The selected instances aren't in a group", ToastKind::Info);
        return;
    }
    ungroup(app, &gids);
}

pub fn ungroup(app: &mut App, gids: &[u64]) {
    checkpoint(app);
    if let Some(a) = asm_mut(app) {
        a.groups.retain(|g| !gids.contains(&g.id));
    }
    app.asm.scene_dirty = true;
}

/// Toolbar Group button: ungroup when the selection is one group, else group it.
pub fn toggle_group(app: &mut App) {
    match selection_is_group(app) {
        Some(g) => ungroup(app, &[g]),
        None => group_selected(app),
    }
}

/// Take instances out of their groups, leaving the rest grouped.
pub fn remove_from_group(app: &mut App, ids: &[u64]) {
    checkpoint(app);
    if let Some(a) = asm_mut(app) {
        a.ungroup_instances(ids);
    }
    app.asm.scene_dirty = true;
}

/// Select a group's members (Shift/Ctrl adds them to the selection).
fn select_group(app: &mut App, gid: u64, add: bool) {
    let ms = asm(app).and_then(|a| a.groups.iter().find(|g| g.id == gid)).map(|g| g.members.clone()).unwrap_or_default();
    if !add {
        app.asm.sel.clear();
    }
    for m in ms {
        if !app.asm.sel.contains(&m) {
            app.asm.sel.push(m);
        }
    }
    app.asm.sel_mate = None;
    app.asm.scene_dirty = true;
}

/// In sight in the viewport: not hidden, or kept by the isolation.
pub fn shown(app: &App, x: &Instance) -> bool {
    match isolated(app) {
        // hiding wins: an isolated instance that gets hidden (Ctrl+Z, say) goes out of sight
        Some(keep) => keep.contains(&x.id) && !x.hidden,
        None => !x.hidden,
    }
}

/// The instances isolated in this assembly, if isolating.
pub fn isolated(app: &App) -> Option<&[u64]> {
    app.isolation.as_ref().filter(|i| i.tab == app.tab && matches!(app.tab, crate::workspace::Tab::Assembly(_))).map(|i| &i.instances[..])
}

/// Show only these instances until the isolation ends (Esc, I, or Exit isolate).
pub fn isolate(app: &mut App, ids: Vec<u64>) {
    if ids.is_empty() {
        app.flash("Select the instances to isolate", ToastKind::Info);
        return;
    }
    // hidden ones stay hidden (Show them first)
    let ids: Vec<u64> = ids.into_iter().filter(|id| asm(app).and_then(|a| a.instance(*id)).is_some_and(|x| !x.hidden)).collect();
    if ids.is_empty() {
        app.flash("The selected instances are hidden: show them first", ToastKind::Info);
        return;
    }
    app.asm.sel.retain(|x| ids.contains(x));
    if app.asm.hover.is_some_and(|h| !ids.contains(&h.inst)) {
        app.asm.hover = None;
    }
    app.isolation = Some(crate::app::Isolation { tab: app.tab, bodies: vec![], instances: ids });
    // an interference result covers what was in sight when it ran
    if app.asm.clashes.is_some() {
        app.asm.clash_stale = true;
    }
    app.asm.scene_dirty = true;
}

/// What an instance opens: its Part Studio with the part selected, or for a sub-assembly the
/// part `leaf` inside it (when given) or else the sub-assembly's own tab.
pub fn open_target(app: &App, inst: u64, leaf: Option<usize>) -> Option<Tab> {
    let x = asm(app)?.instance(inst)?;
    match (x.sub, leaf) {
        (None, _) => Some(Tab::Studio(x.studio)),
        (Some(_), Some(l)) => assembly::leaves_shown(&app.ws.assemblies, x).get(l).map(|(lf, _)| Tab::Studio(lf.studio)),
        (Some(k), None) => Some(Tab::Assembly(k)),
    }
}

/// Open the Part Studio an instance comes from with its part selected (see `open_target`).
pub fn open_part(app: &mut App, inst: u64, leaf: Option<usize>) {
    let Some(x) = asm(app).and_then(|a| a.instance(inst)).cloned() else { return };
    let body = match (x.sub, leaf) {
        (None, _) => Some(x.body),
        (Some(_), Some(l)) => assembly::leaves_shown(&app.ws.assemblies, &x).get(l).map(|(lf, _)| lf.body),
        (Some(_), None) => None,
    };
    let Some(t) = open_target(app, inst, leaf) else { return };
    let exists = match t {
        Tab::Studio(i) => i < app.ws.studios.len(),
        Tab::Assembly(i) => i < app.ws.assemblies.len(),
        _ => false,
    };
    if !exists {
        app.flash("The source of this instance is gone", ToastKind::Info);
        return;
    }
    app.switch_tab(t);
    if let Some(b) = body {
        if app.result.bodies.iter().any(|r| r.id == b) {
            app.picks = vec![crate::doc::Ref::Body { body: b }];
            app.parts_open = true;
            app.scene_dirty = true;
        } else {
            app.flash("That part is no longer in its Part Studio", ToastKind::Info);
        }
    }
}

/// Isolate the selected instances, or end the isolation if one is on.
pub fn toggle_isolate(app: &mut App) {
    if app.isolation.is_some() {
        app.end_isolation();
    } else {
        let ids = app.asm.sel.clone();
        isolate(app, ids);
    }
}

/// Hide or show instances. Saved with the assembly and undoable; hiding one that is isolated
/// also takes it out of the isolation, so it goes out of sight either way.
pub fn set_hidden(app: &mut App, ids: &[u64], hidden: bool) {
    set_hidden_many(app, &[(ids, hidden)]);
}

/// Several hide/show changes as one undo step.
fn set_hidden_many(app: &mut App, changes: &[(&[u64], bool)]) {
    if app.asm.dialog.is_some() {
        // cancelling the mate would put the old visibility back and take the wrong undo step
        app.flash("Finish the mate first", ToastKind::Info);
        return;
    }
    let Some(a) = asm(app) else { return };
    if !changes.iter().any(|(ids, hidden)| a.instances.iter().any(|x| ids.contains(&x.id) && x.hidden != *hidden)) {
        return;
    }
    let stale = app.asm.clash_stale;
    checkpoint(app);
    // the interference result still holds for the parts it checked, unless parts come back
    // into sight that it didn't check
    let showing = changes.iter().any(|(ids, hidden)| !*hidden && !ids.is_empty());
    app.asm.clash_stale = stale || showing;
    for (ids, hidden) in changes {
        set_hidden_now(app, ids, *hidden);
    }
    app.asm.scene_dirty = true;
}

fn set_hidden_now(app: &mut App, ids: &[u64], hidden: bool) {
    if let Some(a) = asm_mut(app) {
        for x in a.instances.iter_mut().filter(|x| ids.contains(&x.id)) {
            x.hidden = hidden;
        }
    }
    if hidden {
        if app.asm.hover.is_some_and(|h| ids.contains(&h.inst)) {
            app.asm.hover = None;
        }
        if isolated(app).is_some() {
            let left = app.isolation.as_mut().map(|i| {
                i.instances.retain(|x| !ids.contains(x));
                i.instances.len()
            });
            if left == Some(0) {
                app.end_isolation();
            }
        }
    }
}

/// H: hide the selected instances, or show them when they are all hidden already.
pub fn toggle_hide_selected(app: &mut App) {
    let sel = app.asm.sel.clone();
    if sel.is_empty() {
        app.flash("Select the instances to hide", ToastKind::Info);
        return;
    }
    let all_hidden = asm(app).map(|a| a.instances.iter().filter(|x| sel.contains(&x.id)).all(|x| x.hidden)).unwrap_or(false);
    set_hidden(app, &sel, !all_hidden);
}

/// Hide every instance but these.
pub fn hide_others(app: &mut App, keep: &[u64]) {
    let others: Vec<u64> = asm(app).map(|a| a.instances.iter().map(|x| x.id).filter(|id| !keep.contains(id)).collect()).unwrap_or_default();
    // the kept ones come into sight if they were hidden
    set_hidden_many(app, &[(keep, false), (others.as_slice(), true)]);
}

/// Shift+H: show every hidden instance.
pub fn show_all(app: &mut App) {
    if app.asm.dialog.is_some() {
        app.flash("Finish the mate first", ToastKind::Info);
        return;
    }
    // everything in sight again, as Show all parts in a Part Studio
    app.end_isolation();
    let ids: Vec<u64> = asm(app).map(|a| a.instances.iter().filter(|x| x.hidden).map(|x| x.id).collect()).unwrap_or_default();
    set_hidden(app, &ids, false);
}

pub fn any_hidden(app: &App) -> bool {
    asm(app).is_some_and(|a| a.instances.iter().any(|x| x.hidden))
}

pub fn fit(app: &mut App) {
    let Some(a) = asm(app) else { return };
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    // just the instances in sight (hidden ones, or ones an isolation leaves out, don't count)
    for x in a.instances.iter().filter(|x| shown(app, x)) {
        if let Some((l, h)) = world_bbox(app, x) {
            lo = lo.min(l);
            hi = hi.max(h);
        }
    }
    if lo.x.is_finite() {
        app.camera.fit(lo.as_vec3(), hi.as_vec3());
    }
    app.asm.scene_dirty = true;
}

// ---------------------------------------------------------------- sidebar

pub fn sidebar(app: &mut App, ui: &mut Ui) {
    motion_tick(app, &ui.ctx().clone());
    crate::asm_anim_ui::tick(app, &ui.ctx().clone());
    if app.phone {
        // no rail on a phone: the pages as tabs
        ui.horizontal(|ui| {
            for pg in AsmPage::ALL {
                let on = app.asm.page == pg;
                let fg = if on { theme::active_text() } else { theme::text() };
                let mut b =
                    egui::Button::image_and_text(icons::image(pg.icon(), 16.0).tint(fg), RichText::new(if pg == AsmPage::Bom { "BOM" } else { pg.label() }).size(12.5).color(fg))
                        .min_size(egui::vec2(0.0, 32.0));
                if on {
                    b = b.fill(theme::active_fill());
                }
                if ui.add(b).clicked() {
                    app.asm.page = pg;
                }
            }
        });
        ui.separator();
    }
    egui::ScrollArea::vertical().id_salt(("asm-page", app.asm.page as u8)).auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(Margin { left: 8, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 1.0;
            match app.asm.page {
                AsmPage::Structure => structure_page(app, ui),
                AsmPage::Motion => motion_page(app, ui),
                AsmPage::Bom => bom_ui(app, ui),
            }
        });
    });
}

/// The icon rail beside the Assembly side panel: its pages; the open page's icon again closes the panel.
pub fn rail(app: &mut App, ui: &mut Ui) {
    ui.add_space(6.0);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for pg in AsmPage::ALL {
            let on = app.sidebar_open && app.asm.page == pg;
            let fg = if on { theme::active_text() } else { theme::text() };
            let mut b = egui::Button::image(icons::image(pg.icon(), 18.0).tint(fg)).min_size(egui::vec2(30.0, 30.0));
            if on {
                b = b.fill(theme::active_fill());
            }
            if ui.add(b).on_hover_text(pg.label()).clicked() {
                if on {
                    app.sidebar_open = false;
                } else {
                    app.asm.page = pg;
                    app.sidebar_open = true;
                }
            }
        }
    });
}

/// A foldable section of the side panel: header (title, count, summary, buttons) and, when open, its body.
/// `buttons` draws into the header's button slot, right to left.
fn fold_section(
    app: &mut App,
    ui: &mut Ui,
    key: &'static str,
    title: &str,
    count: Option<usize>,
    summary: &str,
    summary_col: Option<Color32>,
    bw: f32,
    buttons: impl FnOnce(&mut App, &mut Ui),
    body: impl FnOnce(&mut App, &mut Ui),
) {
    let open = !app.asm.folded.contains(key);
    ui.add_space(4.0);
    let (r, slot) = crate::tree_ui::header(ui, title, count, summary, summary_col, Some(open), bw);
    if let Some(slot) = slot {
        crate::tree_ui::in_slot(ui, slot, |ui| buttons(app, ui));
    }
    if r.clicked() {
        if open {
            app.asm.folded.insert(key);
        } else {
            app.asm.folded.remove(key);
        }
    }
    if open {
        body(app, ui);
    }
}

/// Instances, mates and relations (and an interference check's result).
fn structure_page(app: &mut App, ui: &mut Ui) {
    if app.asm.insert_open {
        fold_section(
            app,
            ui,
            "insert",
            "Insert",
            None,
            "click a part to add it",
            None,
            24.0,
            |app, ui| {
                if crate::tree_ui::icon_button(ui, "close", "Close", true).clicked() {
                    app.asm.insert_open = false;
                }
            },
            |app, ui| {
                egui::Frame::new().inner_margin(Margin { left: 6, right: 2, top: 2, bottom: 6 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    insert_panel(app, ui)
                });
            },
        );
    }
    let mut f = std::mem::take(&mut app.asm.filter);
    crate::tree_ui::filter_box(ui, &mut f, "Filter instances and mates");
    app.asm.filter = f;
    let Some(a) = asm(app) else { return };
    let n = a.instances.len();
    let fixed = a.instances.iter().filter(|x| x.fixed).count();
    let summary = if fixed > 0 { format!("{fixed} fixed") } else { String::new() };
    fold_section(
        app,
        ui,
        "instances",
        "Instances",
        Some(n),
        &summary,
        None,
        46.0,
        |app, ui| {
            let regroup = selection_is_group(app);
            let (icon, tip) = if regroup.is_some() { ("ungroup", "Ungroup (Ctrl+Shift+G)") } else { ("group", "Group the selected instances (Ctrl+G)") };
            if crate::tree_ui::icon_button(ui, icon, tip, regroup.is_some() || app.asm.sel.len() > 1).clicked() {
                toggle_group(app);
            }
            if crate::tree_ui::icon_button(ui, "import", "Insert parts from Part Studios", true).clicked() {
                app.asm.insert_open = !app.asm.insert_open;
            }
        },
        instances,
    );
    let Some(a) = asm(app) else { return };
    let n = a.mates.len();
    let failing = a.mates.iter().filter(|m| app.asm.failed.contains(&m.id)).count();
    let off = a.mates.iter().filter(|m| m.suppressed).count();
    let mut parts = vec![];
    if failing > 0 {
        parts.push(format!("{failing} failing"));
    }
    if off > 0 {
        parts.push(format!("{off} suppressed"));
    }
    let col = (failing > 0).then(theme::error_soft);
    fold_section(
        app,
        ui,
        "mates",
        "Mates",
        Some(n),
        &parts.join(" · "),
        col,
        24.0,
        |app, ui| {
            ui.menu_image_button(icons::image("plus", 13.0).tint(theme::muted()), |ui| {
                for k in MateKind::ALL {
                    if ui.add(egui::Button::image_and_text(icons::image(k.icon(), 14.0).tint(theme::icon()), k.label())).clicked() {
                        start_mate(app, k);
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("New mate");
        },
        mates,
    );
    if app.asm.relation.is_some() || asm(app).map(|a| !a.relations.is_empty()).unwrap_or(false) {
        let n = asm(app).map(|a| a.relations.len()).unwrap_or(0);
        fold_section(
            app,
            ui,
            "relations",
            "Relations",
            Some(n),
            "",
            None,
            24.0,
            |app, ui| {
                ui.menu_image_button(icons::image("plus", 13.0).tint(theme::muted()), |ui| {
                    for k in RelationKind::ALL {
                        if ui.button(k.label()).clicked() {
                            app.asm.relation = Some((k, None, None, if k == RelationKind::Screw { 2.0 } else { 1.0 }, false, None, false));
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("New relation");
            },
            relations,
        );
    }
    if app.asm.checking || app.asm.clashes.is_some() {
        let n = app.asm.clashes.as_ref().map(|c| c.len());
        fold_section(
            app,
            ui,
            "clashes",
            "Interference",
            n,
            "",
            None,
            24.0,
            |app, ui| {
                if crate::tree_ui::icon_button(ui, "clash", "Check again", !app.asm.checking).clicked() {
                    check_interference(app);
                }
            },
            clashes_ui,
        );
    }
}

/// Motions and animations, the PCB simulation's motion, the exploded view.
fn motion_page(app: &mut App, ui: &mut Ui) {
    let Some(ai) = asm_index(app) else { return };
    if motion_data(app, ai).is_some() {
        fold_section(
            app,
            ui,
            "pcb-motion",
            "Circuit motion",
            None,
            "",
            None,
            0.0,
            |_, _| {},
            |app, ui| {
                egui::Frame::new().inner_margin(Margin { left: 8, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    motion_ui(app, ui, ai)
                });
            },
        );
    }
    let (motions, movable) = app.ws.assemblies.get(ai).map(|a| (a.motions.len(), !crate::asm_anim::movable_mates(a).is_empty())).unwrap_or((0, false));
    fold_section(
        app,
        ui,
        "anim",
        "Motions",
        Some(motions),
        "",
        None,
        0.0,
        |_, _| {},
        |app, ui| {
            if motions == 0 && !movable {
                crate::tree_ui::hint(ui, 0, "Motions move slider, revolute and cylindrical mates. Add one of those mates first.");
                return;
            }
            egui::Frame::new().inner_margin(Margin { left: 8, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                crate::asm_anim_ui::section_ui(app, ui, ai)
            });
        },
    );
    let steps = app.ws.assemblies.get(ai).map(|a| a.explode_steps.len()).unwrap_or(0);
    let summary = if app.asm.explode > 0.0 { "shown" } else { "" };
    fold_section(
        app,
        ui,
        "explode",
        "Exploded view",
        Some(steps),
        summary,
        None,
        24.0,
        |app, ui| {
            let on = app.asm.explode > 0.0;
            if crate::tree_ui::toggle_icon(ui, "transform", on, if on { "Put the parts back" } else { "Show the exploded view" }).clicked() {
                let stepped = asm(app).map(|a| !a.explode_steps.is_empty()).unwrap_or(false);
                app.asm.explode = if on {
                    0.0
                } else if stepped {
                    1.0
                } else {
                    0.8
                };
                app.asm.scene_dirty = true;
            }
        },
        |app, ui| {
            egui::Frame::new().inner_margin(Margin { left: 8, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                if app.asm.explode > 0.0 {
                    let stepped = asm(app).map(|a| !a.explode_steps.is_empty()).unwrap_or(false);
                    let range = if stepped { 0.0..=1.0 } else { 0.05..=3.0 };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if stepped { "Steps" } else { "Distance" }).size(12.0).color(theme::muted()));
                        ui.spacing_mut().slider_width = (ui.available_width() - 12.0).max(40.0);
                        if ui.add(egui::Slider::new(&mut app.asm.explode, range).show_value(false)).changed() {
                            app.asm.scene_dirty = true;
                        }
                    });
                }
                explode_ui(app, ui)
            });
        },
    );
}

fn insert_panel(app: &mut App, ui: &mut Ui) {
    let mut add: Option<(usize, crate::doc::BodyId, String)> = None;
    for (si, s) in app.ws.studios.iter().enumerate() {
        ui.label(RichText::new(&s.name).color(theme::muted()).size(12.0));
        let bodies = app.studio_bodies(si);
        if bodies.is_empty() {
            ui.label(RichText::new("  (no parts yet)").color(theme::muted()).italics().size(12.0));
        }
        for b in bodies {
            // unnamed parts are called after their Part Studio when there are several studios
            let name = app.studio_doc(si).and_then(|d| d.parts.get(&crate::doc::body_key(b.id))).and_then(|p| p.name.clone()).unwrap_or_else(|| {
                if app.ws.studios.len() > 1 {
                    if bodies.len() == 1 { s.name.clone() } else { format!("{} {}", s.name, b.name) }
                } else {
                    b.name.clone()
                }
            });
            if ui
                .add(egui::Button::image_and_text(icons::image("extrude", 14.0).tint(theme::icon()), RichText::new(&name).size(12.5)))
                .on_hover_text("Insert an instance")
                .clicked()
            {
                add = Some((si, b.id, name));
            }
        }
    }
    // other assemblies, as rigid sub-assemblies
    let cur = asm_index(app);
    let subs: Vec<(usize, String)> = app
        .ws
        .assemblies
        .iter()
        .enumerate()
        .filter(|(k, a)| cur.map(|c| !assembly::contains(&app.ws.assemblies, *k, c)).unwrap_or(true) && !a.instances.is_empty())
        .map(|(k, a)| (k, a.name.clone()))
        .collect();
    let mut add_sub = None;
    if !subs.is_empty() {
        ui.label(RichText::new("Assemblies").color(theme::muted()).size(12.0));
        for (k, name) in subs {
            if ui
                .add(egui::Button::image_and_text(icons::image("assembly", 14.0).tint(theme::icon()), RichText::new(&name).size(12.5)))
                .on_hover_text("Insert as a sub-assembly")
                .clicked()
            {
                add_sub = Some((k, name));
            }
        }
    }
    if let Some((studio, body, name)) = add {
        insert(app, studio, body, None, name);
    }
    if let Some((k, name)) = add_sub {
        insert(app, 0, (0, 0), Some(k), name);
    }
}

pub fn insert(app: &mut App, studio: usize, body: crate::doc::BodyId, sub: Option<usize>, name: String) {
    checkpoint(app);
    // place new instances beside what is already there
    let mut max_x = f64::NEG_INFINITY;
    if let Some(a) = asm(app) {
        for x in &a.instances {
            if let Some((_, hi)) = world_bbox(app, x) {
                max_x = max_x.max(hi.x);
            }
        }
    }
    let probe = Instance { id: 0, name: String::new(), studio, body, pose: Pose::default(), fixed: false, hidden: false, sub };
    let min_x = world_bbox(app, &probe).map(|b| b.0.x).unwrap_or(0.0);
    let t = if max_x.is_finite() { [max_x + 10.0 - min_x, 0.0, 0.0] } else { [0.0; 3] };
    let Some(a) = asm_mut(app) else { return };
    let id = a.new_id();
    let n = a.instances.iter().filter(|x| x.sub == sub && (sub.is_some() || (x.studio == studio && x.body == body))).count() + 1;
    let fixed = a.instances.is_empty();
    a.instances.push(Instance { id, name: format!("{name} <{n}>"), studio, body, pose: Pose { t, ..Default::default() }, fixed, hidden: false, sub });
    app.asm.scene_dirty = true;
    if fixed {
        fit(app);
    }
}

/// One line of the Instances list.
enum InstRow {
    /// A group's header: id, name, member count, folded, all members hidden, any member in sight.
    Group(u64, String, usize, bool, bool, bool),
    /// An instance: id, name, fixed, hidden, out of sight, in a group (indented).
    Inst(u64, String, bool, bool, bool, Option<u64>),
}

fn instances(app: &mut App, ui: &mut Ui) {
    let Some(a) = asm(app) else { return };
    if a.instances.is_empty() {
        crate::tree_ui::hint(ui, 0, "Use Insert to add parts from Part Studios, or Library for screws, bearings and motors.");
        return;
    }
    let ai = asm_index(app).unwrap_or(0);
    let filter = app.asm.filter.clone();
    let hit = |x: &Instance| crate::tree_ui::matches(&filter, &[&x.name]);
    // each group shows where its first member is, with its members under it
    let mut rows: Vec<InstRow> = vec![];
    let mut done: Vec<u64> = vec![];
    for x in &a.instances {
        match a.group_of(x.id) {
            None if !hit(x) => {}
            None => rows.push(InstRow::Inst(x.id, x.name.clone(), x.fixed, x.hidden, !shown(app, x), None)),
            Some(g) if !done.contains(&g.id) => {
                done.push(g.id);
                let ms: Vec<&Instance> = a.instances.iter().filter(|m| g.members.contains(&m.id)).collect();
                if !crate::tree_ui::matches(&filter, &[&g.name]) && !ms.iter().any(|m| hit(m)) {
                    continue;
                }
                rows.push(InstRow::Group(g.id, g.name.clone(), ms.len(), g.folded, ms.iter().all(|m| m.hidden), ms.iter().any(|m| shown(app, m))));
                if !g.folded {
                    for m in ms {
                        rows.push(InstRow::Inst(m.id, m.name.clone(), m.fixed, m.hidden, !shown(app, m), Some(g.id)));
                    }
                }
            }
            Some(_) => {}
        }
    }
    let any_hidden = a.instances.iter().any(|x| x.hidden);
    let multi = app.asm.sel.len() > 1;
    let mut hide: Option<(Vec<u64>, bool)> = None;
    let mut others: Option<Vec<u64>> = None;
    let mut show_every = false;
    let mut iso: Option<Option<Vec<u64>>> = None;
    let mut fix: Option<(Vec<u64>, bool)> = None;
    let mut open: Option<u64> = None;
    let mut group_these: Option<Vec<u64>> = None;
    let mut ungroup_g: Option<u64> = None;
    let mut out_of_group: Option<Vec<u64>> = None;
    let mut fold: Option<u64> = None;
    let mut pick_group: Option<(u64, bool)> = None;
    let mut rename: Option<(u64, String)> = None;
    let mut group_menu = false;
    let mut unfold: Option<(usize, u64)> = None;
    let subs: std::collections::HashMap<u64, usize> = a.instances.iter().filter_map(|x| x.sub.map(|k| (x.id, k))).collect();
    let fixed_ids: Vec<u64> = a.instances.iter().filter(|x| x.fixed).map(|x| x.id).collect();
    for row in rows {
        let (id, name, fixed, hidden, out_of_sight, in_group) = match row {
            InstRow::Group(gid, name, n, folded, all_hidden, any_shown) => {
                let members = asm(app).and_then(|a| a.groups.iter().find(|g| g.id == gid)).map(|g| g.members.clone()).unwrap_or_default();
                let picked = !members.is_empty() && members.iter().all(|m| app.asm.sel.contains(m));
                let all_fixed = members.iter().all(|i| fixed_ids.contains(i));
                let count = n.to_string();
                let out = crate::tree_ui::Row::new("group", &name).fold(!folded).meta(&count).selected(picked).dim(!any_shown).slot(40.0, all_hidden || all_fixed).show(ui);
                let over = ui.rect_contains_pointer(out.resp.rect);
                let r = out.resp.on_hover_text("A group moves as one rigid body. Click selects its instances; the arrow folds it");
                let mut slot_hit = false;
                if let Some(slot) = out.slot {
                    crate::tree_ui::in_slot(ui, slot, |ui| {
                        if all_hidden || over {
                            if crate::tree_ui::toggle_icon(ui, if all_hidden { "eyeOff" } else { "eye" }, all_hidden, if all_hidden { "Show group" } else { "Hide group" })
                                .clicked()
                            {
                                hide = Some((members.clone(), !all_hidden));
                                slot_hit = true;
                            }
                        } else {
                            ui.add_space(18.0);
                        }
                        if all_fixed || over {
                            if crate::tree_ui::toggle_icon(ui, "pin", all_fixed, if all_fixed { "Unfix group" } else { "Fix group" }).clicked() {
                                fix = Some((members.clone(), !all_fixed));
                                slot_hit = true;
                            }
                        }
                    });
                }
                if !slot_hit && out.fold_clicked {
                    fold = Some(gid);
                } else if !slot_hit && r.clicked() {
                    pick_group = Some((gid, ui.input(|i| i.modifiers.shift || i.modifiers.command)));
                }
                if r.double_clicked() {
                    fold = Some(gid);
                }
                r.context_menu(|ui| {
                    group_menu = true;
                    let mut nm = name.clone();
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        if ui.text_edit_singleline(&mut nm).changed() {
                            rename = Some((gid, nm.clone()));
                        }
                    });
                    ui.separator();
                    if ui.button("Select instances").clicked() {
                        pick_group = Some((gid, false));
                        ui.close();
                    }
                    if ui.button(if folded { "Unfold" } else { "Fold" }).clicked() {
                        fold = Some(gid);
                        ui.close();
                    }
                    if ui.button("Ungroup").on_hover_text("The instances move on their own again (Ctrl+Shift+G)").clicked() {
                        ungroup_g = Some(gid);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(if all_hidden { "Show group" } else { "Hide group" }).clicked() {
                        hide = Some((members.clone(), !all_hidden));
                        ui.close();
                    }
                    if ui.button("Isolate group").on_hover_text("Show only this group, until Esc, I or Exit isolate").clicked() {
                        iso = Some(Some(members.clone()));
                        ui.close();
                    }
                    if app.isolation.is_some() && ui.button("Exit isolate").clicked() {
                        iso = Some(None);
                        ui.close();
                    }
                    if ui.button(if all_fixed { "Unfix group" } else { "Fix group" }).on_hover_text("A group with a fixed instance stays where it is").clicked() {
                        fix = Some((members.clone(), !all_fixed));
                        ui.close();
                    }
                });
                continue;
            }
            InstRow::Inst(id, name, fixed, hidden, out_of_sight, in_group) => (id, name, fixed, hidden, out_of_sight, in_group),
        };
        let picked = app.asm.sel.contains(&id);
        let (base, sfx) = split_suffix(&name);
        let sub = subs.get(&id).copied();
        let unfolded = sub.is_some() && app.asm.open_subs.contains(&(ai, id));
        let depth = if in_group.is_some() { 1 } else { 0 };
        let mut row =
            crate::tree_ui::Row::new(if sub.is_some() { "assembly" } else { "part" }, base).suffix(sfx).depth(depth).selected(picked).dim(out_of_sight).slot(40.0, fixed || hidden);
        if sub.is_some() {
            row = row.fold(unfolded);
        }
        let out = row.show(ui);
        let over = ui.rect_contains_pointer(out.resp.rect);
        let r = out.resp;
        // the selected instances when this row is one of them, else just this one
        let these = if picked { app.asm.sel.clone() } else { vec![id] };
        let mut slot_hit = false;
        if let Some(slot) = out.slot {
            crate::tree_ui::in_slot(ui, slot, |ui| {
                if hidden || over {
                    if crate::tree_ui::toggle_icon(ui, if hidden { "eyeOff" } else { "eye" }, hidden, if hidden { "Show (H)" } else { "Hide (H)" }).clicked() {
                        hide = Some((these.clone(), !hidden));
                        slot_hit = true;
                    }
                } else {
                    ui.add_space(18.0);
                }
                if fixed || over {
                    let tip = if fixed { "Fixed: stays where it is when mates are solved. Click to free it" } else { "Fix: keep it where it is when mates are solved" };
                    if crate::tree_ui::toggle_icon(ui, "pin", fixed, tip).clicked() {
                        fix = Some((these.clone(), !fixed));
                        slot_hit = true;
                    }
                }
            });
        }
        if slot_hit {
        } else if out.fold_clicked {
            unfold = Some((ai, id));
        } else if r.clicked() {
            if !ui.input(|i| i.modifiers.shift || i.modifiers.command) {
                app.asm.sel.clear();
            }
            app.asm.sel.push(id);
            app.asm.sel_mate = None;
            app.asm.scene_dirty = true;
        }
        if r.double_clicked() {
            open = Some(id);
        }
        r.context_menu(|ui| {
            let sub = asm(app).and_then(|a| a.instance(id)).is_some_and(|x| x.sub.is_some());
            if ui.button(if sub { "Open sub-assembly" } else { "Open part" }).on_hover_text(if sub { "Go to the sub-assembly's tab (double-click)" } else { "Go to its Part Studio with the part selected (double-click)" }).clicked() {
                open = Some(id);
                ui.close();
            }
            ui.separator();
            let n = these.len();
            let what = if n > 1 { format!(" {n} instances") } else { String::new() };
            if ui.button(format!("{}{what}", if hidden { "Show" } else { "Hide" })).on_hover_text("H").clicked() {
                hide = Some((these.clone(), !hidden));
                ui.close();
            }
            if ui.button("Hide others").on_hover_text("Hide every instance but this").clicked() {
                others = Some(these.clone());
                ui.close();
            }
            if any_hidden && ui.button("Show all").on_hover_text("Shift+H").clicked() {
                show_every = true;
                ui.close();
            }
            ui.separator();
            let label = if n > 1 { format!("Isolate {n} instances") } else { "Isolate".to_string() };
            if ui.button(label).on_hover_text("Show only this, until Esc, I or Exit isolate").clicked() {
                iso = Some(Some(these.clone()));
                ui.close();
            }
            if app.isolation.is_some() && ui.button("Exit isolate").clicked() {
                iso = Some(None);
                ui.close();
            }
            ui.separator();
            let all_fixed = these.iter().all(|i| fixed_ids.contains(i));
            if ui.button(format!("{}{what}", if all_fixed { "Unfix" } else { "Fix" })).on_hover_text("Fixed instances stay where they are when mates are solved").clicked() {
                fix = Some((these.clone(), !all_fixed));
                ui.close();
            }
            ui.separator();
            if n > 1 && !same_group(app, &these) && ui.button(format!("Group {n} instances")).on_hover_text("They move as one rigid body (Ctrl+G)").clicked() {
                group_these = Some(these.clone());
                ui.close();
            }
            if in_group.is_some() {
                if ui.button(if n > 1 && multi { format!("Remove{what} from group") } else { "Remove from group".into() }).on_hover_text("This instance moves on its own again").clicked() {
                    out_of_group = Some(these.clone());
                    ui.close();
                }
                if ui.button("Ungroup").on_hover_text("Dissolve the whole group (Ctrl+Shift+G)").clicked() {
                    ungroup_g = in_group;
                    ui.close();
                }
            }
        });
        if let (true, Some(k)) = (unfolded, sub) {
            if let Some(o) = sub_rows(app, ui, k, depth + 1, id) {
                match o {
                    SubAct::Unfold(key) => unfold = Some(key),
                    SubAct::Pick => {
                        app.asm.sel = vec![id];
                        app.asm.sel_mate = None;
                        app.asm.scene_dirty = true;
                    }
                    SubAct::Open => open = Some(id),
                }
            }
        }
    }
    if let Some(key) = unfold {
        if !app.asm.open_subs.remove(&key) {
            app.asm.open_subs.insert(key);
        }
    }
    if let Some((gid, nm)) = rename {
        // one undo step per rename, not per letter
        if app.asm.renaming != Some(gid) {
            checkpoint(app);
            app.asm.renaming = Some(gid);
        }
        if let Some(g) = asm_mut(app).and_then(|a| a.groups.iter_mut().find(|g| g.id == gid)) {
            g.name = nm;
        }
    } else if !group_menu {
        app.asm.renaming = None;
    }
    if let Some(gid) = fold {
        // folding is a view choice: saved with the assembly, not an undo step
        if let Some(g) = asm_mut(app).and_then(|a| a.groups.iter_mut().find(|g| g.id == gid)) {
            g.folded = !g.folded;
        }
    }
    if let Some((gid, add)) = pick_group {
        select_group(app, gid, add);
    }
    if let Some(ids) = group_these {
        group_ids(app, &ids);
    }
    if let Some(g) = ungroup_g {
        ungroup(app, &[g]);
    }
    if let Some(ids) = out_of_group {
        remove_from_group(app, &ids);
    }
    if let Some((ids, on)) = fix {
        set_fixed(app, &ids, on);
    }
    match iso {
        Some(Some(ids)) => isolate(app, ids),
        Some(None) => app.end_isolation(),
        None => {}
    }
    if let Some((ids, h)) = hide {
        set_hidden(app, &ids, h);
    }
    if let Some(keep) = others {
        hide_others(app, &keep);
    }
    if show_every {
        show_all(app);
    }
    if let Some(id) = open {
        open_part(app, id, None);
    }
}

/// What a click in a sub-assembly's unfolded rows asks for.
enum SubAct {
    Unfold((usize, u64)),
    /// Select the top-level instance they belong to.
    Pick,
    /// Open the sub-assembly (double-click).
    Open,
}

/// The instances inside sub-assembly `k`, under its row: shown, not edited here (they belong to its own tab).
fn sub_rows(app: &App, ui: &mut Ui, k: usize, depth: u8, top: u64) -> Option<SubAct> {
    let a = app.ws.assemblies.get(k)?;
    let mut act = None;
    for x in &a.instances {
        let (base, sfx) = split_suffix(&x.name);
        let open = x.sub.is_some() && app.asm.open_subs.contains(&(k, x.id));
        let mut row = crate::tree_ui::Row::new(if x.sub.is_some() { "assembly" } else { "part" }, base).suffix(sfx).depth(depth).dim(x.hidden);
        if x.sub.is_some() {
            row = row.fold(open);
        }
        let out = row.show(ui);
        if out.fold_clicked {
            act = Some(SubAct::Unfold((k, x.id)));
        } else if out.resp.double_clicked() {
            act = Some(SubAct::Open);
        } else if out.resp.clicked() {
            act = Some(SubAct::Pick);
        }
        let _ = top;
        if let (true, Some(kk)) = (open, x.sub) {
            if depth < 6 {
                if let Some(o) = sub_rows(app, ui, kk, depth + 1, top) {
                    act = Some(o);
                }
            }
        }
    }
    act
}

/// "Bracket <2>" → ("Bracket", "<2>"): the instance number shown muted.
fn split_suffix(name: &str) -> (&str, &str) {
    match name.rfind(" <") {
        Some(i) if name.ends_with('>') => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    }
}

fn mates(app: &mut App, ui: &mut Ui) {
    let Some(a) = asm(app) else { return };
    if a.mates.is_empty() {
        crate::tree_ui::hint(ui, 0, "Pick a mate type in the toolbar (or +), then a face or edge on each of two parts.");
        return;
    }
    let filter = app.asm.filter.clone();
    let inst_name = |c: &Option<Connector>| c.as_ref().and_then(|c| a.instance(c.inst)).map(|x| split_suffix(&x.name).0.to_string());
    // (id, name, kind, suppressed, picking, joins)
    let rows: Vec<(u64, String, MateKind, bool, bool, String)> = a
        .mates
        .iter()
        .filter(|m| crate::tree_ui::matches(&filter, &[&m.name, m.kind.label()]))
        .map(|m| {
            let joins = match (inst_name(&m.a), inst_name(&m.b)) {
                (Some(x), Some(y)) => format!("{x} ↔ {y}"),
                _ => "picking…".to_string(),
            };
            (m.id, m.name.clone(), m.kind, m.suppressed, m.a.is_none() || m.b.is_none(), joins)
        })
        .collect();
    let mut action = None;
    for (id, name, kind, suppressed, picking, joins) in rows {
        let failed = app.asm.failed.contains(&id);
        let lost = app.asm.lost.contains(&id);
        let picked = match &app.asm.dialog {
            Some(d) => d.mate == id,
            None => app.asm.sel_mate == Some(id),
        };
        use crate::tree_ui::Status;
        let status = if suppressed {
            Status::Off
        } else if picking {
            Status::Busy
        } else if failed {
            Status::Error
        } else if lost {
            Status::Warn
        } else {
            Status::Ok
        };
        let out = crate::tree_ui::Row::new(kind.icon(), &name)
            .meta(&joins)
            .meta_share(0.36)
            .status(Some(status))
            .selected(picked)
            .struck(suppressed)
            .error(failed && !suppressed)
            .show(ui);
        let tip = if failed {
            format!("{} mate, can't be satisfied: {joins}", kind.label())
        } else if lost {
            format!("{} mate: the face or edge it was placed on is gone", kind.label())
        } else {
            format!("{} mate: {joins}", kind.label())
        };
        let r = out.resp.on_hover_text(tip);
        if r.clicked() {
            app.asm.sel_mate = Some(id);
            app.asm.sel.clear();
            app.asm.scene_dirty = true;
        }
        if r.double_clicked() {
            action = Some(("edit", id));
        }
        r.context_menu(|ui| {
            if ui.button("Edit").clicked() {
                action = Some(("edit", id));
                ui.close();
            }
            if matches!(kind, MateKind::Slider | MateKind::Revolute | MateKind::Cylindrical) && ui.button("Animate").on_hover_text("Make a motion slider for this mate").clicked() {
                action = Some(("animate", id));
                ui.close();
            }
            if ui.button(if suppressed { "Unsuppress" } else { "Suppress" }).clicked() {
                action = Some(("suppress", id));
                ui.close();
            }
            if ui.button(RichText::new("Delete").color(theme::error_soft())).clicked() {
                action = Some(("delete", id));
                ui.close();
            }
        });
    }
    match action {
        Some(("edit", id)) => {
            if let Some(i) = asm_index(app) {
                let before = app.ws.assemblies[i].clone();
                checkpoint(app);
                app.asm.dialog = Some(MateDialog { mate: id, asm: i, before, active: 0 });
            }
        }
        Some(("animate", id)) => {
            if let Some(i) = asm_index(app) {
                crate::asm_anim_ui::new_motion_for(app, i, id);
            }
        }
        Some(("suppress", id)) => {
            checkpoint(app);
            if let Some(a) = asm_mut(app) {
                if let Some(m) = a.mates.iter_mut().find(|m| m.id == id) {
                    m.suppressed = !m.suppressed;
                }
            }
            solve_suspect(app, &[], &[id]);
        }
        Some(("delete", id)) => {
            checkpoint(app);
            if let Some(a) = asm_mut(app) {
                a.mates.retain(|m| m.id != id);
            }
            solve(app, &[]);
            app.asm.scene_dirty = true;
        }
        _ => {}
    }
}

/// A bill of materials line.
pub struct BomRow {
    pub item: usize,
    pub name: String,
    pub qty: usize,
    pub material: String,
    /// Mass each, g.
    pub mass: Option<f64>,
    /// Raw stock each, like "Flat bar 10 × 40 × 85 mm" ("" for parts not cut from stock).
    pub stock: String,
}

pub fn bom(app: &dyn crate::drawing_ui::DocCtx, a: &Assembly) -> Vec<BomRow> {
    let mut rows: Vec<((usize, crate::doc::BodyId), BomRow)> = vec![];
    // hidden parts are only out of sight: they are still in the assembly, at every level
    for leaf in a.instances.iter().flat_map(|x| assembly::leaves_with(&app.ws().assemblies, x, true).into_iter().map(move |l| (x, l))) {
        let (x, l) = leaf;
        let key = (l.studio, l.body);
        if let Some(r) = rows.iter_mut().find(|r| r.0 == key) {
            r.1.qty += 1;
            continue;
        }
        let doc = app.studio_doc(l.studio);
        let props = doc.and_then(|d| d.parts.get(&crate::doc::body_key(l.body))).cloned().unwrap_or_default();
        let mesh = app.bodies(l.studio).iter().find(|b| b.id == l.body);
        // parts from different Part Studios all start out as "Part 1": say which studio
        let studio_name = app.ws().studios.get(l.studio).map(|s| s.name.clone()).filter(|_| app.ws().studios.len() > 1);
        let name = props.name.clone().or_else(|| mesh.map(|m| match &studio_name {
            Some(s) => format!("{s} / {}", m.name),
            None => m.name.clone(),
        })).unwrap_or_else(|| x.name.clone());
        let density = props.material.as_ref().and_then(|m| crate::doc::MATERIALS.iter().find(|q| q.0 == m)).map(|q| q.1);
        let mass = match (density, mesh) {
            (Some(d), Some(m)) => Some(m.volume / 1000.0 * d),
            _ => None,
        };
        // bought parts (screws, bearings) are not cut from stock
        let bought = app.ws().studios.get(l.studio).is_some_and(|s| s.name == crate::stdparts::STUDIO);
        let stock = if bought { String::new() } else { crate::stock_parts::bom_text(mesh, &props, doc.map(|d| d.units).unwrap_or_default()) };
        rows.push((key, BomRow { item: 0, name, qty: 1, material: props.material.unwrap_or_default(), mass, stock }));
    }
    rows.into_iter().enumerate().map(|(i, r)| BomRow { item: i + 1, ..r.1 }).collect()
}

const DIRS: [(&str, [f64; 3]); 6] = [("+X", [1.0, 0.0, 0.0]), ("−X", [-1.0, 0.0, 0.0]), ("+Y", [0.0, 1.0, 0.0]), ("−Y", [0.0, -1.0, 0.0]), ("+Z", [0.0, 0.0, 1.0]), ("−Z", [0.0, 0.0, -1.0])];

fn explode_ui(app: &mut App, ui: &mut Ui) {
    let Some(a) = asm(app) else { return };
    let steps = a.explode_steps.clone();
    let names = |ids: &[u64]| ids.iter().filter_map(|i| a.instance(*i).map(|x| x.name.clone())).collect::<Vec<_>>().join(", ");
    let labels: Vec<String> = steps.iter().map(|s| names(&s.insts)).collect();
    if steps.is_empty() {
        ui.label(RichText::new("Spreading parts out from the centre. Select parts and add steps to explode them in order.").color(theme::muted()).size(12.0));
    }
    let mut edited = steps.clone();
    let mut delete = None;
    for (i, st) in edited.iter_mut().enumerate() {
        ui.label(RichText::new(format!("Step {} · {}", i + 1, labels[i])).size(12.5));
        ui.horizontal(|ui| {
            let cur = DIRS.iter().find(|d| d.1 == st.dir).map(|d| d.0).unwrap_or("custom");
            egui::ComboBox::from_id_salt(("xdir", i)).width(54.0).selected_text(cur).show_ui(ui, |ui| {
                for (n, d) in DIRS {
                    if ui.selectable_label(st.dir == d, n).clicked() {
                        st.dir = d;
                    }
                }
            });
            ui.add(egui::DragValue::new(&mut st.distance).speed(1.0).suffix(" mm"));
            if ui.add(egui::Button::image(icons::image("close", 12.0).tint(theme::muted())).frame(false)).on_hover_text("Delete step").clicked() {
                delete = Some(i);
            }
        });
    }
    let sel = app.asm.sel.clone();
    let add = ui.add_enabled(!sel.is_empty(), egui::Button::new("Add step from selection")).on_disabled_hover_text("Select parts to move in this step").clicked();
    if edited != steps || delete.is_some() || add {
        checkpoint(app);
        let n = edited.len();
        if let Some(a) = asm_mut(app) {
            a.explode_steps = edited;
            if let Some(i) = delete {
                a.explode_steps.remove(i);
            }
            if add {
                a.explode_steps.push(assembly::ExplodeStep { insts: sel, dir: [0.0, 0.0, 1.0], distance: 50.0 });
            }
        }
        if add || (n == 0) {
            app.asm.explode = 1.0;
        }
        app.asm.scene_dirty = true;
    }
}

/// A measure pick's pose (part to world) and the part's mesh.
fn hit_part<'a>(app: &'a App, h: &Hit) -> Option<(Pose, &'a crate::kernel::BodyMesh, String)> {
    let a = asm(app)?;
    let x = a.instance(h.inst)?;
    let part = parts_of(app, x).into_iter().nth(h.leaf)??;
    Some((display_pose(app, a, x).compose(&part.local), part.mesh, x.name.clone()))
}

/// Make the measure numbers again when the picks or the parts' poses changed.
fn update_measure(app: &mut App) {
    let Some(m) = &app.asm.measure else { return };
    let key: Vec<(Hit, Pose)> = m.picks.iter().filter_map(|h| hit_part(app, h).map(|(p, _, _)| (*h, p))).collect();
    if m.cache.as_ref().map(|c| c.key == key).unwrap_or(false) {
        return;
    }
    let (mut items, mut of_pick) = (vec![], vec![]);
    for h in &m.picks {
        of_pick.push(None);
        let Some((pose, mesh, name)) = hit_part(app, h) else { continue };
        let xf = |p: DVec3| pose.apply(p);
        let geo = match (h.edge, h.face) {
            (Some(e), _) => crate::measure::edge_geo(mesh, e, &xf),
            (None, Some(f)) => crate::measure::face_geo(mesh, f, &xf),
            _ => None,
        };
        if let Some(geo) = geo {
            *of_pick.last_mut().unwrap() = Some(items.len());
            items.push(crate::measure::Item { name, geo, at: pose.apply(h.local.into()) });
        }
    }
    let report = crate::measure::report(&items, crate::measure::Fmt(crate::expr::Units::Mm));
    if let Some(m) = &mut app.asm.measure {
        m.cache = Some(crate::measure::Cache { key, items, of_pick, report });
    }
    app.asm.scene_dirty = true;
}

fn measure_window(app: &mut App, ui: &Ui, rect: egui::Rect) {
    let Some(m) = &app.asm.measure else { return };
    let empty = crate::measure::Report::default();
    let (n, report) = match &m.cache {
        Some(c) => (c.items.len(), &c.report),
        None => (0, &empty),
    };
    let hint = "Click faces and edges to measure them. Click a pick again to drop it, or empty space to start over.";
    match crate::measure::window(ui.ctx(), "asm-measure-window", rect, report, n, hint) {
        crate::measure::Action::None => {}
        crate::measure::Action::Clear => {
            if let Some(m) = &mut app.asm.measure {
                m.picks.clear();
            }
        }
        crate::measure::Action::Close => app.asm.measure = None,
        crate::measure::Action::Remove(i) => {
            if let Some(m) = &mut app.asm.measure {
                if let Some(p) = m.cache.as_ref().and_then(|c| c.of_pick.iter().position(|x| *x == Some(i))) {
                    m.picks.remove(p);
                }
            }
        }
    }
    app.asm.scene_dirty = true;
}

fn bom_ui(app: &mut App, ui: &mut Ui) {
    let Some(a) = asm(app) else { return };
    let rows = bom(app, a);
    let total: f64 = rows.iter().filter_map(|r| r.mass.map(|m| m * r.qty as f64)).sum();
    let summary = if total > 0.0 { format!("{} g", crate::expr::trim(total, 1)) } else { String::new() };
    let (_, slot) = crate::tree_ui::header(ui, "Bill of materials", Some(rows.len()), &summary, None, None, 24.0);
    let mut export = false;
    if let Some(slot) = slot {
        crate::tree_ui::in_slot(ui, slot, |ui| {
            if crate::tree_ui::icon_button(ui, "export", "Export CSV…", !rows.is_empty()).clicked() {
                export = true;
            }
        });
    }
    ui.add_space(4.0);
    if rows.is_empty() {
        crate::tree_ui::hint(ui, 0, "Insert parts to list them here.");
        return;
    }
    let any_stock = rows.iter().any(|r| !r.stock.is_empty());
    let any_mass = rows.iter().any(|r| r.mass.is_some());
    egui::ScrollArea::horizontal().id_salt("bom-x").show(ui, |ui| {
        egui::Grid::new("bom").striped(true).spacing([10.0, 6.0]).show(ui, |ui| {
            let mut heads = vec!["#", "Part", "Qty", "Material"];
            if any_mass {
                heads.push("Mass");
            }
            if any_stock {
                heads.push("Stock");
            }
            for h in heads {
                ui.label(RichText::new(h).color(theme::muted()).size(11.5));
            }
            ui.end_row();
            for r in &rows {
                ui.label(RichText::new(r.item.to_string()).size(12.0).color(theme::muted()));
                ui.label(RichText::new(&r.name).size(12.0));
                ui.label(RichText::new(r.qty.to_string()).size(12.0));
                ui.label(RichText::new(if r.material.is_empty() { "—" } else { &r.material }).size(12.0));
                if any_mass {
                    ui.label(RichText::new(r.mass.map(|m| format!("{} g", crate::expr::trim(m, 1))).unwrap_or("—".into())).size(12.0));
                }
                if any_stock {
                    ui.label(RichText::new(if r.stock.is_empty() { "—" } else { &r.stock }).size(12.0));
                }
                ui.end_row();
            }
        });
    });
    if export {
        let mut csv = String::from("Item,Part,Quantity,Material,Mass each (g),Stock\n");
        for r in &rows {
            let q = |t: &str| t.replace('"', "'");
            csv.push_str(&format!("{},\"{}\",{},{},{},\"{}\"\n", r.item, q(&r.name), r.qty, r.material, r.mass.map(|v| format!("{v:.2}")).unwrap_or_default(), q(&r.stock)));
        }
        if let Some(p) = app.save_file_dialog("CSV", &["csv"], "bom.csv") {
            match std::fs::write(&p, csv) {
                Ok(()) => app.flash_info(format!("Exported {}", p.display()), Some(std::time::Duration::from_secs(3))),
                Err(e) => app.flash(format!("Could not export: {e}"), ToastKind::Error),
            }
        }
    }
}

// ---------------------------------------------------------------- viewport

fn pick(app: &App, s: Vec2) -> Option<Hit> {
    let a = asm(app)?;
    let cam = &app.camera;
    let parts = placed(app, a);
    // edges first: the nearest one on screen that no part hides
    let mut near: Vec<(f32, DVec3, Hit)> = vec![];
    for part in parts.iter().filter(|p| near_on_screen(cam, p, s, 6.0)) {
        let (m, pose) = (part.mesh, &part.pose);
        for (ei, e) in m.edges.iter().enumerate() {
            let world: Vec<DVec3> = e.pts.iter().map(|p| pose.apply(DVec3::from(p.map(|v| v as f64)))).collect();
            let pts: Vec<Vec2> = world.iter().map(|p| cam.project(p.as_vec3())).collect();
            for (k, w) in pts.windows(2).enumerate() {
                let d = w[1] - w[0];
                let t = if d.length_squared() < 1e-9 { 0.0 } else { ((s - w[0]).dot(d) / d.length_squared()).clamp(0.0, 1.0) };
                let dist = (w[0] + d * t - s).length();
                if dist < 6.0 {
                    // the view is orthographic, so the screen parameter carries over to the 3D point
                    let at = world[k] + (world[k + 1] - world[k]) * t as f64;
                    near.push((dist, at, Hit { inst: part.inst, leaf: part.leaf, face: None, edge: Some(ei), local: e.mid }));
                }
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, _, h)) = near.into_iter().find(|(_, p, _)| !occluded_by(cam, &parts, *p)) {
        return Some(h);
    }
    let (o, d) = cam.ray(s);
    let (o, d) = (o.as_dvec3(), d.as_dvec3());
    let mut best: Option<(f64, Hit)> = None;
    for part in &parts {
        let (m, pose) = (part.mesh, &part.pose);
        // ray into the part's coordinates
        let lo = pose.inverse_apply(o);
        let ld = pose.inverse_dir(d);
        // parts the ray misses, or only meets behind the nearest hit so far, are skipped whole
        match ray_box(lo, ld, m) {
            Some(t) if best.as_ref().map(|b| t <= b.0).unwrap_or(true) => {}
            _ => continue,
        }
        for (ti, t) in m.indices.chunks(3).enumerate() {
            let v = |i: u32| DVec3::new(m.positions[3 * i as usize] as f64, m.positions[3 * i as usize + 1] as f64, m.positions[3 * i as usize + 2] as f64);
            if let Some(tt) = ray_tri(lo, ld, v(t[0]), v(t[1]), v(t[2])) {
                if best.as_ref().map(|b| tt < b.0).unwrap_or(true) {
                    best = Some((tt, Hit { inst: part.inst, leaf: part.leaf, face: Some(m.tri_face[ti] as usize), edge: None, local: (lo + ld * tt).into() }));
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// Whether a shown part lies in front of world point `p` (an edge behind another part).
fn occluded_by(cam: &crate::camera::Camera, parts: &[Placed], p: DVec3) -> bool {
    let (o, d) = cam.ray(cam.project(p.as_vec3()));
    let (o, d) = (o.as_dvec3(), d.as_dvec3().normalize());
    let depth = (p - o).dot(d);
    // the faces that end at the edge meet the ray at its own depth: a few pixels of slack
    let slack = cam.wpp() as f64 * 3.0;
    for part in parts {
        let (m, pose) = (part.mesh, &part.pose);
        let (lo, ld) = (pose.inverse_apply(o), pose.inverse_dir(d));
        if !ray_box(lo, ld, m).is_some_and(|t| t < depth - slack) {
            continue;
        }
        for t in m.indices.chunks(3) {
            let v = |i: u32| DVec3::new(m.positions[3 * i as usize] as f64, m.positions[3 * i as usize + 1] as f64, m.positions[3 * i as usize + 2] as f64);
            if let Some(tt) = ray_tri(lo, ld, v(t[0]), v(t[1]), v(t[2])) {
                if tt < depth - slack {
                    return true;
                }
            }
        }
    }
    false
}

fn ray_tri(o: DVec3, d: DVec3, a: DVec3, b: DVec3, c: DVec3) -> Option<f64> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = o - a;
    let u = tv.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = tv.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

fn connector_for(app: &App, h: &Hit) -> Option<Connector> {
    let a = asm(app)?;
    let x = a.instance(h.inst)?;
    let part = parts_of(app, x).into_iter().nth(h.leaf)??;
    let c = assembly::infer_connector(h.inst, h.leaf, part.mesh, h.face, h.edge, h.local.into())?;
    // from the part's coordinates into the instance's
    let l = part.local;
    Some(Connector { origin: l.apply(c.origin.into()).into(), z: l.dir(c.z.into()).into(), x: l.dir(c.x.into()).into(), ..c })
}

/// World point and (for faces) normal of a hit, at its displayed pose.
fn hit_world(app: &App, h: &Hit) -> Option<(DVec3, Option<DVec3>)> {
    let a = asm(app)?;
    let x = a.instance(h.inst)?;
    let part = parts_of(app, x).into_iter().nth(h.leaf)??;
    let pose = display_pose(app, a, x).compose(&part.local);
    let n = h.face.and_then(|f| part.mesh.faces.get(f)).filter(|f| f.planar).map(|f| pose.dir(DVec3::from(f.normal)).normalize());
    Some((pose.apply(h.local.into()), n))
}

fn build_scene(app: &App) -> SceneData {
    let mut s = SceneData::default();
    let Some(a) = asm(app) else { return s };
    let dialog_conns: Vec<Connector> =
        app.asm.dialog.as_ref().and_then(|d| a.mates.iter().find(|m| m.id == d.mate)).map(|m| m.a.iter().chain(m.b.iter()).copied().collect()).unwrap_or_default();
    let mate_insts: Vec<u64> =
        app.asm.sel_mate.filter(|_| app.asm.dialog.is_none()).and_then(|id| a.mates.iter().find(|m| m.id == id)).map(|m| m.a.iter().chain(m.b.iter()).map(|c| c.inst).collect()).unwrap_or_default();
    let mut cache = app.asm.meshes.borrow_mut();
    let mut used = std::collections::HashMap::new();
    let finish = if app.realistic { 2.0 } else { 0.0 };
    let (edge_col, hover_col, picked_col) = (crate::viewport::rgba(vp::edge(), 1.0), crate::viewport::rgba(vp::hover(), 1.0), crate::viewport::rgba(vp::picked(), 1.0));
    for part in placed(app, a) {
        let m = part.mesh;
        let key = (part.studio, m.id);
        let sig = mesh_sig(m);
        // the GPU copy of the mesh, made once and shared by every instance of the part
        let obj = match cache.get(&key).filter(|c| c.0 == sig).or_else(|| used.get(&key).filter(|c: &&(MeshSig, Arc<ObjMesh>)| c.0 == sig)) {
            Some(c) => c.1.clone(),
            None => Arc::new(ObjMesh::from_body(m)),
        };
        used.insert(key, (sig, obj.clone()));
        let sel = app.asm.sel.contains(&part.inst) || mate_insts.contains(&part.inst);
        let hov = app.asm.hover.filter(|h| h.inst == part.inst && h.leaf == part.leaf);
        let (r, t) = (part.pose.m(), DVec3::from(part.pose.t));
        let model = glam::DMat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), t.extend(1.0)).as_mat4();
        s.objects.push(ObjDraw {
            mesh: obj,
            model,
            color: if sel { picked_col } else { crate::viewport::rgba(part.color, 1.0) },
            hover_face: hov.and_then(|h| h.face).map(|f| f as i32).unwrap_or(-1),
            hover_color: hover_col,
            finish,
            edge_color: edge_col,
            edge_width: vp::edge_w(),
        });
        // the hovered edge, thicker and on top
        if let Some(e) = hov.and_then(|h| h.edge).and_then(|ei| m.edges.get(ei)) {
            let pts: Vec<Vec3> = e.pts.iter().map(|p| part.pose.apply(DVec3::from(p.map(|v| v as f64))).as_vec3()).collect();
            s.polyline(&pts, 3.0, hover_col, true);
        }
    }
    *cache = used;
    drop(cache);
    // measured faces and edges, on top of their parts
    if let Some(m) = &app.asm.measure {
        for (k, h) in m.picks.iter().enumerate() {
            let Some((pose, mesh, _)) = hit_part(app, h) else { continue };
            let pc = m.cache.as_ref().and_then(|c| c.color(k)).unwrap_or(vp::picked());
            let col = crate::viewport::rgba(pc, 1.0);
            let xf = |p: DVec3| pose.apply(p);
            match (h.edge, h.face) {
                (Some(ei), _) => {
                    if let Some(e) = mesh.edges.get(ei) {
                        let pts: Vec<Vec3> = e.pts.iter().map(|p| xf(DVec3::from(p.map(|v| v as f64))).as_vec3()).collect();
                        s.polyline(&pts, 10.0, crate::viewport::rgba(pc, 0.28), true);
                        s.polyline(&pts, 3.8, col, true);
                    }
                }
                (None, Some(fi)) => {
                    if let Some(crate::measure::Geo::Plane { tris, .. } | crate::measure::Geo::Surface { tris, .. }) = crate::measure::face_geo(mesh, fi, &xf) {
                        for t in tris {
                            // lifted off the face so it doesn't fight with it
                            let lift = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero() * 0.02;
                            s.tri(true, t.map(|p| (p + lift).as_vec3()), crate::viewport::rgba(pc, 0.6));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // mate connectors being picked
    let size = (app.camera.wpp() * 28.0) as f64;
    for c in &dialog_conns {
        if let Some((o, z, xx)) = a.world(c) {
            let y = z.cross(xx);
            for (d, col) in [(xx, vp::axis_x()), (y, vp::axis_y()), (z, vp::axis_z())] {
                s.lines_top.push(crate::render::LineInst {
                    a: o.as_vec3().into(),
                    b: (o + d * size).as_vec3().into(),
                    width: 2.5,
                    bias: 0.0,
                    color: crate::viewport::rgba(col, 1.0),
                });
            }
            s.point(o.as_vec3(), 8.0, crate::viewport::rgba(vp::snap(), 1.0));
        }
    }
    s
}

pub fn viewport(app: &mut App, ui: &mut Ui) {
    let t0 = std::time::Instant::now();
    viewport_inner(app, ui);
    perf_note(t0);
}

/// With RCAD_PERF set, print each frame's assembly viewport time (picking, solving and making
/// the scene; not the GPU's drawing) and the time since the frame before, in milliseconds.
fn perf_note(t0: std::time::Instant) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    if !*ON.get_or_init(|| std::env::var_os("RCAD_PERF").is_some()) {
        return;
    }
    let now = std::time::Instant::now();
    let gap = LAST.lock().unwrap().replace(now).map(|l| (now - l).as_secs_f64() * 1e3).unwrap_or(0.0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    eprintln!("rcad-perf {ms} work {:.3} frame {gap:.1}", (now - t0).as_secs_f64() * 1e3);
}

fn viewport_inner(app: &mut App, ui: &mut Ui) {
    crate::stdparts_ui::window(app, &ui.ctx().clone());
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    if app.viewport_rect != rect {
        app.viewport_rect = rect;
        app.asm.scene_dirty = true;
    }
    app.camera.size = Vec2::new(rect.width().max(1.0), rect.height().max(1.0));
    crate::viewport::paint_background(ui.painter(), rect, app.realistic);
    let before = (app.camera.target, app.camera.back, app.camera.up, app.camera.half_height);
    let free = app.asm.hover.is_none() && app.asm.dialog.is_none() && app.asm.measure.is_none();
    crate::viewport::navigate(app, ui, &resp, free);
    let look = Some((app.realistic, theme::is_dark()));
    if app.asm.look != look {
        app.asm.look = look;
        app.asm.scene_dirty = true;
    }
    // the parts are drawn by the GPU from any view: only the mate connectors of an open mate
    // dialog are sized to the screen and need the scene made again when the view moves
    if app.asm.dialog.is_some() && before != (app.camera.target, app.camera.back, app.camera.up, app.camera.half_height) {
        app.asm.scene_dirty = true;
    }
    let local = |p: Pos2| Vec2::new(p.x - rect.min.x, p.y - rect.min.y);

    // the section handles come before picking, selecting and dragging parts: while one is under
    // the pointer or being dragged, the rest of the viewport sees a response that never hovers,
    // clicks or drags
    let bounds = section_bounds(app);
    let on_handles = app.asm.dialog.is_none() && app.asm.drag.is_none() && crate::section_gizmo::input(app, ui, &resp, rect, bounds);
    let resp = if on_handles {
        if app.asm.hover.take().is_some() {
            app.asm.scene_dirty = true;
        }
        ui.interact(egui::Rect::from_min_size(rect.min, egui::Vec2::ZERO), ui.id().with("asm-section-handles"), Sense::hover())
    } else {
        resp
    };

    follow_parts(app);
    if asm(app).map(|a| a.instances.is_empty()).unwrap_or(true) && !app.asm.insert_open {
        app.asm.insert_open = true;
    }

    // hover
    if app.nav.is_none() && app.asm.drag.is_none() {
        // picking runs again only when the pointer, the view or the scene changed
        let cam = (app.camera.target, app.camera.back, app.camera.up, app.camera.half_height, app.camera.size);
        let h = match resp.hover_pos().map(local) {
            None => None,
            Some(p) => match &app.asm.pick_cache {
                Some((q, c, v, h)) if *q == p && *c == cam && *v == app.scene.version => *h,
                _ => {
                    let h = pick(app, p);
                    app.asm.pick_cache = Some((p, cam, app.scene.version, h));
                    h
                }
            },
        };
        if h != app.asm.hover {
            app.asm.hover = h;
            app.asm.scene_dirty = true;
        }
    }

    // clicks: mate picks or selection
    if resp.clicked_by(egui::PointerButton::Primary) {
        let h = app.asm.hover;
        if let Some(m) = &mut app.asm.measure {
            // clicks add a face or edge (or take it back out); empty space starts over
            match h {
                Some(h) => {
                    let same = |x: &Hit| x.inst == h.inst && x.leaf == h.leaf && x.face == h.face && x.edge == h.edge;
                    if let Some(i) = m.picks.iter().position(same) {
                        m.picks.remove(i);
                    } else {
                        m.picks.push(h);
                    }
                }
                None => m.picks.clear(),
            }
            app.asm.scene_dirty = true;
        } else if let Some(d) = &app.asm.dialog {
            if let Some(h) = h {
                // both sides of a mate must be on different parts
                let other = asm(app).and_then(|a| a.mates.iter().find(|m| m.id == d.mate)).and_then(|m| if d.active == 0 { m.b } else { m.a });
                if other.map(|o| o.inst == h.inst).unwrap_or(false) {
                    app.flash("Pick the second side on a different part", ToastKind::Info);
                } else if let Some(c) = connector_for(app, &h) {
                    let (mid, active) = (d.mate, d.active);
                    let mut solve_now = false;
                    if let Some(a) = asm_mut(app) {
                        if let Some(m) = a.mates.iter_mut().find(|m| m.id == mid) {
                            if active == 0 {
                                m.a = Some(c);
                            } else {
                                m.b = Some(c);
                            }
                            solve_now = m.a.is_some() && m.b.is_some() && m.a.unwrap().inst != m.b.unwrap().inst;
                        }
                    }
                    if let Some(d) = &mut app.asm.dialog {
                        d.active = if active == 0 { 1 } else { 0 };
                    }
                    if solve_now {
                        // the instance with fewer mates (or inserted later) moves to meet the other
                        let hold = asm(app).map(|a| assembly::mate_anchor(a, mid)).unwrap_or_default();
                        let before: Vec<Pose> = asm(app).map(|a| a.instances.iter().map(|x| x.pose).collect()).unwrap_or_default();
                        if let Some(a) = asm_mut(app) {
                            assembly::place_new_mate(a, mid, &hold);
                        }
                        solve(app, &hold);
                        if app.asm.failed.contains(&mid) {
                            // it can't be met with the other mates: leave the parts where they were,
                            // not wherever the placing put them along the travel the others leave free
                            if let Some(a) = asm_mut(app) {
                                for (x, p) in a.instances.iter_mut().zip(&before) {
                                    x.pose = *p;
                                }
                            }
                            solve(app, &hold);
                        }
                    }
                    app.asm.scene_dirty = true;
                }
            }
        } else {
            let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
            if !add {
                app.asm.sel.clear();
            }
            app.asm.sel_mate = None;
            if let Some(h) = h {
                if let Some(i) = app.asm.sel.iter().position(|x| *x == h.inst) {
                    app.asm.sel.remove(i);
                } else {
                    app.asm.sel.push(h.inst);
                }
            }
            app.asm.scene_dirty = true;
        }
    }

    if resp.secondary_clicked() && app.asm.dialog.is_none() && app.asm.measure.is_none() {
        if let Some(p) = resp.interact_pointer_pos().or(resp.hover_pos()) {
            app.asm.ctx = Some((p, app.asm.hover.map(|h| (h.inst, h.leaf))));
        }
    }

    // dragging instances (left drag; Shift rotates)
    if app.asm.dialog.is_none() {
        if resp.drag_started_by(egui::PointerButton::Primary) {
            if let Some(h) = app.asm.hover {
                // a group with a fixed member stays put as a whole
                let fixed = asm(app).map(|a| a.instance(h.inst).is_none() || a.held_fixed(h.inst)).unwrap_or(true);
                if !fixed {
                    checkpoint(app);
                    let start = asm(app).and_then(|a| a.instance(h.inst)).map(|x| x.pose).unwrap_or_default();
                    let rotate = ui.input(|i| i.modifiers.shift);
                    // slide in the plane of the grabbed face, else in the world plane facing the camera most
                    let (p, n) = hit_world(app, &h).unwrap_or((DVec3::ZERO, None));
                    let back = app.camera.back.as_dvec3().normalize();
                    let world = [DVec3::Z, DVec3::Y, DVec3::X].into_iter().max_by(|a, b| a.dot(back).abs().partial_cmp(&b.dot(back).abs()).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(DVec3::Z);
                    let n = n.filter(|n| n.dot(back).abs() > 0.2).unwrap_or(world);
                    app.asm.drag = Some(Drag { inst: h.inst, start, rotate, moved: Vec2::ZERO, plane: (p, n), grab: start.inverse_apply(p) });
                }
            }
        }
        if let Some(mut d) = app.asm.drag.take() {
            let down = ui.input(|i| i.pointer.primary_down());
            let delta = ui.input(|i| i.pointer.delta());
            d.moved += Vec2::new(delta.x, delta.y);
            let cam = app.camera.clone();
            let c_local = asm(app).and_then(|a| a.instance(d.inst)).map(|x| centroid_local(app, x)).unwrap_or(DVec3::ZERO);
            // each frame moves the part on from where the mates last left it (not from where the
            // drag started), so a part on a revolute swings round after the pointer step by step
            // and one at a limit stays there however far the drag goes
            let cur = asm(app).and_then(|a| a.instance(d.inst)).map(|x| x.pose).unwrap_or(d.start);
            let mut target = None;
            let pose = if d.rotate {
                let c = cur.apply(c_local);
                let w = (cam.up.as_dvec3() * delta.x as f64 + cam.right().as_dvec3() * delta.y as f64) * 0.01;
                cur.perturbed(w, DVec3::ZERO, c)
            } else {
                // the grabbed point follows the pointer across its plane
                let (p0, n) = d.plane;
                let hit = |s: Vec2| {
                    let (o, dir) = cam.ray(s);
                    let (o, dir) = (o.as_dvec3(), dir.as_dvec3());
                    let den = dir.dot(n);
                    (den.abs() > 1e-9).then(|| o + dir * ((p0 - o).dot(n) / den))
                };
                let now = ui.input(|i| i.pointer.latest_pos()).map(local);
                let t = match now.and_then(hit).filter(|t| (*t - p0).length() < 1e6) {
                    Some(t) => t,
                    None => {
                        let wpp = cam.wpp() as f64;
                        d.start.apply(d.grab) + cam.right().as_dvec3() * (d.moved.x as f64 * wpp) - cam.up.as_dvec3() * (d.moved.y as f64 * wpp)
                    }
                };
                target = Some(t);
                cur.perturbed(DVec3::ZERO, t - cur.apply(d.grab), DVec3::ZERO)
            };
            let id = d.inst;
            if let Some(a) = asm_mut(app) {
                // the rest of its group comes along
                a.move_rigid(id, pose);
            }
            if d.rotate {
                solve(app, &[id]);
            } else {
                solve_drag(app, id, d.grab);
            }
            if let (Some(t), Some(now)) = (target, asm(app).and_then(|a| a.instance(id)).map(|x| x.pose)) {
                // still closing in on the pointer: keep going without waiting for the mouse
                let (before, after) = ((t - cur.apply(d.grab)).length(), (t - now.apply(d.grab)).length());
                if down && after > 0.05 && before - after > 1e-3 {
                    ui.ctx().request_repaint();
                }
            }
            if down {
                app.asm.drag = Some(d);
            }
        }
    }

    if app.asm.scene_dirty {
        app.asm.scene_dirty = false;
        let mut s = build_scene(app);
        s.version = app.scene.version.wrapping_add(1);
        app.scene = Arc::new(s);
    }
    let ppp = ui.ctx().pixels_per_point();
    let cb = ViewportCallback {
        scene: app.scene.clone(),
        view_proj: app.camera.view_proj(),
        eye_dir: app.camera.back,
        clip: app.section.map(|s| s.clip()).unwrap_or([0.0; 4]),
        size_px: [rect.width() * ppp, rect.height() * ppp],
        pixels_per_point: ppp,
        realistic: app.realistic,
    };
    ui.painter().add(eframe::egui_wgpu::Callback::new_paint_callback(rect, cb));
    let painter = ui.painter_at(rect);
    if app.asm.dialog.is_none() && !crate::notes::capturing(app) {
        crate::section_gizmo::paint(app, ui, &painter, rect, bounds);
    }
    crate::viewport::view_cube(app, ui, rect);
    if let Some(n) = isolated(app).map(|k| k.len()) {
        if crate::viewport::isolation_banner(ui, rect, &format!("Isolated: {n} instance{}", if n == 1 { "" } else { "s" })) {
            app.end_isolation();
        }
    }
    if let (Some(h), Some(p), None) = (app.asm.hover, resp.hover_pos(), app.asm.ctx) {
        if let Some(x) = asm(app).and_then(|a| a.instance(h.inst)) {
            let what = if h.edge.is_some() { "edge" } else { "face" };
            crate::viewport::label_box(&painter, p + egui::vec2(14.0, 18.0), &format!("{} · {what}", x.name), theme::text());
        }
    }
    if app.asm.measure.is_some() {
        update_measure(app);
        if app.asm.scene_dirty {
            ui.ctx().request_repaint();
        }
        let to_screen = |p: DVec3| {
            let v = app.camera.project(p.as_vec3());
            rect.min + egui::vec2(v.x, v.y)
        };
        if let Some(c) = app.asm.measure.as_ref().and_then(|m| m.cache.as_ref()) {
            crate::measure::paint_overlay(&painter, &c.report, &c.items, &to_screen);
        }
        measure_window(app, ui, rect);
    }
    mate_dialog(app, ui, rect);
    viewport_menu(app, ui);
    // double-click a part: open it in its Part Studio
    if resp.double_clicked_by(egui::PointerButton::Primary) && app.asm.dialog.is_none() && app.asm.measure.is_none() && app.asm.ctx.is_none() {
        if let Some(h) = app.asm.hover {
            open_part(app, h.inst, Some(h.leaf));
        }
    }
}

/// Right-click in the viewport: hide, show and isolate.
fn viewport_menu(app: &mut App, ui: &mut Ui) {
    let Some((pos, target)) = app.asm.ctx else { return };
    if app.nav.as_ref().is_some_and(|n| n.moved > 3.0) {
        app.asm.ctx = None;
        return;
    }
    let target = target.filter(|(id, _)| asm(app).is_some_and(|a| a.instance(*id).is_some()));
    let leaf = target.map(|t| t.1);
    let target = target.map(|t| t.0);
    let mut close = false;
    let mut open: Option<(u64, Option<usize>)> = None;
    let area = egui::Area::new(egui::Id::new("asm-ctx-menu")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
        egui::Frame::menu(ui.style()).fill(theme::panel_2()).show(ui, |ui| {
            ui.set_min_width(200.0);
            if let Some(id) = target {
                let name = asm(app).and_then(|a| a.instance(id)).map(|x| x.name.clone()).unwrap_or_default();
                ui.label(RichText::new(name).color(theme::muted()).size(11.0));
                // the selected instances when the clicked one is among them, else just that one
                let these = if app.asm.sel.contains(&id) { app.asm.sel.clone() } else { vec![id] };
                let n = these.len();
                let sub = asm(app).and_then(|a| a.instance(id)).is_some_and(|x| x.sub.is_some());
                // inside a sub-assembly, say which part the click landed on
                let part = match (sub, leaf.and_then(|l| open_target(app, id, Some(l)))) {
                    (true, Some(Tab::Studio(k))) => app.ws.studios.get(k).map(|s| format!("Open part: {}", s.name)),
                    _ => None,
                };
                if ui.button(part.unwrap_or_else(|| "Open part".into())).on_hover_text("Go to its Part Studio with the part selected (double-click)").clicked() {
                    open = Some((id, leaf));
                    close = true;
                }
                if sub && ui.button("Open sub-assembly").clicked() {
                    open = Some((id, None));
                    close = true;
                }
                ui.separator();
                if ui.button(if n > 1 { format!("Hide {n} instances") } else { "Hide".to_string() }).on_hover_text("H").clicked() {
                    set_hidden(app, &these, true);
                    close = true;
                }
                if ui.button("Hide others").clicked() {
                    hide_others(app, &these);
                    close = true;
                }
                if ui.button(if n > 1 { format!("Isolate {n} instances") } else { "Isolate".to_string() }).on_hover_text("I").clicked() {
                    isolate(app, these.clone());
                    close = true;
                }
                let all_fixed = asm(app).is_some_and(|a| these.iter().all(|id| a.instance(*id).is_some_and(|x| x.fixed)));
                if ui.button(if all_fixed { "Unfix" } else { "Fix" }).on_hover_text("Fixed instances stay where they are when mates are solved").clicked() {
                    set_fixed(app, &these, !all_fixed);
                    close = true;
                }
                ui.separator();
                if n > 1 && !same_group(app, &these) && ui.button(format!("Group {n} instances")).on_hover_text("They move as one rigid body (Ctrl+G)").clicked() {
                    group_ids(app, &these);
                    close = true;
                }
                let group = asm(app).and_then(|a| a.group_of(id)).map(|g| (g.id, g.name.clone()));
                if let Some((gid, gname)) = group {
                    if ui.button(format!("Select {gname}")).on_hover_text("Select every instance in its group").clicked() {
                        select_group(app, gid, false);
                        close = true;
                    }
                    if ui.button(format!("Isolate {gname}")).clicked() {
                        let ms = asm(app).map(|a| a.rigid_with(id)).unwrap_or_default();
                        isolate(app, ms);
                        close = true;
                    }
                    if ui.button("Remove from group").clicked() {
                        remove_from_group(app, &[id]);
                        close = true;
                    }
                    if ui.button(format!("Ungroup {gname}")).on_hover_text("Ctrl+Shift+G").clicked() {
                        ungroup(app, &[gid]);
                        close = true;
                    }
                }
                ui.separator();
            }
            if any_hidden(app) && ui.button("Show all").on_hover_text("Shift+H").clicked() {
                show_all(app);
                close = true;
            }
            if app.isolation.is_some() && ui.button("Exit isolate").clicked() {
                app.end_isolation();
                close = true;
            }
            if ui.button("Zoom to fit").on_hover_text("F").clicked() {
                fit(app);
                close = true;
            }
            if !app.asm.sel.is_empty() && ui.button("Clear selection").clicked() {
                app.asm.sel.clear();
                app.asm.scene_dirty = true;
                close = true;
            }
        });
    });
    let clicked_elsewhere = ui.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !ui.input(|i| i.pointer.secondary_pressed());
    if close || clicked_elsewhere || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.asm.ctx = None;
    }
    if let Some((id, leaf)) = open {
        open_part(app, id, leaf);
    }
}

fn check_interference(app: &mut App) {
    let Some(a) = asm(app) else { return };
    let mut items: Vec<(usize, crate::doc::BodyId, [f64; 12])> = vec![];
    let mut ids = vec![];
    for x in a.instances.iter().filter(|x| shown(app, x)) {
        for l in assembly::leaves(&app.ws.assemblies, x) {
            let p = x.pose.compose(&l.pose);
            let m = p.m();
            let t = p.t;
            items.push((l.studio, l.body, [m.x_axis.x, m.y_axis.x, m.z_axis.x, t[0], m.x_axis.y, m.y_axis.y, m.z_axis.y, t[1], m.x_axis.z, m.y_axis.z, m.z_axis.z, t[2]]));
            ids.push(x.id);
        }
    }
    app.asm.clash_ids = ids;
    app.asm.clash_stale = false;
    let docs = app.studio_docs();
    app.kernel.set_studios(docs);
    app.kernel.interference(items);
    app.asm.checking = true;
    app.asm.clashes = None;
}

pub fn interference_result(app: &mut App, pairs: Vec<(usize, usize, f64)>) {
    let ids = app.asm.clash_ids.clone();
    // clashes inside one sub-assembly belong to that assembly, not this one
    app.asm.clashes = Some(pairs.into_iter().filter_map(|(i, j, v)| Some((*ids.get(i)?, *ids.get(j)?, v))).filter(|(p, q, _)| p != q).collect());
    app.asm.checking = false;
    app.asm.scene_dirty = true;
}

fn clashes_ui(app: &mut App, ui: &mut Ui) {
    if app.asm.checking {
        ui.label(RichText::new("Checking…").color(theme::muted()).size(12.0));
        return;
    }
    let Some(list) = app.asm.clashes.clone() else { return };
    let Some(a) = asm(app) else { return };
    let stale = app.asm.clash_stale;
    if stale {
        ui.label(RichText::new("Out of date: parts changed since this check. Run Interference again.").color(theme::muted()).italics().size(12.0));
    }
    if list.is_empty() {
        ui.label(RichText::new("No parts overlap").color(if stale { theme::muted() } else { theme::ok_green() }).size(12.5));
    }
    let name = |id: u64| a.instance(id).map(|x| x.name.clone()).unwrap_or_default();
    let rows: Vec<(u64, u64, String)> = list.iter().map(|(p, q, v)| (*p, *q, format!("{} overlaps {} · {} mm³", name(*p), name(*q), crate::expr::trim(*v, 2)))).collect();
    for (p, q, text) in rows {
        if ui.add(egui::Button::new(RichText::new(text).size(12.0).color(if stale { theme::muted() } else { theme::error_soft() })).min_size(egui::vec2(ui.available_width(), 20.0))).clicked() {
            app.asm.sel = vec![p, q];
            app.asm.scene_dirty = true;
        }
    }
}

fn relations(app: &mut App, ui: &mut Ui) {
    // the one being made
    if let Some((kind, mut ma, mut mb, mut ratio, mut reverse, mut mc, mut reverse_c)) = app.asm.relation {
        let Some(a) = asm(app) else { return };
        let mates: Vec<(u64, String, MateKind)> = a.mates.iter().map(|m| (m.id, m.name.clone(), m.kind)).collect();
        let want_a: &[MateKind] = match kind {
            RelationKind::Gear | RelationKind::Rack | RelationKind::Belt => &[MateKind::Revolute, MateKind::Cylindrical],
            RelationKind::Screw => &[MateKind::Cylindrical],
        };
        let want_b: &[MateKind] = match kind {
            RelationKind::Gear => &[MateKind::Revolute, MateKind::Cylindrical],
            _ => &[MateKind::Slider, MateKind::Cylindrical],
        };
        ui.label(RichText::new(kind.label()).strong());
        let pick = |ui: &mut Ui, id: &str, label: &str, cur: &mut Option<u64>, want: &[MateKind], other: Option<u64>| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).color(theme::muted()).size(12.0));
                let name = cur.and_then(|c| mates.iter().find(|m| m.0 == c)).map(|m| m.1.clone()).unwrap_or_else(|| "Choose…".into());
                egui::ComboBox::from_id_salt(id).selected_text(name).show_ui(ui, |ui| {
                    for (mid, n, k) in &mates {
                        // a mate can't drive itself
                        if want.contains(k) && other != Some(*mid) && ui.selectable_label(*cur == Some(*mid), n).clicked() {
                            *cur = Some(*mid);
                        }
                    }
                });
            });
        };
        let other_b = if kind == RelationKind::Screw { None } else { mb };
        pick(ui, "rel-a", "Driving mate", &mut ma, want_a, other_b);
        if kind != RelationKind::Screw {
            pick(ui, "rel-b", "Driven mate", &mut mb, want_b, ma);
        }
        if kind == RelationKind::Belt {
            pick(ui, "rel-c", "Second slider (optional)", &mut mc, want_b, mb);
            if mc.is_some() {
                ui.checkbox(&mut reverse_c, "Second slider counts negative (X − Y)");
            }
        }
        ui.horizontal(|ui| {
            let label = match kind {
                RelationKind::Gear => "Ratio",
                RelationKind::Rack | RelationKind::Belt => "Pitch radius (mm)",
                RelationKind::Screw => "Pitch (mm/turn)",
            };
            ui.label(RichText::new(label).color(theme::muted()).size(12.0));
            ui.add(egui::DragValue::new(&mut ratio).speed(0.05));
        });
        ui.checkbox(&mut reverse, "Reverse direction");
        let ready = ma.is_some() && (kind == RelationKind::Screw || mb.is_some());
        let mut done = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, egui::Button::new("OK")).clicked() {
                checkpoint(app);
                if let Some(asm) = asm_mut(app) {
                    let id = asm.new_id();
                    let n = asm.relations.iter().filter(|r| r.kind == kind).count() + 1;
                    let c = if kind == RelationKind::Belt { mc.filter(|c| Some(*c) != mb) } else { None };
                    let mut r =
                        Relation { id, name: format!("{} {n}", kind.label()), kind, a: ma.unwrap(), b: mb, ratio, reverse, phase: 0.0, c, reverse_c: c.is_some() && reverse_c };
                    r.phase = assembly::relation_phase(asm, &r);
                    asm.relations.push(r);
                }
                done = true;
            }
            if ui.button("Cancel").clicked() {
                done = true;
            }
        });
        app.asm.relation = if done { None } else { Some((kind, ma, mb, ratio, reverse, mc, reverse_c)) };
        ui.separator();
    }
    let Some(a) = asm(app) else { return };
    let rows: Vec<(u64, String)> = a.relations.iter().map(|r| (r.id, r.name.clone())).collect();
    let mut delete = None;
    for (id, name) in rows {
        let r = crate::tree_ui::Row::new("relGear", &name).status(Some(crate::tree_ui::Status::Ok)).show(ui).resp;
        r.context_menu(|ui| {
            if ui.button("Delete").clicked() {
                delete = Some(id);
                ui.close();
            }
        });
    }
    if let Some(id) = delete {
        checkpoint(app);
        if let Some(a) = asm_mut(app) {
            a.relations.retain(|r| r.id != id);
        }
    }
}

fn mate_dialog(app: &mut App, ui: &mut Ui, rect: egui::Rect) {
    let Some(d) = &app.asm.dialog else { return };
    if asm_index(app) != Some(d.asm) {
        app.asm.dialog = None;
        return;
    }
    let (mid, active) = (d.mate, d.active);
    let Some(a) = asm(app) else { return };
    let Some(m) = a.mates.iter().find(|m| m.id == mid).cloned() else {
        app.asm.dialog = None;
        return;
    };
    let name_of = |c: &Option<Connector>| c.and_then(|c| a.instance(c.inst)).map(|x| x.name.clone());
    let (na, nb) = (name_of(&m.a), name_of(&m.b));
    let mut edited = m.clone();
    let mut ok = false;
    let mut cancel = false;
    let mut set_active = None;
    let units = app.studio_doc(0).map(|d| d.units).unwrap_or_default();
    egui::Area::new(egui::Id::new("mate-dialog")).order(egui::Order::Middle).fixed_pos(rect.min + egui::vec2(10.0, 10.0)).show(ui.ctx(), |ui| {
        egui::Frame::new().fill(theme::window()).stroke(Stroke::new(1.0, theme::border())).corner_radius(8).inner_margin(Margin { left: 10, right: 10, top: 8, bottom: 10 }).show(
            ui,
            |ui| {
                ui.set_width(300.0);
                ui.horizontal(|ui| {
                    ui.add(icons::image(m.kind.icon(), 18.0).tint(theme::icon()));
                    ui.label(RichText::new(&m.name).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::image(icons::image("close", 16.0).tint(theme::icon()))).on_hover_text("Cancel (Esc)").clicked() {
                            cancel = true;
                        }
                        if ui.add(egui::Button::image(icons::image("check", 16.0).tint(theme::ok_green()))).on_hover_text("OK (Enter)").clicked() {
                            ok = true;
                        }
                    });
                });
                egui::Grid::new("mate-grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label(RichText::new("Type").color(theme::muted()));
                    egui::ComboBox::from_id_salt("mate-kind").selected_text(edited.kind.label()).show_ui(ui, |ui| {
                        for k in MateKind::ALL {
                            ui.selectable_value(&mut edited.kind, k, k.label());
                        }
                    });
                    ui.end_row();
                    for (i, (label, n)) in [("First", &na), ("Second", &nb)].into_iter().enumerate() {
                        ui.label(RichText::new(label).color(theme::muted()));
                        let fr = egui::Frame::new()
                            .fill(theme::bg())
                            .stroke(Stroke::new(1.0, if active == i { theme::accent() } else { theme::border() }))
                            .corner_radius(5)
                            .inner_margin(Margin::symmetric(6, 3));
                        let r = fr
                            .show(ui, |ui| {
                                ui.set_width(180.0);
                                match n {
                                    Some(n) => ui.label(RichText::new(n).size(12.0)),
                                    None => ui.label(RichText::new("Pick a face, edge or circle").italics().color(theme::muted()).size(12.0)),
                                };
                            })
                            .response;
                        if r.interact(Sense::click()).clicked() {
                            set_active = Some(i);
                        }
                        ui.end_row();
                    }
                    ui.label(RichText::new(format!("Offset ({})", units.label())).color(theme::muted()));
                    let mut off = edited.offset / units.scale();
                    if ui.add(egui::DragValue::new(&mut off).speed(0.5)).changed() {
                        edited.offset = off * units.scale();
                    }
                    ui.end_row();
                    ui.label(RichText::new("Offset X / Y").color(theme::muted()));
                    ui.horizontal(|ui| {
                        for k in 0..2 {
                            let mut v = edited.offset_xy[k] / units.scale();
                            if ui.add(egui::DragValue::new(&mut v).speed(0.5)).changed() {
                                edited.offset_xy[k] = v * units.scale();
                            }
                        }
                    });
                    ui.end_row();
                    ui.label(RichText::new("Rotation (°)").color(theme::muted()));
                    ui.add(egui::DragValue::new(&mut edited.rotation).speed(1.0));
                    ui.end_row();
                    if matches!(edited.kind, MateKind::Revolute | MateKind::Slider | MateKind::Cylindrical) {
                        let unit = if edited.kind == MateKind::Revolute { "°" } else { units.label() };
                        let mut on = edited.limits.is_some();
                        ui.label(RichText::new("Limits").color(theme::muted()));
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut on, "").changed() {
                                edited.limits = if on { Some(if edited.kind == MateKind::Revolute { [-90.0, 90.0] } else { [0.0, 50.0] }) } else { None };
                            }
                            if let Some(l) = &mut edited.limits {
                                let sc = if edited.kind == MateKind::Revolute { 1.0 } else { units.scale() };
                                for k in 0..2 {
                                    let mut v = l[k] / sc;
                                    if ui.add(egui::DragValue::new(&mut v).speed(1.0).suffix(format!(" {unit}"))).changed() {
                                        l[k] = v * sc;
                                    }
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
                ui.checkbox(&mut edited.flip, "Flip primary axis");
                ui.add_space(4.0);
                ui.label(RichText::new("Click a face, edge or circular edge on each part · Enter to accept").color(theme::muted()).size(12.0));
            },
        );
    });
    if let Some(i) = set_active {
        if let Some(d) = &mut app.asm.dialog {
            d.active = i;
        }
    }
    let changed = edited.kind != m.kind
        || edited.flip != m.flip
        || edited.offset != m.offset
        || edited.offset_xy != m.offset_xy
        || edited.rotation != m.rotation
        || edited.limits != m.limits;
    if changed {
        if let Some(a) = asm_mut(app) {
            if let Some(mm) = a.mates.iter_mut().find(|x| x.id == mid) {
                *mm = edited.clone();
            }
            if let Some(k) = a.mates.iter().position(|x| x.id == mid).filter(|_| edited.kind != m.kind) {
                // "Revolute 2" becomes the next free "Fastened n", not a second "Fastened 1"
                let auto = |kind: MateKind, name: &str| name.strip_prefix(kind.label()).and_then(|r| r.trim().parse::<u32>().ok()).is_some();
                if auto(m.kind, &m.name) {
                    let used = |name: &str| a.mates.iter().any(|x| x.id != mid && x.name == name);
                    let mut n = 1;
                    while used(&format!("{} {n}", edited.kind.label())) {
                        n += 1;
                    }
                    a.mates[k].name = format!("{} {n}", edited.kind.label());
                } else {
                    a.mates[k].name = m.name.replace(m.kind.label(), edited.kind.label());
                }
            }
        }
        solve(app, &[]);
    }
    if ok {
        mate_ok(app);
    } else if cancel {
        mate_cancel(app);
    }
}

#[allow(dead_code)]
fn rotation_between(a: DVec3, b: DVec3) -> DMat3 {
    let axis = a.cross(b);
    if axis.length() < 1e-12 {
        return DMat3::IDENTITY;
    }
    DMat3::from_axis_angle(axis.normalize(), a.angle_between(b))
}
