//! The Manufacture tab's high-detail view: what the setup (and the setups it follows) leaves, every move
//! swept exactly, at micrometres (see docs/hd-simulation.md). The surface is coloured by deviation from the
//! design, by the operation that cut it, or plain to read the finish; a click reads a spot; a box dragged on
//! the view zooms the simulation in; a slider stops it before an operation; and the result saves as the
//! same web page `export_cam_simulation` `detail` writes.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{Color32, Margin, Pos2, RichText, Sense, Stroke, Ui};
use glam::{DVec3, Mat4, Vec2, Vec3};
use serde_json::Value;

use crate::agent::cam::hd::{self, Ask, Detail};
use crate::app::{App, ToastKind};
use crate::cam_hd::NONE;
use crate::cam_hd_mesh::CAP;
use crate::cam_paths::{Part, Toolpath};
use crate::render::{ObjDraw, ObjMesh, ObjVertex, SceneData};
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Colour {
    /// Plain metal, to read the finish.
    Finish,
    #[default]
    Deviation,
    Operation,
}

impl Colour {
    fn key(self) -> &'static str {
        match self {
            Colour::Finish => "finish",
            Colour::Deviation => "deviation",
            Colour::Operation => "operation",
        }
    }
}

/// What a run is made from: the toolpaths (`CamUi::key`), the box (work coordinates) and where it stops.
#[derive(Clone, PartialEq, Debug)]
struct RunKey {
    paths: u64,
    bx: Option<[[f64; 3]; 2]>,
    upto: Option<u64>,
}

/// A finished run and what the view keeps of it outside the lock (the page export holds it a while).
struct Res {
    key: RunKey,
    detail: Arc<Mutex<Detail>>,
    summary: Value,
    labels: Vec<String>,
    origin: DVec3,
    rot: glam::DMat3,
    lo: DVec3,
    hi: DVec3,
}

/// Results of a run on its way: the key, when it started, the result.
type Running = (RunKey, Instant, Receiver<Result<Detail, String>>);

#[derive(Default)]
pub struct HdUi {
    pub on: bool,
    job: Option<Running>,
    res: Option<Res>,
    err: Option<String>,
    /// The run that failed (not started again until something changes).
    failed: Option<RunKey>,
    pub colour: Colour,
    /// Deviation colour range, µm either way.
    range_um: f64,
    /// Zoom box in work coordinates (None: the whole stock).
    bx: Option<[[f64; 3]; 2]>,
    /// Stop before this operation of the setup (None: run them all).
    upto: Option<u64>,
    /// The surface as drawn and what it was coloured for.
    mesh: Option<Arc<ObjMesh>>,
    mesh_for: Option<(Colour, u64, usize)>,
    /// Dragging a box on the view.
    pub boxing: bool,
    drag_from: Option<Pos2>,
    /// The spot read (setup coordinates) and what it says.
    read: Option<(DVec3, String)>,
    /// A spot gone to from the summary (setup coordinates).
    marker: Option<DVec3>,
    /// The view goes to the box when this run arrives.
    fit_next: bool,
    /// A page being written: opened in the browser when done (Play) or just saved.
    export: Option<(bool, Receiver<Result<std::path::PathBuf, String>>)>,
}

/// The result is what the view shows.
pub fn shown(app: &App) -> bool {
    app.cam.hd.on && app.cam.hd.mesh.is_some()
}

pub(crate) fn toggle(app: &mut App) {
    if app.cam.paths.is_empty() {
        return;
    }
    let hd = &mut app.cam.hd;
    hd.on = !hd.on;
    hd.boxing = false;
    if hd.on {
        app.cam.sim_on = false;
        app.cam.playing = false;
        if hd.range_um <= 0.0 {
            hd.range_um = 50.0;
        }
    }
    app.cam.scene_dirty = true;
}

fn want(app: &App) -> RunKey {
    RunKey { paths: app.cam.key, bx: app.cam.hd.bx, upto: app.cam.hd.upto }
}

