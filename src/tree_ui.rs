//! The tree row shared by the side panels (Part Studio features, Assembly instances and mates,
//! Manufacture operations and tools): one height, indent, icon column, selection mark and hover
//! state, taken from the theme, so every tab's tree looks the same.
//!
//! A row is: fold arrow, icon, name (and a muted suffix), then on the right a muted note
//! (`meta`), a slot for buttons (shown on hover or selection, or always with `keep`) and a status dot.

use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, CornerRadius, Rect, Response, Sense, Stroke, Ui};

use crate::{icons, theme};

/// Indent per tree level.
pub const INDENT: f32 = 18.0;

/// What a row's status dot says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    /// Built, solved.
    Ok,
    /// Built with warnings.
    Warn,
    /// Failed, can't be satisfied.
    Error,
    /// Suppressed: a hollow ring.
    Off,
    /// Being made: a turning arc.
    Busy,
}

/// One tree row. Build with [`Row::new`] and the setters, then [`Row::show`].
#[derive(Clone, Default)]
pub struct Row<'a> {
    depth: u8,
    fold: Option<bool>,
    icon: &'a str,
    name: &'a str,
    suffix: &'a str,
    meta: &'a str,
    status: Option<Status>,
    sel: bool,
    dim: bool,
    struck: bool,
    error: bool,
    slot: f32,
    keep: bool,
    drag: bool,
    lead: Option<(&'a str, Color32)>,
    meta_share: f32,
}

/// What came of showing a row.
pub struct RowOut {
    pub resp: Response,
    /// The fold arrow was clicked (not the rest of the row).
    pub fold_clicked: bool,
    /// Where the row's buttons go, when they show (right to left with [`in_slot`]).
    pub slot: Option<Rect>,
}

impl<'a> Row<'a> {
    pub fn new(icon: &'a str, name: &'a str) -> Self {
        Row { icon, name, ..Default::default() }
    }
    pub fn depth(mut self, d: u8) -> Self {
        self.depth = d;
        self
    }
    /// A fold arrow, open or closed.
    pub fn fold(mut self, open: bool) -> Self {
        self.fold = Some(open);
        self
    }
    /// Muted text right after the name, like an instance's "<2>".
    pub fn suffix(mut self, s: &'a str) -> Self {
        self.suffix = s;
        self
    }
    /// A muted note at the right (tool and time, the parts a mate joins, a count).
    pub fn meta(mut self, s: &'a str) -> Self {
        self.meta = s;
        self
    }
    pub fn status(mut self, s: Option<Status>) -> Self {
        self.status = s;
        self
    }
    pub fn selected(mut self, on: bool) -> Self {
        self.sel = on;
        self
    }
    /// Out of sight (hidden, rolled back): icon and name muted.
    pub fn dim(mut self, on: bool) -> Self {
        self.dim = on;
        self
    }
    /// Suppressed: name muted and struck through.
    pub fn struck(mut self, on: bool) -> Self {
        self.struck = on;
        self
    }
    /// Failing: icon and name in the error colour.
    pub fn error(mut self, on: bool) -> Self {
        self.error = on;
        self
    }
    /// Room for buttons at the right, shown while the row is hovered; with `keep`, always.
    pub fn slot(mut self, w: f32, keep: bool) -> Self {
        self.slot = w;
        self.keep = keep;
        self
    }
    /// The row can be dragged (to reorder).
    pub fn draggable(mut self, on: bool) -> Self {
        self.drag = on;
        self
    }
    /// The most of the row's text room the meta may take (0.45 unless set).
    pub fn meta_share(mut self, f: f32) -> Self {
        self.meta_share = f;
        self
    }
    /// A small icon in front of the meta (a note or warning mark).
    pub fn lead(mut self, icon: &'a str, col: Color32) -> Self {
        self.lead = Some((icon, col));
        self
    }

