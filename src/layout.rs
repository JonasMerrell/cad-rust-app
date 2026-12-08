//! Window layouts: where the tools, the feature tree, feature dialogs and document tabs go,
//! and how tools are reached. Independent of the theme (colours and sizes).
//! Classic is today's layout and the default; the rest are candidates, picked in
//! Preferences → Layout. Phone mode always uses its own layout.

use std::sync::atomic::{AtomicUsize, Ordering};

use egui::{CornerRadius, RichText, Sense, Stroke, Ui};

use crate::doc::Ref;
use crate::{icons, theme};

/// How Part Studio tools are reached.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tools {
    /// One row of icon chips across the top.
    Top,
    /// Labelled tools sorted into tabs (Create, Modify, Pattern, …).
    Ribbon,
    /// A vertical icon rail down the left edge.
    Rail,
    /// No toolbar: a command bar in the viewport suggests tools for the selection.
    Command,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tree {
    Left,
    Right,
    /// A panel floating over the viewport.
    Floating,
}

pub struct Layout {
    pub id: &'static str,
    pub name: &'static str,
    pub blurb: &'static str,
    pub tools: Tools,
    pub tree: Tree,
    /// Feature dialogs fill the tree's panel instead of floating over the viewport.
    pub docked_dialog: bool,
    /// Document tabs across the top instead of the bottom.
    pub tabs_top: bool,
    /// The viewport runs to the window edges (no card gap around it).
    pub full_bleed: bool,
}

pub const LAYOUTS: &[Layout] = &[
    Layout {
        id: "classic",
        name: "Classic",
        blurb: "Today's layout: tool chips across the top, the tree on the left, dialogs floating over the model, tabs at the bottom.",
        tools: Tools::Top,
        tree: Tree::Left,
        docked_dialog: false,
        tabs_top: false,
        full_bleed: false,
    },
    Layout {
        id: "property-panel",
        name: "Property Panel",
        blurb: "A feature's dialog takes over the left panel while you edit it, like a property manager, so nothing covers the model.",
        tools: Tools::Top,
        tree: Tree::Left,
        docked_dialog: true,
        tabs_top: false,
        full_bleed: false,
    },
    Layout {
        id: "ribbon",
        name: "Ribbon",
        blurb: "Labelled tools sorted into tabs (Create, Modify, Pattern, Surface, Sheet metal); document tabs on top; docked dialogs.",
        tools: Tools::Ribbon,
        tree: Tree::Left,
        docked_dialog: true,
        tabs_top: true,
        full_bleed: false,
    },
    Layout {
        id: "canvas",
        name: "Canvas",
        blurb: "The model runs edge to edge: tools in a slim rail on the left, the feature tree floats over the viewport (and steps aside while you sketch), tabs on top.",
        tools: Tools::Rail,
        tree: Tree::Floating,
        docked_dialog: true,
        tabs_top: true,
        full_bleed: true,
    },
    Layout {
        id: "command",
        name: "Command",
        blurb: "No toolbar. Select something and a bar under the model offers what fits it (edge: Fillet, Chamfer; face: Sketch, Shell, Hole…); type for the rest.",
        tools: Tools::Command,
        tree: Tree::Right,
        docked_dialog: true,
        tabs_top: true,
        full_bleed: false,
    },
    Layout {
        id: "right-hand",
        name: "Right-hand",
        blurb: "The feature tree and feature dialogs on the right, next to the view tools; the left edge stays free for the model.",
        tools: Tools::Top,
        tree: Tree::Right,
        docked_dialog: true,
        tabs_top: false,
        full_bleed: false,
    },
];

static CUR: AtomicUsize = AtomicUsize::new(0);
static PHONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const CLASSIC: &Layout = &LAYOUTS[0];

/// The layout in use; Classic while in phone mode.
pub fn get() -> &'static Layout {
    if PHONE.load(Ordering::Relaxed) { CLASSIC } else { &LAYOUTS[CUR.load(Ordering::Relaxed)] }
}

/// The chosen layout, whatever the phone mode.
pub fn chosen() -> usize {
    CUR.load(Ordering::Relaxed)
}

pub fn set_phone(phone: bool) {
    PHONE.store(phone, Ordering::Relaxed);
}

pub fn index_of(id: &str) -> Option<usize> {
    LAYOUTS.iter().position(|l| l.id.eq_ignore_ascii_case(id))
}

