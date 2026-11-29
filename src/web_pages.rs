//! Web pages kept in rCAD: the printer's Mainsail, the CNC's page, a router, ... A short list (name and
//! address) in `~/.config/cad-rust-app/web-pages.json`, edited in the "Web pages" window, opened from
//! the globe button in the top bar, the document menu or command search.
//!
//! On Linux a page opens live in rCAD's web viewer, `rcad-web` (crates/rcad-web, WebKitGTK): one window
//! with a tab per page that rCAD starts once and sends pages to on its stdin, and that closes with rCAD.
//! It is a separate program in its own window because rCAD's wgpu window has nothing a WebKit view can be
//! embedded in on Wayland, and so that `rcad` itself doesn't need WebKitGTK to start. Where the viewer
//! is missing or can't start (no libwebkit2gtk-4.1, Windows, macOS), the page opens in the browser.
//!
//! rCAD only opens pages: it never uploads to the printer or starts anything there.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::RichText;
use serde::{Deserialize, Serialize};

use crate::app::{App, ToastKind};
use crate::theme;

pub const FORMAT: &str = "rcad-web-pages/1";
const FILE: &str = "web-pages.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct WebPage {
    pub name: String,
    /// Empty until it is filled in (the CNC page's address isn't known by default).
    #[serde(default)]
    pub url: String,
}

#[derive(Serialize, Deserialize)]
struct PagesFile {
    format: String,
    pages: Vec<WebPage>,
}

/// The list rCAD starts with: the SimpleCore printer's Mainsail (Moonraker at :7125 behind it) and a
/// CNC entry whose address is for the user to fill in.
pub fn defaults() -> Vec<WebPage> {
    vec![WebPage { name: "Printer — Mainsail".into(), url: "http://192.168.0.169/".into() }, WebPage { name: "CNC".into(), url: String::new() }]
}

fn config_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("cad-rust-app").join(FILE))
}

fn parse(text: &str) -> Option<Vec<WebPage>> {
    let f: PagesFile = serde_json::from_str(text).ok()?;
    (f.format == FORMAT).then_some(f.pages)
}

/// The saved list, or the defaults when there is none yet.
pub fn load() -> Vec<WebPage> {
    config_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| parse(&t)).unwrap_or_else(defaults)
}

pub fn save(pages: &[WebPage]) -> Result<(), String> {
    let p = config_file().ok_or("no home folder to keep the list in")?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let text = serde_json::to_string_pretty(&PagesFile { format: FORMAT.into(), pages: pages.to_vec() }).unwrap_or_default();
    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
}

/// `192.168.0.169` → `http://192.168.0.169`; an address with a scheme stays as it is.
pub fn with_scheme(u: &str) -> String {
    let u = u.trim();
    if u.is_empty() || u.contains("://") { u.to_string() } else { format!("http://{u}") }
}

/// The page named `q` (any case), or a page made from an address.
pub fn find(pages: &[WebPage], q: &str) -> Option<WebPage> {
    let q = q.trim();
    if let Some(p) = pages.iter().find(|p| p.name.eq_ignore_ascii_case(q)) {
        return Some(p.clone());
    }
    let ql = q.to_lowercase();
    if let Some(p) = pages.iter().find(|p| p.name.to_lowercase().contains(&ql)) {
        return Some(p.clone());
    }
    (q.contains('.') || q.contains("://") || q.contains(':')).then(|| WebPage { name: q.split("://").last().unwrap_or(q).trim_end_matches('/').to_string(), url: with_scheme(q) })
}

/// The viewer program: `RCAD_WEB`, else `rcad-web` next to rCAD, else on the PATH.
fn helper() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RCAD_WEB").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let name = "rcad-web";
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))).filter(|p| p.is_file()) {
        return Some(p);
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

struct Viewer {
    child: Child,
    stdin: ChildStdin,
    /// The end of what it wrote to stderr (why it couldn't start).
    stderr: Arc<Mutex<String>>,
    started: Instant,
    /// The page it was started for, opened in the browser if it can't start.
    first: WebPage,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        // closing stdin closes the viewer; reap it so it doesn't linger as a zombie
        let _ = self.child.try_wait();
    }
}

#[derive(Default)]
pub struct WebUi {
    pages: Vec<WebPage>,
    loaded: bool,
    pub edit_open: bool,
    /// Why the last save or start failed.
    error: Option<String>,
    viewer: Option<Viewer>,
    /// "Open the printer's page" after slicing (page index, shown until).
    hint: Option<(usize, Instant)>,
}

