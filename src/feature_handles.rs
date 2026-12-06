//! Drag handles on the feature being edited: an arrow at the end of an extrude for its depth
//! (both ends when symmetric, and the second side), a handle on a chamfer's or fillet's face for
//! its distance or radius, and one at the end of a revolve for its angle. Dragging writes the
//! value into the feature dialog and the model rebuilds as it goes. Plain drags snap to 1 mm or
//! 1°, Shift to 0.1, Ctrl to 10 mm or 15° (as the wheel steps). One drag is one undo step.

use egui::{Color32, Pos2, Stroke, Ui};
use glam::{DVec2, DVec3, Vec2};

use crate::app::App;
use crate::doc::{EndType, FeatId, Op, Ref};
use crate::expr::Kind;
use crate::value_step::{Size, fmt, snap, step};

/// Arrow length on screen, in points.
const ARROW_PX: f32 = 46.0;
/// Least handle travel per unit of a chamfer's distance or a fillet's radius.
const MIN_GAIN: f64 = 0.7;
/// How close the pointer must be to grab a handle, in points.
const GRAB_PX: f32 = 9.0;

/// The value a handle changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Depth,
    Depth2,
    Distance,
    Radius,
    Angle,
}

impl Field {
    fn kind(self) -> Kind {
        if self == Field::Angle { Kind::Angle } else { Kind::Length }
    }
}

/// How a handle moves as its value grows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    /// Along `dir`, `gain` mm of handle travel per mm of value.
    Linear { dir: DVec3, gain: f64 },
    /// About the axis through `o` along `axis` (right-handed); `gain` degrees of travel per degree.
    Turn { o: DVec3, axis: DVec3, gain: f64 },
}

/// A handle as it is now.
#[derive(Clone, Copy, Debug)]
pub struct Handle {
    pub field: Field,
    /// Where it sits (world, mm).
    pub at: DVec3,
    pub motion: Motion,
    /// The value now, in document units (degrees for angles); None when the field is an expression.
    pub value: Option<f64>,
    /// Drawn as an arrow pointing the way the value grows (extrude, revolve); else a bar.
    pub arrow: bool,
}

/// A drag in progress.
#[derive(Clone, Copy)]
struct Drag {
    feature: FeatId,
    field: Field,
    /// Which of the handles of that field (a symmetric extrude has two).
    which: usize,
    start: Pos2,
    /// The handle and its value when the drag started.
    at0: DVec3,
    motion: Motion,
    v0: f64,
    /// Turn handles: the pointer's angle about the axis at the start, and the last one (unwrapped).
    ang0: f64,
    ang_last: f64,
}

fn drag_id() -> egui::Id {
    egui::Id::new("feature-handle-drag")
}

fn hover_id() -> egui::Id {
    egui::Id::new("feature-handle-hover")
}

/// The text of a field of `op`, to read or write.
pub fn field_mut(op: &mut Op, field: Field) -> Option<&mut String> {
    match (op, field) {
        (Op::Extrude { depth, .. }, Field::Depth) => Some(depth),
        (Op::Extrude { depth2, .. }, Field::Depth2) => Some(depth2),
        (Op::Chamfer { distance, .. }, Field::Distance) => Some(distance),
        (Op::Fillet { radius, .. }, Field::Radius) => Some(radius),
        (Op::Revolve { angle, .. }, Field::Angle) => Some(angle),
        _ => None,
    }
}

/// Where a profile reference lies and the normal of its plane.
fn profile_point(app: &App, r: &Ref) -> Option<(DVec3, DVec3)> {
    match r {
        Ref::Region { sketch, point } => match app.doc.feature(*sketch).map(|f| &f.op) {
            Some(Op::Sketch { frame, .. }) => Some((frame.to_world(DVec2::from(*point)), frame.normal())),
            _ => None,
        },
        Ref::Face { point, normal, .. } => Some((DVec3::from(*point), DVec3::from(*normal))),
        _ => None,
    }
}