pub fn set(i: usize) {
    CUR.store(i.min(LAYOUTS.len() - 1), Ordering::Relaxed);
    if let Some(p) = pref_path() {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, format!("{}\n", LAYOUTS[chosen()].id));
    }
}

/// `CAD_LAYOUT=<id>` wins, then `~/.config/cad-rust-app/layout`; Classic by default.
pub fn load_pref() {
    let saved = pref_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| index_of(t.trim()));
    let i = std::env::var("CAD_LAYOUT").ok().and_then(|t| index_of(t.trim())).or(saved).unwrap_or(0);
    CUR.store(i, Ordering::Relaxed);
}

fn pref_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
    Some(base.join("cad-rust-app").join("layout"))
}

/// The ribbon's tabs and their feature kinds.
pub const RIBBON: &[(&str, &[&str])] = &[
    ("Create", &["sketch", "plane", "extrude", "revolve", "sweep", "loft", "thicken", "rib", "helix"]),
    ("Modify", &["fillet", "chamfer", "shell", "hole", "draft", "moveFace", "deleteFace", "split", "boolean", "transform"]),
    ("Pattern", &["linearPattern", "circularPattern", "curvePattern", "pointPattern", "mirror"]),
    ("Surface", &["surfaceExtrude", "surfaceRevolve", "surfaceLoft", "fill", "offsetSurface", "knit"]),
    ("Sheet metal", &["sheetMetal", "flange", "tab", "convertSheet"]),
    ("Insert", &["derived", "heal"]),
];

/// A ribbon tool: icon above a short label.
pub fn ribbon_button(ui: &mut Ui, icon: &str, label: &str, tip: &str, enabled: bool) -> egui::Response {
    let font = egui::FontId::proportional((theme::body_size() - 1.5).max(10.0));
    let g = ui.painter().layout_no_wrap(label.to_string(), font, theme::text());
    let w = (g.size().x + 14.0).max(52.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 50.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if resp.hovered() && enabled {
        p.rect(rect, CornerRadius::same(theme::radius()), theme::hover_fill(), Stroke::new(1.0, theme::hover_stroke()), egui::StrokeKind::Inside);
    }
    let alpha = if enabled { 1.0 } else { 0.4 };
    let ir = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 17.0), egui::vec2(22.0, 22.0));
    icons::image(icon, 22.0).tint(theme::icon().gamma_multiply(alpha)).paint_at(ui, ir);
    ui.painter().galley(egui::pos2(rect.center().x - g.size().x / 2.0, rect.top() + 32.0), g, theme::text().gamma_multiply(alpha));
    resp.on_hover_text(tip)
}

/// A tab in the ribbon's tab row.
pub fn ribbon_tab(ui: &mut Ui, label: &str, on: bool) -> egui::Response {
    let font = if on { egui::FontId::new(theme::body_size(), theme::medium()) } else { egui::FontId::proportional(theme::body_size()) };
    let col = if on { theme::text() } else { theme::muted() };
    let g = ui.painter().layout_no_wrap(label.to_string(), font, col);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + 20.0, 24.0), Sense::click());
    if on {
        ui.painter().hline(egui::Rangef::new(rect.left() + 6.0, rect.right() - 6.0), rect.bottom() - 1.0, Stroke::new(2.0, theme::accent()));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(theme::radius()), theme::panel_2());
    }
    ui.painter().galley(egui::pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0 - 1.0), g, col);
    resp
}

/// Tools that fit what is selected, best first, for the Command layout's bar.
pub fn suggestions(picks: &[Ref]) -> Vec<&'static str> {
    let has = |f: fn(&Ref) -> bool| picks.iter().any(f);
    let only = |f: fn(&Ref) -> bool| !picks.is_empty() && picks.iter().all(f);
    let mut v: Vec<&'static str> = vec![];
    if picks.is_empty() {
        v.extend(["sketch", "plane", "extrude", "revolve", "helix"]);
    } else if only(|r| matches!(r, Ref::Region { .. })) {
        v.extend(["extrude", "revolve", "sweep", "loft", "surfaceExtrude"]);
    } else if only(|r| matches!(r, Ref::Edge { .. })) {
        v.extend(["fillet", "chamfer", "sweep", "helix"]);
    } else if only(|r| matches!(r, Ref::Face { .. })) {
        v.extend(["sketch", "fillet", "chamfer", "shell", "hole", "draft", "moveFace", "deleteFace", "plane", "mirror"]);
    } else if only(|r| matches!(r, Ref::OriginPlane { .. } | Ref::FeaturePlane { .. })) {
        v.extend(["sketch", "plane", "mirror"]);
    } else if has(|r| matches!(r, Ref::Body { .. })) {
        v.extend(["shell", "linearPattern", "circularPattern", "mirror", "boolean", "transform", "split"]);
    } else {
        v.extend(["fillet", "chamfer", "extrude", "sketch"]);
    }
    v
}