impl WebUi {
    pub fn pages(&mut self) -> &[WebPage] {
        if !self.loaded {
            self.pages = load();
            self.loaded = true;
        }
        &self.pages
    }

    /// The list where only `&self` is at hand (command search); read from the file until loaded.
    pub fn list(&self) -> std::borrow::Cow<'_, [WebPage]> {
        if self.loaded { std::borrow::Cow::Borrowed(&self.pages) } else { std::borrow::Cow::Owned(load()) }
    }
}

/// Open page `i` of the list.
pub fn open_index(app: &mut App, i: usize) {
    let Some(p) = app.web.pages().get(i).cloned() else { return };
    if p.url.trim().is_empty() {
        app.web.edit_open = true;
        app.flash(format!("Fill in the address of “{}” first", p.name), ToastKind::Info);
        return;
    }
    open_page(app, p);
}

pub fn open_page(app: &mut App, p: WebPage) {
    let p = WebPage { url: with_scheme(&p.url), ..p };
    app.web.hint = None;
    match show_in_viewer(&mut app.web, &p) {
        Ok(()) => {}
        Err(why) => {
            crate::printing::open_url(&p.url);
            app.flash_info(format!("Opened {} in the browser ({why})", p.name), Some(Duration::from_secs(6)));
        }
    }
}

/// Send `p` to the running viewer, or start one for it.
fn show_in_viewer(w: &mut WebUi, p: &WebPage) -> Result<(), String> {
    let line = format!("{}\n", serde_json::json!({"name": p.name, "url": p.url}));
    if let Some(v) = w.viewer.as_mut() {
        let alive = matches!(v.child.try_wait(), Ok(None));
        if alive && v.stdin.write_all(line.as_bytes()).and_then(|_| v.stdin.flush()).is_ok() {
            return Ok(());
        }
        w.viewer = None;
    }
    let exe = helper().ok_or_else(|| {
        if cfg!(target_os = "linux") { "rCAD's web viewer, rcad-web, isn't installed next to rcad".to_string() } else { "the built-in viewer is Linux only".to_string() }
    })?;
    let mut child = Command::new(&exe).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("could not start {}: {e}", exe.display()))?;
    let mut stdin = child.stdin.take().ok_or("no pipe to the viewer")?;
    let stderr = Arc::new(Mutex::new(String::new()));
    if let Some(mut err) = child.stderr.take() {
        let tail = stderr.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut t = tail.lock().unwrap();
                t.push_str(&String::from_utf8_lossy(&buf[..n]));
                if t.len() > 8000 {
                    let cut = t.len() - 4000;
                    let cut = (cut..t.len()).find(|&i| t.is_char_boundary(i)).unwrap_or(0);
                    t.drain(..cut);
                }
            }
        });
    }
    stdin.write_all(line.as_bytes()).map_err(|e| format!("the viewer closed at once: {e}"))?;
    w.viewer = Some(Viewer { child, stdin, stderr, started: Instant::now(), first: p.clone() });
    w.error = None;
    Ok(())
}

/// Every frame: notice a viewer that couldn't start (then the page opens in the browser), and draw
/// the list window and the after-slicing hint.
pub fn frame(app: &mut App, ctx: &egui::Context) {
    if let Some(v) = app.web.viewer.as_mut() {
        match v.child.try_wait() {
            Ok(Some(status)) => {
                let quick = v.started.elapsed() < Duration::from_secs(15);
                let first = v.first.clone();
                let tail = v.stderr.lock().map(|t| t.clone()).unwrap_or_default();
                app.web.viewer = None;
                if quick && !status.success() {
                    // e.g. "error while loading shared libraries: libwebkit2gtk-4.1.so.0", or no display
                    let why = tail
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .map(|l| l.trim().trim_start_matches("rcad-web: ").to_string())
                        .unwrap_or_else(|| format!("it exited with {status}"));
                    let why = if why.contains("libwebkit2gtk") || why.contains("libjavascriptcoregtk") {
                        format!("{why}; install libwebkit2gtk-4.1 for the built-in viewer")
                    } else {
                        why
                    };
                    app.web.error = Some(format!("The web viewer could not start: {why}"));
                    crate::printing::open_url(&first.url);
                    app.flash(format!("The web viewer could not start, so {} opened in the browser: {why}", first.name), ToastKind::Error);
                }
            }
            Ok(None) if v.started.elapsed() < Duration::from_secs(15) => ctx.request_repaint_after(Duration::from_millis(300)),
            _ => {}
        }
    }
    if app.web.edit_open {
        edit_window(app, ctx);
    }
    hint_ui(app, ctx);
}