/// An axis reference as a point and unit direction, from the document and the built model.
fn axis_point(app: &App, r: &Ref) -> Option<(DVec3, DVec3)> {
    match r {
        Ref::Axis { axis } => Some((DVec3::ZERO, [DVec3::X, DVec3::Y, DVec3::Z][*axis as usize % 3])),
        Ref::SketchCurve { sketch, curve } => match app.doc.feature(*sketch).map(|f| &f.op) {
            Some(Op::Sketch { sketch: sk, frame, .. }) => match sk.curve(*curve).map(|c| &c.geom) {
                Some(crate::sketch::Geom::Line { a, b }) => {
                    let (pa, pb) = (frame.to_world(sk.pv(*a)), frame.to_world(sk.pv(*b)));
                    ((pb - pa).length() > 1e-9).then(|| (pa, (pb - pa).normalize()))
                }
                _ => None,
            },
            _ => None,
        },
        Ref::Edge { point, .. } => {
            let p = DVec3::from(*point);
            let e = app.result.bodies.iter().flat_map(|b| &b.edges).filter(|e| e.linear && e.pts.len() >= 2).min_by(|a, b| {
                let d = |e: &crate::kernel::EdgeInfo| (DVec3::from(e.mid) - p).length();
                d(a).total_cmp(&d(b))
            })?;
            let (a, b) = (glam::Vec3::from(e.pts[0]).as_dvec3(), glam::Vec3::from(*e.pts.last().unwrap()).as_dvec3());
            ((b - a).length() > 1e-9).then(|| (a, (b - a).normalize()))
        }
        _ => None,
    }
}

/// The point of the faces feature `fid` made that is nearest `p`.
fn nearest_on_feature_faces(app: &App, fid: FeatId, p: DVec3) -> Option<DVec3> {
    let mut best: Option<(f64, DVec3)> = None;
    for b in &app.result.bodies {
        let mine: Vec<bool> = b.faces.iter().map(|f| f.name.as_ref().is_some_and(|n| n.feature == fid)).collect();
        if !mine.iter().any(|m| *m) {
            continue;
        }
        let v = |i: u32| DVec3::new(b.positions[i as usize * 3] as f64, b.positions[i as usize * 3 + 1] as f64, b.positions[i as usize * 3 + 2] as f64);
        for (t, tri) in b.indices.chunks(3).enumerate() {
            if !b.tri_face.get(t).is_some_and(|f| mine.get(*f as usize).copied().unwrap_or(false)) {
                continue;
            }
            let q = closest_on_triangle(p, v(tri[0]), v(tri[1]), v(tri[2]));
            let d = (q - p).length_squared();
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, q));
            }
        }
    }
    best.map(|b| b.1)
}

