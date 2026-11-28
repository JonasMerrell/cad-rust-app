//! Drag handles on the section plane: an arrow that pushes or pulls the cut along its normal,
//! and two rings that tilt it about the plane's own axes (the pivot stays on the plane).

use egui::{Color32, Pos2, Stroke, Ui};
use glam::{DQuat, DVec3, Vec3};

use crate::app::{App, Section};

/// Arrow length and ring radius on screen, in points.
const ARROW_PX: f32 = 80.0;
const RING_PX: f32 = 58.0;
/// How close the pointer must be to grab a handle, in points.
const GRAB_PX: f32 = 8.0;
/// Tilting snaps to this many degrees; Shift turns freely.
const SNAP_DEG: f64 = 5.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Handle {
    Push,
    /// Turn about the plane's first (0) or second (1) in-plane axis.
    Tilt(usize),
}

/// A drag in progress: what was grabbed, where, and the section when it started.
#[derive(Clone, Copy)]
struct Drag {
    handle: Handle,
    start: Pos2,
    sec: Section,
    pivot: DVec3,
}

fn drag_id() -> egui::Id {
    egui::Id::new("section-gizmo-drag")
}

/// The handle under the pointer, for drawing it highlighted.
fn hover_id() -> egui::Id {
    egui::Id::new("section-gizmo-hover")
}

/// The bounds of a Part Studio's visible parts, which the handles sit in the middle of.
pub fn studio_bounds(app: &App) -> Option<(DVec3, DVec3)> {
    let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for b in app.result.bodies.iter().filter(|b| !app.part_hidden(b.id)) {
        lo = lo.min(DVec3::from(b.bbox[0]));
        hi = hi.max(DVec3::from(b.bbox[1]));
    }
    lo.x.is_finite().then_some((lo, hi))
}

/// Where the handles sit: the middle of `bounds` (the parts shown), moved onto the plane.
fn pivot(bounds: Option<(DVec3, DVec3)>, s: &Section) -> DVec3 {
    let n = DVec3::from(s.normal);
    let c = bounds.map(|(lo, hi)| (lo + hi) * 0.5).unwrap_or(DVec3::ZERO);
    c - n * (n.dot(c) - s.offset)
}

/// Two unit axes lying in the plane.
fn plane_axes(n: DVec3) -> (DVec3, DVec3) {
    let helper = if n.x.abs() < 0.9 { DVec3::X } else { DVec3::Y };
    let u = n.cross(helper).normalize();
    (u, n.cross(u))
}

/// The handles in screen space: arrow base and tip, and each ring as a closed polyline.
struct Shapes {
    base: Pos2,
    tip: Pos2,
    rings: [Vec<Pos2>; 2],
    axes: [DVec3; 2],
}

fn shapes(app: &App, s: &Section, pivot: DVec3, rect: egui::Rect) -> Shapes {
    let cam = &app.camera;
    let wpp = cam.wpp() as f64;
    let to_screen = |p: DVec3| {
        let v = cam.project(p.as_vec3());
        Pos2::new(rect.min.x + v.x, rect.min.y + v.y)
    };
    let n = DVec3::from(s.normal);
    // the arrow points to the side that is cut away
    let d = if s.flip { -n } else { n };
    let (u, v) = plane_axes(n);
    let r = RING_PX as f64 * wpp;
    // the ring for turning about `u` lies in the plane of `n` and `v`, and the other way round
    let ring = |a: DVec3, b: DVec3| (0..=48).map(|i| (i as f64 / 48.0) * std::f64::consts::TAU).map(|t| to_screen(pivot + (a * t.cos() + b * t.sin()) * r)).collect::<Vec<_>>();
    Shapes { base: to_screen(pivot), tip: to_screen(pivot + d * (ARROW_PX as f64 * wpp)), rings: [ring(n, v), ring(n, u)], axes: [u, v] }
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let (ab, ap) = (b - a, p - a);
    let t = if ab.length_sq() < 1e-6 { 0.0 } else { (ap.dot(ab) / ab.length_sq()).clamp(0.0, 1.0) };
    (a + ab * t - p).length()
}

fn handle_at(sh: &Shapes, p: Pos2) -> Option<Handle> {
    let mut best: Option<(f32, Handle)> = None;
    let mut consider = |d: f32, h: Handle| {
        if d < GRAB_PX && best.is_none_or(|b| d < b.0) {
            best = Some((d, h));
        }
    };
    consider(seg_dist(p, sh.base, sh.tip), Handle::Push);
    for (k, ring) in sh.rings.iter().enumerate() {
        let d = ring.windows(2).map(|w| seg_dist(p, w[0], w[1])).fold(f32::INFINITY, f32::min);
        consider(d, Handle::Tilt(k));
    }
    best.map(|b| b.1)
}