/// What the selection is, in words, for the command bar.
pub fn describe(picks: &[Ref]) -> String {
    if picks.is_empty() {
        return "Nothing selected".into();
    }
    let n = picks.len();
    let kind = |r: &Ref| match r {
        Ref::Face { .. } => "face",
        Ref::Edge { .. } => "edge",
        Ref::Vertex { .. } => "vertex",
        Ref::Region { .. } => "sketch region",
        Ref::Body { .. } => "part",
        Ref::OriginPlane { .. } | Ref::FeaturePlane { .. } => "plane",
        _ => "item",
    };
    let first = kind(&picks[0]);
    if picks.iter().all(|r| kind(r) == first) {
        if n == 1 { format!("1 {first}") } else { format!("{n} {first}s") }
    } else {
        format!("{n} items")
    }
}

/// The layout list for Preferences: a small diagram, the name and a line on each.
/// Returns the layout clicked.
pub fn picker(ui: &mut Ui) -> Option<usize> {
    ui.set_min_width(340.0);
    let cur = chosen();
    let mut picked = None;
    for (i, l) in LAYOUTS.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::click());
        let p = ui.painter();
        if i == cur {
            p.rect_filled(rect, CornerRadius::same(theme::radius()), theme::sel_fill());
        } else if resp.hovered() {
            p.rect_filled(rect, CornerRadius::same(theme::radius()), theme::panel_2());
        }
        let d = egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 6.0), egui::vec2(52.0, 34.0));
        diagram(p, d, l);
        let x = d.right() + 10.0;
        let name = if i == cur { format!("{}  ✔", l.name) } else { l.name.to_string() };
        p.text(egui::pos2(x, rect.top() + 6.0), egui::Align2::LEFT_TOP, name, egui::FontId::new(theme::body_size(), theme::medium()), theme::text());
        let blurb = ui.painter().layout(l.blurb.to_string(), egui::FontId::proportional(10.5), theme::muted(), rect.right() - x - 6.0);
        ui.painter().with_clip_rect(rect).galley(egui::pos2(x, rect.top() + 21.0), blurb, theme::muted());
        if resp.on_hover_text(l.blurb).clicked() {
            picked = Some(i);
        }
    }
    picked
}

/// A thumbnail of the layout: panels as blocks.
fn diagram(p: &egui::Painter, r: egui::Rect, l: &Layout) {
    let line = theme::border();
    let block = theme::lerp(theme::panel_2(), theme::muted(), 0.35);
    let acc = theme::accent();
    p.rect(r, 3.0, theme::panel(), Stroke::new(1.0, line), egui::StrokeKind::Inside);
    let mut top = r.top() + 2.0;
    let mut bottom = r.bottom() - 2.0;
    let (mut left, mut right) = (r.left() + 2.0, r.right() - 2.0);
    if l.tabs_top {
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(left + 14.0, top + 3.0)), 1.0, block);
        top += 5.0;
    } else {
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(left, bottom - 3.0), egui::pos2(left + 14.0, bottom)), 1.0, block);
        bottom -= 5.0;
    }
    match l.tools {
        Tools::Top => {
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + 4.0)), 1.0, acc.gamma_multiply(0.7));
            top += 6.0;
        }
        Tools::Ribbon => {
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + 8.0)), 1.0, acc.gamma_multiply(0.7));
            top += 10.0;
        }
        Tools::Rail => {
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(left + 4.0, bottom)), 1.0, acc.gamma_multiply(0.7));
            left += 6.0;
        }
        Tools::Command => {}
    }
    let tree_w = 13.0;
    let view = match l.tree {
        Tree::Left => {
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(left + tree_w, bottom)), 1.0, block);
            egui::Rect::from_min_max(egui::pos2(left + tree_w + 2.0, top), egui::pos2(right, bottom))
        }
        Tree::Right => {
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(right - tree_w, top), egui::pos2(right, bottom)), 1.0, block);
            right -= tree_w + 2.0;
            egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom))
        }
        Tree::Floating => egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom)),
    };
    p.rect_filled(view, 1.0, theme::vp::background());
    p.rect_stroke(view, 1.0, Stroke::new(0.5, line), egui::StrokeKind::Inside);
    if l.tree == Tree::Floating {
        p.rect_filled(egui::Rect::from_min_size(view.min + egui::vec2(2.0, 2.0), egui::vec2(tree_w - 2.0, view.height() - 4.0)), 2.0, block.gamma_multiply(0.85));
    }
    if l.tools == Tools::Command {
        let c = egui::pos2(view.center().x, view.bottom() - 4.0);
        p.rect_filled(egui::Rect::from_center_size(c, egui::vec2(view.width() * 0.6, 4.0)), 2.0, acc.gamma_multiply(0.7));
    }
}