/// Start a run when what is shown isn't what is asked for, collect finished runs and page exports.
pub fn step(app: &mut App, ctx: &egui::Context) {
    if let Some((open, rx)) = &app.cam.hd.export {
        let open = *open;
        match rx.try_recv() {
            Ok(r) => {
                app.cam.hd.export = None;
                match r {
                    Ok(p) if open => {
                        crate::printing::open_url(&p.to_string_lossy());
                        app.flash_info("The playback opened in the browser", Some(std::time::Duration::from_secs(3)));
                    }
                    Ok(p) => app.flash_info(format!("Saved {}", p.display()), Some(std::time::Duration::from_secs(3))),
                    Err(e) => app.flash(format!("Could not save: {e}"), ToastKind::Error),
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(_) => app.cam.hd.export = None,
        }
    }
    if let Some((key, _, rx)) = &app.cam.hd.job {
        match rx.try_recv() {
            Ok(r) => {
                let key = key.clone();
                app.cam.hd.job = None;
                match r {
                    Ok(d) => {
                        app.cam.hd.err = None;
                        app.cam.hd.res = Some(Res {
                            key,
                            summary: d.summary.clone(),
                            labels: d.labels.clone(),
                            origin: d.origin,
                            rot: d.rot,
                            lo: d.lo,
                            hi: d.hi,
                            detail: Arc::new(Mutex::new(d)),
                        });
                        app.cam.hd.mesh_for = None;
                        app.cam.hd.read = None;
                        if std::mem::take(&mut app.cam.hd.fit_next) {
                            fit(app);
                        }
                    }
                    Err(e) => {
                        app.cam.hd.err = Some(e);
                        app.cam.hd.failed = Some(key);
                    }
                }
                app.cam.scene_dirty = true;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(_) => app.cam.hd.job = None,
        }
    }
    if !app.cam.hd.on {
        return;
    }
    let w = want(app);
    let have = app.cam.hd.res.as_ref().map(|r| r.key == w).unwrap_or(false);
    let failed = app.cam.hd.failed.as_ref() == Some(&w);
    if !have && !failed && app.cam.hd.job.is_none() && !app.cam.computing && !app.cam.paths.is_empty() {
        start(app, w);
    }
    recolour(app);
}

fn hash_key(k: &RunKey) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    k.paths.hash(&mut h);
    format!("{:?}{:?}", k.bx, k.upto).hash(&mut h);
    h.finish()
}

fn start(app: &mut App, key: RunKey) {
    let (Some(c), Some(part)) = (crate::cam_ui::cam(app).cloned(), app.cam.part.clone()) else { return };
    let ci = match app.tab {
        crate::workspace::Tab::Cam(i) => i,
        _ => return,
    };
    // the setups before this one as the background build left them, then this one
    let mut built: Vec<(crate::cam::Cam, Part, Vec<Toolpath>)> = app.cam.earlier.iter().cloned().collect();
    built.push((c.clone(), (*part).clone(), app.cam.paths.clone()));
    let sel = crate::cam_jaws::input_bodies(&app.ws.cams, ci);
    let bodies: Vec<crate::kernel::BodyMesh> = hd::design_bodies(app.studio_bodies(c.studio), app.studio_doc(c.studio), &sel).into_iter().cloned().collect();
    let ask = Ask {
        bx: key.bx.map(|b| (DVec3::from(b[0]), DVec3::from(b[1]))),
        cell: None,
        upto_op: key.upto,
        spacing: None,
        // the editor draws it as one mesh: a bit lighter than the page
        target: 2e6,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    app.cam.hd.err = None;
    app.cam.hd.failed = None;
    app.cam.hd.job = Some((key, Instant::now(), rx));
    std::thread::spawn(move || {
        let refs: Vec<&crate::kernel::BodyMesh> = bodies.iter().collect();
        let r = hd::detail_of(&built, &refs, &ask, 0.0).map(|mut d| {
            d.deviations();
            d
        });
        let _ = tx.send(r);
    });
}

fn pack(c: [u8; 3]) -> u32 {
    c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16 | 0xff << 24
}

const CAP_RGB: [u8; 3] = [0x8a, 0x90, 0x98];
/// The stock's own faces, which no tool reached.
const STOCK_RGB: [u8; 3] = [0xc8, 0xa8, 0x78];
const FINISH_RGB: [u8; 3] = [0xc6, 0xcb, 0xd2];
/// Surfaces too far from the design to measure (more than 5 mm off).
const FAR_RGB: [u8; 3] = [0xb8, 0xb0, 0xa4];

/// Colour the surface for the colouring and range picked (again when they change).
fn recolour(app: &mut App) {
    let hd = &mut app.cam.hd;
    let Some(res) = &hd.res else {
        if hd.mesh.take().is_some() {
            app.cam.scene_dirty = true;
        }
        return;
    };
    let want = (hd.colour, hash_key(&res.key), hd.range_um.to_bits() as usize);
    if hd.mesh_for == Some(want) && hd.mesh.is_some() {
        return;
    }
    // the page export has it: try again next frame
    let Ok(d) = res.detail.try_lock() else { return };
    let range = (hd.range_um / 1000.0).max(1e-6);
    let n = d.mesh.pos.len();
    let mut verts = Vec::with_capacity(n);
    for i in 0..n {
        let by = d.mesh.by[i];
        let rgb = if by == CAP {
            CAP_RGB
        } else {
            match hd.colour {
                Colour::Finish => FINISH_RGB,
                Colour::Deviation => match d.dev.get(i).copied().filter(|x| x.is_finite()) {
                    Some(x) => hd::dev_rgb(x as f64 / range),
                    None if by == NONE => STOCK_RGB,
                    None => FAR_RGB,
                },
                Colour::Operation => match (d.label_of)(by) {
                    Some(k) => crate::cam_sim::PATH_COLOURS[k % crate::cam_sim::PATH_COLOURS.len()],
                    None => STOCK_RGB,
                },
            }
        };
        verts.push(ObjVertex { pos: d.mesh.pos[i], face: u32::MAX, normal: d.mesh.nrm[i], color: pack(rgb) });
    }
    hd.mesh = Some(Arc::new(ObjMesh { key: ObjMesh::next_key(), verts, indices: d.mesh.idx.clone(), edges: vec![], colored: true }));
    hd.mesh_for = Some(want);
    app.cam.scene_dirty = true;
}

/// The box the run covers, setup coordinates.
fn run_box(res: &Res) -> (DVec3, DVec3) {
    let (mut a, mut b) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for k in 0..8 {
        let p = res.rot * DVec3::new([res.lo.x, res.hi.x][k & 1], [res.lo.y, res.hi.y][(k >> 1) & 1], [res.lo.z, res.hi.z][(k >> 2) & 1]);
        a = a.min(p);
        b = b.max(p);
    }
    (a, b)
}

fn fit(app: &mut App) {
    if let Some(res) = &app.cam.hd.res {
        let (a, b) = run_box(res);
        app.camera.fit(a.as_vec3(), b.as_vec3());
        app.cam.scene_dirty = true;
    }
}

fn rgba(c: Color32, a: f32) -> [f32; 4] {
    crate::viewport::rgba(c, a)
}

/// The view while the high-detail result is shown: the surface, the box it covers, the work zero and the
/// spots read or gone to.
pub fn scene(app: &App) -> SceneData {
    let mut s = SceneData::default();
    let hd = &app.cam.hd;
    let to = |p: DVec3| p.as_vec3();
    if let (Some(m), Some(res)) = (&hd.mesh, &hd.res) {
        s.objects.push(ObjDraw {
            mesh: m.clone(),
            model: Mat4::from_mat3(res.rot.as_mat3()),
            color: [1.0; 4],
            hover_face: -1,
            hover_color: [0.0; 4],
            finish: 0.0,
            edge_color: [0.0; 4],
            edge_width: 0.0,
        });
        let (lo, hi) = run_box(res);
        let corner = |k: usize| to(DVec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][(k >> 2) & 1]));
        let col = rgba(Color32::from_rgb(0xc8, 0x8a, 0x3c), 0.7);
        for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
            s.line(corner(a), corner(b), 1.0, col);
        }
        let o = res.origin;
        let size = (app.camera.wpp() * 40.0) as f64;
        for (d, col) in [(DVec3::X, theme::vp::axis_x()), (DVec3::Y, theme::vp::axis_y()), (DVec3::Z, theme::vp::axis_z())] {
            s.lines_top.push(crate::render::LineInst { a: to(o).into(), b: to(o + d * size).into(), width: 2.5, bias: 0.0, color: rgba(col, 1.0) });
        }
    }
    if let Some(p) = hd.marker {
        s.point(to(p), 11.0, rgba(Color32::from_rgb(0xff, 0xd0, 0x30), 1.0));
    }
    if let Some((p, _)) = &hd.read {
        s.point(to(*p), 9.0, rgba(Color32::from_rgb(0x20, 0x20, 0x24), 1.0));
    }
    s
}

