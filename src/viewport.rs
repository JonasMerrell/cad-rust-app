//! The 3D viewport: navigation, scene assembly, picking and model-mode overlays.

use std::sync::Arc;

use egui::{Color32, Pos2, Sense, Stroke, Ui};
use glam::{DVec2, DVec3, Vec2, Vec3};

use crate::app::{App, Measure};
use crate::doc::{Op, OriginPlane, Ref};
use crate::regions::find_regions;
use crate::render::{SceneData, ViewportCallback};
use crate::sketch::{Frame, Geom};
use crate::theme::{to_rgba, vp};

pub struct Nav {
    pub orbit: bool,
    pub moved: f32,
    pub last: Pos2,
    pub button: egui::PointerButton,
}

pub fn rgba(c: Color32, a: f32) -> [f32; 4] {
    to_rgba(c, a)
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    if app.viewport_rect != rect {
        app.viewport_rect = rect;
        app.scene_dirty = true;
    }
    app.camera.size = Vec2::new(rect.width().max(1.0), rect.height().max(1.0));
    paint_background(ui.painter(), rect, app.realistic);

    let free = app.sketch.is_none() && app.hover.is_none() && app.pencil.is_none();
    navigate(app, ui, &resp, free);
    let local = |p: Pos2| Vec2::new(p.x - rect.min.x, p.y - rect.min.y);

    // hover + clicks; the section handles come first
    let pointer = resp.hover_pos();
    // the edited feature's handles (extrude depth, chamfer distance, …) come before the section's
    let on_handles = app.sketch.is_none()
        && app.pencil.is_none()
        && (crate::feature_handles::input(app, ui, &resp, rect) || crate::section_gizmo::input(app, ui, &resp, rect, crate::section_gizmo::studio_bounds(app)));
    if on_handles {
        if app.hover.is_some() {
            app.hover = None;
            app.scene_dirty = true;
        }
    } else if app.sketch.is_some() {
        crate::sketcher::viewport_input(app, ui, &resp, rect);
    } else if app.pencil.is_some() {
        app.notes.hover = None;
        crate::notes::input(app, ui, &resp, rect);
    } else if app.nav.is_none() {
        // note pins sit above the model
        let pin = pointer.filter(|_| app.measure.is_none()).and_then(|p| crate::notes::pin_under(app, rect, p));
        app.notes.hover = pin;
        let hit = pointer.filter(|_| !crate::home::hide_hover(app) && pin.is_none()).and_then(|p| pick(app, local(p)));
        // a row hovered in the feature dialog's selection list lights up its item
        let shown = app.dialog.as_ref().and_then(|d| d.hover_row.clone()).or_else(|| hit.clone());
        if shown != app.hover {
            app.hover = shown;
            app.scene_dirty = true;
        }
        if pin.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked_by(egui::PointerButton::Primary) {
            let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
            if let Some(id) = pin {
                crate::notes::open(app, id);
            } else if app.notes.adding && app.measure.is_none() && app.dialog.is_none() {
                crate::notes::click(app, hit);
            } else {
                click(app, hit, add);
            }
        }
    }
    if resp.secondary_clicked() {
        if let Some(p) = pointer {
            app.context_menu = Some((p, app.hover.clone()));
        }
    }

    update_measure(app);
    if app.scene_dirty {
        app.scene_dirty = false;
        let mut s = build_scene(app);
        s.version = app.scene.version.wrapping_add(1);
        app.scene = Arc::new(s);
    }

    let ppp = ui.ctx().pixels_per_point();
    let clip = app.section.map(|s| s.clip()).unwrap_or([0.0; 4]);
    let cb = ViewportCallback {
        scene: app.scene.clone(),
        view_proj: app.camera.view_proj(),
        eye_dir: app.camera.back,
        clip,
        size_px: [rect.width() * ppp, rect.height() * ppp],
        pixels_per_point: ppp,
        realistic: app.realistic,
    };
    ui.painter().add(eframe::egui_wgpu::Callback::new_paint_callback(rect, cb));

    // 2D overlays
    let painter = ui.painter_at(rect);
    if app.sketch.is_some() {
        crate::sketcher::overlay(app, ui, &painter, rect);
    } else {
        model_overlay(app, &painter, rect);
        if !crate::notes::capturing(app) {
            crate::section_gizmo::paint(app, ui, &painter, rect, crate::section_gizmo::studio_bounds(app));
            crate::feature_handles::paint(app, ui, &painter, rect);
        }
        if app.measure.is_none() {
            crate::notes::paint(app, ui, &painter, rect);
        }
        crate::notes::paint_pencil(app, ui, &painter, rect);
    }
    // the picture for Claude shows the model and the drawing, not the view's controls
    if !crate::notes::capturing(app) {
        view_cube(app, ui, rect);
        view_tools(app, ui, rect);
    }
    if app.sketch.is_none() {
        measure_window(app, ui, rect);
    }
    if let Some(n) = app.isolated_parts().map(|b| b.len()) {
        if isolation_banner(ui, rect, &format!("Isolated: {n} part{}", if n == 1 { "" } else { "s" })) {
            app.end_isolation();
        }
    }
    context_menu(app, ui);
}

/// The note at the top of the viewport while isolating; true when Exit isolate is clicked.
pub fn isolation_banner(ui: &Ui, rect: egui::Rect, text: &str) -> bool {
    let pal = crate::theme::pal();
    let mut exit = false;
    egui::Area::new(egui::Id::new("isolation-banner"))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(egui::pos2(rect.center().x, rect.top() + 10.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::new().fill(pal.panel).stroke(Stroke::new(1.0, pal.active_stroke)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(crate::icons::image("isolate", 14.0).tint(pal.active_text));
                    ui.label(egui::RichText::new(text).size(12.0).color(pal.text));
                    if ui.button(egui::RichText::new("Exit isolate").size(12.0)).on_hover_text("Show everything again (Esc or I)").clicked() {
                        exit = true;
                    }
                });
            });
        });
    exit
}

/// Viewport background: a soft vertical gradient.
pub fn paint_background(painter: &egui::Painter, rect: egui::Rect, realistic: bool) {
    let mut m = egui::Mesh::default();
    // a photo-studio sweep for realistic mode
    let (a, b) = if realistic {
        if crate::theme::is_dark() { (egui::Color32::from_rgb(0x3a, 0x3f, 0x47), egui::Color32::from_rgb(0x16, 0x18, 0x1c)) } else { (egui::Color32::from_rgb(0xf4, 0xf5, 0xf7), egui::Color32::from_rgb(0xb8, 0xbd, 0xc4)) }
    } else {
        (vp::background(), vp::background_2())
    };
    m.colored_vertex(rect.left_top(), a);
    m.colored_vertex(rect.right_top(), a);
    m.colored_vertex(rect.right_bottom(), b);
    m.colored_vertex(rect.left_bottom(), b);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(m));
}