/// The Command layout's bar under the model: what is selected, a command field, and the tools that fit.
/// Returns the feature kind clicked, or `Some("")` when the command field was clicked.
pub fn command_bar(ui: &mut Ui, rect: egui::Rect, picks: &[Ref], ready: bool, recent: &[&'static str]) -> Option<&'static str> {
    let mut out = None;
    let sugg = suggestions(picks);
    egui::Area::new(egui::Id::new("command-bar")).order(egui::Order::Middle).pivot(egui::Align2::CENTER_BOTTOM).fixed_pos(egui::pos2(rect.center().x, rect.bottom() - 12.0)).show(
        ui.ctx(),
        |ui| {
            egui::Frame::new()
                .fill(theme::window())
                .stroke(Stroke::new(1.0, theme::border()))
                .corner_radius(theme::look().window_radius)
                .shadow(ui.visuals().popup_shadow)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_max_width(rect.width() - 40.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        // the command field: opens the command palette
                        let (fr, fresp) = ui.allocate_exact_size(egui::vec2(190.0, 28.0), Sense::click());
                        ui.painter().rect(
                            fr,
                            CornerRadius::same(theme::radius()),
                            theme::input_fill(),
                            Stroke::new(1.0, if fresp.hovered() { theme::hover_stroke() } else { theme::border() }),
                            egui::StrokeKind::Inside,
                        );
                        icons::image("search", 14.0).tint(theme::muted()).paint_at(ui, egui::Rect::from_center_size(egui::pos2(fr.left() + 14.0, fr.center().y), egui::vec2(14.0, 14.0)));
                        ui.painter().text(
                            egui::pos2(fr.left() + 28.0, fr.center().y),
                            egui::Align2::LEFT_CENTER,
                            "Type a command…  (S)",
                            egui::FontId::proportional(theme::body_size()),
                            theme::muted(),
                        );
                        if fresp.on_hover_text("Search every command (S, / or Ctrl+K)").clicked() {
                            out = Some("");
                        }
                        ui.add_space(6.0);
                        ui.label(RichText::new(describe(picks)).size(theme::look().small).color(theme::muted()));
                        let (r, _) = ui.allocate_exact_size(egui::vec2(1.0, 20.0), Sense::hover());
                        ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, theme::border()));
                        let mut shown = 0;
                        for k in sugg.iter().chain(recent.iter().filter(|k| !sugg.contains(k))).take(8) {
                            let label = crate::doc::kind_label(k);
                            let tip = match crate::app::shortcut(k) {
                                Some(s) => format!("{label} ({s})"),
                                None => label.to_string(),
                            };
                            let main = shown == 0 && !picks.is_empty();
                            let fg = if main { theme::active_text() } else { theme::text() };
                            let mut b = egui::Button::image_and_text(icons::image(k, 16.0).tint(fg), RichText::new(label).size(theme::body_size()).color(fg)).min_size(egui::vec2(0.0, 28.0));
                            if main {
                                b = b.fill(theme::active_fill()).stroke(Stroke::new(1.0, theme::hover_stroke()));
                            }
                            if ui.add_enabled(ready, b).on_hover_text(tip).clicked() {
                                out = Some(*k);
                            }
                            shown += 1;
                        }
                    });
                });
        },
    );
    out
}