    pub fn show(self, ui: &mut Ui) -> RowOut {
        let h = theme::look().row_h;
        let sense = if self.drag { Sense::click_and_drag() } else { Sense::click() };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), sense);
        let over = ui.rect_contains_pointer(rect);
        paint_bg(ui, rect, self.sel, over);
        let p = ui.painter_at(rect);
        let x0 = rect.left() + 4.0 + self.depth as f32 * INDENT;
        let arrow = Rect::from_min_size(egui::pos2(x0, rect.center().y - 6.0), egui::vec2(12.0, 12.0));
        if let Some(open) = self.fold {
            icons::image(if open { "chevronDown" } else { "chevronRight" }, 12.0).tint(theme::muted()).paint_at(ui, arrow);
        }
        let ic = Rect::from_min_size(egui::pos2(x0 + 15.0, rect.center().y - 8.0), egui::vec2(16.0, 16.0));
        let icol = if self.error {
            theme::error_soft()
        } else if self.dim || self.struck {
            theme::muted()
        } else if theme::look().accent_tree_icons {
            theme::accent()
        } else {
            tree_icon()
        };
        icons::image(self.icon, 16.0).tint(icol).paint_at(ui, ic);

        // from the right: the status dot, the button slot, the meta
        let mut right = rect.right() - 6.0;
        if let Some(s) = self.status {
            status_dot(ui, egui::pos2(right - 4.0, rect.center().y), s);
            right -= 14.0;
        }
        let show_slot = self.slot > 0.0 && (self.keep || over);
        let slot = show_slot.then(|| Rect::from_min_max(egui::pos2(right - self.slot, rect.top()), egui::pos2(right, rect.bottom())));
        if show_slot {
            right -= self.slot + 2.0;
        }
        let tx = ic.right() + 6.0;
        let fg = if self.error {
            theme::error_soft()
        } else if self.dim || self.struck {
            theme::muted()
        } else {
            theme::text()
        };
        let font = egui::FontId::proportional(theme::body_size());
        let small = egui::FontId::proportional(theme::look().small);
        // the meta keeps up to 45 % of the room; the name gets the rest and is cut first
        let room = (right - tx).max(0.0);
        let meta_g = (!self.meta.is_empty() && !(show_slot && !self.keep))
            .then(|| one_line(ui, self.meta, small.clone(), theme::muted(), room * if self.meta_share > 0.0 { self.meta_share } else { 0.45 }));
        let lead_w = if self.lead.is_some() && meta_g.is_some() { 15.0 } else { 0.0 };
        let meta_w = meta_g.as_ref().map(|g| g.size().x + 10.0 + lead_w).unwrap_or(0.0);
        let name_room = (room - meta_w).max(0.0);
        let g = one_line(ui, self.name, font.clone(), fg, name_room);
        let name_w = g.size().x;
        let ty = rect.center().y - g.size().y / 2.0;
        if self.struck {
            p.hline(egui::Rangef::new(tx, tx + name_w), rect.center().y, Stroke::new(1.0, theme::muted()));
        }
        p.galley(egui::pos2(tx, ty), g, fg);
        if !self.suffix.is_empty() && name_room - name_w > 20.0 {
            let sg = one_line(ui, self.suffix, font, theme::muted(), name_room - name_w - 4.0);
            p.galley(egui::pos2(tx + name_w + 4.0, rect.center().y - sg.size().y / 2.0), sg, theme::muted());
        }
        if let Some(mg) = meta_g {
            let mx = right - mg.size().x;
            if let Some((icon, col)) = self.lead {
                let r = Rect::from_center_size(egui::pos2(mx - 9.0, rect.center().y), egui::vec2(12.0, 12.0));
                icons::image(icon, 12.0).tint(col).paint_at(ui, r);
            }
            p.galley(egui::pos2(mx, rect.center().y - mg.size().y / 2.0), mg, theme::muted());
        } else if let (Some((icon, col)), false) = (self.lead, show_slot) {
            let r = Rect::from_center_size(egui::pos2(right - 6.0, rect.center().y), egui::vec2(12.0, 12.0));
            icons::image(icon, 12.0).tint(col).paint_at(ui, r);
        }
        let fold_clicked = self.fold.is_some() && resp.clicked() && resp.interact_pointer_pos().is_some_and(|q| q.x < arrow.right() + 3.0);
        RowOut { resp, fold_clicked, slot }
    }
}

/// The icon colour of tree rows: between text and muted.
pub fn tree_icon() -> Color32 {
    theme::lerp(theme::text(), theme::muted(), 0.45)
}