/// Mouse and touch navigation. `free_drag`: a primary drag here would do nothing
/// else, so on a phone one finger orbits (two fingers pan and pinch-zoom).
pub fn navigate(app: &mut App, ui: &Ui, resp: &egui::Response, free_drag: bool) {
    let rect = resp.rect;
    if let Some(mt) = ui.input(|i| i.multi_touch()) {
        if resp.contains_pointer() || rect.contains(mt.center_pos) {
            app.nav = None;
            if mt.translation_delta != egui::Vec2::ZERO {
                app.camera.pan(mt.translation_delta.x, mt.translation_delta.y);
                app.scene_dirty = true;
                app.asm.scene_dirty = true;
            }
            // zoom_delta below handles the pinch
        }
    }
    let (pos, scroll, pinch) = ui.input(|i| (i.pointer.hover_pos(), i.smooth_scroll_delta.y, i.zoom_delta()));
    // the feature dialog and the sketch's dimension box float over the viewport; scrolling their
    // lists or stepping their values with the wheel must not zoom
    let over_dialog = |p: Pos2| ui.ctx().layer_id_at(p).map(|l| l.id).is_some_and(|id| id == egui::Id::new("feature-dialog") || id == egui::Id::new("dim-edit"));
    if let Some(p) = pos {
        if rect.contains(p) && !over_dialog(p) {
            let local = Vec2::new(p.x - rect.min.x, p.y - rect.min.y);
            if scroll.abs() > 0.0 {
                app.camera.zoom_at(local, (scroll * 0.0035).exp());
                app.scene_dirty = true;
            }
            if (pinch - 1.0).abs() > 1e-4 {
                app.camera.zoom_at(local, pinch);
                app.scene_dirty = true;
            }
        }
    }
    let (down_sec, down_mid, shift, delta, latest) = ui.input(|i| {
        (i.pointer.button_down(egui::PointerButton::Secondary), i.pointer.button_down(egui::PointerButton::Middle), i.modifiers.shift, i.pointer.delta(), i.pointer.latest_pos())
    });
    let touches = ui.input(|i| i.any_touches());
    if app.nav.is_none() && (app.phone || touches) && free_drag && resp.drag_started_by(egui::PointerButton::Primary) && ui.input(|i| i.multi_touch().is_none()) {
        app.nav = Some(Nav { orbit: true, moved: 0.0, last: latest.unwrap_or_default(), button: egui::PointerButton::Primary });
    }
    if app.nav.is_none() && (resp.drag_started_by(egui::PointerButton::Secondary) || resp.drag_started_by(egui::PointerButton::Middle)) {
        let button = if down_mid { egui::PointerButton::Middle } else { egui::PointerButton::Secondary };
        app.nav = Some(Nav { orbit: button == egui::PointerButton::Secondary && !shift, moved: 0.0, last: latest.unwrap_or_default(), button });
    }
    if let Some(n) = &mut app.nav {
        let still = match n.button {
            egui::PointerButton::Middle => down_mid,
            egui::PointerButton::Primary => ui.input(|i| i.pointer.primary_down() && i.multi_touch().is_none()),
            _ => down_sec,
        };
        if !still {
            app.nav = None;
        } else if delta != egui::Vec2::ZERO {
            n.moved += delta.length();
            if n.orbit {
                app.camera.orbit(delta.x, delta.y);
            } else {
                app.camera.pan(delta.x, delta.y);
            }
            app.scene_dirty = true;
            ui.ctx().set_cursor_icon(if n.orbit { egui::CursorIcon::AllScroll } else { egui::CursorIcon::Grabbing });
        }
    }
}

// ---------------------------------------------------------------- picking