/// The pages as menu items (the globe button and the document menu).
pub fn menu(app: &mut App, ui: &mut egui::Ui) {
    ui.set_min_width(230.0);
    let pages = app.web.pages().to_vec();
    let mut open = None;
    for (i, p) in pages.iter().enumerate() {
        let empty = p.url.trim().is_empty();
        let b = egui::Button::image_and_text(crate::icons::image("globe", 15.0).tint(theme::text()), &p.name);
        let r = ui.add(b).on_hover_text(if empty { "No address yet: click to fill it in".to_string() } else { p.url.clone() });
        if r.clicked() {
            open = Some(i);
            ui.close();
        }
    }
    if pages.is_empty() {
        ui.label(RichText::new("No pages yet").color(theme::muted()));
    }
    ui.separator();
    if ui.add(egui::Button::image_and_text(crate::icons::image("settings", 15.0).tint(theme::text()), "Edit web pages…")).clicked() {
        app.web.edit_open = true;
        ui.close();
    }
    if let Some(i) = open {
        open_index(app, i);
    }
}

pub fn open_editor(app: &mut App) {
    app.web.edit_open = true;
}

fn edit_window(app: &mut App, ctx: &egui::Context) {
    app.web.pages();
    let mut open = true;
    let mut changed = false;
    let mut launch = None;
    let mut remove = None;
    let viewer_note = if helper().is_some() {
        "Pages open live in rCAD's web viewer window, one tab each, and stay connected while you work."
    } else if cfg!(target_os = "linux") {
        "rCAD's web viewer (rcad-web) isn't installed next to rcad, so pages open in the browser."
    } else {
        "Pages open in the browser (the built-in viewer is Linux only)."
    };
    egui::Window::new("Web pages").open(&mut open).collapsible(false).resizable(true).min_width(580.0).show(ctx, |ui| {
        ui.label(RichText::new("Machine pages to open from rCAD, such as the printer's Mainsail or the CNC's page.").color(theme::muted()));
        ui.label(RichText::new(viewer_note).size(11.5).color(theme::muted()));
        ui.add_space(6.0);
        egui::Grid::new("web-pages").num_columns(4).spacing([6.0, 6.0]).show(ui, |ui| {
            ui.label(RichText::new("Name").color(theme::muted()));
            ui.label(RichText::new("Address").color(theme::muted()));
            ui.end_row();
            for (i, p) in app.web.pages.iter_mut().enumerate() {
                changed |= ui.add_sized([170.0, 24.0], egui::TextEdit::singleline(&mut p.name).hint_text("Name")).changed();
                changed |= ui.add_sized([280.0, 24.0], egui::TextEdit::singleline(&mut p.url).hint_text("http://…  (fill in)")).changed();
                if ui.add_enabled(!p.url.trim().is_empty(), egui::Button::new("Open")).clicked() {
                    launch = Some(i);
                }
                if ui.add(egui::Button::image(crate::icons::image("close", 13.0).tint(theme::muted()))).on_hover_text("Remove this page").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("+ Add page").clicked() {
                app.web.pages.push(WebPage::default());
                changed = true;
            }
            if ui.button("Restore defaults").on_hover_text("The printer's Mainsail and an empty CNC entry").clicked() {
                app.web.pages = defaults();
                changed = true;
            }
        });
        ui.label(
            RichText::new("Kept in ~/.config/cad-rust-app/web-pages.json. rCAD only shows the pages; anything sent to a machine is what you click there.")
                .size(11.5)
                .color(theme::muted()),
        );
        if let Some(e) = &app.web.error {
            ui.label(RichText::new(e).color(theme::error()));
        }
    });
    if let Some(i) = remove {
        app.web.pages.remove(i);
        changed = true;
    }
    if changed {
        app.web.error = save(&app.web.pages).err().map(|e| format!("Could not save the list: {e}"));
    }
    if let Some(i) = launch {
        open_index(app, i);
    }
    app.web.edit_open = open;
}

/// After G-code is made: offer the page of the machine it is for (`printer` or `cnc`), if one has
/// an address. Only a button to look; nothing is sent.
pub fn hint(app: &mut App, machine: &str) {
    let words: &[&str] = if machine == "cnc" { &["cnc", "mill", "router", "rcnc"] } else { &["mainsail", "fluidd", "printer", "klipper", "octoprint", "moonraker"] };
    let i = app.web.pages().iter().position(|p| !p.url.trim().is_empty() && words.iter().any(|w| p.name.to_lowercase().contains(w)));
    if let Some(i) = i {
        app.web.hint = Some((i, Instant::now() + Duration::from_secs(20)));
    }
}

fn hint_ui(app: &mut App, ctx: &egui::Context) {
    let Some((i, until)) = app.web.hint else { return };
    let Some(p) = app.web.pages.get(i).cloned() else {
        app.web.hint = None;
        return;
    };
    if Instant::now() > until {
        app.web.hint = None;
        return;
    }
    ctx.request_repaint_after(until.saturating_duration_since(Instant::now()));
    let r = app.viewport_rect;
    let mut go = false;
    let mut dismiss = false;
    egui::Area::new(egui::Id::new("web-hint")).order(egui::Order::Foreground).pivot(egui::Align2::RIGHT_BOTTOM).fixed_pos(egui::pos2(r.right() - 14.0, r.bottom() - 14.0)).show(
        ctx,
        |ui| {
            egui::Frame::new()
                .fill(theme::toast())
                .stroke(egui::Stroke::new(1.0, theme::border()))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .shadow(ui.visuals().popup_shadow)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add(egui::Button::image_and_text(crate::icons::image("globe", 15.0).tint(theme::text()), format!("Open {}", p.name)))
                            .on_hover_text(format!("{} (only opens the page; nothing is uploaded)", p.url))
                            .clicked()
                        {
                            go = true;
                        }
                        if ui.add(egui::Button::image(crate::icons::image("close", 12.0).tint(theme::muted())).frame(false)).on_hover_text("Dismiss").clicked() {
                            dismiss = true;
                        }
                    });
                });
        },
    );
    if dismiss {
        app.web.hint = None;
    }
    if go {
        open_index(app, i);
    }
}

