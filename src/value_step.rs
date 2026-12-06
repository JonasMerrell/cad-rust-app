//! Stepping numeric values with the scroll wheel (value boxes) and snapping dragged values
//! (viewport handles): the same step sizes and modifiers for both.
//!
//! Plain: 1 mm (or 1° for angles), Shift: fine (a tenth), Ctrl: coarse (ten times; 15° for angles).

use crate::expr::{Kind, Units};

/// How big a step is: plain, Shift for fine, Ctrl (Cmd) for coarse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Normal,
    Fine,
    Coarse,
}

impl Size {
    pub fn from_mods(m: egui::Modifiers) -> Size {
        if m.command || m.ctrl {
            Size::Coarse
        } else if m.shift {
            Size::Fine
        } else {
            Size::Normal
        }
    }
}

/// The step in document units (degrees for angles).
pub fn step(kind: Kind, units: Units, size: Size) -> f64 {
    match kind {
        Kind::Angle => match size {
            Size::Normal => 1.0,
            Size::Fine => 0.1,
            Size::Coarse => 15.0,
        },
        Kind::Count => match size {
            Size::Fine => 0.1,
            _ => 1.0,
        },
        Kind::Length => {
            // 1 mm in metric documents; a tenth of an inch, a hundredth of a foot
            let base = match units {
                Units::Mm => 1.0,
                Units::Cm => 0.1,
                Units::M => 0.001,
                Units::In => 0.1,
                Units::Ft => 0.01,
            };
            match size {
                Size::Normal => base,
                Size::Fine => base * 0.1,
                Size::Coarse => base * 10.0,
            }
        }
    }
}

/// Decimals needed to show multiples of `step` exactly.
fn decimals_of(step: f64) -> usize {
    (0..9).find(|d| ((step * 10f64.powi(*d as i32)).round() - step * 10f64.powi(*d as i32)).abs() < 1e-9).unwrap_or(9)
}

/// Decimals written in a plain number ("12.50" → 2).
fn decimals_in(s: &str) -> usize {
    s.split_once('.').map(|(_, f)| f.chars().take_while(|c| c.is_ascii_digit()).count()).unwrap_or(0)
}

/// A value box's text stepped `n` steps (negative: down), or None when it isn't a plain number
/// (an expression such as `w / 2` is left alone) or the step would cross or land on zero
/// (a depth, distance or radius doesn't flip sign by scrolling). Counts stay at 1 or more.
pub fn step_text(text: &str, n: i32, step: f64, kind: Kind) -> Option<String> {
    let t = text.trim();
    let v: f64 = t.parse().ok()?;
    if !v.is_finite() || n == 0 {
        return None;
    }
    let dec = decimals_of(step).max(decimals_in(t));
    let raw = v + n as f64 * step;
    let new = (raw * 10f64.powi(dec as i32)).round() / 10f64.powi(dec as i32);
    let new = if kind == Kind::Count {
        if new < 1.0 {
            return None;
        }
        new
    } else {
        if v != 0.0 && (new == 0.0 || new.signum() != v.signum()) {
            return None;
        }
        new
    };
    let s = crate::expr::trim(new, dec);
    (s != t).then_some(s)
}

/// A dragged value snapped to multiples of the step (Shift: fine, Ctrl: coarse).
pub fn snap(v: f64, step: f64) -> f64 {
    if step <= 0.0 {
        return v;
    }
    let dec = decimals_of(step);
    let s = (v / step).round() * step;
    (s * 10f64.powi(dec as i32)).round() / 10f64.powi(dec as i32)
}

/// The text a dragged value is written as.
pub fn fmt(v: f64, step: f64) -> String {
    crate::expr::trim(v, decimals_of(step).max(1))
}

/// Pixels of touchpad scrolling that make one step.
const POINTS_PER_STEP: f32 = 40.0;

/// Wheel steps over `rect` this frame (up is positive) and the modifiers held, or None when the
/// pointer isn't over it or nothing was scrolled. The scroll is taken: the viewport doesn't zoom
/// and no panel scrolls with it.
pub fn wheel(ui: &egui::Ui, rect: egui::Rect) -> Option<(i32, egui::Modifiers)> {
    let ctx = ui.ctx();
    let over = ui.input(|i| i.pointer.hover_pos()).map(|p| rect.contains(p) && ui.layer_id() == ctx.layer_id_at(p).unwrap_or(ui.layer_id())).unwrap_or(false);
    if !over {
        return None;
    }
    let mut lines = 0.0f32;
    let mut points = 0.0f32;
    let mut mods = ui.input(|i| i.modifiers);
    ui.input(|i| {
        for e in &i.events {
            if let egui::Event::MouseWheel { unit, delta, modifiers, .. } = e {
                // Shift+wheel can come as a sideways scroll
                let d = if delta.y != 0.0 { delta.y } else { delta.x };
                match unit {
                    egui::MouseWheelUnit::Point => points += d,
                    _ => lines += d,
                }
                mods = *modifiers;
            }
        }
    });
    if lines == 0.0 && points == 0.0 {
        // still eat the smoothed tail of earlier wheel events
        take_scroll(ui);
        return None;
    }
    take_scroll(ui);
    // egui can run a frame's UI twice (a discarded sizing pass) with the same events: step once
    let frame = ctx.cumulative_frame_nr();
    let seen = egui::Id::new("value-step-frame");
    if ctx.data(|d| d.get_temp::<u64>(seen)) == Some(frame) {
        return None;
    }
    ctx.data_mut(|d| d.insert_temp(seen, frame));
    let id = egui::Id::new("value-step-points");
    let acc = ctx.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0) + points;
    let from_points = (acc / POINTS_PER_STEP).trunc();
    ctx.data_mut(|d| d.insert_temp(id, acc - from_points * POINTS_PER_STEP));
    let n = lines.round() as i32 + from_points as i32;
    (n != 0).then_some((n, mods))
}