/// Handle the section handles' input. True while the pointer is on a handle or dragging one,
/// so the viewport doesn't also pick, select or orbit.
pub fn input(app: &mut App, ui: &Ui, resp: &egui::Response, rect: egui::Rect, bounds: Option<(DVec3, DVec3)>) -> bool {
    let Some(sec) = app.section else {
        ui.ctx().data_mut(|d| d.remove::<Drag>(drag_id()));
        return false;
    };
    let ctx = ui.ctx().clone();
    let dragging: Option<Drag> = ctx.data(|d| d.get_temp(drag_id()));
    let pointer = ui.input(|i| i.pointer.latest_pos());

    if let Some(g) = dragging {
        if !ui.input(|i| i.pointer.primary_down()) {
            ctx.data_mut(|d| d.remove::<Drag>(drag_id()));
            return false;
        }
        let Some(p) = pointer else { return true };
        let free = ui.input(|i| i.modifiers.shift);
        let s = apply(app, &g, p, rect, free);
        if Some(s) != app.section {
            app.section = Some(s);
            app.scene_dirty = true;
            app.asm.scene_dirty = true;
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        return true;
    }

    let pv = pivot(bounds, &sec);
    let sh = shapes(app, &sec, pv, rect);
    let over = pointer.filter(|p| rect.contains(*p) && resp.hovered()).and_then(|p| handle_at(&sh, p));
    if over.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let press = ui.input(|i| i.pointer.press_origin());
        if let Some(h) = press.and_then(|p| handle_at(&sh, p)) {
            ctx.data_mut(|d| d.insert_temp(drag_id(), Drag { handle: h, start: press.unwrap(), sec, pivot: pv }));
            return true;
        }
    }
    ctx.data_mut(|d| d.insert_temp(hover_id(), over));
    over.is_some()
}

/// The section a drag gives with the pointer at `p`.
fn apply(app: &App, g: &Drag, p: Pos2, rect: egui::Rect, free: bool) -> Section {
    let s0 = g.sec;
    let n0 = DVec3::from(s0.normal);
    let sh = shapes(app, &s0, g.pivot, rect);
    match g.handle {
        Handle::Push => {
            let wpp = app.camera.wpp() as f64;
            let axis = sh.tip - sh.base;
            // seen end-on the arrow has no length on screen: drag up and down instead
            let (dir, px_per_unit) = if axis.length() > 8.0 { (axis.normalized(), axis.length() as f64 / (ARROW_PX as f64 * wpp)) } else { (egui::vec2(0.0, -1.0), 1.0 / wpp) };
            let along = (p - g.start).dot(dir) as f64 / px_per_unit;
            let sign = if s0.flip { -1.0 } else { 1.0 };
            Section { offset: s0.offset + along * sign, ..s0 }
        }
        Handle::Tilt(k) => {
            let a = sh.axes[k];
            // the angle swept around the handles' centre on screen
            let (v0, v1) = (g.start - sh.base, p - sh.base);
            let mut ang = (v0.x * v1.y - v0.y * v1.x).atan2(v0.dot(v1)) as f64;
            // screen angles turn clockwise (y is down); match the axis' sense as seen
            let toward = a.dot(DVec3::from(Vec3::from(app.camera.back))) > 0.0;
            if toward {
                ang = -ang;
            }
            if !free {
                let step = SNAP_DEG.to_radians();
                ang = (ang / step).round() * step;
            }
            let n = (DQuat::from_axis_angle(a, ang) * n0).normalize();
            if ang == 0.0 {
                return s0;
            }
            // tilting leaves the origin planes: the cut turns about the pivot, which stays on it
            Section { plane: 4, normal: n.to_array(), offset: n.dot(g.pivot), ..s0 }
        }
    }
}

/// Draw the handles (on top of the model).
pub fn paint(app: &App, ui: &Ui, painter: &egui::Painter, rect: egui::Rect, bounds: Option<(DVec3, DVec3)>) {
    let Some(sec) = app.section else { return };
    let dragging: Option<Drag> = ui.ctx().data(|d| d.get_temp(drag_id()));
    let pv = dragging.map(|g| g.pivot).unwrap_or_else(|| pivot(bounds, &sec));
    let sh = shapes(app, &sec, pv, rect);
    let hover: Option<Handle> = ui.ctx().data(|d| d.get_temp::<Option<Handle>>(hover_id())).flatten();
    let active = |h: Handle| dragging.map(|g| g.handle == h).unwrap_or(false) || hover == Some(h);
    let accent = crate::theme::accent();
    for (k, ring) in sh.rings.iter().enumerate() {
        let on = active(Handle::Tilt(k));
        let c = crate::theme::vp::snap();
        painter.add(egui::Shape::line(ring.clone(), Stroke::new(if on { 3.0 } else { 1.6 }, if on { c } else { c.gamma_multiply(0.75) })));
    }
    let on = active(Handle::Push);
    let (w, c) = if on { (4.0, accent) } else { (2.5, accent.gamma_multiply(0.9)) };
    painter.line_segment([sh.base, sh.tip], Stroke::new(w, c));
    let axis = sh.tip - sh.base;
    if axis.length() > 8.0 {
        let d = axis.normalized();
        let side = egui::vec2(-d.y, d.x);
        let head = 12.0;
        painter.add(egui::Shape::convex_polygon(vec![sh.tip + d * 2.0, sh.tip - d * head + side * head * 0.5, sh.tip - d * head - side * head * 0.5], c, Stroke::NONE));
    }
    painter.circle_filled(sh.base, 4.0, Color32::WHITE);
    painter.circle_stroke(sh.base, 4.0, Stroke::new(1.5, accent));
}