/// What is under the cursor in model mode.
pub fn pick(app: &App, s: Vec2) -> Option<Ref> {
    let cam = &app.camera;
    let px = 7.0;
    let to_screen = |p: DVec3| cam.project(p.as_vec3());
    let seg_px = |a: Vec2, b: Vec2| {
        let d = b - a;
        let t = if d.length_squared() < 1e-9 { 0.0 } else { ((s - a).dot(d) / d.length_squared()).clamp(0.0, 1.0) };
        (a + d * t - s).length()
    };
    let rolled = rolled_ids(app);
    // sketch points (for holes etc.)
    let mut best: Option<(f32, Ref)> = None;
    for f in &app.doc.features {
        if app.feature_hidden(f) || rolled.contains(&f.id) {
            continue;
        }
        if let Op::Sketch { sketch, frame, .. } = &f.op {
            for p in &sketch.points {
                let w = frame.to_world(p.v());
                let d = (to_screen(w) - s).length();
                if d < px && best.as_ref().map(|b| d < b.0).unwrap_or(true) && section_keeps(app, w) && (app.xray || !occluded(app, w)) {
                    best = Some((d, Ref::SketchPoint { sketch: f.id, point: p.id }));
                }
            }
        }
    }
    if let Some((_, r)) = best {
        return Some(r);
    }
    // model vertices (edge ends), while measuring
    if app.measure.is_some() {
        let mut best: Option<(f32, DVec3)> = None;
        for b in app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)) {
            for e in &b.edges {
                for p in [e.pts.first(), e.pts.last()].into_iter().flatten() {
                    let w = Vec3::from(*p).as_dvec3();
                    let d = (to_screen(w) - s).length();
                    if d < px * 1.2 && best.map(|b| d < b.0).unwrap_or(true) && section_keeps(app, w) && (app.xray || !occluded(app, w)) {
                        best = Some((d, w));
                    }
                }
            }
        }
        if let Some((_, w)) = best {
            return Some(Ref::Vertex { point: w.into() });
        }
    }
    // model edges: the nearest one on screen that no face hides
    let mut near: Vec<(f32, DVec3, Ref)> = vec![];
    for b in app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)) {
        for e in &b.edges {
            let pts: Vec<Vec2> = e.pts.iter().map(|p| cam.project(Vec3::from(*p))).collect();
            for (k, w) in pts.windows(2).enumerate() {
                let d = seg_px(w[0], w[1]);
                if d < px * 0.85 {
                    // the 3D point under the cursor (the view is orthographic, so the screen parameter carries over)
                    let dd = w[1] - w[0];
                    let t = if dd.length_squared() < 1e-9 { 0.0 } else { ((s - w[0]).dot(dd) / dd.length_squared()).clamp(0.0, 1.0) };
                    let (p0, p1) = (Vec3::from(e.pts[k]).as_dvec3(), Vec3::from(e.pts[k + 1]).as_dvec3());
                    near.push((d, p0 + (p1 - p0) * t as f64, Ref::Edge { point: e.mid, name: Default::default() }));
                }
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    // nothing the section view cut away
    if let Some((_, _, r)) = near.into_iter().find(|(_, p, _)| section_keeps(app, *p) && (app.xray || !occluded(app, *p))) {
        return Some(r);
    }
    // curve features
    let mut best: Option<(f32, Ref)> = None;
    for c in app.result.curves.iter().filter(|c| !curve_hidden(app, c.feature)) {
        let pts: Vec<Vec2> = c.pts.iter().map(|p| cam.project(Vec3::from(*p))).collect();
        for w in pts.windows(2) {
            let d = seg_px(w[0], w[1]);
            if d < px * 0.85 && best.as_ref().map(|b| d < b.0).unwrap_or(true) {
                best = Some((d, Ref::Curve { feature: c.feature }));
            }
        }
    }
    if let Some((_, r)) = best {
        return Some(r);
    }
    // sketch curves, again skipping the ones behind the part
    let mut near: Vec<(f32, DVec3, Ref)> = vec![];
    for f in &app.doc.features {
        if app.feature_hidden(f) || rolled.contains(&f.id) {
            continue;
        }
        if let Op::Sketch { sketch, frame, .. } = &f.op {
            for c in &sketch.curves {
                let world: Vec<DVec3> = sketch.tessellate(c, 2.0).iter().map(|p| frame.to_world(*p)).collect();
                let pts: Vec<Vec2> = world.iter().map(|p| to_screen(*p)).collect();
                for (k, w) in pts.windows(2).enumerate() {
                    let d = seg_px(w[0], w[1]);
                    if d < px * 0.7 {
                        let dd = w[1] - w[0];
                        let t = if dd.length_squared() < 1e-9 { 0.0 } else { ((s - w[0]).dot(dd) / dd.length_squared()).clamp(0.0, 1.0) };
                        near.push((d, world[k] + (world[k + 1] - world[k]) * t as f64, Ref::SketchCurve { sketch: f.id, curve: c.id }));
                    }
                }
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    // nothing the section view cut away
    if let Some((_, _, r)) = near.into_iter().find(|(_, p, _)| section_keeps(app, *p) && (app.xray || !occluded(app, *p))) {
        return Some(r);
    }
    // faces, regions and planes by depth along the view ray
    let (o, d) = cam.ray(s);
    let (o, d) = (o.as_dvec3(), d.as_dvec3());
    let mut best: Option<(f64, Ref)> = None;
    fn consider(best: &mut Option<(f64, Ref)>, t: f64, r: Ref) {
        if t > 0.0 && best.as_ref().map(|b| t < b.0).unwrap_or(true) {
            *best = Some((t, r));
        }
    }
    if !app.xray {
        for b in app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)) {
            for (ti, tri) in b.indices.chunks(3).enumerate() {
                let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
                if let Some(t) = ray_tri(o, d, v(tri[0]), v(tri[1]), v(tri[2])) {
                    if section_keeps(app, o + d * t) {
                        let fi = b.tri_face[ti] as usize;
                        let fa = &b.faces[fi];
                        consider(&mut best, t, Ref::Face { point: (o + d * t).into(), normal: fa.normal, name: Default::default() });
                    }
                }
            }
        }
    }
    for f in &app.doc.features {
        if app.feature_hidden(f) || rolled.contains(&f.id) {
            continue;
        }
        if let Op::Sketch { sketch, frame, .. } = &f.op {
            if let Some((t, p)) = ray_plane(o, d, frame) {
                for r in find_regions(sketch) {
                    if r.contains(p) {
                        // regions sit on faces; prefer them on ties
                        consider(&mut best, t - 1e-3, Ref::Region { sketch: f.id, point: r.sample.into() });
                        break;
                    }
                }
            }
        }
    }
    // origin planes only when nothing else is under the cursor
    if best.is_some() {
        return best.map(|b| b.1);
    }
    let size = plane_size(app) as f64;
    for p in OriginPlane::ALL {
        if app.default_hidden(p.name().trim_end_matches(" plane")) {
            continue;
        }
        let fr = p.frame();
        if let Some((t, l)) = ray_plane(o, d, &fr) {
            // the planes are centred on the origin
            if l.x.abs() <= size / 2.0 && l.y.abs() <= size / 2.0 {
                consider(&mut best, t + 1e-3, Ref::OriginPlane { plane: p });
            }
        }
    }
    for f in &app.doc.features {
        if let (Op::Plane { .. }, Some(fr)) = (&f.op, app.result.frames.get(&f.id)) {
            if app.feature_hidden(f) || rolled.contains(&f.id) {
                continue;
            }
            if let Some((t, l)) = ray_plane(o, d, fr) {
                if l.x.abs() <= size / 2.0 && l.y.abs() <= size / 2.0 {
                    consider(&mut best, t + 1e-3, Ref::FeaturePlane { feature: f.id });
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// The nearest shown face under screen point `s`: depth along the (normalised) view ray, body and
/// face index.
pub fn face_hit(app: &App, s: Vec2) -> Option<(f64, crate::doc::BodyId, usize)> {
    let (o, d) = app.camera.ray(s);
    let (o, d) = (o.as_dvec3(), d.as_dvec3().normalize());
    let mut best: Option<(f64, crate::doc::BodyId, usize)> = None;
    for b in app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)) {
        for (ti, tri) in b.indices.chunks(3).enumerate() {
            let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
            if let Some(t) = ray_tri(o, d, v(tri[0]), v(tri[1]), v(tri[2])) {
                if best.is_none_or(|x| t < x.0) && section_keeps(app, o + d * t) {
                    best = Some((t, b.id, b.tri_face[ti] as usize));
                }
            }
        }
    }
    best
}

/// Whether a face of a shown body lies in front of model point `p` (an edge point behind the part).
pub fn occluded(app: &App, p: DVec3) -> bool {
    let cam = &app.camera;
    let (o, d) = cam.ray(cam.project(p.as_vec3()));
    let (o, d) = (o.as_dvec3(), d.as_dvec3().normalize());
    let depth = (p - o).dot(d);
    // faces that end at the edge meet the ray at its own depth: allow a few pixels of slack for tessellation
    let (lo, hi) = app.model_bounds();
    let slack = (cam.wpp() as f64 * 3.0).max((hi - lo).length() * 1e-4);
    for b in app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)) {
        for tri in b.indices.chunks(3) {
            let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
            if let Some(t) = ray_tri(o, d, v(tri[0]), v(tri[1]), v(tri[2])) {
                if t < depth - slack && section_keeps(app, o + d * t) {
                    return true;
                }
            }
        }
    }
    false
}

fn section_keeps(app: &App, p: DVec3) -> bool {
    app.section.map(|s| s.keeps(p)).unwrap_or(true)
}

pub fn ray_plane(o: DVec3, d: DVec3, fr: &Frame) -> Option<(f64, DVec2)> {
    let n = fr.normal();
    let den = d.dot(n);
    if den.abs() < 1e-9 {
        return None;
    }
    let t = (DVec3::from(fr.origin) - o).dot(n) / den;
    Some((t, fr.to_local(o + d * t)))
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

fn click(app: &mut App, hit: Option<Ref>, add: bool) {
    if let Some(m) = &mut app.measure {
        // clicks add to the measure (or take a pick back out); empty space starts over
        match hit {
            Some(r) => {
                if let Some(i) = m.picks.iter().position(|x| *x == r) {
                    m.picks.remove(i);
                } else {
                    m.picks.push(r)
                }
            }
            None => m.picks.clear(),
        }
        app.scene_dirty = true;
        return;
    }
    if app.dialog.is_some() {
        if let Some(r) = hit {
            crate::dialog::add_pick(app, r);
        }
        return;
    }
    match hit {
        Some(r) => {
            if let Some(i) = app.picks.iter().position(|x| *x == r) {
                app.picks.remove(i);
            } else {
                if !add && !can_multi(&app.picks, &r) {
                    app.picks.clear();
                }
                app.picks.push(r);
            }
        }
        None => app.picks.clear(),
    }
    app.scene_dirty = true;
}

/// Clicking adds to the selection (like the original) while the kinds are compatible.
fn can_multi(picks: &[Ref], r: &Ref) -> bool {
    let kind = |r: &Ref| std::mem::discriminant(r);
    picks.iter().all(|p| kind(p) == kind(r))
}

pub fn rolled_ids(app: &App) -> std::collections::HashSet<u64> {
    let rb = app.doc.rollback_index();
    app.doc.features.iter().enumerate().filter(|(i, f)| *i >= rb || f.suppressed).map(|(_, f)| f.id).collect()
}

/// A curve feature (helix) out of sight: hidden, or left out by the view filter or an isolation.
fn curve_hidden(app: &App, feature: u64) -> bool {
    app.doc.feature(feature).is_some_and(|f| app.feature_hidden(f))
}

pub fn plane_size(app: &App) -> f32 {
    let (lo, hi) = app.model_bounds();
    (((hi - lo).max_element() as f32) * 0.6).clamp(100.0, 1e5)
}

// ---------------------------------------------------------------- scene

/// The number badge colour of a measure pick, when `r` is one.
fn measure_color(app: &App, r: &Ref) -> Option<Color32> {
    let m = app.measure.as_ref()?;
    let i = m.picks.iter().position(|x| x == r)?;
    m.cache.as_ref()?.color(i)
}

fn is_picked(app: &App, r: &Ref) -> bool {
    app.picks.contains(r) || app.measure.as_ref().map(|m| m.picks.contains(r)).unwrap_or(false) || crate::dialog::field_refs(app).iter().any(|x| x == r)
}

fn build_scene(app: &App) -> SceneData {
    let mut s = SceneData::default();
    s.decals = app.decal_draws();
    let in_sketch = app.sketch.as_ref().map(|k| k.feature);
    let rolled = rolled_ids(app);
    let size = plane_size(app);

    // origin planes and axes
    for p in OriginPlane::ALL {
        let r = Ref::OriginPlane { plane: p };
        let fr = p.frame();
        let hov = app.hover.as_ref() == Some(&r);
        let picked = is_picked(app, &r);
        if (in_sketch.is_some() || app.default_hidden(p.name().trim_end_matches(" plane"))) && !picked {
            continue;
        }
        let col = if picked {
            vp::picked()
        } else if hov {
            vp::hover()
        } else {
            vp::plane()
        };
        let q = |x: f32, y: f32| (fr.to_world(DVec2::new(x as f64, y as f64))).as_vec3();
        let h = size / 2.0;
        let quad = [q(-h, -h), q(h, -h), q(h, h), q(-h, h)];
        s.quad(true, quad, rgba(col, if picked || hov { 0.22 } else { 0.045 }));
        let mut ring = quad.to_vec();
        ring.push(quad[0]);
        s.polyline(&ring, 1.2, rgba(col, if picked || hov { 0.95 } else { 0.45 }), false);
    }
    if !app.default_hidden("Origin") {
        let al = size * 0.45;
        s.line(Vec3::ZERO, Vec3::X * al, 1.6, rgba(vp::axis_x(), 0.8));
        s.line(Vec3::ZERO, Vec3::Y * al, 1.6, rgba(vp::axis_y(), 0.8));
        s.line(Vec3::ZERO, Vec3::Z * al, 1.6, rgba(vp::axis_z(), 0.8));
        s.point(Vec3::ZERO, 6.0, rgba(vp::geometry(), 0.9));
    }

    // plane features
    for f in &app.doc.features {
        if let (Op::Plane { .. }, Some(fr)) = (&f.op, app.result.frames.get(&f.id)) {
            if app.feature_hidden(f) || rolled.contains(&f.id) {
                continue;
            }
            let r = Ref::FeaturePlane { feature: f.id };
            let hov = app.hover.as_ref() == Some(&r);
            let picked = is_picked(app, &r) || app.dialog.as_ref().map(|d| d.feature == f.id).unwrap_or(false);
            let col = if picked {
                vp::picked()
            } else if hov {
                vp::hover()
            } else {
                vp::plane()
            };
            let h = (size / 2.0) as f64;
            let q = |x: f64, y: f64| fr.to_world(DVec2::new(x, y)).as_vec3();
            let quad = [q(-h, -h), q(h, -h), q(h, h), q(-h, h)];
            s.quad(true, quad, rgba(col, if picked || hov { 0.22 } else { 0.08 }));
            let mut ring = quad.to_vec();
            ring.push(quad[0]);
            s.polyline(&ring, 1.2, rgba(col, 0.7), false);
        }
    }

    // bodies
    let hover_face = match &app.hover {
        Some(Ref::Face { point, .. }) => Some(DVec3::from(*point)),
        _ => None,
    };
    let picked_faces: Vec<DVec3> = app
        .picks
        .iter()
        .chain(app.measure.iter().flat_map(|m| m.picks.iter()))
        .chain(crate::dialog::field_refs(app).iter())
        .filter_map(|r| if let Ref::Face { point, .. } = r { Some(DVec3::from(*point)) } else { None })
        .collect();
    // measured faces take their number's colour
    let measure_faces: Vec<(DVec3, Color32)> = app
        .measure
        .iter()
        .flat_map(|m| m.picks.iter())
        .filter_map(|r| if let Ref::Face { point, .. } = r { measure_color(app, r).map(|c| (DVec3::from(*point), c)) } else { None })
        .collect();
    let body_alpha = if app.xray || in_sketch.is_some() { 0.35 } else { 1.0 };
    // printability colouring: overhangs and thin walls, against the lowest point of all parts
    let floor = app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)).map(|b| b.bbox[0][2]).fold(f64::INFINITY, f64::min);
    for b in app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)) {
        let classes: Option<Vec<u8>> = (app.print_view && !b.surface).then(|| {
            app.print_cache.borrow_mut().entry(b.id).or_insert_with(|| crate::printing::classify(b, floor, app.print.overhang, app.print.min_wall)).clone()
        });
        let body_picked = is_picked(app, &Ref::Body { body: b.id });
        let body_hovered = app.hover.as_ref() == Some(&Ref::Body { body: b.id });
        let body_measured = measure_color(app, &Ref::Body { body: b.id });
        // which faces are highlighted
        let face_of = |p: DVec3| -> Option<usize> {
            let mut best = (f64::INFINITY, None);
            for (ti, tri) in b.indices.chunks(3).enumerate() {
                let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
                let d = crate::kernel::point_triangle_distance(p, v(tri[0]), v(tri[1]), v(tri[2]));
                if d < best.0 {
                    best = (d, Some(b.tri_face[ti] as usize));
                }
            }
            if best.0 < 1e-3 * (1.0 + p.length()) { best.1 } else { None }
        };
        let hov_f = hover_face.and_then(face_of);
        let picked_f: Vec<usize> = picked_faces.iter().filter_map(|p| face_of(*p)).collect();
        let measured_f: Vec<(usize, Color32)> = measure_faces.iter().filter_map(|(p, c)| face_of(*p).map(|f| (f, *c))).collect();
        let transparent = body_alpha < 1.0;
        let list_len = if transparent { s.transparent.len() } else { s.opaque.len() };
        let _ = list_len;
        let finish = if classes.is_some() { 0.0 } else { app.part_finish(b.id) };
        // glass is drawn see-through
        let transparent = transparent || (finish == 5.0);
        // hidden line: faces in the background colour hide the edges behind them; wireframe: no faces
        let mode = app.session.render_mode;
        for (ti, tri) in b.indices.chunks(3).enumerate() {
            if mode == 2 {
                break;
            }
            let fi = b.tri_face[ti] as usize;
            let col = if let Some((_, c)) = measured_f.iter().find(|x| x.0 == fi) {
                *c
            } else if let Some(c) = body_measured {
                c
            } else if body_picked || picked_f.contains(&fi) {
                vp::picked()
            } else if body_hovered || hov_f == Some(fi) {
                vp::hover()
            } else {
                match classes.as_ref().and_then(|c| c.get(ti)) {
                    Some(1) => egui::Color32::from_rgb(0xe0, 0x4f, 0x4f),
                    Some(2) => egui::Color32::from_rgb(0xa8, 0x55, 0xd8),
                    _ if mode == 1 => vp::background(),
                    _ => app.part_color(b.id),
                }
            };
            let list = if transparent { &mut s.transparent } else { &mut s.opaque };
            for &i in tri {
                let i = i as usize;
                list.push(crate::render::MeshVertex {
                    pos: [b.positions[3 * i], b.positions[3 * i + 1], b.positions[3 * i + 2]],
                    normal: [b.normals[3 * i], b.normals[3 * i + 1], b.normals[3 * i + 2]],
                    color: rgba(col, body_alpha),
                    finish,
                });
            }
        }
        for e in &b.edges {
            let r = Ref::Edge { point: e.mid, name: Default::default() };
            let hov = app.hover.as_ref() == Some(&r);
            let picked = is_picked(app, &r);
            let pc = measure_color(app, &r).unwrap_or(vp::picked());
            let (col, w) = if picked {
                (rgba(pc, 1.0), 3.0)
            } else if hov {
                (rgba(vp::hover(), 1.0), 3.0)
            } else {
                (rgba(vp::edge(), 1.0), 1.4)
            };
            let pts: Vec<Vec3> = e.pts.iter().map(|p| Vec3::from(*p)).collect();
            if picked {
                s.polyline(&pts, 10.0, rgba(pc, 0.28), true);
            }
            s.polyline(&pts, if picked { 3.8 } else { w }, col, picked || hov || app.xray || mode == 2);
        }
    }

    // sketches (the one being edited is drawn by the sketcher)
    for f in &app.doc.features {
        if Some(f.id) == in_sketch || app.feature_hidden(f) || rolled.contains(&f.id) {
            continue;
        }
        if let Op::Sketch { sketch, frame, .. } = &f.op {
            let sk_picked = is_picked(app, &Ref::FeaturePlane { feature: f.id });
            for r in find_regions(sketch) {
                let rr = Ref::Region { sketch: f.id, point: r.sample.into() };
                let hov = app.hover.as_ref().map(|h| matches!(h, Ref::Region { sketch, point } if *sketch == f.id && r.contains(DVec2::from(*point)))).unwrap_or(false);
                let picked = is_picked(app, &rr)
                    || app
                        .picks
                        .iter()
                        .chain(crate::dialog::field_refs(app).iter())
                        .any(|x| matches!(x, Ref::Region { sketch, point } if *sketch == f.id && r.contains(DVec2::from(*point))));
                let (col, a) = if picked {
                    (vp::picked(), 0.45)
                } else if hov {
                    (vp::hover(), 0.35)
                } else {
                    (vp::sketch(), 0.10)
                };
                // lift slightly towards the viewer so regions on faces stay visible
                let lift = frame.normal().as_vec3() * 0.01;
                for t in &r.tris {
                    let w = t.map(|p| frame.to_world(p).as_vec3() + lift);
                    s.tri(true, w, rgba(col, a));
                }
            }
            for c in &sketch.curves {
                let r = Ref::SketchCurve { sketch: f.id, curve: c.id };
                let hov = app.hover.as_ref() == Some(&r);
                let picked = is_picked(app, &r);
                let col = if picked || sk_picked {
                    vp::picked()
                } else if hov {
                    vp::hover()
                } else if c.construction {
                    vp::construction()
                } else {
                    vp::sketch()
                };
                let pts: Vec<Vec3> = sketch.tessellate(c, 1.0).iter().map(|p| frame.to_world(*p).as_vec3()).collect();
                if c.construction {
                    dashed(&mut s, &pts, 1.2, rgba(col, 0.9), app.camera.wpp() * 6.0);
                } else {
                    s.polyline(&pts, if hov || picked { 2.4 } else { 1.6 }, rgba(col, 1.0), hov || picked);
                }
            }
            for p in &sketch.points {
                let r = Ref::SketchPoint { sketch: f.id, point: p.id };
                let hov = app.hover.as_ref() == Some(&r);
                let picked = is_picked(app, &r);
                if hov || picked {
                    s.point(frame.to_world(p.v()).as_vec3(), 7.0, rgba(if picked { vp::picked() } else { vp::hover() }, 1.0));
                } else if !sketch.curves.iter().any(|c| matches!(c.geom, Geom::Circle { .. } | Geom::Arc { .. }) && crate::sketch::Sketch::curve_points(&c.geom)[0] == p.id) {
                    s.point(frame.to_world(p.v()).as_vec3(), 3.5, rgba(vp::sketch(), 0.9));
                }
            }
        }
    }

    // curve features (helices)
    for c in app.result.curves.iter().filter(|c| !curve_hidden(app, c.feature)) {
        let r = Ref::Curve { feature: c.feature };
        let col = if is_picked(app, &r) {
            vp::picked()
        } else if app.hover.as_ref() == Some(&r) {
            vp::hover()
        } else {
            vp::sketch()
        };
        let pts: Vec<Vec3> = c.pts.iter().map(|p| Vec3::from(*p)).collect();
        s.polyline(&pts, 2.0, rgba(col, 1.0), false);
    }

    // sketch curves picked as references
    if let Some(sess) = &app.sketch {
        crate::sketcher::scene(app, sess, &mut s);
    }

    // vertices: the hovered one and the measured ones
    for r in app.hover.iter().chain(app.measure.iter().flat_map(|m| m.picks.iter())) {
        if let Ref::Vertex { point } = r {
            let picked = is_picked(app, r);
            let pc = measure_color(app, r).unwrap_or(vp::picked());
            let p = DVec3::from(*point).as_vec3();
            if picked {
                s.point(p, 14.0, rgba(pc, 0.3));
            }
            s.point(p, if picked { 8.0 } else { 7.0 }, rgba(if picked { pc } else { vp::hover() }, 1.0));
        }
    }
    s
}

pub fn dashed(s: &mut SceneData, pts: &[Vec3], w: f32, col: [f32; 4], dash: f32) {
    let mut on = true;
    let mut left = dash;
    for win in pts.windows(2) {
        let (mut a, b) = (win[0], win[1]);
        let mut seg = (b - a).length();
        while seg > 1e-9 {
            let step = left.min(seg);
            let p = a + (b - a).normalize() * step;
            if on {
                s.lines_top.push(crate::render::LineInst { a: a.into(), b: p.into(), width: w, bias: 0.0, color: col });
            }
            a = p;
            seg -= step;
            left -= step;
            if left <= 1e-9 {
                on = !on;
                left = dash;
            }
        }
    }
}

// ---------------------------------------------------------------- overlays

fn model_overlay(app: &mut App, painter: &egui::Painter, rect: egui::Rect) {
    let cam = app.camera.clone();
    let to_screen = |p: DVec3| {
        let v = cam.project(p.as_vec3());
        Pos2::new(rect.min.x + v.x, rect.min.y + v.y)
    };
    // sketch dimensions on the model
    if app.show_dims {
        let rolled = rolled_ids(app);
        for f in &app.doc.features {
            if app.feature_hidden(f) || rolled.contains(&f.id) {
                continue;
            }
            if let Op::Sketch { sketch, frame, .. } = &f.op {
                crate::sketcher::draw_dims(app, sketch, frame, painter, rect, None, None);
            }
        }
    }
    if let Some(m) = &app.measure {
        if let Some(c) = &m.cache {
            crate::measure::paint_overlay(painter, &c.report, &c.items, &to_screen);
        }
        for (a, b, l) in &m.kept {
            let (sa, sb) = (to_screen((*a).into()), to_screen((*b).into()));
            painter.line_segment([sa, sb], Stroke::new(1.2, vp::dim()));
            label_box(painter, sa + (sb - sa) / 2.0, l, vp::dim());
        }
    }
    // model-check problem being shown
    if let Some(at) = app.issue_focus {
        if app.result.issues.iter().any(|i| i.at == at) {
            let c = to_screen(DVec3::from(at));
            let t = painter.ctx().input(|i| i.time) as f32;
            let r = 14.0 + 4.0 * (t * 4.0).sin();
            painter.circle_stroke(c, r, Stroke::new(2.5, crate::theme::error()));
            painter.circle_filled(c, 3.0, crate::theme::error());
            if let Some(is) = app.result.issues.iter().find(|i| i.at == at) {
                label_box(painter, c + egui::vec2(0.0, -r - 14.0), &is.describe(), crate::theme::error());
            }
            painter.ctx().request_repaint();
        } else {
            app.issue_focus = None;
        }
    }
    // hover label
    if let (Some(h), Some(p)) = (&app.hover, painter.ctx().pointer_hover_pos()) {
        if rect.contains(p) && app.nav.is_none() {
            let text = hover_text(app, h);
            label_box(painter, p + egui::vec2(14.0, 18.0), &text, crate::theme::text());
        }
    }
}

fn hover_text(app: &App, r: &Ref) -> String {
    match r {
        Ref::Edge { point, .. } => {
            for b in &app.result.bodies {
                if let Some(e) = b.edges.iter().find(|e| e.mid == *point) {
                    let kind = if e.linear {
                        "line"
                    } else if e.circular {
                        "circle"
                    } else {
                        "curve"
                    };
                    return format!("{kind} edge · {}", app.doc.units.fmt_with(e.length));
                }
            }
            "edge".into()
        }
        Ref::Face { .. } => "face".into(),
        _ => r.describe(),
    }
}

pub fn label_box(painter: &egui::Painter, at: Pos2, text: &str, color: Color32) {
    let font = egui::FontId::proportional(12.0);
    let g = painter.layout_no_wrap(text.to_string(), font, color);
    let r = egui::Rect::from_center_size(at, g.size() + egui::vec2(12.0, 4.0));
    painter.rect(r, 5.0, crate::theme::label_bg(), Stroke::new(1.0, crate::theme::border()), egui::StrokeKind::Inside);
    painter.galley(r.min + egui::vec2(6.0, 2.0), g, color);
}

/// The view cube in the top-right corner of the viewport: click a face
/// for that standard view, the arrows turn the view by 90°, the small button
/// below goes back to isometric. Also draws the X/Y/Z triad.
pub fn view_cube(app: &mut App, ui: &Ui, rect: egui::Rect) {
    use crate::camera::StdView;
    let size = egui::vec2(150.0, 162.0);
    let origin = egui::pos2(rect.right() - size.x - 8.0, rect.top() + 8.0);
    let mut changed = false;
    egui::Area::new(egui::Id::new("view-cube")).order(egui::Order::Middle).fixed_pos(origin).show(ui.ctx(), |ui| {
        let (r, resp) = ui.allocate_exact_size(size, Sense::click());
        let p = ui.painter();
        let c = egui::pos2(r.center().x, r.top() + 70.0);
        let s = 30.0;
        let cam = &app.camera;
        let (right, up, back) = (cam.right(), cam.up, cam.back);
        let proj = |v: Vec3| c + egui::vec2(v.dot(right), -v.dot(up)) * s;
        let hover = resp.hover_pos();
        let pal = crate::theme::pal();

        // axes from the hidden back corner
        let o = Vec3::splat(-1.0);
        for (dir, col, l) in [(Vec3::X, vp::axis_x(), "X"), (Vec3::Y, vp::axis_y(), "Y"), (Vec3::Z, vp::axis_z(), "Z")] {
            let a = proj(o);
            let b = proj(o + dir * 2.7);
            p.line_segment([a, b], Stroke::new(1.6, col));
            p.text(b + (b - a).normalized() * 6.0, egui::Align2::CENTER_CENTER, l, egui::FontId::proportional(10.5), col);
        }

        let faces: [(Vec3, &str, StdView); 6] = [
            (Vec3::Z, "Top", StdView::Top),
            (-Vec3::Z, "Bottom", StdView::Bottom),
            (-Vec3::Y, "Front", StdView::Front),
            (Vec3::Y, "Back", StdView::Back),
            (Vec3::X, "Right", StdView::Right),
            (-Vec3::X, "Left", StdView::Left),
        ];
        let mut clicked_view = None;
        // edges and corners: the view looks along them (corners first, they are smallest)
        let mut spots: Vec<Vec3> = vec![];
        for x in [-1.0f32, 1.0] {
            for y in [-1.0f32, 1.0] {
                for z in [-1.0f32, 1.0] {
                    spots.push(Vec3::new(x, y, z));
                }
            }
        }
        for (a, b) in [(0usize, 1usize), (0, 2), (1, 2)] {
            for sa in [-1.0f32, 1.0] {
                for sb in [-1.0f32, 1.0] {
                    let mut v = Vec3::ZERO;
                    v[a] = sa;
                    v[b] = sb;
                    spots.push(v);
                }
            }
        }
        let spot = hover.and_then(|h| spots.iter().copied().filter(|d| d.normalize().dot(back) > 0.15).find(|d| proj(*d).distance(h) < if d.abs().min_element() > 0.5 { 7.0 } else { 6.5 }));
        let mut clicked_dir = None;
        for (n, label, view) in faces {
            let facing = n.dot(back);
            if facing <= 1e-3 {
                continue;
            }
            // two in-plane axes
            let (u, v) = if n.z.abs() > 0.5 {
                (Vec3::X, Vec3::Y)
            } else if n.x.abs() > 0.5 {
                (Vec3::Y, Vec3::Z)
            } else {
                (Vec3::X, Vec3::Z)
            };
            let pts: Vec<Pos2> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().map(|(a, b)| proj(n + u * *a + v * *b)).collect();
            let hovered = spot.is_none() && hover.map(|h| point_in_quad(h, &pts)).unwrap_or(false);
            let shade = 0.86 + 0.14 * facing;
            let (base, edge) =
                if crate::theme::is_dark() { (crate::theme::hex(0x46505d), crate::theme::hex(0x7a8696)) } else { (crate::theme::hex(0xeef1f5), crate::theme::hex(0x9aa5b2)) };
            let fill = if hovered { crate::theme::lerp(base, pal.accent, 0.35) } else { base.gamma_multiply(shade).to_opaque() };
            p.add(egui::Shape::convex_polygon(pts.clone(), fill, Stroke::new(1.0, edge)));
            if facing > 0.3 {
                let ctr = proj(n);
                let fs = 9.0 + 2.5 * facing;
                p.text(ctr, egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(fs), pal.text.gamma_multiply(0.45 + 0.55 * facing));
            }
            if hovered && resp.clicked() {
                clicked_view = Some(view);
            }
        }

        if let Some(d) = spot {
            let at = proj(d);
            p.circle_filled(at, 5.0, pal.accent);
            let tip = if d.abs().min_element() > 0.5 { "View from this corner" } else { "View from this edge" };
            egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::new("cube-spot"), egui::PopupAnchor::Pointer).show(|ui| ui.label(tip));
            if resp.clicked() {
                clicked_dir = Some(d.normalize());
            }
        }

        // rotate arrows: left/right turn about the screen up axis, up/down about the screen right axis
        let arrows = [
            (egui::vec2(-66.0, 0.0), 0.0f32, "Rotate left 90°", (up, 1.0f32)),
            (egui::vec2(66.0, 0.0), 180.0, "Rotate right 90°", (up, -1.0)),
            (egui::vec2(0.0, -64.0), 90.0, "Rotate up 90°", (right, 1.0)),
            (egui::vec2(0.0, 64.0), 270.0, "Rotate down 90°", (right, -1.0)),
        ];
        let mut turn = None;
        for (off, ang, tip, (axis, sign)) in arrows {
            let at = c + off;
            let hit = egui::Rect::from_center_size(at, egui::vec2(16.0, 16.0));
            let hov = hover.map(|h| hit.contains(h)).unwrap_or(false);
            let a = ang.to_radians();
            let d = egui::vec2(a.cos(), -a.sin());
            let n = egui::vec2(-d.y, d.x);
            let col = if hov { pal.accent } else { pal.muted.gamma_multiply(0.7) };
            p.add(egui::Shape::convex_polygon(vec![at - d * 5.0, at + d * 4.0 + n * 5.0, at + d * 4.0 - n * 5.0], col, Stroke::NONE));
            if hov {
                egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::new(tip), egui::PopupAnchor::Pointer).show(|ui| ui.label(tip));
                if resp.clicked() {
                    turn = Some((axis, sign));
                }
            }
        }

        // home (isometric) button
        let home = egui::Rect::from_center_size(egui::pos2(r.right() - 16.0, r.bottom() - 10.0), egui::vec2(20.0, 18.0));
        let hov = hover.map(|h| home.contains(h)).unwrap_or(false);
        if hov {
            p.rect_filled(home, 3.0, pal.panel_2);
        }
        crate::icons::image("isoView", 15.0).tint(if hov { pal.accent } else { pal.muted }).paint_at(ui, egui::Rect::from_center_size(home.center(), egui::vec2(15.0, 15.0)));
        if hov {
            egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::new("cube-home"), egui::PopupAnchor::Pointer).show(|ui| ui.label("Home: isometric view (0)"));
            if resp.clicked() {
                clicked_view = Some(StdView::Iso);
            }
        }

        if let Some(d) = clicked_dir {
            app.camera.set_orientation(d, Vec3::Z);
            changed = true;
        } else if let Some(v) = clicked_view {
            app.camera.set_view(v);
            changed = true;
        } else if let Some((axis, sign)) = turn {
            let q = glam::Quat::from_axis_angle(axis, sign * std::f32::consts::FRAC_PI_2);
            let (b, u) = (q * app.camera.back, q * app.camera.up);
            app.camera.set_orientation(b, u);
            changed = true;
        }
    });
    if changed {
        app.scene_dirty = true;
        app.asm.scene_dirty = true;
    }
}