/// The point of triangle abc nearest p (Ericson, Real-Time Collision Detection 5.1.5).
fn closest_on_triangle(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// Turn `p` about the axis (o, axis) by `deg` degrees.
fn turn(p: DVec3, o: DVec3, axis: DVec3, deg: f64) -> DVec3 {
    o + glam::DQuat::from_axis_angle(axis, deg.to_radians()) * (p - o)
}

/// The handles of the feature open in the dialog.
pub fn handles(app: &App) -> Vec<Handle> {
    let Some(d) = &app.dialog else { return vec![] };
    let fid = d.feature;
    let Some(f) = app.doc.feature(fid) else { return vec![] };
    let (vars, _) = app.doc.var_values();
    let units = app.doc.units;
    // plain numbers can be dragged; the value shown either way
    let value = |s: &str, kind: Kind| s.trim().parse::<f64>().ok().filter(|_| crate::doc::eval(s, kind, &vars, units).is_ok());
    let mm = units.scale();
    let mut out = vec![];
    match &f.op {
        Op::Extrude { profiles, end, depth, opposite, second, depth2, .. } => {
            if !matches!(end, EndType::Blind | EndType::Symmetric) {
                return out;
            }
            let Some((base, n)) = profiles.first().and_then(|r| profile_point(app, r)) else { return out };
            let n = n.normalize();
            // which way it went: where its end face is (a cut may have turned round), else the option
            let mut s = if *opposite { -1.0 } else { 1.0 };
            let ends: Vec<DVec3> = app
                .result
                .bodies
                .iter()
                .flat_map(|b| &b.faces)
                .filter(|x| x.name.as_ref().is_some_and(|nm| nm.feature == fid && nm.role == "end"))
                .map(|x| DVec3::from(x.center))
                .collect();
            if *end == EndType::Blind {
                if let Some(c) = ends.iter().min_by(|a, b| (**a - base).length().total_cmp(&(**b - base).length())) {
                    let along = (*c - base).dot(n);
                    if along.abs() > 1e-6 {
                        s = along.signum();
                    }
                }
            }
            let dir = n * s;
            let ev = |t: &str| crate::doc::eval(t, Kind::Length, &vars, units).ok();
            let dv = ev(depth).unwrap_or(0.0);
            if *end == EndType::Symmetric {
                for k in [1.0, -1.0] {
                    out.push(Handle {
                        field: Field::Depth,
                        at: base + dir * k * dv * mm / 2.0,
                        motion: Motion::Linear { dir: dir * k, gain: 0.5 },
                        value: value(depth, Kind::Length),
                        arrow: true,
                    });
                }
            } else {
                out.push(Handle { field: Field::Depth, at: base + dir * dv * mm, motion: Motion::Linear { dir, gain: 1.0 }, value: value(depth, Kind::Length), arrow: true });
                if *second {
                    let d2 = ev(depth2).unwrap_or(0.0);
                    out.push(Handle {
                        field: Field::Depth2,
                        at: base - dir * d2 * mm,
                        motion: Motion::Linear { dir: -dir, gain: 1.0 },
                        value: value(depth2, Kind::Length),
                        arrow: true,
                    });
                }
            }
        }
        Op::Chamfer { edges, distance, .. } | Op::Fillet { edges, radius: distance, .. } => {
            let field = if matches!(f.op, Op::Chamfer { .. }) { Field::Distance } else { Field::Radius };
            let Some(p) = edges.iter().find_map(|r| match r {
                Ref::Edge { point, .. } | Ref::Face { point, .. } => Some(DVec3::from(*point)),
                _ => None,
            }) else {
                return out;
            };
            let v = crate::doc::eval(distance, Kind::Length, &vars, units).ok().filter(|v| *v > 0.0);
            // on the face the feature made, nearest the picked edge; it moves in as the value grows
            let (Some(v), Some(q)) = (v, nearest_on_feature_faces(app, fid, p)) else { return out };
            let off = q - p;
            if off.length() < 1e-6 {
                return out;
            }
            // a fillet's face moves in only about 0.3 mm per mm of radius: a handle that slow on screen
            // would be twitchy, so it sits a little deeper and moves at least 0.7 mm per mm
            let gain = (off.length() / (v * mm)).max(MIN_GAIN);
            let dir = off.normalize();
            out.push(Handle { field, at: p + dir * gain * v * mm, motion: Motion::Linear { dir, gain }, value: value(distance, Kind::Length), arrow: false });
        }
        Op::Revolve { profiles, axis, mode, angle, .. } => {
            if mode == "full" {
                return out;
            }
            let (Some((p, _)), Some((o, ax))) = (profiles.first().and_then(|r| profile_point(app, r)), axis.as_ref().and_then(|r| axis_point(app, r))) else { return out };
            // the profile point needs to be off the axis to turn about it
            let off = (p - o) - ax * (p - o).dot(ax);
            if off.length() < 1e-6 {
                return out;
            }
            let a = crate::doc::eval(angle, Kind::Angle, &vars, units).ok().unwrap_or(0.0);
            let v = value(angle, Kind::Angle);
            if mode == "symmetric" {
                for k in [1.0, -1.0] {
                    out.push(Handle { field: Field::Angle, at: turn(p, o, ax, k * a / 2.0), motion: Motion::Turn { o, axis: ax * k, gain: 0.5 }, value: v, arrow: true });
                }
            } else {
                out.push(Handle { field: Field::Angle, at: turn(p, o, ax, a), motion: Motion::Turn { o, axis: ax, gain: 1.0 }, value: v, arrow: true });
            }
        }
        _ => {}
    }
    out
}

fn to_screen(app: &App, rect: egui::Rect, p: DVec3) -> Pos2 {
    let v = app.camera.project(p.as_vec3());
    Pos2::new(rect.min.x + v.x, rect.min.y + v.y)
}

/// The way a handle grows on screen (unit), from its point: the arrow's direction.
fn screen_dir(app: &App, rect: egui::Rect, h: &Handle) -> Option<egui::Vec2> {
    let wpp = app.camera.wpp() as f64;
    let d = match h.motion {
        Motion::Linear { dir, .. } => dir,
        Motion::Turn { o, axis, .. } => axis.cross(h.at - o).normalize_or_zero(),
    };
    let v = to_screen(app, rect, h.at + d * (ARROW_PX as f64 * wpp)) - to_screen(app, rect, h.at);
    (v.length() > 6.0).then(|| v.normalized())
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let (ab, ap) = (b - a, p - a);
    let t = if ab.length_sq() < 1e-6 { 0.0 } else { (ap.dot(ab) / ab.length_sq()).clamp(0.0, 1.0) };
    (a + ab * t - p).length()
}

/// The handle under screen point `p`, as (field, which).
fn handle_at(app: &App, rect: egui::Rect, hs: &[Handle], p: Pos2) -> Option<(Field, usize)> {
    let mut best: Option<(f32, (Field, usize))> = None;
    for (i, h) in hs.iter().enumerate() {
        let s = to_screen(app, rect, h.at);
        let mut d = (s - p).length();
        if let Some(dir) = screen_dir(app, rect, h) {
            let reach = if h.arrow { (0.0, ARROW_PX) } else { (-ARROW_PX * 0.4, ARROW_PX * 0.4) };
            d = d.min(seg_dist(p, s + dir * reach.0, s + dir * reach.1));
        }
        let which = hs[..i].iter().filter(|x| x.field == h.field).count();
        if d < GRAB_PX && best.is_none_or(|b| d < b.0) {
            best = Some((d, (h.field, which)));
        }
    }
    best.map(|b| b.1)
}

/// The pointer's angle (degrees) about a turn handle's axis, in the plane through `at` across it.
fn pointer_angle(app: &App, rect: egui::Rect, p: Pos2, o: DVec3, axis: DVec3, at: DVec3) -> Option<f64> {
    let (ro, rd) = app.camera.ray(Vec2::new(p.x - rect.min.x, p.y - rect.min.y));
    let (ro, rd) = (ro.as_dvec3(), rd.as_dvec3());
    let den = rd.dot(axis);
    // seen side on, the plane is a line: no angle to read
    if den.abs() < 0.2 {
        return None;
    }
    let t = (at - ro).dot(axis) / den;
    let q = ro + rd * t;
    let c = o + axis * (at - o).dot(axis);
    let x = (at - c).normalize_or_zero();
    let y = axis.cross(x);
    let v = q - c;
    Some(v.dot(y).atan2(v.dot(x)).to_degrees())
}

/// The value a drag gives with the pointer at `p`, before snapping.
fn drag_value(app: &App, rect: egui::Rect, g: &mut Drag, p: Pos2) -> f64 {
    let wpp = app.camera.wpp() as f64;
    let mm = if g.field.kind() == Kind::Length { app.doc.units.scale() } else { 1.0 };
    match g.motion {
        Motion::Linear { dir, gain } => {
            let a = to_screen(app, rect, g.at0);
            let b = to_screen(app, rect, g.at0 + dir * (ARROW_PX as f64 * wpp));
            let axis = b - a;
            // seen end-on the handle has no length on screen: drag up and down instead
            let along_mm =
                if axis.length() > 6.0 { (p - g.start).dot(axis.normalized()) as f64 * (ARROW_PX as f64 * wpp) / axis.length() as f64 } else { -(p.y - g.start.y) as f64 * wpp };
            g.v0 + along_mm / gain / mm
        }
        Motion::Turn { o, axis, gain } => match pointer_angle(app, rect, p, o, axis, g.at0) {
            Some(a) => {
                // unwrap past ±180°
                let mut a = a;
                while a - g.ang_last > 180.0 {
                    a -= 360.0;
                }
                while a - g.ang_last < -180.0 {
                    a += 360.0;
                }
                g.ang_last = a;
                g.v0 + (a - g.ang0) / gain
            }
            None => {
                // along the turn's tangent on screen, a degree per point
                let d = screen_dir(app, rect, &Handle { field: g.field, at: g.at0, motion: g.motion, value: None, arrow: true }).unwrap_or(egui::vec2(0.0, -1.0));
                g.v0 + (p - g.start).dot(d) as f64 / gain
            }
        },
    }
}

/// Handle the feature handles' input. True while the pointer is on a handle or dragging one, so the
/// viewport doesn't also pick, select or orbit.
pub fn input(app: &mut App, ui: &Ui, resp: &egui::Response, rect: egui::Rect) -> bool {
    let ctx = ui.ctx().clone();
    let Some(fid) = app.dialog.as_ref().map(|d| d.feature) else {
        ctx.data_mut(|d| {
            d.remove::<Drag>(drag_id());
            d.remove::<Option<(Field, usize)>>(hover_id());
        });
        return false;
    };
    let pointer = ui.input(|i| i.pointer.latest_pos());
    if let Some(mut g) = ctx.data(|d| d.get_temp::<Drag>(drag_id())).filter(|g| g.feature == fid) {
        if !ui.input(|i| i.pointer.primary_down()) {
            ctx.data_mut(|d| d.remove::<Drag>(drag_id()));
            return false;
        }
        let Some(p) = pointer else { return true };
        let raw = drag_value(app, rect, &mut g, p);
        let kind = g.field.kind();
        let st = step(kind, app.doc.units, Size::from_mods(ui.input(|i| i.modifiers)));
        let mut v = snap(raw, st);
        // sizes stay above zero; a revolve stays within a turn
        if v < st {
            v = st;
        }
        if kind == Kind::Angle && v > 360.0 {
            v = 360.0;
        }
        let text = fmt(v, st);
        if let Some(t) = app.doc.feature_mut(fid).and_then(|f| field_mut(&mut f.op, g.field)) {
            if t.trim() != text {
                *t = text;
                app.changed();
            }
        }
        ctx.data_mut(|d| d.insert_temp(drag_id(), g));
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        return true;
    }
    let hs = handles(app);
    if hs.is_empty() {
        ctx.data_mut(|d| d.remove::<Option<(Field, usize)>>(hover_id()));
        return false;
    }
    let over = pointer.filter(|p| rect.contains(*p) && resp.hovered()).and_then(|p| handle_at(app, rect, &hs, p));
    if over.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let press = ui.input(|i| i.pointer.press_origin());
        if let Some(((field, which), start)) = press.and_then(|p| handle_at(app, rect, &hs, p).map(|h| (h, p))) {
            let h = hs.iter().filter(|h| h.field == field).nth(which).copied().unwrap();
            let Some(v0) = h.value else {
                let what = match field {
                    Field::Depth | Field::Depth2 => "depth",
                    Field::Distance => "distance",
                    Field::Radius => "radius",
                    Field::Angle => "angle",
                };
                app.flash(format!("The {what} is an expression: change it in the dialog"), crate::app::ToastKind::Info);
                return true;
            };
            let ang0 = match h.motion {
                Motion::Turn { o, axis, .. } => pointer_angle(app, rect, start, o, axis, h.at).unwrap_or(0.0),
                _ => 0.0,
            };
            // one drag is one undo step
            app.dialog_step();
            ctx.data_mut(|d| d.insert_temp(drag_id(), Drag { feature: fid, field, which, start, at0: h.at, motion: h.motion, v0, ang0, ang_last: ang0 }));
            return true;
        }
    }
    let changed = ctx.data(|d| d.get_temp::<Option<(Field, usize)>>(hover_id())).flatten() != over;
    ctx.data_mut(|d| d.insert_temp(hover_id(), over));
    if changed {
        ctx.request_repaint();
    }
    over.is_some()
}