/// Clicks and box drags on the view while it is shown.
pub fn interact(app: &mut App, ui: &Ui, resp: &egui::Response, rect: egui::Rect) {
    let local = |p: Pos2| Vec2::new(p.x - rect.left(), p.y - rect.top());
    if app.cam.hd.boxing {
        if resp.drag_started_by(egui::PointerButton::Primary) {
            app.cam.hd.drag_from = resp.interact_pointer_pos();
        }
        if let (Some(a), Some(b)) = (app.cam.hd.drag_from, ui.input(|i| i.pointer.latest_pos())) {
            let r = egui::Rect::from_two_pos(a, b);
            ui.painter_at(rect).rect(
                r,
                2.0,
                Color32::from_rgba_unmultiplied(0xe0, 0x9a, 0x30, 30),
                Stroke::new(1.5, Color32::from_rgb(0xe0, 0x9a, 0x30)),
                egui::StrokeKind::Inside,
            );
            if resp.drag_stopped() {
                app.cam.hd.drag_from = None;
                app.cam.hd.boxing = false;
                if r.width() > 6.0 && r.height() > 6.0 {
                    box_from(app, egui::Rect::from_min_max(local(r.min).to_array().into(), local(r.max).to_array().into()));
                }
            }
        }
        return;
    }
    if resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            read_at(app, local(p));
        }
    }
}