fn point_in_quad(p: Pos2, q: &[Pos2]) -> bool {
    let mut sign = 0.0f32;
    for i in 0..q.len() {
        let a = q[i];
        let b = q[(i + 1) % q.len()];
        let cr = (b - a).x * (p - a).y - (b - a).y * (p - a).x;
        if cr.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = cr.signum();
        } else if cr.signum() != sign {
            return false;
        }
    }
    true
}

/// Vertical strip of view tools on the right edge of the Part Studio viewport:
/// section, X-ray, dimensions, measure, zoom to fit, views.
pub fn view_tools(app: &mut App, ui: &Ui, rect: egui::Rect) {
    let pal = crate::theme::pal();
    // below the view cube when there is room, else beside it, so it never covers the cube
    let below = rect.top() + 8.0 + 162.0 + 6.0;
    let pos = if rect.height() >= below - rect.top() + 300.0 {
        egui::pos2(rect.right() - 46.0, (rect.center().y - 120.0).max(below))
    } else {
        egui::pos2(rect.right() - 150.0 - 8.0 - 50.0, rect.top() + 8.0)
    };
    // the section's offset, right beside the tools while a section is on
    if let Some(sec) = app.section {
        egui::Area::new(egui::Id::new("section-offset")).order(egui::Order::Middle).pivot(egui::Align2::RIGHT_TOP).fixed_pos(egui::pos2(pos.x - 6.0, pos.y)).show(ui.ctx(), |ui| {
            egui::Frame::new().fill(pal.panel).stroke(Stroke::new(1.0, pal.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("Section · {}", sec.label())).size(12.0).color(pal.muted));
                    app.section_offset_ui(ui);
                    if ui.add(egui::Button::image(crate::icons::image("close", 14.0).tint(pal.text)).frame(false)).on_hover_text("End the section view").clicked() {
                        app.section = None;
                        app.scene_dirty = true;
                    }
                });
            });
        });
    }
    egui::Area::new(egui::Id::new("view-tools")).order(egui::Order::Middle).fixed_pos(pos).show(ui.ctx(), |ui| {
        egui::Frame::new()
            .fill(pal.panel)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(8)
            .shadow(ui.visuals().popup_shadow)
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.vertical(|ui| {
                    let btn = |ui: &mut Ui, icon: &str, tip: &str, on: bool| {
                        let fg = if on { pal.active_text } else { pal.text };
                        let mut b = egui::Button::image(crate::icons::image(icon, 18.0).tint(fg)).min_size(egui::vec2(28.0, 28.0));
                        if on {
                            b = b.fill(pal.active_fill).stroke(Stroke::new(1.0, pal.active_stroke));
                        }
                        ui.add(b).on_hover_text(tip)
                    };
                    let on = app.section.is_some();
                    let r = egui::containers::menu::MenuButton::from_button({
                        let fg = if on { pal.active_text } else { pal.text };
                        let mut b = egui::Button::image(crate::icons::image("section", 18.0).tint(fg)).min_size(egui::vec2(28.0, 28.0));
                        if on {
                            b = b.fill(pal.active_fill).stroke(Stroke::new(1.0, pal.active_stroke));
                        }
                        b
                    })
                    // stays open while choosing, so the offset below can be set straight away
                    .config(egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
                    .ui(ui, |ui| {
                        ui.set_min_width(230.0);
                        app.section_choices(ui);
                        if app.section.is_some() {
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("Offset");
                                app.section_offset_ui(ui);
                            });
                        }
                    });
                    r.0.on_hover_text("Section view");
                    if btn(ui, "xray", "See-through bodies (X-ray)", app.xray).clicked() {
                        app.xray = !app.xray;
                        app.scene_dirty = true;
                    }
                    let (tip, on) = match app.session.render_mode {
                        1 => ("Hidden line: click for wireframe", true),
                        2 => ("Wireframe: click for shaded", true),
                        _ => ("Shaded: click for hidden line", false),
                    };
                    if btn(ui, "display", tip, on).clicked() {
                        app.session.render_mode = (app.session.render_mode + 1) % 3;
                        app.scene_dirty = true;
                    }
                    let v = app.doc.view;
                    let tip = if v.hide_sketches { "All sketches hidden: click to show them (Shift+K)" } else { "Hide all sketches (Shift+K)" };
                    if btn(ui, "sketch", tip, v.hide_sketches).clicked() {
                        app.toggle_hide_sketches();
                    }
                    let tip = if v.hide_refs {
                        "Reference geometry hidden (origin, planes, helices): click to show it (Shift+P)"
                    } else {
                        "Hide reference geometry: the origin, planes and helices (Shift+P)"
                    };
                    if btn(ui, "planeSheet", tip, v.hide_refs).clicked() {
                        app.toggle_hide_refs();
                    }
                    if btn(ui, "dimension", "Show dimensions on the model", app.show_dims).clicked() {
                        app.show_dims = !app.show_dims;
                        app.scene_dirty = true;
                    }
                    if btn(ui, "measure", "Measure (M)", app.measure.is_some()).clicked() {
                        app.toggle_measure();
                    }
                    if btn(ui, "isolate", crate::app::ISOLATE_TIP, app.isolation.is_some()).clicked() {
                        app.toggle_isolate();
                    }
                    if btn(ui, "note", "Notes: click a face to pin a note to it; Claude sees them too (T)", app.notes.adding).clicked() {
                        crate::notes::toggle_adding(app);
                    }
                    if btn(ui, "pencil", "Pencil: draw on the part and send the drawing to Claude (P)", app.pencil.is_some()).clicked() {
                        crate::notes::toggle_pencil(app);
                    }
                    if btn(ui, "normal", "Normal to: look straight at the selected plane or face (N)", false).clicked() {
                        app.view_normal_to_selection();
                    }
                    if btn(ui, "printer", "Printability: overhangs in red, walls thinner than the limit in purple (limits in 3D printing settings)", app.print_view).clicked() {
                        app.print_view = !app.print_view;
                        if app.print_view {
                            app.measure = None;
                        }
                        app.scene_dirty = true;
                    }
                    if btn(ui, "sun", "Realistic: studio lighting and reflections (set finishes under a part's Appearance)", app.realistic).clicked() {
                        app.realistic = !app.realistic;
                        app.scene_dirty = true;
                        app.asm.scene_dirty = true;
                    }
                    if btn(ui, "fit", "Zoom to fit (F)", false).clicked() {
                        app.fit_view();
                    }
                });
            });
    });
}

