//! Simulation tab: supports, loads and analysis settings in the sidebar, faces picked in the viewport,
//! and results drawn as colour maps on the deformed mesh.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{Color32, Margin, Pos2, RichText, Sense, Stroke, Ui};
use glam::{DVec3, Vec2, Vec3};

use crate::app::App;
use crate::cam_ui::{row, section};
use crate::doc::BodyId;
use crate::fea::{self, Analysis, FacePick, Input, LoadKind, Outcome, ProfileKind, Solution, Study, SupportKind};
use crate::fea_mesh::Mesh;
use crate::icons;
use crate::kernel::BodyMesh;
use crate::render::{MeshVertex, SceneData, ViewportCallback};
use crate::theme::{self, vp};
use crate::workspace::Tab;

#[path = "fea_adv_ui.rs"]
mod adv;
#[path = "fea_bc_ui.rs"]
mod bc;

/// What the colours show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Field {
    #[default]
    Stress,
    Disp,
    DispX,
    DispY,
    DispZ,
    Safety,
    /// Largest principal stress (tension).
    Principal1,
    /// Smallest principal stress (compression).
    Principal3,
}

impl Field {
    const ALL: [Field; 8] = [Field::Stress, Field::Principal1, Field::Principal3, Field::Disp, Field::DispX, Field::DispY, Field::DispZ, Field::Safety];
    fn label(self) -> &'static str {
        match self {
            Field::Stress => "Von Mises stress",
            Field::Principal1 => "Max principal stress",
            Field::Principal3 => "Min principal stress",
            Field::Disp => "Displacement",
            Field::DispX => "Displacement X",
            Field::DispY => "Displacement Y",
            Field::DispZ => "Displacement Z",
            Field::Safety => "Factor of safety",
        }
    }
}

type JobResult = (u64, Result<Outcome, String>);

pub struct FeaUi {
    pub scene_dirty: bool,
    /// The study and parts the shown result was solved from.
    pub key: u64,
    pub outcome: Option<Arc<Outcome>>,
    pub error: Option<String>,
    job: Option<(u64, Receiver<JobResult>, Arc<AtomicBool>)>,
    progress: Arc<Mutex<(String, f32)>>,
    pub computing: bool,
    /// Start simulation was pressed: solve the open study on the next frame.
    pub start: bool,
    /// The study the shown result belongs to, and the key of the open study as it is now.
    solved_of: Option<usize>,
    now_key: u64,
    /// Measured solve time over the estimate, from this session's runs (scales the next estimates).
    speed: f64,
    /// When the running job started and its estimated seconds.
    job_clock: Option<(Instant, f64)>,
    mesh_cache: Option<(u64, Arc<Mesh>)>,
    /// The last estimate, by what it depends on (the study and parts, the cached mesh and the speed).
    est_cache: Option<(u64, fea::Cost)>,
    mesh_rx: Option<(u64, Receiver<Arc<Mesh>>)>,
    /// The selected support or load (its faces are picked in the viewport).
    pub sel: Option<u64>,
    pub show_results: bool,
    pub show_mesh: bool,
    pub field: Field,
    /// Deformation as a multiple of the automatic exaggeration (0: undeformed).
    pub deform: f32,
    pub true_scale: bool,
    pub mode: usize,
    pub frame: usize,
    pub playing: bool,
    /// Animation phase (modal) or frame clock (transient).
    phase: f64,
    last_tick: Option<Instant>,
    stress_cache: Option<((usize, usize), Arc<Vec<[f32; 6]>>)>,
    /// Factor of safety at each node of printed parts, by (outcome, frame).
    safety_cache: Option<((usize, usize), Arc<Vec<f32>>)>,
    /// Largest stress seen in the frames shown so far, so colours stay put while a time history plays.
    stress_hi: f32,
    undo: Vec<Study>,
    redo: Vec<Study>,
    /// The study the undo steps belong to.
    undo_of: Option<usize>,
    last_ck: Option<Instant>,
    hover: Option<u32>,
    fitted: bool,
    /// Resolved faces of every support and load, for the current study and parts.
    picks_key: u64,
    picks: Vec<(u64, Vec<u32>)>,
    /// Probes pinned on the result (nodes of the shown mesh).
    pub pins: Vec<u32>,
    /// Mark where the shown field is largest (smallest for the factor of safety).
    pub show_max: bool,
    /// Picking a periodic pair's side B (else side A).
    side_b: bool,
    /// The BC whose card is open in the sidebar (its fields shown).
    pub open: Option<u64>,
    /// The BC whose point a click on the part places.
    pub point_pick: Option<u64>,
    /// Face areas, centroids and glyph points, by `picks_key`.
    geo: Option<(u64, Arc<bc::Geo>)>,
}

impl Default for FeaUi {
    fn default() -> Self {
        FeaUi {
            scene_dirty: Default::default(),
            key: Default::default(),
            outcome: Default::default(),
            error: Default::default(),
            job: Default::default(),
            progress: Default::default(),
            computing: Default::default(),
            start: Default::default(),
            solved_of: Default::default(),
            now_key: Default::default(),
            speed: 1.0,
            job_clock: Default::default(),
            mesh_cache: Default::default(),
            est_cache: None,
            mesh_rx: Default::default(),
            sel: Default::default(),
            show_results: true,
            show_mesh: Default::default(),
            field: Default::default(),
            deform: 1.0,
            true_scale: Default::default(),
            mode: Default::default(),
            frame: Default::default(),
            playing: Default::default(),
            phase: Default::default(),
            last_tick: Default::default(),
            stress_cache: Default::default(),
            safety_cache: Default::default(),
            stress_hi: Default::default(),
            undo: Default::default(),
            redo: Default::default(),
            undo_of: None,
            last_ck: Default::default(),
            hover: Default::default(),
            fitted: Default::default(),
            picks_key: Default::default(),
            picks: Default::default(),
            pins: Default::default(),
            show_max: Default::default(),
            side_b: false,
            open: None,
            point_pick: None,
            geo: None,
        }
    }
}

fn index(app: &App) -> Option<usize> {
    match app.tab {
        Tab::Sim(i) => Some(i),
        _ => None,
    }
}

pub fn study(app: &App) -> Option<&Study> {
    index(app).and_then(|i| app.ws.sims.get(i))
}

pub fn study_mut(app: &mut App) -> Option<&mut Study> {
    let i = index(app)?;
    app.ws.sims.get_mut(i)
}

/// The undo steps are the open study's: another study's are dropped.
fn own_history(app: &mut App) {
    let i = index(app);
    if app.fea.undo_of != i {
        app.fea.undo.clear();
        app.fea.redo.clear();
        app.fea.last_ck = None;
        app.fea.undo_of = i;
    }
}

/// Forget every undo step (tab operations renumber the studies).
pub fn clear_history(app: &mut App) {
    app.fea.undo.clear();
    app.fea.redo.clear();
    app.fea.last_ck = None;
}

pub fn undo(app: &mut App) {
    own_history(app);
    let Some(i) = index(app) else { return };
    if let Some(c) = app.fea.undo.pop() {
        let cur = std::mem::replace(&mut app.ws.sims[i], c);
        app.fea.redo.push(cur);
        app.fea.scene_dirty = true;
    }
}

pub fn redo(app: &mut App) {
    own_history(app);
    let Some(i) = index(app) else { return };
    if let Some(c) = app.fea.redo.pop() {
        let cur = std::mem::replace(&mut app.ws.sims[i], c);
        app.fea.undo.push(cur);
        app.fea.scene_dirty = true;
    }
}

pub fn can_undo(app: &App) -> bool {
    app.fea.undo_of == index(app) && !app.fea.undo.is_empty()
}

pub fn can_redo(app: &App) -> bool {
    app.fea.undo_of == index(app) && !app.fea.redo.is_empty()
}

/// Record an undo step with the state before an edit (edits closer together than a second share one step).
fn record(app: &mut App, before: Study) {
    own_history(app);
    let now = Instant::now();
    if app.fea.last_ck.map(|t| now.duration_since(t).as_secs_f32() > 1.0).unwrap_or(true) {
        app.fea.undo.push(before);
        if app.fea.undo.len() > 200 {
            app.fea.undo.remove(0);
        }
        app.fea.redo.clear();
    }
    app.fea.last_ck = Some(now);
    app.fea.scene_dirty = true;
}

fn edit(app: &mut App, f: impl FnOnce(&mut Study)) {
    let Some(c) = study(app).cloned() else { return };
    app.fea.last_ck = None;
    if let Some(m) = study_mut(app) {
        f(m);
    }
    record(app, c);
}

fn study_input(app: &App, s: &Study) -> Input {
    fea::input(app.studio_bodies(s.studio), app.studio_doc(s.studio), &s.bodies)
}

fn hash_input(input: &Input, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    input.tris.len().hash(h);
    // every coordinate and face number counts: a small edit on a big part (a fillet's radius, a hole
    // moved) keeps the triangle count, and must still give new results. A cheap multiply-rotate mix
    // keeps this fast enough to run every frame.
    let mut s = 0u64;
    let mut mix = |v: u64| s = (s.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    for (t, f) in input.tris.iter().zip(&input.face) {
        for p in t {
            mix(p.x.to_bits());
            mix(p.y.to_bits());
            mix(p.z.to_bits());
        }
        mix(*f as u64);
    }
    for b in &input.body {
        mix(*b as u64);
    }
    s.hash(h);
    input.part_material.hash(h);
    input.materials.hash(h);
}

fn study_key(s: &Study, input: &Input) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut c = s.clone();
    c.name.clear();
    serde_json::to_string(&c).unwrap_or_default().hash(&mut h);
    hash_input(input, &mut h);
    h.finish()
}