fn take_scroll(ui: &egui::Ui) {
    ui.ctx().input_mut(|i| {
        i.smooth_scroll_delta = egui::Vec2::ZERO;
    });
}

/// Gap between wheel steps that starts a new undo step.
const BURST_GAP: f64 = 0.8;

/// Whether a wheel step on the box `id` starts a new burst (one undo step per burst): it does when
/// another box was scrolled last or the wheel rested for a moment.
pub fn burst_starts(ctx: &egui::Context, id: egui::Id) -> bool {
    let key = egui::Id::new("value-step-burst");
    let now = ctx.input(|i| i.time);
    let last = ctx.data(|d| d.get_temp::<(egui::Id, f64)>(key));
    ctx.data_mut(|d| d.insert_temp(key, (id, now)));
    !matches!(last, Some((l, t)) if l == id && now - t < BURST_GAP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_plain_numbers_only() {
        assert_eq!(step_text("10", 1, 1.0, Kind::Length).as_deref(), Some("11"));
        assert_eq!(step_text(" 10 ", -3, 1.0, Kind::Length).as_deref(), Some("7"));
        assert_eq!(step_text("w / 2", 1, 1.0, Kind::Length), None);
        assert_eq!(step_text("10 mm", 1, 1.0, Kind::Length), None);
        assert_eq!(step_text("", 1, 1.0, Kind::Length), None);
    }

    #[test]
    fn keeps_decimals_without_float_noise() {
        assert_eq!(step_text("0.2", 1, 0.1, Kind::Length).as_deref(), Some("0.3"));
        assert_eq!(step_text("12.25", 1, 1.0, Kind::Length).as_deref(), Some("13.25"));
        assert_eq!(step_text("12.25", -1, 0.1, Kind::Length).as_deref(), Some("12.15"));
        assert_eq!(step_text("5", 2, 0.1, Kind::Length).as_deref(), Some("5.2"));
        assert_eq!(step_text("1.5", 1, 10.0, Kind::Length).as_deref(), Some("11.5"));
    }

    #[test]
    fn never_crosses_zero() {
        assert_eq!(step_text("1", -1, 1.0, Kind::Length), None);
        assert_eq!(step_text("0.5", -1, 1.0, Kind::Length), None);
        assert_eq!(step_text("-2", 1, 1.0, Kind::Length).as_deref(), Some("-1"));
        assert_eq!(step_text("-1", 1, 1.0, Kind::Length), None);
        // a zero offset can go either way
        assert_eq!(step_text("0", -1, 1.0, Kind::Length).as_deref(), Some("-1"));
        assert_eq!(step_text("1", -1, 1.0, Kind::Count), None);
        assert_eq!(step_text("2", -1, 1.0, Kind::Count).as_deref(), Some("1"));
    }

    #[test]
    fn step_sizes() {
        let m = |shift, ctrl| egui::Modifiers { shift, ctrl, command: ctrl, ..Default::default() };
        assert_eq!(step(Kind::Length, Units::Mm, Size::from_mods(m(false, false))), 1.0);
        assert_eq!(step(Kind::Length, Units::Mm, Size::from_mods(m(true, false))), 0.1);
        assert_eq!(step(Kind::Length, Units::Mm, Size::from_mods(m(false, true))), 10.0);
        assert_eq!(step(Kind::Angle, Units::Mm, Size::Normal), 1.0);
        assert_eq!(step(Kind::Angle, Units::In, Size::Coarse), 15.0);
        assert!((step(Kind::Length, Units::In, Size::Fine) - 0.01).abs() < 1e-12);
    }

    #[test]
    fn snapping() {
        assert_eq!(snap(12.34, 1.0), 12.0);
        assert_eq!(snap(12.36, 0.1), 12.4);
        assert_eq!(snap(17.0, 10.0), 20.0);
        assert_eq!(fmt(12.0, 1.0), "12");
        assert_eq!(fmt(0.30000000000000004, 0.1), "0.3");
    }
}