/// The part a face, edge or body selection belongs to.
pub fn body_of(app: &App, r: &Ref) -> Option<crate::doc::BodyId> {
    match r {
        Ref::Body { body } => Some(*body),
        Ref::Edge { point, .. } => app.result.bodies.iter().find(|b| b.edges.iter().any(|e| e.mid == *point)).map(|b| b.id),
        Ref::Face { point, .. } => {
            let p = DVec3::from(*point);
            let mut best: Option<(f64, crate::doc::BodyId)> = None;
            for b in &app.result.bodies {
                let (lo, hi) = (DVec3::from(b.bbox[0]) - 1e-3, DVec3::from(b.bbox[1]) + 1e-3);
                if p.cmplt(lo).any() || p.cmpgt(hi).any() {
                    continue;
                }
                for t in b.indices.chunks(3) {
                    let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
                    let (a, bb, c) = (v(t[0]), v(t[1]), v(t[2]));
                    let n = (bb - a).cross(c - a).normalize_or_zero();
                    let d = (p - a).dot(n).abs() + ((a + bb + c) / 3.0 - p).length() * 1e-6;
                    // inside the triangle (projected)
                    let q = p - n * (p - a).dot(n);
                    let inside = [(a, bb), (bb, c), (c, a)].iter().all(|(u, w)| (*w - *u).cross(q - *u).dot(n) >= -1e-6);
                    if inside && best.map(|x| d < x.0).unwrap_or(true) {
                        best = Some((d, b.id));
                    }
                }
            }
            best.filter(|x| x.0 < 0.05).map(|x| x.1)
        }
        _ => None,
    }
}