/// The surface's points under a screen rectangle (view coordinates) set the zoom box: across what shows
/// there, through the whole depth.
fn box_from(app: &mut App, r: egui::Rect) {
    let Some(res) = &app.cam.hd.res else { return };
    let Ok(d) = res.detail.try_lock() else { return };
    let rot = res.rot.as_mat3();
    let (mut a, mut b) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for p in &d.mesh.pos {
        let q = rot * Vec3::from(*p);
        let s = app.camera.project(q);
        if r.contains(Pos2::new(s.x, s.y)) {
            a = a.min(q);
            b = b.max(q);
        }
    }
    let o = res.origin.as_vec3();
    drop(d);
    if !(a.x <= b.x) {
        app.flash("No surface under that box", ToastKind::Info);
        return;
    }
    let pad = Vec3::splat(0.05);
    let (lo, hi) = (a - o - pad, b - o + pad);
    let round = |v: Vec3| [v.x, v.y, v.z].map(|x| (x as f64 * 1000.0).round() / 1000.0);
    app.cam.hd.bx = Some([round(lo), round(hi)]);
    app.cam.hd.fit_next = true;
    app.cam.hd.marker = None;
}

/// Read the surface at a spot of the view: the nearest point drawn under the cursor.
fn read_at(app: &mut App, at: Vec2) {
    let Some(res) = &app.cam.hd.res else { return };
    let Ok(d) = res.detail.try_lock() else { return };
    let rot = res.rot.as_mat3();
    let back = app.camera.back;
    let mut best: Option<(f32, usize)> = None;
    for (i, p) in d.mesh.pos.iter().enumerate() {
        let q = rot * Vec3::from(*p);
        let s = app.camera.project(q);
        if (s - at).length_squared() < 25.0 {
            let depth = q.dot(back);
            if best.is_none_or(|b| depth > b.0) {
                best = Some((depth, i));
            }
        }
    }
    let Some((_, i)) = best else {
        app.cam.hd.read = None;
        return;
    };
    let q = rot.as_dmat3() * DVec3::from(d.mesh.pos[i].map(|x| x as f64));
    let w = q - res.origin;
    let by = d.mesh.by[i];
    let mut lines = vec![];
    if by == CAP {
        lines.push("Section (the box's side)".to_string());
    } else {
        match d.dev.get(i).copied().filter(|x| x.is_finite()) {
            Some(x) if x >= 0.0 => lines.push(format!("{:.1} µm left on", x * 1000.0)),
            Some(x) => lines.push(format!("{:.1} µm cut in", -x * 1000.0)),
            None => lines.push("Far from the design (not measured)".to_string()),
        }
        lines.push(match (d.label_of)(by).and_then(|k| res.labels.get(k)) {
            Some(l) => format!("Cut by {l}"),
            None => "Not cut (the stock's face)".to_string(),
        });
    }
    lines.push(format!("X {:.3}  Y {:.3}  Z {:.3}", w.x, w.y, w.z));
    app.cam.hd.read = Some((q, lines.join("\n")));
    app.cam.scene_dirty = true;
}