fn mesh_key(s: &Study, input: &Input, size: f64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    hash_input(input, &mut h);
    fea::mixed(s, input).hash(&mut h);
    size.to_bits().hash(&mut h);
    s.refine.hash(&mut h);
    serde_json::to_string(&s.mesh_controls).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// Take finished results, and solve the open study in the background when Start simulation is pressed.
fn refresh(app: &mut App, ctx: &egui::Context) {
    if let Some((k, rx, _)) = &app.fea.job {
        if let Ok((key, res)) = rx.try_recv() {
            if key == *k {
                app.fea.key = key;
                match res {
                    Ok(o) => {
                        // a time history opens at its largest displacement
                        if let Solution::Transient(t) = &o.solution {
                            app.fea.frame = t.frames.iter().enumerate().max_by(|a, b| fea::max_mag(&a.1.1).total_cmp(&fea::max_mag(&b.1.1))).map(|x| x.0).unwrap_or(0);
                        }
                        if app.fea.outcome.as_ref().is_none_or(|p| !Arc::ptr_eq(&p.mesh, &o.mesh) && p.mesh.nodes != o.mesh.nodes) {
                            app.fea.pins.clear();
                        }
                        app.fea.outcome = Some(Arc::new(o));
                        app.fea.stress_hi = 0.0;
                        // not while a BC's card is open or its faces or point are being picked
                        if app.fea.sel.is_none() && app.fea.open.is_none() && app.fea.point_pick.is_none() {
                            app.fea.show_results = true;
                        }
                        app.fea.error = None;
                        // what the run took against its estimate tunes the next estimates to this computer
                        if let Some((t0, est)) = app.fea.job_clock.take().filter(|c| c.1 > 2.0) {
                            let k = (t0.elapsed().as_secs_f64() / est).clamp(0.05, 20.0);
                            // `est` already carries the current speed: the measured speed is speed × k, and
                            // the new one is the geometric mean of the old and the measured
                            app.fea.speed = (app.fea.speed * k.sqrt()).clamp(0.05, 20.0);
                        }
                    }
                    Err(e) => {
                        app.fea.outcome = None;
                        app.fea.error = Some(e);
                    }
                }
                app.fea.stress_cache = None;
                app.fea.safety_cache = None;
                app.fea.frame = app.fea.frame.min(frames(app).saturating_sub(1));
                app.fea.mode = app.fea.mode.min(modes(app).saturating_sub(1));
                app.fea.scene_dirty = true;
            }
            app.fea.job = None;
            app.fea.computing = false;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
    }
    let Some(s) = study(app).cloned() else { return };
    let input = study_input(app, &s);
    let key = study_key(&s, &input);
    app.fea.now_key = key;
    // another study's result is not shown on this one
    if app.fea.solved_of != index(app) && app.fea.job.is_none() {
        if app.fea.outcome.is_some() || app.fea.error.is_some() {
            app.fea.outcome = None;
            app.fea.error = None;
            app.fea.scene_dirty = true;
        }
        app.fea.key = 0;
        app.fea.solved_of = index(app);
    }
    // nothing runs until the user presses Start simulation
    if !std::mem::take(&mut app.fea.start) {
        return;
    }
    if let Some((_, _, cancel)) = app.fea.job.take() {
        cancel.store(true, Ordering::Relaxed);
        app.fea.computing = false;
    }
    app.fea.solved_of = index(app);
    if input.tris.is_empty() {
        app.fea.key = key;
        app.fea.outcome = None;
        app.fea.error = Some("This Part Studio has no parts".into());
        app.fea.scene_dirty = true;
        return;
    }
    // a study that is not held and loaded yet has nothing to solve: don't mesh it
    if !ready(&s) {
        return;
    }
    let size = s.element_size(&input);
    let mk = mesh_key(&s, &input, size);
    let cached = app.fea.mesh_cache.as_ref().filter(|m| m.0 == mk).map(|m| m.1.clone());
    app.fea.job_clock = Some((Instant::now(), estimate(app, &s, &input).secs));
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    app.fea.job = Some((key, rx, cancel.clone()));
    app.fea.computing = true;
    let progress = app.fea.progress.clone();
    *progress.lock().unwrap() = ("Starting".into(), 0.0);
    let ctx = ctx.clone();
    let (mtx, mrx) = std::sync::mpsc::channel::<Arc<Mesh>>();
    std::thread::spawn(move || {
        let stop = || cancel.load(Ordering::Relaxed);
        let report = |what: &str, f: f32| {
            *progress.lock().unwrap() = (what.to_string(), f);
            ctx.request_repaint();
        };
        let mesh = match cached {
            Some(m) => Some(m),
            None => {
                report("Meshing", 0.0);
                match fea::mesh_input(&s, &input, size, &stop) {
                    Ok(m) => {
                        let m = Arc::new(m);
                        let _ = mtx.send(m.clone());
                        Some(m)
                    }
                    Err(e) => {
                        let _ = tx.send((key, Err(e)));
                        ctx.request_repaint();
                        return;
                    }
                }
            }
        };
        let res = fea::run(&s, &input, mesh, &report, &stop);
        if !stop() {
            let _ = tx.send((key, res));
        }
        ctx.request_repaint();
    });
    // the new mesh, once made, is kept for the next solve
    app.fea.mesh_rx = Some((mk, mrx));
}

/// Unknowns (3 per node) above which the mesh size is shown as a warning.
const BIG_MESH: f64 = 500_000.0;

/// What solving the open study would take, from its unknowns (the cached mesh's when there is one), scaled
/// by how this computer's earlier runs compared with their estimates.
fn estimate(app: &mut App, s: &Study, input: &Input) -> fea::Cost {
    // the estimate sizes the refinement at every hole and fillet: worked out again only when the study,
    // the parts, the cached mesh or the speed change, not every frame
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        study_key(s, input).hash(&mut h);
        app.fea.mesh_cache.as_ref().map(|m| (m.0, m.1.nodes.len())).hash(&mut h);
        app.fea.speed.to_bits().hash(&mut h);
        h.finish()
    };
    if let Some((k, c)) = app.fea.est_cache {
        if k == key {
            return c;
        }
    }
    let size = s.element_size(input);
    let mk = mesh_key(s, input, size);
    let nodes = match app.fea.mesh_cache.as_ref().filter(|m| m.0 == mk) {
        Some(m) => m.1.nodes.len() as f64,
        None => fea::estimate_nodes(s, input, size),
    };
    let meshed = app.fea.mesh_cache.as_ref().is_some_and(|m| m.0 == mk);
    let mut c = fea::estimate_cost(s, input.thickness(), nodes, meshed);
    c.secs *= app.fea.speed;
    app.fea.est_cache = Some((key, c));
    c
}

/// Stop the running solve; the shown results stay.
fn stop(app: &mut App) {
    if let Some((_, _, cancel)) = app.fea.job.take() {
        cancel.store(true, Ordering::Relaxed);
    }
    app.fea.computing = false;
    app.fea.job_clock = None;
    app.fea.scene_dirty = true;
}

/// Why a study can't be solved yet, if it can't.
fn not_ready(s: &Study) -> Option<&'static str> {
    if ready(s) {
        return None;
    }
    Some(match (s.mode, s.analysis) {
        (_, Analysis::Flow) => "Flow studies are set up and solved with the agent's simulation tools for now; their view here comes next.",
        (fea::SimMode::Advanced, _) => "Add a support (a boundary condition that holds the part) to solve.",
        (_, Analysis::Transient) => "Add a load to solve.",
        _ => "Hold the part with a support and add a load to solve.",
    })
}

/// A duration like 40 s, 3 min or 1.5 h.
fn fmt_secs(t: f64) -> String {
    if t < 1.0 {
        "under a second".into()
    } else if t < 90.0 {
        format!("{:.0} s", t)
    } else if t < 5400.0 {
        format!("{:.0} min", t / 60.0)
    } else {
        format!("{} h", sig(t / 3600.0))
    }
}

/// A memory size like 350 MB or 4.2 GB.
fn fmt_bytes(b: f64) -> String {
    if b < 1e9 { format!("{:.0} MB", (b / 1e6).max(1.0)) } else { format!("{} GB", sig(b / 1e9)) }
}

/// Memory of this computer, in bytes (Linux: total RAM from /proc/meminfo).
fn ram() -> Option<f64> {
    // read once: the sidebar asks every frame
    static RAM: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *RAM.get_or_init(|| {
        let t = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb: f64 = t.lines().find(|l| l.starts_with("MemTotal"))?.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024.0)
    })
}

/// Whether a study has what its analysis needs before it is worth meshing: static needs a support and a
/// load, transient a load; modal works on its own (free-free).
fn ready(s: &Study) -> bool {
    if s.analysis == Analysis::Flow {
        return false;
    }
    if s.mode == fea::SimMode::Advanced {
        return s.advanced.bcs.iter().any(|b| !b.suppressed && b.bc.holds() && !b.faces.is_empty());
    }
    let held = s.supports.iter().any(|x| !x.suppressed && !x.faces.is_empty());
    let loaded = s.loads.iter().any(|x| !x.suppressed && (x.kind == LoadKind::Gravity || !x.faces.is_empty()));
    match s.analysis {
        Analysis::Static => held && loaded,
        Analysis::Transient => loaded,
        Analysis::Modal => true,
        Analysis::Flow => false,
    }
}

/// A count like 12 300 or 1.2 million.
fn fmt_count(n: f64) -> String {
    if n >= 1e6 {
        format!("{} million", sig(n / 1e6))
    } else if n >= 1e4 {
        format!("{:.0} 000", (n / 1e3).round())
    } else {
        format!("{:.0}", n.round())
    }
}

fn take_mesh(app: &mut App) {
    if let Some((mk, rx)) = &app.fea.mesh_rx {
        if let Ok(m) = rx.try_recv() {
            app.fea.mesh_cache = Some((*mk, m));
            app.fea.mesh_rx = None;
        }
    }
}

fn frames(app: &App) -> usize {
    match app.fea.outcome.as_deref().map(|o| &o.solution) {
        Some(Solution::Transient(t)) => t.frames.len(),
        _ => 0,
    }
}

fn modes(app: &App) -> usize {
    match app.fea.outcome.as_deref().map(|o| &o.solution) {
        Some(Solution::Modal { modes }) => modes.len(),
        _ => 0,
    }
}

// ---------------------------------------------------------------- toolbar

pub fn toolbar(app: &mut App, ui: &mut Ui) {
    let simple = study(app).is_none_or(|s| s.mode == fea::SimMode::Simple);
    App::group(ui, |ui| {
        if !simple {
            return;
        }
        for (k, tip) in [(SupportKind::Fixed, "Hold faces so they cannot move"), (SupportKind::Roller, "Let faces slide but not move off their surface (also for symmetry planes)")]
        {
            if app.tool_button(ui, k.icon(), k.label(), tip, k == SupportKind::Fixed, false, true).clicked() {
                add_support(app, k);
            }
        }
    });
    App::group(ui, |ui| {
        if !simple {
            return;
        }
        for (k, tip) in
            [(LoadKind::Force, "A force spread over faces"), (LoadKind::Pressure, "A pressure pushing on faces"), (LoadKind::Gravity, "The part's own weight, or any acceleration")]
        {
            if app.tool_button(ui, k.icon(), k.label(), tip, k == LoadKind::Force, false, true).clicked() {
                add_load(app, k);
            }
        }
    });
    App::group(ui, |ui| {
        let ok = study(app).is_some_and(|s| ready(s));
        if app.fea.computing {
            if app.tool_button(ui, "close", "Stop", "Stop the simulation; the last results stay", true, true, true).clicked() {
                stop(app);
            }
        } else {
            let tip = study(app).and_then(not_ready).unwrap_or("Mesh the parts and solve the study");
            if app.tool_button(ui, "play", "Start", tip, true, false, ok).clicked() {
                app.fea.start = true;
                ui.ctx().request_repaint();
            }
        }
    });
    App::group(ui, |ui| {
        let has = app.fea.outcome.is_some();
        if app.tool_button(ui, "feaResults", "Results", "Show the results on the deformed part", true, app.fea.show_results && has, has).clicked() {
            app.fea.show_results = !app.fea.show_results;
            if app.fea.show_results {
                app.fea.sel = None;
            }
            app.fea.scene_dirty = true;
        }
        if app.tool_button(ui, "feaMesh", "Mesh", "Show the element mesh", false, app.fea.show_mesh, true).clicked() {
            app.fea.show_mesh = !app.fea.show_mesh;
            app.fea.scene_dirty = true;
        }
        let can_play = has && app.fea.outcome.as_ref().map(|o| !matches!(o.solution, Solution::Static { .. })).unwrap_or(false);
        let icon = if app.fea.playing { "pause" } else { "camSim" };
        if app.tool_button(ui, icon, "Animate", "Play the mode shape or the time history (Space)", false, app.fea.playing, can_play).clicked() {
            toggle_play(app);
        }
    });
}

pub(crate) fn toggle_play(app: &mut App) {
    app.fea.playing = !app.fea.playing;
    app.fea.show_results = true;
    app.fea.last_tick = None;
    if app.fea.playing && app.fea.frame + 1 >= frames(app) {
        app.fea.frame = 0;
        app.fea.phase = 0.0;
    }
    app.fea.scene_dirty = true;
}

pub(crate) fn add_support(app: &mut App, k: SupportKind) {
    let mut id = 0;
    edit(app, |s| id = s.add_support(k));
    app.fea.sel = Some(id);
    app.fea.open = Some(id);
    app.fea.show_results = false;
}

pub(crate) fn add_load(app: &mut App, k: LoadKind) {
    let mut id = 0;
    edit(app, |s| id = s.add_load(k));
    app.fea.sel = (k != LoadKind::Gravity).then_some(id);
    app.fea.open = Some(id);
    app.fea.show_results = false;
    app.fea.scene_dirty = true;
}

pub fn shortcuts(app: &mut App, ctx: &egui::Context) {
    use egui::Key;
    let pressed = |k: Key| ctx.input(|i| i.key_pressed(k));
    // no Ctrl combinations here yet; Ctrl+letter is not the letter's tool
    if ctx.egui_wants_keyboard_input() || crate::app::key_mods(ctx).0 {
        return;
    }
    if pressed(Key::Space) {
        toggle_play(app);
    }
    if pressed(Key::Escape) {
        app.fea.sel = None;
        app.fea.point_pick = None;
        app.fea.show_results = true;
        app.fea.scene_dirty = true;
    }
    if pressed(Key::Delete) || pressed(Key::Backspace) {
        if let Some(id) = app.fea.sel.take() {
            if app.fea.open == Some(id) {
                app.fea.open = None;
            }
            edit(app, |s| {
                s.supports.retain(|x| x.id != id);
                s.loads.retain(|x| x.id != id);
                s.mesh_controls.retain(|x| x.id != id);
                s.advanced.bcs.retain(|x| x.id != id);
                s.advanced.periodic.retain(|x| x.id != id);
            });
        }
    }
    if pressed(Key::F) {
        fit(app);
    }
}

pub(crate) fn fit(app: &mut App) {
    let Some(s) = study(app) else { return };
    let input = study_input(app, s);
    if input.tris.is_empty() {
        return;
    }
    let (lo, hi) = input.bounds();
    app.camera.fit(lo.as_vec3(), hi.as_vec3());
    app.fea.scene_dirty = true;
}

// ---------------------------------------------------------------- sidebar