/// Draw the handles (on top of the model), with the value beside the one dragged or pointed at.
pub fn paint(app: &App, ui: &Ui, painter: &egui::Painter, rect: egui::Rect) {
    let Some(fid) = app.dialog.as_ref().map(|d| d.feature) else { return };
    let mut hs = handles(app);
    let drag: Option<Drag> = ui.ctx().data(|d| d.get_temp::<Drag>(drag_id())).filter(|g| g.feature == fid);
    let units = app.doc.units;
    // the dragged handle goes where its value puts it now, not where the last rebuild had it
    // (one that failed to build has no face to sit on)
    if let Some(g) = drag {
        let v = app.doc.feature(fid).and_then(|f| field_mut(&mut f.op.clone(), g.field).and_then(|t| t.trim().parse::<f64>().ok()));
        let mm = if g.field.kind() == Kind::Length { units.scale() } else { 1.0 };
        let at = match (g.motion, v) {
            (Motion::Linear { dir, gain }, Some(v)) => g.at0 + dir * gain * (v - g.v0) * mm,
            (Motion::Turn { o, axis, gain }, Some(v)) => turn(g.at0, o, axis, (v - g.v0) * gain),
            _ => g.at0,
        };
        let me = hs.iter().enumerate().filter(|(_, h)| h.field == g.field).nth(g.which).map(|(i, _)| i);
        let h = Handle { field: g.field, at, motion: g.motion, value: v, arrow: !matches!(g.field, Field::Distance | Field::Radius) };
        match me {
            Some(i) => hs[i] = h,
            None if g.which == 0 => hs.push(h),
            None => {}
        }
    }
    if hs.is_empty() {
        return;
    }
    let hover: Option<(Field, usize)> = ui.ctx().data(|d| d.get_temp::<Option<(Field, usize)>>(hover_id())).flatten();
    let accent = crate::theme::accent();
    for (i, h) in hs.iter().enumerate() {
        let which = hs[..i].iter().filter(|x| x.field == h.field).count();
        let key = Some((h.field, which));
        let dragged = drag.is_some_and(|g| (g.field, g.which) == (h.field, which));
        let on = dragged || (drag.is_none() && hover == key);
        let c = if h.value.is_some() { accent } else { crate::theme::muted() };
        let (w, c) = if on { (3.5, c) } else { (2.2, c.gamma_multiply(0.9)) };
        let s = to_screen(app, rect, h.at);
        if let Some(d) = screen_dir(app, rect, h) {
            if h.arrow {
                let tip = s + d * ARROW_PX;
                painter.line_segment([s, tip], Stroke::new(w, c));
                let side = egui::vec2(-d.y, d.x);
                let head = 11.0;
                painter.add(egui::Shape::convex_polygon(vec![tip + d * 2.0, tip - d * head + side * head * 0.5, tip - d * head - side * head * 0.5], c, Stroke::NONE));
            } else {
                // a bar across the edge, the way the face moves
                let half = ARROW_PX * 0.4;
                painter.line_segment([s - d * half, s + d * half], Stroke::new(w, c));
                for e in [-1.0f32, 1.0] {
                    let tip = s + d * half * e;
                    let side = egui::vec2(-d.y, d.x);
                    painter.add(egui::Shape::convex_polygon(vec![tip + d * e * 2.0, tip - d * e * 8.0 + side * 4.0, tip - d * e * 8.0 - side * 4.0], c, Stroke::NONE));
                }
            }
        }
        painter.circle_filled(s, if on { 6.0 } else { 5.0 }, Color32::WHITE);
        painter.circle_stroke(s, if on { 6.0 } else { 5.0 }, Stroke::new(2.0, c));
        if on {
            let text = match (h.value, h.field.kind()) {
                (Some(v), Kind::Angle) => format!("{}°", crate::expr::trim(v, 3)),
                (Some(v), _) => format!("{} {}", crate::expr::trim(v, 3), units.label()),
                (None, _) => "expression".into(),
            };
            let at = s + egui::vec2(14.0, -14.0);
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), crate::theme::text());
            let r = egui::Rect::from_min_size(at - egui::vec2(0.0, galley.size().y), galley.size()).expand2(egui::vec2(6.0, 3.0));
            painter.rect(r, 4.0, crate::theme::window(), Stroke::new(1.0, c), egui::StrokeKind::Outside);
            painter.galley(r.min + egui::vec2(6.0, 3.0), galley, crate::theme::text());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_point_on_a_triangle() {
        let (a, b, c) = (DVec3::ZERO, DVec3::X * 10.0, DVec3::Y * 10.0);
        assert_eq!(closest_on_triangle(DVec3::new(2.0, 2.0, 5.0), a, b, c), DVec3::new(2.0, 2.0, 0.0));
        assert_eq!(closest_on_triangle(DVec3::new(-3.0, -3.0, 0.0), a, b, c), a);
        assert_eq!(closest_on_triangle(DVec3::new(5.0, -4.0, 1.0), a, b, c), DVec3::new(5.0, 0.0, 0.0));
        assert!((closest_on_triangle(DVec3::new(10.0, 10.0, 0.0), a, b, c) - DVec3::new(5.0, 5.0, 0.0)).length() < 1e-12);
    }

    #[test]
    fn turning_about_an_axis() {
        let p = turn(DVec3::new(10.0, 0.0, 0.0), DVec3::ZERO, DVec3::Z, 90.0);
        assert!((p - DVec3::new(0.0, 10.0, 0.0)).length() < 1e-9);
    }

    #[test]
    fn fields_of_ops() {
        let mut e = Op::new_default("extrude").unwrap();
        *field_mut(&mut e, Field::Depth).unwrap() = "12".into();
        assert!(matches!(&e, Op::Extrude { depth, .. } if depth == "12"));
        assert!(field_mut(&mut e, Field::Radius).is_none());
        let mut f = Op::new_default("fillet").unwrap();
        assert!(field_mut(&mut f, Field::Radius).is_some());
        let mut r = Op::new_default("revolve").unwrap();
        assert!(field_mut(&mut r, Field::Angle).is_some());
    }
}