fn context_menu(app: &mut App, ui: &mut Ui) {
    let Some((pos, target)) = app.context_menu.clone() else { return };
    if app.nav.as_ref().map(|n| n.moved > 3.0).unwrap_or(false) {
        app.context_menu = None;
        return;
    }
    let mut close = false;
    let area = egui::Area::new(egui::Id::new("ctx-menu")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
        egui::Frame::menu(ui.style()).fill(crate::theme::panel_2()).show(ui, |ui| {
            ui.set_min_width(200.0);
            if let Some(t) = &target {
                ui.label(egui::RichText::new(t.describe()).color(crate::theme::muted()).size(11.0));
                if ui.button("Select").clicked() {
                    if !app.picks.contains(t) {
                        app.picks.push(t.clone());
                    }
                    close = true;
                }
                if let Some(b) = body_of(app, t) {
                    if ui.button("Hide part").clicked() {
                        let keep: Vec<Ref> = app.picks.iter().filter(|r| body_of(app, r) != Some(b)).cloned().collect();
                        app.picks = keep;
                        app.set_part_hidden(b, true);
                        close = true;
                    }
                    // the selected parts when the clicked one is among them, else just that part
                    let sel = app.selected_parts();
                    let these = if sel.contains(&b) { sel } else { vec![b] };
                    let label = if these.len() > 1 { format!("Isolate {} parts", these.len()) } else { "Isolate part".to_string() };
                    if ui.button(label).clicked() {
                        app.isolate_parts(these);
                        close = true;
                    }
                }
                let sketch_feat = match t {
                    Ref::Region { sketch, .. } | Ref::SketchCurve { sketch, .. } | Ref::SketchPoint { sketch, .. } => Some(*sketch),
                    Ref::FeaturePlane { feature } => Some(*feature),
                    _ => None,
                };
                if let Some(f) = sketch_feat.filter(|f| app.doc.feature(*f).map(|x| matches!(x.op, Op::Sketch { .. } | Op::Plane { .. })).unwrap_or(false)) {
                    let label = if matches!(app.doc.feature(f).map(|x| &x.op), Some(Op::Plane { .. })) { "Hide plane" } else { "Hide sketch" };
                    if ui.button(label).clicked() {
                        app.checkpoint();
                        if let Some(x) = app.doc.feature_mut(f) {
                            x.hidden = true;
                        }
                        app.picks.clear();
                        app.changed();
                        close = true;
                    }
                }
                if let Ref::Face { point, normal, .. } = t {
                    if t.is_planar() && ui.button("Add decal (image)…").clicked() {
                        let (p, n) = (*point, *normal);
                        close = true;
                        app.add_decal(p, n);
                    }
                }
                if let Ref::Face { .. } = t {
                    if ui.button("Add note here").clicked() {
                        crate::notes::click(app, Some(t.clone()));
                        close = true;
                    }
                }
                if t.is_planar() && ui.button("New sketch here").clicked() {
                    app.picks = vec![t.clone()];
                    app.start_feature("sketch");
                    close = true;
                }
                if let Ref::Face { point, normal, .. } = t {
                    if ui.button("View normal to").clicked() {
                        app.camera.set_orientation(DVec3::from(*normal).as_vec3(), if normal[2].abs() > 0.9 { Vec3::Y } else { Vec3::Z });
                        app.camera.target = DVec3::from(*point).as_vec3();
                        app.scene_dirty = true;
                        close = true;
                    }
                }
                let sk = match t {
                    Ref::FeaturePlane { feature } | Ref::Region { sketch: feature, .. } | Ref::SketchCurve { sketch: feature, .. } | Ref::SketchPoint { sketch: feature, .. } => {
                        Some(*feature)
                    }
                    _ => None,
                };
                if let Some(f) = sk {
                    if ui.button("Edit feature").clicked() {
                        app.edit_feature(f);
                        close = true;
                    }
                }
                ui.separator();
            }
            if ui.button("Zoom to fit").clicked() {
                app.fit_view();
                close = true;
            }
            if app.isolation.is_some() && ui.button("Exit isolate").clicked() {
                app.end_isolation();
                close = true;
            }
            if app.doc.parts.values().any(|p| p.hidden) && ui.button("Show all parts").clicked() {
                app.show_all_parts();
                close = true;
            }
            if !app.picks.is_empty() && ui.button("Clear selection").clicked() {
                app.picks.clear();
                app.scene_dirty = true;
                close = true;
            }
        });
    });
    let clicked_elsewhere = ui.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && !ui.input(|i| i.pointer.secondary_pressed());
    if close || clicked_elsewhere || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.context_menu = None;
    }
}