pub fn sidebar(app: &mut App, ui: &mut Ui) {
    let Some(before) = study(app).cloned() else {
        ui.label("No Simulation tab");
        return;
    };
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        section(ui, "Study", |ui| study_ui(app, ui));
        let advanced = study(app).is_some_and(|s| s.mode == fea::SimMode::Advanced);
        if advanced {
            adv::sections(app, ui);
        } else {
            section(ui, "Boundary conditions", |ui| bc::simple(app, ui));
        }
        match study(app).filter(|s| s.mode == fea::SimMode::Simple).map(|s| s.analysis) {
            Some(Analysis::Modal) => section(ui, "Modes", |ui| modal_settings(app, ui)),
            Some(Analysis::Transient) => section(ui, "Time history", |ui| transient_settings(app, ui)),
            _ => {}
        }
        section(ui, "Mesh", |ui| mesh_ui(app, ui));
        if let Some(id) = app.fea.sel.filter(|id| study(app).is_some_and(|s| s.mesh_controls.iter().any(|x| x.id == *id))) {
            section(ui, "Mesh control", |ui| mesh_control_ui(app, ui, id));
        }
        section(ui, "Results", |ui| results_ui(app, ui));
    });
    if study(app).map(|c| *c != before).unwrap_or(false) {
        record(app, before);
    }
}

fn study_ui(app: &mut App, ui: &mut Ui) {
    let studios: Vec<String> = app.ws.studios.iter().map(|s| s.name.clone()).collect();
    let Some(si) = index(app) else { return };
    let studio = app.ws.sims[si].studio.min(studios.len().saturating_sub(1));
    let bodies: Vec<(BodyId, String)> = app.studio_bodies(studio).iter().filter(|b| !b.surface).map(|b| (b.id, b.name.clone())).collect();
    let input = study_input(app, &app.ws.sims[si]);
    let part_material = input.part_material.clone().filter(|m| fea::elastic(m).is_some());
    let mut used: Vec<String> = fea::part_materials(&app.ws.sims[si], &input).into_iter().map(|m| m.0).collect();
    if used.is_empty() {
        used.push(fea::material_of(&app.ws.sims[si], &input).0);
    }
    used.sort();
    used.dedup();
    let mut need_build = None;
    let s = &mut app.ws.sims[si];
    row(ui, "Part Studio", |ui| {
        egui::ComboBox::from_id_salt("fea-studio").selected_text(studios.get(s.studio).cloned().unwrap_or_default()).show_ui(ui, |ui| {
            for (i, n) in studios.iter().enumerate() {
                if ui.selectable_value(&mut s.studio, i, n).changed() {
                    s.bodies.clear();
                    s.supports.iter_mut().for_each(|x| x.faces.clear());
                    s.loads.iter_mut().for_each(|x| x.faces.clear());
                    s.mesh_controls.iter_mut().for_each(|x| x.faces.clear());
                    s.advanced.bcs.iter_mut().for_each(|x| x.faces.clear());
                    s.advanced.periodic.iter_mut().for_each(|x| {
                        x.a.clear();
                        x.b.clear();
                    });
                    need_build = Some(i);
                }
            }
        });
    });
    if bodies.len() > 1 {
        row(ui, "Parts", |ui| {
            ui.vertical(|ui| {
                for (id, name) in &bodies {
                    let mut on = s.bodies.is_empty() || s.bodies.contains(id);
                    if ui.checkbox(&mut on, name).on_hover_text("Parts that touch are bonded together").changed() {
                        if s.bodies.is_empty() {
                            s.bodies = bodies.iter().map(|b| b.0).collect();
                        }
                        if on {
                            s.bodies.push(*id);
                        } else {
                            s.bodies.retain(|b| b != id);
                        }
                        if s.bodies.len() == bodies.len() {
                            s.bodies.clear();
                        }
                    }
                }
            });
        });
    }
    let mut mode = s.mode;
    row(ui, "Mode", |ui| {
        ui.radio_value(&mut mode, fea::SimMode::Simple, "Simple").on_hover_text("Supports and loads; static, modal and transient analyses");
        ui.radio_value(&mut mode, fea::SimMode::Advanced, "Advanced")
            .on_hover_text("crackh3d's boundary conditions (displacement, symmetry, traction, springs, remote points, …), periodic pairs and its solver; static only");
    });
    if mode != s.mode {
        s.mode = mode;
        if mode == fea::SimMode::Advanced {
            s.analysis = Analysis::Static;
        }
    }
    let advanced = s.mode == fea::SimMode::Advanced;
    if !advanced {
    row(ui, "Analysis", |ui| {
        egui::ComboBox::from_id_salt("fea-analysis").width(160.0).selected_text(s.analysis.label()).show_ui(ui, |ui| {
            for a in Analysis::ALL {
                let tip = match a {
                    Analysis::Static => "Deflection and stress under steady loads",
                    Analysis::Modal => "Natural frequencies and how the part vibrates at each",
                    Analysis::Transient => "How the part moves over time when loads change suddenly, strike or shake it",
                    Analysis::Flow => "Air or water flowing through or round the parts",
                };
                ui.selectable_value(&mut s.analysis, a, a.label()).on_hover_text(tip);
            }
        });
    });
    }
    row(ui, "Material", |ui| {
        let from_part = format!("From part ({})", part_material.clone().unwrap_or_else(|| "Steel".into()));
        let text = if s.material.is_empty() { from_part.clone() } else { s.material.clone() };
        egui::ComboBox::from_id_salt("fea-material").width(160.0).selected_text(text).show_ui(ui, |ui| {
            ui.selectable_value(&mut s.material, String::new(), from_part).on_hover_text("The material set on the part in its Part Studio (steel when none is set)");
            for m in fea::MATERIALS {
                ui.selectable_value(&mut s.material, m.0.to_string(), m.0).on_hover_text(format!("E {} GPa · ν {} · {} g/cm³ · yield {} MPa", m.1 / 1000.0, m.2, m.3, m.4));
            }
        });
    });
    // the structural loss factor of each material: it damps transient runs and sets each mode's decay
    for name in &used {
        let lib = fea::loss_factor(name);
        let cur = s.loss_factors.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|x| *x.1).unwrap_or(lib);
        let mut v = cur;
        let label = if used.len() > 1 { format!("η {name}") } else { "Loss factor η".to_string() };
        row(ui, &label, |ui| {
            ui.add(egui::DragValue::new(&mut v).range(0.0..=1.0).speed(0.0001).max_decimals(5)).on_hover_text(format!(
                "Structural damping: the share of strain energy lost per radian of vibration (library value for {name}: {lib}). It damps transient runs and gives each mode its ring-down time"
            ));
        });
        if v != cur {
            s.loss_factors.retain(|k, _| !k.eq_ignore_ascii_case(name));
            if (v - lib).abs() > 1e-12 {
                s.loss_factors.insert(name.clone(), v);
            }
        }
    }
    // 3D-printed plastics: walls, infill and layers
    let printable: Vec<&'static crate::fea_print::Printed> = used.iter().filter_map(|m| crate::fea_print::printed(m)).collect();
    if !advanced && !printable.is_empty() {
        print_rows(ui, s, &printable);
    }
    if advanced {
        adv::study_rows(app, ui);
    }
    if let Some(i) = need_build {
        // the picks were of the other studio's faces
        app.fea.sel = None;
        app.fea.open = None;
        app.fea.point_pick = None;
        crate::cam_ui::ensure_built(app, i);
    }
    if bodies.is_empty() {
        ui.label(RichText::new("This Part Studio has no parts yet").color(theme::error_soft()));
    }
}