/// The label of the spot read, over the view.
pub fn overlay(app: &App, painter: &egui::Painter) {
    let Some((p, text)) = &app.cam.hd.read else { return };
    let s = app.camera.project(p.as_vec3());
    let at = painter.clip_rect().left_top() + egui::vec2(s.x, s.y);
    let font = egui::FontId::proportional(12.0);
    let g = painter.layout(text.clone(), font, theme::text(), 320.0);
    let size = g.size() + egui::vec2(14.0, 8.0);
    let mut r = egui::Rect::from_min_size(at + egui::vec2(12.0, -size.y - 6.0), size);
    // clear of the card on the right
    if r.right() > painter.clip_rect().right() - 310.0 {
        r = r.translate(egui::vec2(-size.x - 24.0, 0.0));
    }
    painter.rect(r, 6.0, theme::window(), Stroke::new(1.0, theme::border()), egui::StrokeKind::Inside);
    painter.galley(r.min + egui::vec2(7.0, 4.0), g, theme::text());
}

/// Go to a spot (work coordinates) and mark it.
fn go_to(app: &mut App, w: [f64; 3]) {
    let Some(res) = &app.cam.hd.res else { return };
    let p = DVec3::from(w) + res.origin;
    app.camera.target = p.as_vec3();
    app.camera.half_height = app.camera.half_height.min(4.0);
    app.cam.hd.marker = Some(p);
    app.cam.scene_dirty = true;
}

fn at_of(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

/// Write the page (with the playback of every setup's cuts): to a file the user picks, or with `play` to a
/// temporary file that then opens in the browser.
fn save_page(app: &mut App, play: bool) {
    let Some(res) = &app.cam.hd.res else { return };
    let Some(c) = crate::cam_ui::cam(app) else { return };
    let name: String = c.name.chars().map(|ch| if ch.is_ascii_alphanumeric() || "-_".contains(ch) { ch } else { '_' }).collect();
    let title = format!("{} · high detail", c.name);
    let detail = res.detail.clone();
    let (colour, range) = (app.cam.hd.colour.key(), app.cam.hd.range_um / 1000.0);
    let p = if play {
        let dir = std::env::temp_dir().join("rcad-high-detail");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            app.flash(format!("Could not make {}: {e}", dir.display()), ToastKind::Error);
            return;
        }
        dir.join(format!("{name} playback.html"))
    } else {
        let Some(p) = app.save_file_dialog("Web page", &["html", "htm"], format!("{name} high detail.html")) else { return };
        p
    };
    let (tx, rx) = std::sync::mpsc::channel();
    app.cam.hd.export = Some((play, rx));
    app.flash_info(if play { "Making the playback…" } else { "Saving the page…" }, None);
    std::thread::spawn(move || {
        let r = match detail.lock() {
            Ok(mut d) => hd::page(&mut d, &title, colour, range).and_then(|text| std::fs::write(&p, text).map_err(|e| e.to_string())).map(|_| p),
            Err(_) => Err("the result is gone".to_string()),
        };
        let _ = tx.send(r);
    });
}