/// One line of text cut with an ellipsis to `w`.
fn one_line(ui: &Ui, text: &str, font: egui::FontId, col: Color32, w: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, col);
    job.wrap = TextWrapping::truncate_at_width(w.max(1.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A row's background: the theme's selection mark when picked, a soft fill when hovered.
pub fn paint_bg(ui: &Ui, rect: Rect, picked: bool, hovered: bool) {
    let look = theme::look();
    let p = ui.painter();
    let rr = CornerRadius::same(theme::radius());
    if picked {
        p.rect_filled(rect, rr, theme::sel_fill());
        match look.tree_sel {
            theme::TreeSel::Fill => {}
            theme::TreeSel::Bar => {
                let bar = Rect::from_min_size(rect.min + egui::vec2(0.0, 4.0), egui::vec2(3.0, rect.height() - 8.0));
                p.rect_filled(bar, CornerRadius::same(2), theme::accent());
            }
            theme::TreeSel::Outline => {
                p.rect_stroke(rect.shrink(0.5), rr, Stroke::new(1.5, theme::accent()), egui::StrokeKind::Inside);
            }
        }
    } else if hovered {
        p.rect_filled(rect, rr, theme::panel_2());
    }
}

/// A 7 px status dot centred on `c`.
pub fn status_dot(ui: &Ui, c: egui::Pos2, s: Status) {
    let p = ui.painter();
    match s {
        Status::Ok => {
            p.circle_filled(c, 3.5, theme::ok_green());
        }
        Status::Warn => {
            p.circle_filled(c, 3.5, theme::warn());
        }
        Status::Error => {
            p.circle_filled(c, 3.5, theme::error_soft());
        }
        Status::Off => {
            p.circle_stroke(c, 3.0, Stroke::new(1.3, theme::muted()));
        }
        Status::Busy => {
            // a quarter-open ring that turns
            let t = ui.input(|i| i.time) as f32 * 5.0;
            let pts: Vec<egui::Pos2> = (0..=18).map(|k| t + k as f32 / 18.0 * std::f32::consts::TAU * 0.75).map(|a| c + egui::vec2(a.cos(), a.sin()) * 3.5).collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.5, theme::accent())));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}

/// A section header like "Features (53)": fold arrow, title, count, a muted summary at the right and
/// room for buttons after it (always shown). Returns the header (clicked folds it) and the button slot.
pub fn header(ui: &mut Ui, title: &str, count: Option<usize>, summary: &str, summary_col: Option<Color32>, open: Option<bool>, buttons: f32) -> (Response, Option<Rect>) {
    let h = theme::look().row_h;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click());
    let p = ui.painter_at(rect);
    let mut x = rect.left() + 4.0;
    if let Some(o) = open {
        let a = Rect::from_min_size(egui::pos2(x, rect.center().y - 6.0), egui::vec2(12.0, 12.0));
        icons::image(if o { "chevronDown" } else { "chevronRight" }, 12.0).tint(theme::muted()).paint_at(ui, a);
        x += 16.0;
    }
    let font = egui::FontId::new(theme::body_size(), theme::medium());
    let g = p.layout_no_wrap(title.to_string(), font, theme::text());
    let tw = g.size().x;
    p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, theme::text());
    x += tw;
    if let Some(n) = count {
        let g = p.layout_no_wrap(format!(" ({n})"), egui::FontId::proportional(theme::body_size()), theme::muted());
        let w = g.size().x;
        p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, theme::muted());
        x += w;
    }
    let right = rect.right() - 2.0 - buttons;
    if !summary.is_empty() {
        let small = egui::FontId::proportional(theme::look().small);
        let g = one_line(ui, summary, small, summary_col.unwrap_or(theme::muted()), (right - x - 14.0).max(0.0));
        p.galley(egui::pos2(right - 4.0 - g.size().x, rect.center().y - g.size().y / 2.0), g, summary_col.unwrap_or(theme::muted()));
    }
    let slot = (buttons > 0.0).then(|| Rect::from_min_max(egui::pos2(rect.right() - buttons, rect.top()), egui::pos2(rect.right(), rect.bottom())));
    (resp, slot)
}

/// Widgets in a row's button slot, right to left.
pub fn in_slot<R>(ui: &mut Ui, slot: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    // a child that takes no room in the tree: the row already did
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(slot).layout(egui::Layout::right_to_left(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 2.0;
    add(&mut child)
}

/// A small frameless icon button for row and header slots.
pub fn icon_button(ui: &mut Ui, icon: &str, tip: &str, enabled: bool) -> Response {
    let r = ui.add_enabled(enabled, egui::Button::image(icons::image(icon, 13.0).tint(theme::muted())).frame(false).min_size(egui::vec2(20.0, 20.0)));
    r.on_hover_text(tip)
}

/// A state toggle in a row slot (an instance's pin or eye): accent when on or hovered.
pub fn toggle_icon(ui: &mut Ui, icon: &str, on: bool, tip: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
    let col = if r.hovered() {
        theme::accent()
    } else if on {
        theme::text()
    } else {
        theme::muted()
    };
    icons::image(icon, 13.0).tint(col).paint_at(ui, Rect::from_center_size(rect.center(), egui::vec2(13.0, 13.0)));
    r.on_hover_text(tip)
}

/// A muted line of help under a branch, indented to the names.
pub fn hint(ui: &mut Ui, depth: u8, text: &str) {
    let left = (4.0 + depth as f32 * INDENT + 37.0) as i8;
    egui::Frame::new().inner_margin(egui::Margin { left, right: 6, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.label(egui::RichText::new(text).color(theme::muted()).size(theme::look().small + 0.5));
    });
}

/// The filter box at the top of a tree.
pub fn filter_box(ui: &mut Ui, text: &mut String, hint: &str) {
    ui.horizontal(|ui| {
        ui.add(icons::image("filter", 16.0).tint(theme::muted()));
        ui.add(egui::TextEdit::singleline(text).hint_text(egui::RichText::new(hint).color(theme::muted())).desired_width(ui.available_width()));
    });
    ui.add_space(4.0);
}

/// Whether a filter matches any of the words given.
pub fn matches(filter: &str, words: &[&str]) -> bool {
    let f = filter.trim().to_lowercase();
    f.is_empty() || words.iter().any(|w| w.to_lowercase().contains(&f))
}