/// The 3D-printing settings of a study whose parts are printable plastics.
fn print_rows(ui: &mut Ui, s: &mut Study, printable: &[&'static crate::fea_print::Printed]) {
    use crate::fea_print::{Infill, Print, PrintModel};
    let mut on = s.print.is_some();
    row(ui, "3D printed", |ui| {
        ui.checkbox(&mut on, "FDM").on_hover_text(
            "Model the plastic parts as 3D printed: solid walls and top/bottom layers around a sparse infill, weaker between layers than along them. Off: solid, isotropic material",
        );
    });
    if on != s.print.is_some() {
        s.print = on.then(Print::default);
    }
    let Some(p) = &mut s.print else { return };
    row(ui, "Print model", |ui| {
        egui::ComboBox::from_id_salt("fea-print-model").width(160.0).selected_text(p.model.label()).show_ui(ui, |ui| {
            ui.selectable_value(&mut p.model, PrintModel::Layered, PrintModel::Layered.label()).on_hover_text(
                "Transversely isotropic about the build direction: stiffer and stronger along the layers than across them. Judged by pressure-modified von Mises against the in-plane strength (1.3 × stronger in compression) and by tension across / shear along the layers against the layer bond",
            );
            ui.selectable_value(&mut p.model, PrintModel::Isotropic, PrintModel::Isotropic.label())
                .on_hover_text("The same in every direction: the modulus averaged over directions and the weakest (between-layer) strength, so it is safe whichever way the part is printed");
        });
    });
    row(ui, "Infill", |ui| {
        ui.add(egui::DragValue::new(&mut p.infill).range(0.0..=100.0).speed(1.0).suffix(" %")).on_hover_text("Sparse infill density");
        egui::ComboBox::from_id_salt("fea-print-infill").width(120.0).selected_text(p.pattern.label()).show_ui(ui, |ui| {
            for k in Infill::ALL {
                let tip = match k {
                    Infill::Grid => "Straight walls in two directions (grid, rectilinear, lines, crosshatch): about ρ/4 of the solid's stiffness in the layer plane, ρ along Z",
                    Infill::Triangles => "Triangles: the walls stretch rather than bend, about ρ/3 in the layer plane, ρ along Z",
                    Infill::Honeycomb => "Hexagons: the walls bend in the layer plane (about 1.5 ρ³, very soft), ρ along Z",
                    Infill::Gyroid => "Gyroid, cubic and other curved 3D patterns: alike in every direction, about 0.8 ρ² stiffness and 0.3 ρ^1.5 strength",
                };
                ui.selectable_value(&mut p.pattern, k, k.label()).on_hover_text(tip);
            }
        });
    });
    row(ui, "Walls", |ui| {
        ui.add(egui::DragValue::new(&mut p.walls).range(0..=50)).on_hover_text("Wall (perimeter) loops");
        ui.label("×");
        ui.add(egui::DragValue::new(&mut p.line_width).range(0.1..=3.0).speed(0.01).suffix(" mm")).on_hover_text("Line width");
    });
    row(ui, "Top / bottom", |ui| {
        ui.add(egui::DragValue::new(&mut p.top_bottom).range(0..=100)).on_hover_text("Solid top and bottom layers");
        ui.label("×");
        ui.add(egui::DragValue::new(&mut p.layer_height).range(0.02..=2.0).speed(0.01).suffix(" mm")).on_hover_text("Layer height");
    });
    row(ui, "Build direction", |ui| {
        let dirs: [([f64; 3], &str); 6] = [([0.0, 0.0, 1.0], "+Z"), ([0.0, 0.0, -1.0], "-Z"), ([1.0, 0.0, 0.0], "+X"), ([-1.0, 0.0, 0.0], "-X"), ([0.0, 1.0, 0.0], "+Y"), ([0.0, -1.0, 0.0], "-Y")];
        let text = crate::fea_print::fmt_dir(p.axis());
        egui::ComboBox::from_id_salt("fea-print-dir").width(80.0).selected_text(text).show_ui(ui, |ui| {
            for (d, n) in dirs {
                ui.selectable_value(&mut p.build_dir, d, n);
            }
        })
        .response
        .on_hover_text("The printer's Z (up from the bed) in the Part Studio's axes: the layers lie across it");
    });
    row(ui, "Layer bond", |ui| {
        ui.add(egui::DragValue::new(&mut p.layer_bond).range(0.05..=1.5).speed(0.01).fixed_decimals(2).prefix("× ")).on_hover_text(
            "Strength between layers over the data sheet's Z value. 1 = as tested (small specimens, tuned printer). Use 0.5-0.8 for tall or fast prints, a part cooling fan at full, or a cold enclosure: each layer has cooled before the next lands and bonds less",
        );
    });
    let mut info = vec![];
    for m in printable {
        info.push(format!("{} printed solid: E {} / {} GPa, strength {} / {} MPa (X-Y / Z) · {}", m.name, sig(m.e_xy / 1000.0), sig(m.e_z / 1000.0), sig(m.s_xy), sig(m.s_z), m.source));
    }
    info.push(format!("Shell {} mm walls, {} mm top/bottom: mesh at about that size where the stress matters", sig(p.wall()), sig(p.skin())));
    ui.label(RichText::new(info.join("\n")).color(theme::muted()).size(11.5));
}

fn faces_text(n: usize) -> String {
    match n {
        0 => "no faces".into(),
        1 => "1 face".into(),
        n => format!("{n} faces"),
    }
}

fn trim(v: f64) -> String {
    crate::expr::trim(v, 4)
}

fn modal_settings(app: &mut App, ui: &mut Ui) {
    let Some(s) = study_mut(app) else { return };
    row(ui, "Modes", |ui| {
        ui.add(egui::DragValue::new(&mut s.modes).range(1..=50).speed(0.1));
    });
    if s.supports.iter().all(|x| x.suppressed || x.faces.is_empty()) {
        ui.label(
            RichText::new("No supports: the part vibrates freely. Six modes at 0 Hz (it moving as a whole) come first, then the modes asked for.").color(theme::muted()).size(12.0),
        );
    }
    if s.loads.iter().any(|l| !l.suppressed) {
        ui.label(RichText::new("Loads are ignored here: natural frequencies depend only on the supports, the shape and the material.").color(theme::muted()).size(12.0));
    }
}

fn transient_settings(app: &mut App, ui: &mut Ui) {
    let auto = match app.fea.outcome.as_deref().map(|o| &o.solution) {
        Some(Solution::Transient(t)) => Some(t.duration),
        _ => None,
    };
    let Some(s) = study_mut(app) else { return };
    let t = &mut s.transient;
    row(ui, "Load over time", |ui| {
        egui::ComboBox::from_id_salt("fea-profile").width(150.0).selected_text(t.profile.label()).show_ui(ui, |ui| {
            for p in ProfileKind::ALL {
                ui.selectable_value(&mut t.profile, p, p.label());
            }
        });
    });
    match t.profile {
        ProfileKind::Ramp | ProfileKind::Pulse => {
            let mut ms = t.time * 1000.0;
            row(ui, if t.profile == ProfileKind::Ramp { "Rise time" } else { "Pulse length" }, |ui| {
                if ui.add(egui::DragValue::new(&mut ms).range(0.001..=100000.0).speed(0.01).suffix(" ms").max_decimals(4)).changed() {
                    t.time = ms / 1000.0;
                }
            });
        }
        ProfileKind::Sine => {
            row(ui, "Frequency", |ui| {
                ui.add(egui::DragValue::new(&mut t.frequency).range(0.01..=1e6).speed(1.0).suffix(" Hz").max_decimals(2));
            });
        }
        ProfileKind::Step => {}
    }
    row(ui, "Duration", |ui| {
        let mut on = t.duration.is_some();
        if ui.checkbox(&mut on, "").on_hover_text("Set it yourself (unticked: five periods of the lowest natural frequency)").changed() {
            t.duration = if on { Some(auto.unwrap_or(0.01)) } else { None };
        }
        match &mut t.duration {
            Some(d) => {
                let mut ms = *d * 1000.0;
                if ui.add(egui::DragValue::new(&mut ms).range(0.001..=1e6).speed(0.1).suffix(" ms").max_decimals(3)).changed() {
                    *d = ms / 1000.0;
                }
            }
            None => {
                ui.label(
                    RichText::new(match auto {
                        Some(a) => format!("auto ({})", fea::fmt_time(a)),
                        None => "auto".into(),
                    })
                    .color(theme::muted())
                    .size(12.0),
                );
            }
        }
    });
    row(ui, "Time steps", |ui| {
        ui.add(egui::DragValue::new(&mut t.steps).range(10..=20000).speed(5.0));
    });
    let mut pct = t.damping * 100.0;
    row(ui, "Damping", |ui| {
        if ui
            .add(egui::DragValue::new(&mut pct).range(0.0..=100.0).speed(0.1).suffix(" %").max_decimals(2))
            .on_hover_text("Fraction of critical damping (metals about 1–2 %, plastics 3–5 %)")
            .changed()
        {
            t.damping = pct / 100.0;
        }
    });
}

fn mesh_ui(app: &mut App, ui: &mut Ui) {
    let Some(s) = study(app).cloned() else { return };
    let auto = study_input(app, &s).auto_size(s.refine);
    let mut size = s.mesh_size;
    row(ui, "Element size", |ui| {
        let mut on = size.is_some();
        if ui.checkbox(&mut on, "").on_hover_text("Set it yourself (unticked: worked out from the part)").changed() {
            size = if on { Some(auto) } else { None };
        }
        match &mut size {
            Some(x) => {
                ui.add(egui::DragValue::new(x).range(0.01..=10000.0).speed(0.05).suffix(" mm").max_decimals(3));
            }
            None => {
                ui.label(RichText::new(format!("auto ({} mm)", trim(auto))).color(theme::muted()).size(12.0));
            }
        }
    });
    if size != s.mesh_size {
        if let Some(m) = study_mut(app) {
            m.mesh_size = size;
        }
    }
    let mut refine = s.refine;
    if ui
        .checkbox(&mut refine, "Refine at holes and fillets")
        .on_hover_text("Smaller elements on small holes and fillets, where the stress peaks, growing back to the element size away from them")
        .changed()
    {
        edit(app, |m| m.refine = refine);
    }
    // mesh controls: smaller elements on chosen faces
    let mut action: Option<(&str, u64)> = None;
    for c in &s.mesh_controls {
        let sel = app.fea.sel == Some(c.id);
        ui.horizontal(|ui| {
            let mut text = RichText::new(&c.name).size(12.5);
            if c.suppressed {
                text = text.color(theme::muted()).strikethrough();
            }
            let r = ui.add(egui::Button::selectable(sel, text).truncate());
            if r.clicked() {
                action = Some(("select", c.id));
            }
            r.context_menu(|ui| {
                if ui.button(if c.suppressed { "Unsuppress" } else { "Suppress" }).clicked() {
                    action = Some(("suppress", c.id));
                    ui.close();
                }
                if ui.button(RichText::new("Delete").color(theme::error_soft())).clicked() {
                    action = Some(("delete", c.id));
                    ui.close();
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{} mm · {}", trim(c.size), faces_text(c.faces.len()))).color(theme::muted()).size(11.5));
            });
        });
    }
    if ui.small_button("Add mesh control").on_hover_text("A smaller element size on faces you pick, such as a fillet where the stress peaks").clicked() {
        let mut id = 0;
        let h = size.unwrap_or(auto);
        edit(app, |m| id = m.add_mesh_control(fea::nice(h / 4.0)));
        app.fea.sel = Some(id);
        app.fea.show_results = false;
        app.fea.scene_dirty = true;
    }
    match action {
        Some(("select", id)) => {
            app.fea.sel = if app.fea.sel == Some(id) { None } else { Some(id) };
            app.fea.show_results = app.fea.sel.is_none();
            app.fea.scene_dirty = true;
        }
        Some(("suppress", id)) => edit(app, |m| {
            if let Some(c) = m.mesh_control_mut(id) {
                c.suppressed = !c.suppressed;
            }
        }),
        Some((_, id)) => {
            edit(app, |m| m.mesh_controls.retain(|c| c.id != id));
            if app.fea.sel == Some(id) {
                app.fea.sel = None;
            }
        }
        None => {}
    }
    let input = study_input(app, &s);
    let want = size.unwrap_or(auto);
    // the study as edited above; the estimate is cached, so this is cheap every frame
    let est_nodes = study(app).cloned().filter(|_| !input.tris.is_empty()).map(|c| estimate(app, &c, &input).dof / 3.0).unwrap_or(0.0);
    match app.fea.outcome.as_ref().filter(|o| (o.mesh.size - input.used_size(want)).abs() <= 1e-9 * want.max(1.0)) {
        Some(o) => {
            let m = &o.mesh;
            ui.label(RichText::new(format!("{} nodes · {} elements (10-node)", m.nodes.len(), m.tets.len())).color(theme::muted()).size(12.0));
            if m.smallest > 0.0 && m.smallest < 0.99 * m.size {
                ui.label(RichText::new(format!("Refined down to {} mm", trim(fea::nice(m.smallest)))).color(theme::muted()).size(12.0));
            }
            if m.min_dihedral < 8.0 {
                ui.label(RichText::new(format!("Some elements are flat (smallest angle {:.0}°); try another element size", m.min_dihedral)).color(theme::error_soft()).size(12.0));
            }
        }
        None if !input.tris.is_empty() => {
            // before meshing: how big the mesh will be
            let nodes = est_nodes;
            let col = if 3.0 * nodes > BIG_MESH { theme::error_soft() } else { theme::muted() };
            ui.label(RichText::new(format!("About {} nodes · {} unknowns", fmt_count(nodes), fmt_count(3.0 * nodes))).color(col).size(12.0));
        }
        None => {}
    }
    let used = input.used_size(want);
    if !input.tris.is_empty() && used > want * 1.001 {
        ui.label(RichText::new(format!("{} mm is too small for parts this big: {} mm is used", trim(want), trim(used))).color(theme::error_soft()).size(12.0));
    }
    ui.label(RichText::new("Smaller elements are more accurate but slower. Thin walls want at least two elements across.").color(theme::muted()).size(11.5));
}

fn faces_row(app: &mut App, ui: &mut Ui, id: u64) {
    let n = study(app).and_then(|s| s.faces(id)).map(|f| f.len()).unwrap_or(0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(faces_text(n)).strong().size(12.5));
        if n > 0 && ui.small_button("Clear").clicked() {
            edit(app, |s| {
                if let Some(f) = s.faces_mut(id) {
                    f.clear();
                }
            });
        }
    });
    ui.label(RichText::new("Click faces in the viewport to add or remove them.").color(theme::muted()).size(12.0));
}

fn mesh_control_ui(app: &mut App, ui: &mut Ui, id: u64) {
    let Some(si) = index(app) else { return };
    let Some(c) = app.ws.sims[si].mesh_control_mut(id) else { return };
    row(ui, "Name", |ui| {
        ui.text_edit_singleline(&mut c.name);
    });
    row(ui, "Element size", |ui| {
        ui.add(egui::DragValue::new(&mut c.size).range(0.01..=10000.0).speed(0.02).suffix(" mm").max_decimals(3))
            .on_hover_text("Element size on the faces; it grows back to the study's element size away from them");
    });
    faces_row(app, ui, id);
}

/// The Start simulation button with what the solve will take, or the running solve's progress and Stop.
fn start_ui(app: &mut App, ui: &mut Ui) {
    let Some(s) = study(app).cloned() else { return };
    if app.fea.computing {
        let (what, f) = app.fea.progress.lock().unwrap().clone();
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(format!("{what}…")).size(12.5));
            if let Some((t0, est)) = app.fea.job_clock {
                let t = t0.elapsed().as_secs_f64();
                let left = if est > t { format!(" · about {} left", fmt_secs(est - t)) } else { String::new() };
                ui.label(RichText::new(format!("{}{left}", fmt_secs(t))).color(theme::muted()).size(12.0));
            }
        });
        if f > 0.0 {
            ui.add(egui::ProgressBar::new(f).desired_height(6.0));
        }
        if ui.add_sized([ui.available_width(), 26.0], egui::Button::new("Stop")).on_hover_text("Stop the simulation; the last results stay").clicked() {
            stop(app);
        }
        ui.add_space(4.0);
        return;
    }
    let input = study_input(app, &s);
    if input.tris.is_empty() {
        return;
    }
    let why = not_ready(&s);
    let c = estimate(app, &s, &input);
    let big = c.dof > BIG_MESH || ram().is_some_and(|r| c.bytes > 0.7 * r);
    let up_to_date = app.fea.key == app.fea.now_key && (app.fea.outcome.is_some() || app.fea.error.is_some());
    let label = if up_to_date { "Run again" } else { "Start simulation" };
    // green like Finish sketch while there is something new to solve
    let button = if up_to_date || why.is_some() {
        egui::Button::image_and_text(icons::image("play", 14.0).tint(theme::text()), RichText::new(label).size(12.5))
    } else {
        egui::Button::image_and_text(icons::image("play", 14.0).tint(Color32::WHITE), RichText::new(label).color(Color32::WHITE).strong().size(12.5)).fill(theme::finish())
    };
    let r = ui.add_enabled(why.is_none(), button.min_size(egui::vec2(ui.available_width(), 28.0)));
    let r = match why {
        Some(w) => r.on_disabled_hover_text(w),
        None => r.on_hover_text("Mesh the parts and solve the study"),
    };
    if r.clicked() {
        app.fea.start = true;
        ui.ctx().request_repaint();
    }
    match why {
        Some(w) => {
            ui.label(RichText::new(w).color(theme::muted()).size(12.0));
        }
        None => {
            let col = if big { theme::error_soft() } else { theme::muted() };
            ui.horizontal_wrapped(|ui| {
                if big {
                    ui.add(icons::image("warning", 14.0).tint(theme::error_soft()));
                }
                ui.label(RichText::new(format!("About {} of memory and {} ({} unknowns)", fmt_bytes(c.bytes), fmt_secs(c.secs), fmt_count(c.dof))).color(col).size(12.0))
                    .on_hover_text(
                        "A rough estimate from the number of unknowns (3 per node), before meshing from the element size. \
                         The time adjusts to this computer after each run; transient runs take longer with more time steps",
                    );
            });
            if let Some(r) = ram().filter(|r| c.bytes > 0.7 * r) {
                ui.label(RichText::new(format!("This computer has {} of memory: the solve may run out of it. Use a bigger element size.", fmt_bytes(r))).color(theme::error_soft()).size(12.0));
            }
        }
    }
    ui.add_space(4.0);
}