// ---------------------------------------------------------------- measure

/// The body and face index a picked face point lies on.
fn face_at_point(app: &App, p: DVec3) -> Option<(&crate::kernel::BodyMesh, usize)> {
    let mut best: (f64, Option<(&crate::kernel::BodyMesh, usize)>) = (f64::INFINITY, None);
    for b in app.result.bodies.iter() {
        let (lo, hi) = (DVec3::from(b.bbox[0]), DVec3::from(b.bbox[1]));
        let pad = 1e-3 * (1.0 + p.length());
        if p.cmplt(lo - pad).any() || p.cmpgt(hi + pad).any() {
            continue;
        }
        for (ti, tri) in b.indices.chunks(3).enumerate() {
            let v = |i: u32| DVec3::new(b.positions[3 * i as usize] as f64, b.positions[3 * i as usize + 1] as f64, b.positions[3 * i as usize + 2] as f64);
            let d = crate::kernel::point_triangle_distance(p, v(tri[0]), v(tri[1]), v(tri[2]));
            if d < best.0 {
                best = (d, Some((b, b.tri_face[ti] as usize)));
            }
        }
    }
    if best.0 < 1e-3 * (1.0 + p.length()) { best.1 } else { None }
}

/// The measure picks as geometry in world coordinates.
pub fn measure_items(app: &App, picks: &[Ref]) -> Vec<crate::measure::Item> {
    use crate::measure::{body_geo, edge_geo, face_geo, Geo, Item};
    let id = |p: DVec3| p;
    let mut out = vec![];
    for r in picks {
        let (geo, at, name) = match r {
            Ref::Face { point, .. } => {
                let p = DVec3::from(*point);
                let Some((b, fi)) = face_at_point(app, p) else { continue };
                let name = if app.result.bodies.len() > 1 { app.part_name(b.id) } else { String::new() };
                (face_geo(b, fi, &id), p, name)
            }
            Ref::Edge { point, .. } => {
                let found = app.result.bodies.iter().find_map(|b| b.edges.iter().position(|e| e.mid == *point).map(|i| (b, i)));
                let Some((b, ei)) = found else { continue };
                let name = if app.result.bodies.len() > 1 { app.part_name(b.id) } else { String::new() };
                (edge_geo(b, ei, &id), DVec3::from(*point), name)
            }
            Ref::Vertex { point } => (Some(Geo::Point((*point).into())), DVec3::from(*point), String::new()),
            Ref::Body { body } => {
                let Some(b) = app.result.bodies.iter().find(|b| b.id == *body) else { continue };
                (Some(body_geo(b, &id)), DVec3::from(b.centroid), app.part_name(b.id))
            }
            Ref::OriginPlane { plane } => {
                let fr = plane.frame();
                (Some(Geo::Plane { p: DVec3::from(fr.origin), n: fr.normal(), area: 0.0, tris: vec![] }), DVec3::from(fr.origin), plane.name().to_string())
            }
            Ref::FeaturePlane { feature } => {
                let Some(fr) = app.result.frames.get(feature) else { continue };
                let name = app.doc.feature(*feature).map(|f| f.name.clone()).unwrap_or_default();
                (Some(Geo::Plane { p: DVec3::from(fr.origin), n: fr.normal(), area: 0.0, tris: vec![] }), DVec3::from(fr.origin), name)
            }
            Ref::SketchPoint { sketch, point } => {
                let Some(Op::Sketch { sketch: sk, frame, .. }) = app.doc.feature(*sketch).map(|f| &f.op) else { continue };
                let Some(p) = sk.point(*point) else { continue };
                let w = frame.to_world(p.v());
                (Some(Geo::Point(w)), w, String::new())
            }
            Ref::SketchCurve { sketch, curve } => {
                let Some(Op::Sketch { sketch: sk, frame, .. }) = app.doc.feature(*sketch).map(|f| &f.op) else { continue };
                let Some(c) = sk.curve(*curve) else { continue };
                let pts: Vec<DVec3> = sk.tessellate(c, 0.5).iter().map(|p| frame.to_world(*p)).collect();
                let len: f64 = pts.windows(2).map(|w| (w[1] - w[0]).length()).sum();
                let pt = |id| sk.point(id).map(|p| frame.to_world(p.v()));
                let geo = match &c.geom {
                    Geom::Line { a, b } => pt(*a).zip(pt(*b)).map(|(a, b)| Geo::Line { a, b }),
                    Geom::Circle { c: cc, r } => pt(*cc).map(|cw| Geo::Circle { c: cw, n: frame.normal(), r: *r, len: std::f64::consts::TAU * r, pts: pts.clone() }),
                    Geom::Arc { c: cc, a, .. } => pt(*cc).zip(pt(*a)).map(|(cw, aw)| Geo::Circle { c: cw, n: frame.normal(), r: (aw - cw).length(), len, pts: pts.clone() }),
                    _ => Some(Geo::Curve { pts: pts.clone(), len }),
                };
                let at = if pts.is_empty() { DVec3::ZERO } else { pts[pts.len() / 2] };
                (geo, at, String::new())
            }
            Ref::Curve { feature } => {
                let Some(c) = app.result.curves.iter().find(|c| c.feature == *feature) else { continue };
                let pts: Vec<DVec3> = c.pts.iter().map(|p| Vec3::from(*p).as_dvec3()).collect();
                let len = pts.windows(2).map(|w| (w[1] - w[0]).length()).sum();
                let at = pts.get(pts.len() / 2).copied().unwrap_or_default();
                (Some(Geo::Curve { pts, len }), at, String::new())
            }
            _ => continue,
        };
        if let Some(geo) = geo {
            out.push(Item { name, geo, at });
        }
    }
    out
}