/// `rcad web [NAME | URL]`: open a page of the list (or any address) in the viewer, without the editor.
pub fn cli(args: &[String]) -> i32 {
    let pages = load();
    let Some(q) = args.first().filter(|a| !a.starts_with('-')) else {
        if args.iter().any(|a| a == "--help" || a == "-h") || args.is_empty() {
            println!("usage: rcad web [NAME | URL]   open a web page in rCAD's viewer\n\npages (~/.config/cad-rust-app/{FILE}):");
            for p in &pages {
                println!("  {:<24} {}", p.name, if p.url.is_empty() { "(no address yet)" } else { &p.url });
            }
            return if args.is_empty() { 0 } else { 0 };
        }
        eprintln!("unknown option {}\nusage: rcad web [NAME | URL]", args[0]);
        return 2;
    };
    let Some(p) = find(&pages, q) else {
        eprintln!("no page called “{q}”; rcad web lists them");
        return 2;
    };
    if p.url.trim().is_empty() {
        eprintln!("“{}” has no address yet: fill it in under Web pages in rCAD (or in ~/.config/cad-rust-app/{FILE})", p.name);
        return 2;
    }
    let url = with_scheme(&p.url);
    let Some(exe) = helper() else {
        eprintln!("rCAD's web viewer (rcad-web) isn't installed here; opening {url} in the browser");
        crate::printing::open_url(&url);
        return 0;
    };
    match Command::new(&exe).args(["--standalone", "--page", &p.name, &url]).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("could not start {}: {e}", exe.display());
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_round_trips_and_defaults() {
        let d = defaults();
        assert_eq!(d[0].url, "http://192.168.0.169/");
        assert!(d[1].url.is_empty());
        let text = serde_json::to_string(&PagesFile { format: FORMAT.into(), pages: d.clone() }).unwrap();
        assert_eq!(parse(&text), Some(d));
        // another format id is not this list
        assert_eq!(parse(r#"{"format":"something-else","pages":[]}"#), None);
        assert_eq!(parse(r#"{"format":"rcad-web-pages/1","pages":[{"name":"CNC"}]}"#).unwrap()[0].url, "");
    }

    #[test]
    fn finding_pages() {
        let d = defaults();
        assert_eq!(find(&d, "printer — mainsail").unwrap().url, "http://192.168.0.169/");
        assert_eq!(find(&d, "mainsail").unwrap().name, "Printer — Mainsail");
        assert_eq!(find(&d, "192.168.0.50:8080").unwrap().url, "http://192.168.0.50:8080");
        assert!(find(&d, "nothing").is_none());
        assert_eq!(with_scheme("https://x.y"), "https://x.y");
    }
}