fn results_ui(app: &mut App, ui: &mut Ui) {
    start_ui(app, ui);
    if let Some(e) = app.fea.error.as_ref().filter(|_| !app.fea.computing) {
        ui.label(RichText::new(e).color(theme::error_soft()).size(12.5));
        return;
    }
    let Some(o) = app.fea.outcome.clone() else {
        return;
    };
    // after a change (and while it is being solved) the numbers below are the previous result's
    let stale = app.fea.computing || app.fea.key != app.fea.now_key;
    if stale {
        let text = if app.fea.computing {
            "The numbers below are from before your last change."
        } else {
            "The numbers below are from before your last change: start the simulation to update them."
        };
        ui.label(RichText::new(text).color(theme::muted()).italics().size(12.0));
    }
    for w in &o.warnings {
        ui.horizontal_wrapped(|ui| {
            ui.add(icons::image("warning", 14.0).tint(theme::error_soft()));
            ui.label(RichText::new(w).color(theme::error_soft()).size(12.0));
        });
    }
    let modal = matches!(o.solution, Solution::Modal { .. });
    if !modal {
        row(ui, "Show", |ui| {
            egui::ComboBox::from_id_salt("fea-field").width(150.0).selected_text(app.fea.field.label()).show_ui(ui, |ui| {
                for f in Field::ALL {
                    if ui.selectable_value(&mut app.fea.field, f, f.label()).changed() {
                        app.fea.scene_dirty = true;
                    }
                }
            });
        });
    }
    row(ui, "Deformation", |ui| {
        if ui.add(egui::Slider::new(&mut app.fea.deform, 0.0..=3.0).show_value(false)).changed() {
            app.fea.scene_dirty = true;
        }
        if !modal && ui.checkbox(&mut app.fea.true_scale, "true scale").on_hover_text("Show the real deformation instead of exaggerating it").changed() {
            app.fea.scene_dirty = true;
        }
    });
    row(ui, "Probes", |ui| {
        if ui.checkbox(&mut app.fea.show_max, if modal { "mark max" } else if app.fea.field == Field::Safety { "mark min" } else { "mark max" }).on_hover_text("Mark where the value shown is largest (smallest for the factor of safety) and turn the view to it").changed() {
            if app.fea.show_max {
                go_to_extreme(app, &o);
            }
            app.fea.scene_dirty = true;
        }
        if !app.fea.pins.is_empty() && ui.small_button(format!("Clear {}", app.fea.pins.len())).on_hover_text("Remove the pinned probes").clicked() {
            app.fea.pins.clear();
        }
    });
    ui.label(RichText::new("Hover the part for values; click to pin a probe.").color(theme::muted()).size(11.5));
    ui.add_space(4.0);
    let vcol = if stale { theme::muted() } else { theme::text() };
    let stat = |ui: &mut Ui, k: &str, v: String| {
        row(ui, k, |ui| {
            ui.label(RichText::new(v).strong().size(12.5).color(vcol));
        });
    };
    stat(ui, "Material", o.material.clone());
    stat(ui, "Mass", fmt_mass(o.mass));
    match &o.solution {
        Solution::Static { u, stress, reactions } => {
            let vm = stress.iter().map(crate::fea_solve::von_mises).fold(0.0f32, f32::max) as f64;
            stat(ui, "Max stress", format!("{} MPa", sig(vm)));
            let pr: Vec<[f32; 3]> = stress.iter().map(crate::fea_solve::principal).collect();
            let s1 = pr.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max) as f64;
            let s3 = pr.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min) as f64;
            row(ui, "Principal", |ui| {
                ui.label(RichText::new(format!("{} / {} MPa", sig(s1), sig(s3))).strong().size(12.5).color(vcol))
                    .on_hover_text("The largest tension (max principal stress) and the largest compression (min principal stress) anywhere in the part");
            });
            stat(ui, "Max deflection", format!("{} mm", sig(fea::max_mag(u))));
            let sf = match o.safety {
                Some((walls, _)) => walls,
                None => fea::node_safety(&o, u, stress).into_iter().fold(f64::INFINITY, f64::min),
            };
            row(ui, "Factor of safety", |ui| {
                let col = if stale {
                    theme::muted()
                } else if sf < 1.0 {
                    theme::error()
                } else if sf < 2.0 {
                    Color32::from_rgb(0xe0, 0x9a, 0x20)
                } else {
                    theme::ok_green()
                };
                ui.label(RichText::new(if sf > 1000.0 { "> 1000".into() } else { sig(sf) }).strong().size(12.5).color(col))
                    .on_hover_text(if o.printed {
                        "The walls' smallest margin to the printed material's strength: von Mises against its in-plane strength, and tension across the layers and shear along them against the layer bond".to_string()
                    } else {
                        format!("Yield strength {} MPa over the largest von Mises stress", o.mat.yield_mpa)
                    });
            });
            if let Some((_, infill)) = o.safety {
                row(ui, "Infill safety", |ui| {
                    let col = if stale { theme::muted() } else if infill < 1.0 { Color32::from_rgb(0xe0, 0x9a, 0x20) } else { vcol };
                    ui.label(RichText::new(if infill > 1000.0 { "> 1000".into() } else { sig(infill) }).strong().size(12.5).color(col)).on_hover_text(
                        "The infill's smallest margin to its strength (Gibson–Ashby scaled with its density). Below 1 it would crush or tear locally and leave more of the load to the walls",
                    );
                });
            }
            if let Some(s) = study(app) {
                for (id, r) in reactions {
                    if let Some(name) = s.supports.iter().find(|x| x.id == *id).map(|x| x.name.as_str()).or_else(|| s.advanced.name_of(*id)) {
                        // round-off (below a micronewton) shows as 0
                        let r = r.map(|v| if v.abs() < 1e-6 { 0.0 } else { v });
                        row(ui, &format!("{name} reaction"), |ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(format!("{} N", sig(r.length()))).strong().size(12.5).color(vcol));
                                ui.label(RichText::new(format!("x {} · y {} · z {}", sig(r.x), sig(r.y), sig(r.z))).color(theme::muted()).size(11.5));
                            });
                        });
                    }
                }
            }
        }
        Solution::Modal { modes } => {
            ui.label(RichText::new("Click a mode to see its shape.").color(theme::muted()).size(12.0));
            let damped = modes.iter().any(|m| m.loss > 0.0);
            egui::Grid::new("fea-modes").num_columns(if damped { 5 } else { 3 }).spacing([10.0, 2.0]).show(ui, |ui| {
                ui.label(RichText::new("Mode").color(theme::muted()).size(11.5));
                ui.label(RichText::new("Frequency").color(theme::muted()).size(11.5));
                ui.label(RichText::new("Mass X / Y / Z").color(theme::muted()).size(11.5))
                    .on_hover_text("Effective mass along each axis, as a share of the whole: modes with a large share are the ones shaking excites");
                if damped {
                    ui.label(RichText::new("η").color(theme::muted()).size(11.5)).on_hover_text("The mode's loss factor: the materials' loss factors weighted by where it stores its strain energy");
                    ui.label(RichText::new("−60 dB").color(theme::muted()).size(11.5)).on_hover_text("Ring-down time: how long the mode takes to die away to a thousandth of its amplitude");
                }
                ui.end_row();
                for (i, m) in modes.iter().enumerate() {
                    if ui.add(egui::Button::selectable(app.fea.mode == i, RichText::new(format!("{}", i + 1)).size(12.5))).clicked() {
                        app.fea.mode = i;
                        app.fea.show_results = true;
                        app.fea.stress_cache = None;
                        app.fea.scene_dirty = true;
                    }
                    let f = ui.label(RichText::new(format!("{} Hz", sig(m.freq))).size(12.5).color(if m.rigid { theme::muted() } else { theme::text() }));
                    if m.rigid {
                        f.on_hover_text("A rigid-body mode: the part moving as a whole, as the supports don't stop it");
                    }
                    let p = m.participation.map(|x| format!("{:.0}", x * 100.0));
                    ui.label(RichText::new(format!("{} / {} / {} %", p[0], p[1], p[2])).color(theme::muted()).size(12.0));
                    if damped {
                        if m.loss > 0.0 && m.freq > 1.0 {
                            ui.label(RichText::new(sig(m.loss)).color(theme::muted()).size(12.0));
                            ui.label(RichText::new(fea::fmt_time(decay_60db(m.loss, m.freq))).color(theme::muted()).size(12.0));
                        } else {
                            ui.label("");
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
                let sum = modes.iter().fold([0.0; 3], |a, m| [a[0] + m.participation[0], a[1] + m.participation[1], a[2] + m.participation[2]]);
                ui.label(RichText::new("Sum").color(theme::muted()).size(11.5));
                ui.label("");
                ui.label(RichText::new(format!("{:.0} / {:.0} / {:.0} %", sum[0] * 100.0, sum[1] * 100.0, sum[2] * 100.0)).color(theme::muted()).size(12.0))
                    .on_hover_text("Effective mass of the modes found: well short of 100 % means higher modes still matter for shaking along that axis");
                ui.end_row();
            });
        }
        Solution::Transient(t) => {
            let peak = t.max_disp.iter().copied().fold(0.0, f64::max);
            let at = t.max_disp.iter().position(|x| *x == peak).map(|i| t.times[i]).unwrap_or(0.0);
            stat(ui, "Peak deflection", format!("{} mm at {}", sig(peak), fea::fmt_time(at)));
            if let Some((vm, ts)) = o.peak_stress {
                stat(ui, "Peak stress", format!("{} MPa at {}", sig(vm), fea::fmt_time(ts)));
            }
            if let Some(d) = t.decay {
                stat(ui, "Ring-down (10 %)", fea::fmt_time(d));
            }
            stat(ui, "First mode", format!("{} Hz", sig(t.f1)));
            stat(ui, "Time step", fea::fmt_time(t.dt));
            let fi = app.fea.frame.min(t.frames.len().saturating_sub(1));
            if let Some((tf, _)) = t.frames.get(fi) {
                stat(ui, "Showing", fea::fmt_time(*tf));
            }
            ui.add_space(4.0);
            history_plot(app, ui, t);
            ui.add_space(12.0);
        }
    }
}

/// Largest displacement over time, with the frame being shown: a caption above, the curve with some
/// headroom, and the time axis below.
fn history_plot(app: &mut App, ui: &mut Ui, t: &crate::fea_solve::TransientResult) {
    let tmax = t.times.last().copied().unwrap_or(1.0).max(1e-12);
    let dmax = t.max_disp.iter().copied().fold(0.0, f64::max).max(1e-12);
    ui.label(RichText::new(format!("Largest displacement over time (peak {} mm)", sig(dmax))).color(theme::muted()).size(11.5));
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 100.0), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, theme::panel_2());
    let inner = egui::Rect::from_min_max(rect.min + egui::vec2(6.0, 8.0), rect.max - egui::vec2(6.0, 18.0));
    let to = |tt: f64, d: f64| Pos2::new(inner.left() + (tt / tmax) as f32 * inner.width(), inner.bottom() - (d / dmax) as f32 * inner.height());
    p.hline(inner.x_range(), inner.bottom(), Stroke::new(1.0, theme::border()));
    let pts: Vec<Pos2> = t.times.iter().zip(&t.max_disp).map(|(a, b)| to(*a, *b)).collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.5, theme::accent())));
    if let Some((tf, _)) = t.frames.get(app.fea.frame) {
        let x = to(*tf, 0.0).x;
        p.vline(x, inner.y_range(), Stroke::new(1.0, theme::text()));
    }
    let font = egui::FontId::proportional(10.5);
    p.text(Pos2::new(inner.left(), rect.bottom() - 2.0), egui::Align2::LEFT_BOTTOM, "0", font.clone(), theme::muted());
    p.text(Pos2::new(inner.right(), rect.bottom() - 2.0), egui::Align2::RIGHT_BOTTOM, fea::fmt_time(tmax), font, theme::muted());
    if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged()) {
        let tt = ((pos.x - inner.left()) / inner.width()).clamp(0.0, 1.0) as f64 * tmax;
        if let Some((i, _)) = t.frames.iter().enumerate().min_by(|a, b| (a.1.0 - tt).abs().total_cmp(&(b.1.0 - tt).abs())) {
            app.fea.frame = i;
            app.fea.playing = false;
            app.fea.show_results = true;
            app.fea.scene_dirty = true;
        }
    }
}