/// The card at the view's right: what was run and how long it took, the colouring, the operation slider,
/// the zoom box, the worst spots and the page export.
pub fn card(app: &mut App, ui: &mut Ui, rect: egui::Rect) {
    if !app.cam.hd.on {
        return;
    }
    let w = 290.0_f32.min(rect.width() * 0.45);
    let top = rect.top() + 180.0;
    let room = egui::Rect::from_min_max(Pos2::new(rect.right() - 12.0 - w, top), Pos2::new(rect.right() - 12.0, (rect.bottom() - 24.0).max(top + 80.0)));
    // drags on the card stay off the view
    ui.interact(room, egui::Id::new("cam-hd-card-bg"), Sense::click_and_drag());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room));
    egui::Frame::new().fill(theme::window()).stroke(Stroke::new(1.0, theme::border())).corner_radius(10).inner_margin(Margin::same(10)).show(&mut child, |ui| {
        ui.set_width(w - 22.0);
        ui.set_max_width(w - 22.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("HIGH DETAIL").color(theme::muted()).size(11.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Close").clicked() {
                    app.cam.hd.on = false;
                    app.cam.hd.boxing = false;
                    app.cam.scene_dirty = true;
                }
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("cam-hd-card").max_height(room.height() - 44.0).show(ui, |ui| card_body(app, ui));
    });
}