/// Make the measure numbers again when the picks, the model or the units changed.
pub fn update_measure(app: &mut App) {
    let Some(m) = &app.measure else { return };
    let key = (m.picks.clone(), app.result.bodies.as_ptr() as usize, app.result.bodies.len(), app.doc.units);
    if m.cache.as_ref().map(|c| c.key == key).unwrap_or(false) {
        return;
    }
    let (mut items, mut of_pick) = (vec![], vec![]);
    for r in &m.picks {
        let it = measure_items(app, std::slice::from_ref(r));
        of_pick.push((!it.is_empty()).then_some(items.len()));
        items.extend(it);
    }
    let report = crate::measure::report(&items, crate::measure::Fmt(app.doc.units));
    if let Some(m) = &mut app.measure {
        m.cache = Some(crate::measure::Cache { key, items, of_pick, report });
    }
    // the picks' colours follow their numbers
    app.scene_dirty = true;
}

const MEASURE_HINT: &str = "Click faces, edges or vertices to measure them; click parts in the Parts list to measure whole parts. Click a pick again to drop it, or empty space to start over.";

fn measure_window(app: &mut App, ui: &Ui, rect: egui::Rect) {
    let Some(m) = &app.measure else { return };
    let empty = crate::measure::Report::default();
    let (n, report) = match &m.cache {
        Some(c) => (c.items.len(), &c.report),
        None => (0, &empty),
    };
    match crate::measure::window(ui.ctx(), "measure-window", rect, report, n, MEASURE_HINT) {
        crate::measure::Action::None => {}
        crate::measure::Action::Clear => {
            if let Some(m) = &mut app.measure {
                m.picks.clear();
            }
            app.scene_dirty = true;
        }
        crate::measure::Action::Close => app.toggle_measure(),
        crate::measure::Action::Remove(i) => {
            // the window numbers the picks it could measure: remove that one
            if let Some(m) = &mut app.measure {
                if let Some(p) = m.cache.as_ref().and_then(|c| c.of_pick.iter().position(|x| *x == Some(i))) {
                    m.picks.remove(p);
                }
            }
            app.scene_dirty = true;
        }
    }
}

pub fn measure_text(_app: &App, m: &Measure) -> String {
    let n = m.cache.as_ref().map(|c| c.items.len()).unwrap_or(0);
    match n {
        0 => "Measure: click a face, edge, vertex or part · Esc to stop".into(),
        1 => "Measure: click another to measure between them · click empty space to start over".into(),
        _ => format!("Measure: {n} picked · click a pick again to drop it, empty space to start over, Esc to stop"),
    }
}