/// Time for a mode with loss factor `eta` at `freq` Hz to die away to a thousandth (−60 dB): its amplitude
/// falls as e^(−η ω t / 2).
pub fn decay_60db(eta: f64, freq: f64) -> f64 {
    2.0 * 1000f64.ln() / (eta * std::f64::consts::TAU * freq).max(1e-300)
}

/// Three significant figures.
fn sig(v: f64) -> String {
    if v.abs() < 1e-12 || !v.is_finite() {
        return "0".into();
    }
    let d = (3 - v.abs().log10().floor() as i32 - 1).max(0) as usize;
    format!("{:.*}", d.min(6), v)
}

fn fmt_mass(t: f64) -> String {
    let g = t * 1e6;
    if g >= 1000.0 { format!("{} kg", sig(g / 1000.0)) } else { format!("{} g", sig(g)) }
}

// ---------------------------------------------------------------- results on the mesh

/// Displacement of every node in the state being shown (mm; mode shapes scaled to 1 at most).
fn current_disp(app: &App, o: &Outcome) -> Option<Vec<DVec3>> {
    let u: Vec<f64> = match &o.solution {
        Solution::Static { u, .. } => u.clone(),
        Solution::Modal { modes } => {
            let m = modes.get(app.fea.mode)?;
            let peak = fea::max_mag(&m.shape).max(1e-300);
            let k = if app.fea.playing { app.fea.phase.sin() } else { 1.0 } / peak;
            m.shape.iter().map(|x| x * k).collect()
        }
        Solution::Transient(t) => t.frames.get(app.fea.frame.min(t.frames.len().saturating_sub(1)))?.1.clone(),
    };
    Some(u.chunks(3).map(|c| DVec3::new(c[0], c[1], c[2])).collect())
}

fn current_stress(app: &mut App, o: &Outcome) -> Option<Arc<Vec<[f32; 6]>>> {
    match &o.solution {
        Solution::Static { stress, .. } => Some(Arc::new(stress.clone())),
        Solution::Transient(t) => {
            let k = (1, app.fea.frame);
            if let Some((ck, s)) = &app.fea.stress_cache {
                if *ck == k {
                    return Some(s.clone());
                }
            }
            let u = &t.frames.get(app.fea.frame)?.1;
            let s = Arc::new(crate::fea_solve::nodal_stress(&o.mesh, &o.mat, &o.body_mats, u));
            app.fea.stress_cache = Some((k, s.clone()));
            Some(s)
        }
        Solution::Modal { .. } => None,
    }
}

/// Values at the nodes for the colour map, the range to colour over, its unit, and whether low values are bad.
fn field_values(app: &mut App, o: &Outcome, disp: &[DVec3]) -> (Vec<f32>, f32, f32, &'static str, bool) {
    let modal = matches!(o.solution, Solution::Modal { .. });
    let field = if modal { Field::Disp } else { app.fea.field };
    let vals: Vec<f32> = match field {
        Field::Disp => disp.iter().map(|d| d.length() as f32).collect(),
        Field::DispX => disp.iter().map(|d| d.x as f32).collect(),
        Field::DispY => disp.iter().map(|d| d.y as f32).collect(),
        Field::DispZ => disp.iter().map(|d| d.z as f32).collect(),
        Field::Stress | Field::Safety | Field::Principal1 | Field::Principal3 => {
            let s = current_stress(app, o).unwrap_or_default();
            match field {
                Field::Principal1 => s.iter().map(|x| crate::fea_solve::principal(x)[0]).collect(),
                Field::Principal3 => s.iter().map(|x| crate::fea_solve::principal(x)[2]).collect(),
                Field::Safety => {
                    let u: &[f64] = match &o.solution {
                        Solution::Static { u, .. } => u,
                        Solution::Transient(t) => t.frames.get(app.fea.frame).map(|f| &f.1[..]).unwrap_or(&[]),
                        Solution::Modal { .. } => &[],
                    };
                    let key = (o as *const Outcome as usize, app.fea.frame);
                    if !o.printed {
                        fea::node_safety(o, u, &s).into_iter().map(|v| (v as f32).min(10.0)).collect()
                    } else if let Some(v) = app.fea.safety_cache.as_ref().filter(|c| c.0 == key && c.1.len() == o.mesh.nodes.len()) {
                        v.1.to_vec()
                    } else if u.len() != 3 * o.mesh.nodes.len() {
                        vec![10.0; s.len()]
                    } else {
                        let v: Vec<f32> = fea::node_safety(o, u, &s).into_iter().map(|v| (v as f32).min(10.0)).collect();
                        app.fea.safety_cache = Some((key, Arc::new(v.clone())));
                        v
                    }
                }
                _ => s.iter().map(crate::fea_solve::von_mises).collect(),
            }
        }
    };
    let unit = match field {
        Field::Stress | Field::Principal1 | Field::Principal3 => " MPa",
        Field::Safety => "",
        _ if modal => " (relative)",
        _ => " mm",
    };
    // the range over the whole history for transient results, so colours compare between frames
    let (mut lo, mut hi) = vals.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
    if let (Solution::Transient(t), Field::Disp) = (&o.solution, field) {
        lo = 0.0;
        hi = t.max_disp.iter().copied().fold(0.0, f64::max) as f32;
    }
    if let (Solution::Transient(_), Field::Stress) = (&o.solution, field) {
        app.fea.stress_hi = app.fea.stress_hi.max(hi);
        hi = app.fea.stress_hi;
    }
    if field == Field::Safety {
        // a fixed scale: red at 1 or below, blue at 10 or more
        (lo, hi) = (1.0, 10.0);
    }
    if matches!(field, Field::Stress | Field::Disp) {
        lo = lo.min(0.0).max(0.0);
    }
    if modal {
        (lo, hi) = (0.0, 1.0);
    }
    if !(hi > lo) {
        hi = lo + 1e-9;
    }
    (vals, lo, hi, unit, field == Field::Safety)
}

/// Blue → cyan → green → yellow → red.
pub fn colormap(t: f32) -> Color32 {
    let stops: [(f32, [f32; 3]); 5] = [(0.0, [0.10, 0.25, 0.95]), (0.25, [0.05, 0.75, 0.95]), (0.5, [0.15, 0.85, 0.25]), (0.75, [0.98, 0.85, 0.10]), (1.0, [0.92, 0.12, 0.10])];
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let f = (t - w[0].0) / (w[1].0 - w[0].0);
            let c: [f32; 3] = std::array::from_fn(|k| w[0].1[k] + (w[1].1[k] - w[0].1[k]) * f);
            return Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
        }
    }
    Color32::from_rgb(235, 30, 25)
}

fn rgba(c: Color32, a: f32) -> [f32; 4] {
    crate::viewport::rgba(c, a)
}

/// Deformation scale for drawing: exaggerated to a twentieth of the part size unless true scale is on.
fn deform_scale(app: &App, o: &Outcome) -> f64 {
    let modal = matches!(o.solution, Solution::Modal { .. });
    if app.fea.true_scale && !modal {
        return app.fea.deform.min(1.0) as f64;
    }
    let (lo, hi) = o.mesh.nodes.iter().fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(a, b), p| (a.min(*p), b.max(*p)));
    let size = (hi - lo).length();
    let peak = o.max_disp().max(1e-300);
    app.fea.deform as f64 * size * if modal { 0.08 } else { 0.05 } / peak
}

/// Sub-triangles of a 6-node face (corners 0-2, mid-edges 3: 01, 4: 12, 5: 20).
const SUB: [[usize; 3]; 4] = [[0, 3, 5], [3, 1, 4], [5, 4, 2], [3, 4, 5]];

/// Global face numbers of every triangle of the parts the study uses, in `studio_bodies` order.
fn body_faces(bodies: &[BodyMesh], doc: Option<&crate::doc::Document>, s: &Study) -> Vec<Option<(usize, u32)>> {
    // same numbering as fea::input
    let mut base = 0u32;
    let mut out = vec![];
    for (bi, b) in bodies.iter().enumerate() {
        let hidden = doc.and_then(|d| d.parts.get(&crate::doc::body_key(b.id))).map(|p| p.hidden).unwrap_or(false);
        if if s.bodies.is_empty() { hidden || b.surface } else { !s.bodies.contains(&b.id) } {
            out.push(None);
            continue;
        }
        out.push(Some((bi, base)));
        base += b.faces.len().max(1) as u32;
    }
    out
}

/// Marks side B of a periodic pair in `FeaUi::picks`.
const SIDE_B: u64 = 1 << 63;

fn update_picks(app: &mut App) {
    let Some(s) = study(app).cloned() else { return };
    let input = study_input(app, &s);
    let key = study_key(&s, &input);
    if key == app.fea.picks_key {
        return;
    }
    app.fea.picks_key = key;
    app.fea.scene_dirty = true;
    let ids = s
        .supports
        .iter()
        .map(|x| (x.id, &x.faces))
        .chain(s.loads.iter().map(|x| (x.id, &x.faces)))
        .chain(s.mesh_controls.iter().map(|x| (x.id, &x.faces)))
        .chain(s.advanced.bcs.iter().map(|x| (x.id, &x.faces)))
        // a periodic pair's side A under its id, side B under the id with the top bit set
        .chain(s.advanced.periodic.iter().flat_map(|x| [(x.id, &x.a), (x.id | SIDE_B, &x.b)]));
    app.fea.picks = ids.map(|(id, f)| (id, f.iter().filter_map(|p| input.resolve(p)).collect())).collect();
}