fn card_body(app: &mut App, ui: &mut Ui) {
    ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(60.0);
    // status
    if let Some((_, t, _)) = &app.cam.hd.job {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Sweeping every move… {:.0} s", t.elapsed().as_secs_f64()));
        });
    } else if app.cam.computing {
        ui.label(RichText::new("Waiting for the toolpaths…").color(theme::muted()));
    }
    if let Some(e) = &app.cam.hd.err {
        ui.label(RichText::new(e).color(Color32::from_rgb(0xe0, 0x50, 0x50)));
    }
    let stale = app.cam.hd.res.as_ref().is_some_and(|r| r.key != want(app));
    if let Some(res) = &app.cam.hd.res {
        let s = &res.summary;
        let cell = s["cell_mm"].as_f64().unwrap_or(0.0) * 1000.0;
        let tris = s["triangles"].as_f64().unwrap_or(0.0) / 1e6;
        let secs = s["time_s"]["total"].as_f64().unwrap_or(0.0);
        let setups = s["setups"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" → ")).unwrap_or_default();
        ui.label(RichText::new(format!("{setups}\n{cell:.0} µm grid · {tris:.1} M triangles · {secs:.1} s")).color(theme::muted()).size(11.5));
        if stale {
            ui.label(RichText::new("Showing the last result while the new one runs").color(theme::muted()).size(11.0).italics());
        }
    }
    ui.add_space(6.0);
    // colouring
    ui.horizontal(|ui| {
        for (c, label, tip) in [
            (Colour::Finish, "Finish", "Plain metal, lit to show scallops and steps"),
            (Colour::Deviation, "Deviation", "Blue: stock left on; red: cut into the part; white: on the design"),
            (Colour::Operation, "Operation", "The operation that cut each spot"),
        ] {
            if ui.selectable_label(app.cam.hd.colour == c, label).on_hover_text(tip).clicked() {
                app.cam.hd.colour = c;
                app.cam.scene_dirty = true;
            }
        }
    });
    match app.cam.hd.colour {
        Colour::Deviation => {
            ui.horizontal(|ui| {
                ui.label("±");
                let r = ui.add(egui::Slider::new(&mut app.cam.hd.range_um, 2.0..=1000.0).logarithmic(true).suffix(" µm").max_decimals(0));
                r.on_hover_text("The deviation at full colour");
            });
            legend(ui, app.cam.hd.range_um);
        }
        Colour::Operation => {
            if let Some(res) = &app.cam.hd.res {
                for (k, l) in res.labels.iter().enumerate() {
                    let [r, g, b] = crate::cam_sim::PATH_COLOURS[k % crate::cam_sim::PATH_COLOURS.len()];
                    ui.horizontal(|ui| {
                        let (rr, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
                        ui.painter().rect_filled(rr, 2.0, Color32::from_rgb(r, g, b));
                        ui.label(RichText::new(l).size(11.5));
                    });
                }
            }
        }
        Colour::Finish => {}
    }
    ui.add_space(6.0);
    // stop before an operation of this setup
    let ops: Vec<(u64, String)> = {
        let mut seen = vec![];
        for tp in &app.cam.paths {
            if !tp.moves.is_empty() && !seen.iter().any(|(id, _)| *id == tp.op) {
                let name = crate::cam_ui::cam(app).and_then(|c| c.op(tp.op)).map(|o| o.name.clone()).unwrap_or_default();
                seen.push((tp.op, name));
            }
        }
        seen
    };
    if !ops.is_empty() {
        let n = ops.len();
        let mut k = app.cam.hd.upto.and_then(|u| ops.iter().position(|o| o.0 == u)).unwrap_or(n) as f64;
        let text = if k as usize >= n {
            "After every operation".to_string()
        } else if k == 0.0 {
            format!("Before {} (only the setups before)", ops[0].1)
        } else {
            format!("After {}", ops[k as usize - 1].1)
        };
        ui.label(RichText::new("Up to").color(theme::muted()).size(11.0));
        let r = ui.add(egui::Slider::new(&mut k, 0.0..=n as f64).step_by(1.0).show_value(false));
        ui.label(RichText::new(text).size(11.5));
        let upto = if (k as usize) < n { Some(ops[k as usize].0) } else { None };
        if upto != app.cam.hd.upto && !r.dragged() {
            app.cam.hd.upto = upto;
        }
        if r.drag_stopped() {
            app.cam.hd.upto = upto;
        }
    }
    ui.add_space(6.0);
    // the zoom box
    ui.horizontal(|ui| {
        let tip = "Drag a box over the view: the simulation runs again in it, at a finer grid";
        if ui.selectable_label(app.cam.hd.boxing, "Zoom box…").on_hover_text(tip).clicked() {
            app.cam.hd.boxing = !app.cam.hd.boxing;
        }
        if app.cam.hd.bx.is_some() && ui.button("Whole part").clicked() {
            app.cam.hd.bx = None;
            app.cam.hd.fit_next = true;
            app.cam.hd.marker = None;
        }
        if ui.button("Fit").on_hover_text("Fit the view to the result").clicked() {
            fit(app);
        }
        let busy = app.cam.hd.export.is_some();
        if ui
            .add_enabled(!busy, egui::Button::new(if busy { "Making…" } else { "Play" }))
            .on_hover_text("Watch every setup's cuts, one after the other, swept at micrometres on the graphics card (opens in the browser)")
            .clicked()
        {
            save_page(app, true);
        }
    });
    if app.cam.hd.boxing {
        ui.label(RichText::new("Drag over the part (right drag still turns the view)").color(theme::muted()).size(11.0));
    }
    if let Some(b) = app.cam.hd.bx {
        ui.label(RichText::new(format!("Box X {:.2}…{:.2}  Y {:.2}…{:.2}  Z {:.2}…{:.2}", b[0][0], b[1][0], b[0][1], b[1][1], b[0][2], b[1][2])).color(theme::muted()).size(11.0));
    }
    ui.label(RichText::new("Click the surface to read it").color(theme::muted()).size(11.0));
    // results
    let Some(s) = app.cam.hd.res.as_ref().map(|r| r.summary.clone()) else { return };
    ui.add_space(8.0);
    ui.separator();
    let mut go: Option<[f64; 3]> = None;
    if let Some(g) = s.get("largest_gouge").filter(|g| !g.is_null()) {
        let op = g["operation"].as_str().unwrap_or("");
        if ui
            .link(RichText::new(format!("Largest cut-in {:.1} µm", g["um"].as_f64().unwrap_or(0.0))).color(Color32::from_rgb(0xe0, 0x50, 0x50)))
            .on_hover_text(format!("By {op}: go there"))
            .clicked()
        {
            go = at_of(&g["at"]);
        }
    } else {
        ui.label("Nothing cut into the part");
    }
    if let Some(m) = s.get("most_stock_left").filter(|g| !g.is_null()) {
        if ui
            .link(RichText::new(format!("Most stock left {:.1} µm", m["um"].as_f64().unwrap_or(0.0))).color(Color32::from_rgb(0x40, 0x80, 0xe0)))
            .on_hover_text("Go there")
            .clicked()
        {
            go = at_of(&m["at"]);
        }
    }
    let o = &s["overall"];
    ui.label(
        RichText::new(format!(
            "Of the design's surface: {}% within 10 µm, {}% within 50 µm, {}% over 50 µm left, {}% cut in",
            o["within_10um_pct"], o["within_50um_pct"], o["over_50um_pct"], o["cut_in_pct"]
        ))
        .size(11.5),
    );
    if let Some(faces) = s["faces"].as_array().filter(|f| !f.is_empty()) {
        ui.add_space(4.0);
        ui.label(RichText::new("Worst faces").color(theme::muted()).size(11.0));
        for f in faces.iter().take(10) {
            let (mn, mx) = (f["min_um"].as_f64().unwrap_or(0.0), f["max_um"].as_f64().unwrap_or(0.0));
            let kind = f["kind"].as_str().unwrap_or("face");
            let area = f["area_mm2"].as_f64().unwrap_or(0.0);
            let area = if area >= 10.0 { format!("{area:.0}") } else { format!("{area:.2}") };
            let (text, at) = if f["intended_cut_um"].is_number() {
                (format!("{kind} {area} mm²: cut {} µm on purpose", f["intended_cut_um"]), &f["min_at"])
            } else if -mn * 4.0 > mx {
                (format!("{kind} {area} mm²: {:.1} µm cut in", -mn), &f["min_at"])
            } else {
                (format!("{kind} {area} mm²: {mx:.1} µm left"), &f["max_at"])
            };
            if ui.link(RichText::new(text).size(11.5)).clicked() {
                go = at_of(at);
            }
        }
    }
    if let Some(at) = go {
        go_to(app, at);
    }
    ui.add_space(8.0);
    let busy = app.cam.hd.export.is_some();
    if ui
        .add_enabled(!busy, egui::Button::new(if busy { "Saving…" } else { "Save as web page…" }))
        .on_hover_text("One .html with this result and a playback of the cuts, for any browser")
        .clicked()
    {
        save_page(app, false);
    }
}

/// The deviation colour key: cut in (red) to left on (blue).
fn legend(ui: &mut Ui, range_um: f64) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 12.0), Sense::hover());
    let n = 48;
    for i in 0..n {
        let x = -1.0 + 2.0 * (i as f64 + 0.5) / n as f64;
        let [cr, cg, cb] = hd::dev_rgb(x);
        let a = r.left() + r.width() * i as f32 / n as f32;
        ui.painter().rect_filled(egui::Rect::from_min_max(Pos2::new(a, r.top()), Pos2::new(a + r.width() / n as f32 + 0.5, r.bottom())), 0.0, Color32::from_rgb(cr, cg, cb));
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{range_um:.0} µm cut in")).size(10.5).color(theme::muted()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("{range_um:.0} µm left")).size(10.5).color(theme::muted()));
        });
    });
}