fn build_scene(app: &mut App) -> SceneData {
    let mut sd = SceneData::default();
    let _ = bc::geo(app);
    let Some(s) = study(app).cloned() else { return sd };
    let results = app.fea.show_results && app.fea.sel.is_none() && app.fea.point_pick.is_none();
    let outcome = app.fea.outcome.clone().filter(|_| results);
    // displacements, exaggeration and colour values of the result being shown
    let shown = outcome.as_ref().map(|o| {
        let disp = current_disp(app, o).unwrap_or_else(|| vec![DVec3::ZERO; o.mesh.nodes.len()]);
        let k = deform_scale(app, o);
        let f = field_values(app, o, &disp);
        (disp, k, f)
    });
    let doc = app.studio_doc(s.studio);
    let bodies = app.studio_bodies(s.studio);
    let globals = body_faces(bodies, doc, &s);
    let face_of_item = |id: u64| app.fea.picks.iter().find(|p| p.0 == id).map(|p| p.1.clone()).unwrap_or_default();
    let sel_col = vp::picked();
    // face colours in setup view: each BC's in its type's colour
    let mut tint = bc::tints(app, &s);
    if s.mode == fea::SimMode::Advanced {
        let (side_a, side_b) = (Color32::from_rgb(0x2f, 0x9e, 0x5b), Color32::from_rgb(0xd8, 0x8a, 0x2a));
        for p in s.advanced.periodic.iter().filter(|x| !x.suppressed) {
            for f in face_of_item(p.id) {
                tint.insert(f, side_a);
            }
            for f in face_of_item(p.id | SIDE_B) {
                tint.insert(f, side_b);
            }
        }
    }
    if let Some(id) = app.fea.sel {
        let periodic = s.advanced.periodic.iter().any(|p| p.id == id);
        for f in face_of_item(if periodic && app.fea.side_b { id | SIDE_B } else { id }) {
            tint.insert(f, sel_col);
        }
    }
    if let Some(h) = app.fea.hover {
        tint.entry(h).and_modify(|c| *c = theme::lerp(*c, vp::hover(), 0.5)).or_insert(vp::hover());
    }
    let (lo, hi) = {
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for (b, g) in bodies.iter().zip(&globals) {
            if g.is_some() {
                lo = lo.min(Vec3::from(b.bbox[0].map(|x| x as f32)));
                hi = hi.max(Vec3::from(b.bbox[1].map(|x| x as f32)));
            }
        }
        (lo, hi)
    };
    let size = (hi - lo).length().max(1e-3);
    match (&outcome, shown) {
        (Some(o), Some((disp, k, (vals, vlo, vhi, _, rev)))) => {
            let at = |n: u32| (o.mesh.nodes[n as usize] + disp[n as usize] * k).as_vec3();
            let col = |n: u32| {
                let t = (vals[n as usize] - vlo) / (vhi - vlo);
                rgba(colormap(if rev { 1.0 - t } else { t }), 1.0)
            };
            for (f, _) in &o.mesh.faces {
                for st in SUB {
                    let ids = st.map(|i| f[i]);
                    let p = ids.map(at);
                    let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
                    for (v, id) in p.iter().zip(ids) {
                        sd.opaque.push(MeshVertex { pos: (*v).into(), normal: n.into(), color: col(id), finish: 0.0 });
                    }
                }
            }
            if app.fea.show_mesh {
                for (f, _) in &o.mesh.faces {
                    let ring = [f[0], f[3], f[1], f[4], f[2], f[5], f[0]].map(at);
                    sd.polyline(&ring, 0.8, rgba(Color32::from_rgb(0x20, 0x24, 0x2c), 0.55), false);
                }
            }
            // the undeformed part's edges, faintly
            if k * o.max_disp() > size as f64 * 1e-3 {
                for (b, g) in bodies.iter().zip(&globals) {
                    if g.is_some() {
                        for e in &b.edges {
                            let pts: Vec<Vec3> = e.pts.iter().map(|p| Vec3::from(*p)).collect();
                            sd.polyline(&pts, 1.0, rgba(theme::muted(), 0.45), false);
                        }
                    }
                }
            }
        }
        _ => {
            for (b, g) in bodies.iter().zip(&globals) {
                let Some((_, base)) = g else { continue };
                let pc = doc.and_then(|d| d.parts.get(&crate::doc::body_key(b.id))).and_then(|p| p.color).map(|c| Color32::from_rgb(c[0], c[1], c[2])).unwrap_or(vp::body());
                for (ti, t) in b.indices.chunks(3).enumerate() {
                    let gf = base + b.tri_face.get(ti).copied().unwrap_or(0);
                    let c = tint.get(&gf).copied().unwrap_or(pc);
                    let p = |i: u32| Vec3::new(b.positions[3 * i as usize], b.positions[3 * i as usize + 1], b.positions[3 * i as usize + 2]);
                    sd.tri(false, [p(t[0]), p(t[1]), p(t[2])], rgba(c, 1.0));
                }
                for e in &b.edges {
                    let pts: Vec<Vec3> = e.pts.iter().map(|p| Vec3::from(*p)).collect();
                    sd.polyline(&pts, 1.2, rgba(vp::edge(), 1.0), false);
                }
            }
            if app.fea.show_mesh {
                if let Some(m) = app.fea.outcome.as_ref().map(|o| o.mesh.clone()).or_else(|| app.fea.mesh_cache.as_ref().map(|m| m.1.clone())) {
                    for (f, _) in &m.faces {
                        let ring = [f[0], f[3], f[1], f[4], f[2], f[5], f[0]].map(|n| m.nodes[n as usize].as_vec3());
                        sd.polyline(&ring, 0.8, rgba(Color32::from_rgb(0x20, 0x24, 0x2c), 0.5), false);
                    }
                }
            }
            // supports' and loads' glyphs
            if let Some((_, g)) = &app.fea.geo {
                bc::glyphs(app, &s, g, &mut sd);
            }
        }
    }
    sd
}

/// The face under the cursor: a pick for it and its global face number.
fn hit(app: &App, s: &Study, local: Vec2) -> Option<(FacePick, u32)> {
    let (o, d) = app.camera.ray(local);
    let (o, d) = (o.as_dvec3(), d.as_dvec3());
    let bodies = app.studio_bodies(s.studio);
    let globals = body_faces(bodies, app.studio_doc(s.studio), s);
    let mut best: Option<(f64, FacePick, u32)> = None;
    for (b, g) in bodies.iter().zip(&globals) {
        let Some((_, base)) = g else { continue };
        for (ti, t) in b.indices.chunks(3).enumerate() {
            let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
            let (a, bb, c) = (v(t[0]), v(t[1]), v(t[2]));
            if let Some(tt) = ray_tri(o, d, a, bb, c) {
                if best.as_ref().map(|x| tt < x.0).unwrap_or(true) {
                    let n = (bb - a).cross(c - a).normalize_or_zero();
                    let fi = b.tri_face.get(ti).copied().unwrap_or(0);
                    let p = o + d * tt;
                    let r = |x: f64| (x * 1e4).round() / 1e4;
                    best = Some((tt, FacePick { point: [r(p.x), r(p.y), r(p.z)], normal: [r(n.x), r(n.y), r(n.z)] }, base + fi));
                }
            }
        }
    }
    best.map(|b| (b.1, b.2))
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
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

/// The surface node of the shown result nearest the cursor (within 10 points), facing the viewer.
fn probe_node(app: &App, o: &Outcome, disp: &[DVec3], k: f64, l: Vec2) -> Option<u32> {
    let cam = &app.camera;
    let eye = cam.back.as_dvec3();
    let mut best: Option<(f32, u32)> = None;
    for (f, _) in &o.mesh.faces {
        let p = |i: usize| o.mesh.nodes[f[i] as usize] + disp[f[i] as usize] * k;
        if (p(1) - p(0)).cross(p(2) - p(0)).dot(eye) <= 0.0 {
            continue;
        }
        for &nd in f {
            let s = cam.project((o.mesh.nodes[nd as usize] + disp[nd as usize] * k).as_vec3());
            let d = s.distance(l);
            if d < 10.0 && best.map(|b| d < b.0).unwrap_or(true) {
                best = Some((d, nd));
            }
        }
    }
    best.map(|b| b.1)
}

/// The node where the shown field is at its extreme: the smallest factor of safety or principal stress
/// (the worst compression), else the largest value.
fn extreme(vals: &[f32], field: Field, modal: bool) -> Option<u32> {
    let low = !modal && matches!(field, Field::Safety | Field::Principal3);
    let it = vals.iter().enumerate().filter(|(_, v)| v.is_finite());
    let best = if low { it.min_by(|a, b| a.1.total_cmp(b.1)) } else { it.max_by(|a, b| a.1.total_cmp(b.1)) };
    best.map(|b| b.0 as u32)
}

/// Turn the view to look at the extreme of the shown field.
fn go_to_extreme(app: &mut App, o: &Outcome) {
    let Some(disp) = current_disp(app, o) else { return };
    let modal = matches!(o.solution, Solution::Modal { .. });
    let (vals, ..) = field_values(app, o, &disp);
    let field = if modal { Field::Disp } else { app.fea.field };
    if let Some(nd) = extreme(&vals, field, modal) {
        let k = deform_scale(app, o);
        app.camera.target = (o.mesh.nodes[nd as usize] + disp[nd as usize] * k).as_vec3();
        app.fea.scene_dirty = true;
    }
}

/// A box of text lines (the first one strong) next to `at`, kept inside `clip`.
fn probe_box(painter: &egui::Painter, at: Pos2, lines: &[String], clip: egui::Rect) {
    let galleys: Vec<_> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| painter.layout_no_wrap(l.clone(), egui::FontId::proportional(if i == 0 { 13.0 } else { 11.5 }), if i == 0 { theme::text() } else { theme::muted() }))
        .collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 14.0;
    let h = galleys.iter().map(|g| g.size().y).sum::<f32>() + 8.0;
    let mut r = egui::Rect::from_min_size(at, egui::vec2(w, h));
    if r.right() > clip.right() - 4.0 {
        r = r.translate(egui::vec2(-(w + 28.0), 0.0));
    }
    if r.bottom() > clip.bottom() - 4.0 {
        r = r.translate(egui::vec2(0.0, clip.bottom() - 4.0 - r.bottom()));
    }
    painter.rect(r, 5.0, theme::label_bg(), Stroke::new(1.0, theme::border()), egui::StrokeKind::Inside);
    let mut y = r.top() + 4.0;
    for g in galleys {
        let gh = g.size().y;
        painter.galley(Pos2::new(r.left() + 7.0, y), g, theme::text());
        y += gh;
    }
}

fn step_anim(app: &mut App, ctx: &egui::Context) {
    if !app.fea.playing {
        app.fea.last_tick = None;
        return;
    }
    let Some(o) = app.fea.outcome.clone() else {
        app.fea.playing = false;
        return;
    };
    let now = Instant::now();
    let dt = app.fea.last_tick.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
    app.fea.last_tick = Some(now);
    match &o.solution {
        Solution::Modal { .. } => {
            app.fea.phase = (app.fea.phase + dt * std::f64::consts::TAU * 0.8) % std::f64::consts::TAU;
        }
        Solution::Transient(t) => {
            // the whole history in about four seconds
            app.fea.phase += dt * t.frames.len() as f64 / 4.0;
            let adv = app.fea.phase.floor() as usize;
            app.fea.phase -= adv as f64;
            app.fea.frame += adv;
            if app.fea.frame + 1 >= t.frames.len() {
                app.fea.frame = t.frames.len().saturating_sub(1);
                app.fea.playing = false;
            }
        }
        Solution::Static { .. } => app.fea.playing = false,
    }
    app.fea.scene_dirty = true;
    ctx.request_repaint();
}

pub fn viewport(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    if let Some(s) = study(app) {
        let st = s.studio;
        crate::cam_ui::ensure_built(app, st);
    }
    take_mesh(app);
    refresh(app, &ctx);
    take_mesh(app);
    step_anim(app, &ctx);
    update_picks(app);
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    if app.viewport_rect != rect {
        app.viewport_rect = rect;
        app.fea.scene_dirty = true;
    }
    app.camera.size = Vec2::new(rect.width().max(1.0), rect.height().max(1.0));
    crate::viewport::paint_background(ui.painter(), rect, app.realistic);
    let before = (app.camera.target, app.camera.back, app.camera.up, app.camera.half_height);
    crate::viewport::navigate(app, ui, &resp, true);
    if before != (app.camera.target, app.camera.back, app.camera.up, app.camera.half_height) {
        app.fea.scene_dirty = true;
    }
    let local = resp.hover_pos().map(|p| Vec2::new(p.x - rect.left(), p.y - rect.top()));
    // picking faces for the selected support or load
    let picking =
        app.fea.sel.filter(|id| {
            study(app)
                .map(|s| {
                    s.supports.iter().any(|x| x.id == *id)
                        || s.loads.iter().any(|x| x.id == *id && x.kind != LoadKind::Gravity)
                        || s.mesh_controls.iter().any(|x| x.id == *id)
                        || s.advanced.bcs.iter().any(|x| x.id == *id && x.bc.on_faces())
                        || s.advanced.periodic.iter().any(|x| x.id == *id)
                })
                .unwrap_or(false)
        });
    if let (Some(id), Some(s)) = (picking, study(app).cloned()) {
        let h = local.and_then(|l| hit(app, &s, l));
        let hf = h.as_ref().map(|x| x.1);
        if hf != app.fea.hover {
            app.fea.hover = hf;
            app.fea.scene_dirty = true;
        }
        if resp.clicked() {
            if let Some((pick, gf)) = h {
                let input = study_input(app, &s);
                let side_b = app.fea.side_b;
                edit(app, |st| {
                    let f = match st.advanced.periodic_mut(id) {
                        Some(p) => Some(if side_b { &mut p.b } else { &mut p.a }),
                        None => st.faces_mut(id),
                    };
                    if let Some(f) = f {
                        if let Some(k) = f.iter().position(|p| input.resolve(p) == Some(gf)) {
                            f.remove(k);
                        } else {
                            f.push(pick);
                        }
                    }
                });
            } else {
                app.fea.sel = None;
                app.fea.show_results = true;
                app.fea.scene_dirty = true;
            }
        }
    } else if let (Some(id), Some(s)) = (app.fea.point_pick, study(app).cloned()) {
        // placing a BC's point: on the part under the cursor
        if app.fea.hover.take().is_some() {
            app.fea.scene_dirty = true;
        }
        if resp.clicked() {
            match local.and_then(|l| hit(app, &s, l)) {
                Some((pick, _)) => bc::set_point(app, id, pick.point),
                None => app.fea.point_pick = None,
            }
            app.fea.scene_dirty = true;
        }
    } else if !(app.fea.show_results && app.fea.outcome.is_some()) {
        // the setup view: hovering shows which BC owns a face, a click opens it
        let s = study(app).cloned();
        let h = s.as_ref().and_then(|s| local.and_then(|l| hit(app, s, l)));
        let hf = h.as_ref().map(|x| x.1).filter(|f| s.as_ref().is_some_and(|s| bc::owner(app, s, *f).is_some()));
        if hf != app.fea.hover {
            app.fea.hover = hf;
            app.fea.scene_dirty = true;
        }
        if resp.clicked() {
            if let Some((id, _)) = hf.and_then(|f| s.as_ref().and_then(|s| bc::owner(app, s, f))) {
                if s.as_ref().is_some_and(|s| s.advanced.periodic.iter().any(|p| p.id == id)) {
                    // a periodic pair has no card: select it, as its list does
                    app.fea.sel = Some(id);
                    app.fea.side_b = false;
                } else {
                    app.fea.open = Some(id);
                }
                app.fea.scene_dirty = true;
            }
        }
    } else {
        if app.fea.hover.take().is_some() {
            app.fea.scene_dirty = true;
        }
        // a click on the result pins a probe there (or removes the one there)
        if resp.clicked() && app.fea.show_results {
            if let (Some(o), Some(l)) = (app.fea.outcome.clone(), local) {
                if let Some(disp) = current_disp(app, &o) {
                    let k = deform_scale(app, &o);
                    if let Some(nd) = probe_node(app, &o, &disp, k, l) {
                        match app.fea.pins.iter().position(|p| *p == nd) {
                            Some(i) => {
                                app.fea.pins.remove(i);
                            }
                            None => app.fea.pins.push(nd),
                        }
                    }
                }
            }
        }
    }
    if !app.fea.fitted && study(app).map(|s| !app.studio_bodies(s.studio).is_empty()).unwrap_or(false) {
        app.fea.fitted = true;
        fit(app);
    }
    if app.fea.scene_dirty {
        app.fea.scene_dirty = false;
        let mut s = build_scene(app);
        s.version = app.scene.version.wrapping_add(1);
        app.scene = Arc::new(s);
    }
    let ppp = ui.ctx().pixels_per_point();
    let cb = ViewportCallback {
        scene: app.scene.clone(),
        view_proj: app.camera.view_proj(),
        eye_dir: app.camera.back,
        clip: [0.0; 4],
        size_px: [rect.width() * ppp, rect.height() * ppp],
        pixels_per_point: ppp,
        realistic: app.realistic,
    };
    ui.painter().add(eframe::egui_wgpu::Callback::new_paint_callback(rect, cb));
    let painter = ui.painter_at(rect);
    crate::viewport::view_cube(app, ui, rect);
    overlay(app, ui, &painter, rect, local);
}

fn overlay(app: &mut App, ui: &mut Ui, painter: &egui::Painter, rect: egui::Rect, local: Option<Vec2>) {
    // status in the corner
    let mut line = String::new();
    if app.fea.computing {
        let (what, f) = app.fea.progress.lock().unwrap().clone();
        line = if f > 0.0 { format!("{what}… {:.0}%", f * 100.0) } else { format!("{what}…") };
    } else if let Some(e) = &app.fea.error {
        line = e.clone();
    } else if let Some(o) = &app.fea.outcome {
        line = match &o.solution {
            Solution::Static { u, stress, .. } => {
                let vm = stress.iter().map(crate::fea_solve::von_mises).fold(0.0f32, f32::max) as f64;
                let sf = o.safety.map(|s| s.0).unwrap_or_else(|| fea::node_safety(o, u, stress).into_iter().fold(f64::INFINITY, f64::min));
                format!("Max stress {} MPa · max displacement {} mm · factor of safety {}", sig(vm), sig(fea::max_mag(u)), sig(sf.min(1e4)))
            }
            Solution::Modal { modes } => modes.get(app.fea.mode).map(|m| format!("Mode {} · {} Hz", app.fea.mode + 1, sig(m.freq))).unwrap_or_default(),
            Solution::Transient(t) => t.frames.get(app.fea.frame).map(|f| format!("t = {}", fea::fmt_time(f.0))).unwrap_or_default(),
        };
    }
    if app.fea.sel.is_some() && !app.fea.computing {
        line = "Click faces to add or remove them · Esc when done".into();
    }
    if app.fea.point_pick.is_some() && !app.fea.computing {
        line = "Click the part to place the point · Esc cancels".into();
    }
    // the face under the cursor while picking (or in the setup view): which BC owns it
    if let (Some(f), Some(l), Some(s)) = (app.fea.hover, local, study(app)) {
        if app.fea.point_pick.is_none() {
            let own = bc::owner(app, s, f);
            let text = match (app.fea.sel, own) {
                (Some(id), Some((oid, n))) if (oid == id) => format!("{n} · click to remove it"),
                (Some(_), Some((_, n))) => format!("face of {n} · click to add it here too"),
                (Some(_), None) => "click to add this face".to_string(),
                (None, Some((_, n))) => format!("{n} · click to open it"),
                (None, None) => String::new(),
            };
            if !text.is_empty() {
                let w = painter.layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), theme::text()).size().x;
                crate::viewport::label_box(painter, rect.left_top() + egui::vec2(l.x + 16.0 + w / 2.0, l.y + 18.0), &text, theme::text());
            }
        }
    }
    if !line.is_empty() {
        let col = if app.fea.error.is_some() && !app.fea.computing && app.fea.sel.is_none() { theme::error_soft() } else { theme::text() };
        let w = painter.layout_no_wrap(line.clone(), egui::FontId::proportional(12.0), col).size().x;
        crate::viewport::label_box(painter, rect.left_top() + egui::vec2(16.0 + w / 2.0 + 6.0, 20.0), &line, col);
    }
    let results = app.fea.show_results && app.fea.sel.is_none() && app.fea.point_pick.is_none();
    let Some(o) = app.fea.outcome.clone().filter(|_| results) else { return };
    let Some(disp) = current_disp(app, &o) else { return };
    let (vals, lo, hi, unit, rev) = field_values(app, &o, &disp);
    // legend
    let modal = matches!(o.solution, Solution::Modal { .. });
    let title = if modal {
        "Displacement (relative)".to_string()
    } else {
        format!("{}{}", app.fea.field.label(), if unit.trim().is_empty() { String::new() } else { format!(" ({})", unit.trim()) })
    };
    let bar = egui::Rect::from_min_size(rect.left_top() + egui::vec2(18.0, 58.0), egui::vec2(16.0, 180.0));
    let bg = bar.expand2(egui::vec2(8.0, 22.0)).with_max_x(bar.right() + 82.0).translate(egui::vec2(0.0, 8.0));
    painter.rect(bg, 6.0, theme::label_bg(), Stroke::new(1.0, theme::border()), egui::StrokeKind::Inside);
    painter.text(bg.left_top() + egui::vec2(8.0, 4.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(11.0), theme::text());
    let bar = bar.translate(egui::vec2(0.0, 14.0));
    let n = 24;
    for i in 0..n {
        let t0 = i as f32 / n as f32;
        let r =
            egui::Rect::from_min_max(Pos2::new(bar.left(), bar.bottom() - bar.height() * (t0 + 1.0 / n as f32)), Pos2::new(bar.right(), bar.bottom() - bar.height() * t0 + 0.5));
        let t = t0 + 0.5 / n as f32;
        painter.rect_filled(r, 0.0, colormap(if rev { 1.0 - t } else { t }));
    }
    for i in 0..=4 {
        let t = i as f32 / 4.0;
        let v = lo + (hi - lo) * t;
        let y = bar.bottom() - bar.height() * t;
        let text = if rev && i == 4 && hi >= 10.0 { "≥ 10".to_string() } else { sig(v as f64) };
        painter.text(Pos2::new(bar.right() + 6.0, y), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(11.0), theme::text());
    }
    // probes: pinned ones, the extreme value, and the node nearest the cursor
    let field = if modal { Field::Disp } else { app.fea.field };
    let stress = if modal { None } else { current_stress(app, &o) };
    let k = deform_scale(app, &o);
    let screen = |nd: u32| {
        let s = app.camera.project((o.mesh.nodes[nd as usize] + disp[nd as usize] * k).as_vec3());
        rect.left_top() + egui::vec2(s.x, s.y)
    };
    for (i, nd) in app.fea.pins.clone().into_iter().enumerate() {
        if nd as usize >= vals.len() {
            continue;
        }
        let at = screen(nd);
        painter.circle(at, 4.0, theme::accent(), Stroke::new(1.5, theme::window()));
        let text = format!("{} · {}{}", i + 1, sig(vals[nd as usize] as f64), unit);
        let w = painter.layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), theme::text()).size().x;
        crate::viewport::label_box(painter, at + egui::vec2(w / 2.0 + 14.0, -14.0), &text, theme::text());
    }
    if app.fea.show_max {
        if let Some(nd) = extreme(&vals, field, modal) {
            let at = screen(nd);
            painter.circle_stroke(at, 9.0, Stroke::new(2.0, theme::error()));
            painter.circle_filled(at, 3.0, theme::error());
            let low = !modal && matches!(field, Field::Safety | Field::Principal3);
            let text = format!("{} {}{}", if low { "min" } else { "max" }, sig(vals[nd as usize] as f64), unit);
            let w = painter.layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), theme::error()).size().x;
            crate::viewport::label_box(painter, at + egui::vec2(-w / 2.0 - 16.0, -16.0), &text, theme::error());
        }
    }
    if let Some(nd) = local.and_then(|l| probe_node(app, &o, &disp, k, l)) {
        let at = screen(nd);
        painter.circle_filled(at, 3.5, theme::text());
        let n = nd as usize;
        let p = o.mesh.nodes[n];
        let mut lines = vec![format!("{}{}", sig(vals[n] as f64), unit), format!("at {}, {}, {} mm", sig(p.x), sig(p.y), sig(p.z))];
        match (&stress, field) {
            (Some(st), Field::Stress | Field::Safety | Field::Principal1 | Field::Principal3) => {
                let x = &st[n];
                let pr = crate::fea_solve::principal(x);
                lines.push(format!("von Mises {} MPa", sig(crate::fea_solve::von_mises(x) as f64)));
                lines.push(format!("σ1 {} · σ2 {} · σ3 {} MPa", sig(pr[0] as f64), sig(pr[1] as f64), sig(pr[2] as f64)));
                lines.push(format!("σx {} · σy {} · σz {}", sig(x[0] as f64), sig(x[1] as f64), sig(x[2] as f64)));
                lines.push(format!("τxy {} · τyz {} · τzx {}", sig(x[3] as f64), sig(x[4] as f64), sig(x[5] as f64)));
            }
            _ => {
                let d = disp[n];
                let u = if modal { " (relative)" } else { " mm" };
                lines.push(format!("x {} · y {} · z {}{u}", sig(d.x), sig(d.y), sig(d.z)));
            }
        }
        probe_box(painter, at + egui::vec2(14.0, -12.0), &lines, rect);
    }
    // playback strip for transient results
    if let Solution::Transient(t) = &o.solution {
        let strip = egui::Rect::from_min_size(Pos2::new(rect.left() + 16.0, rect.bottom() - 88.0), egui::vec2((rect.width() - 32.0).min(560.0), 40.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(strip));
        egui::Frame::new().fill(theme::window()).stroke(Stroke::new(1.0, theme::border())).corner_radius(6).inner_margin(Margin::symmetric(8, 4)).show(&mut child, |ui| {
            ui.horizontal(|ui| {
                let icon = if app.fea.playing { "pause" } else { "camSim" };
                if ui.add(egui::Button::image(icons::image(icon, 16.0).tint(theme::text()))).on_hover_text(if app.fea.playing { "Pause" } else { "Play the result over time" }).clicked() {
                    toggle_play(app);
                }
                let mut f = app.fea.frame as f64;
                ui.spacing_mut().slider_width = (strip.width() - 150.0).max(60.0);
                if ui.add(egui::Slider::new(&mut f, 0.0..=(t.frames.len().max(1) - 1) as f64).show_value(false)).changed() {
                    app.fea.frame = f as usize;
                    app.fea.playing = false;
                    app.fea.scene_dirty = true;
                }
                let tt = t.frames.get(app.fea.frame).map(|x| x.0).unwrap_or(0.0);
                ui.label(RichText::new(fea::fmt_time(tt)).size(12.0));
            });
        });
    }
}
