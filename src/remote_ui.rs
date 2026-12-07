//! The start screen's tab of the paired computer's projects (pairing with netdash's rCAD server,
//! then a file tree of its folders, projects, documents and other files), saving an open remote document back after each save, the warning when the other
//! computer's copy changes underneath, and the reload / keep mine / save as copy prompt when a save
//! meets such a change. The network work is in `remote.rs` and runs on threads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, UNIX_EPOCH};

use egui::{Align, Frame, Layout, Margin, RichText};

use crate::app::{App, ToastKind};
use crate::icons;
use crate::remote::{self, Client, Listing, Opened, ProjectFile, Pushed, RemoteDoc, SaveError, Server};
use crate::theme;

/// How often an open remote document is checked for changes made over there.
const POLL: Duration = Duration::from_secs(5);
/// How often the caches of the open working copy are offered back to the other computer.
const CACHE_PUSH: Duration = Duration::from_secs(180);

type Rx<T> = Option<Receiver<T>>;

/// A save that met a change made on the other computer, waiting for the user's choice.
struct Conflict {
    local: PathBuf,
    /// The remote copy's etag now (what "keep mine" may replace).
    theirs: Option<String>,
    copy_name: String,
}

#[derive(Default)]
pub struct RemoteUi {
    server: Option<Server>,
    loaded: bool,
    link_text: String,
    addr: String,
    token: String,
    pairing: Rx<Result<(Server, Listing), String>>,
    pair_error: Option<String>,
    /// The paired computer's files (the last list stays shown while a new one is fetched).
    list: Option<Result<Listing, String>>,
    list_rx: Rx<Result<Listing, String>>,
    /// A change to the folders being asked for, the request under way, and why the last one failed.
    edit: Option<Edit>,
    edit_rx: Rx<Result<String, String>>,
    edit_error: Option<String>,
    /// The name field has been focused once (so Enter can take focus away and submit).
    edit_focused: bool,
    /// A project file being fetched ("<project id>/<path>") and where it went.
    downloading: Option<(String, Receiver<Result<PathBuf, String>>)>,
    filter: String,
    opening: Option<(String, Receiver<Result<Opened, String>>)>,
    /// The open document, when it is a working copy of a remote one.
    current: Option<PathBuf>,
    saving: Option<(PathBuf, Receiver<Result<Pushed, SaveError>>)>,
    /// Saved again while the last save was still going over.
    save_again: Option<PathBuf>,
    conflict: Option<Conflict>,
    /// A reload / keep mine / copy under way: the document to open when it's done (None: stay).
    resolving: Option<Receiver<Result<Option<PathBuf>, String>>>,
    polling: Rx<Result<Option<String>, String>>,
    polled: Option<Instant>,
    /// The remote copy changed (its etag), and the etag the user said "not now" to.
    changed: Option<String>,
    dismissed: Option<String>,
    /// Couldn't reach the other computer at the last check.
    offline: Option<String>,
    /// For waking the UI when a thread is done.
    ctx: Option<egui::Context>,
    /// Cache entries being sent back (`remote::push_cache`), and when that last started.
    cache_push: Rx<Result<usize, String>>,
    cache_pushed: Option<Instant>,
}

fn ensure_loaded(app: &mut App) {
    if !app.remote.loaded {
        app.remote.server = remote::load_server();
        app.remote.loaded = true;
    }
}

/// The paired computer's name for menus ("netdash"), or None when there isn't one.
pub fn paired_name(app: &mut App) -> Option<String> {
    ensure_loaded(app);
    app.remote.server.as_ref().map(|s| s.label())
}

/// Show the paired computer's files (the start screen's tab of them), fetched afresh.
pub fn open_window(app: &mut App) {
    ensure_loaded(app);
    crate::home::show_tab(app, crate::home::Tab::Server);
    app.remote.pair_error = None;
    if app.remote.server.is_some() && app.remote.list_rx.is_none() {
        load_docs(app);
    }
}

fn spawn<T: Send + 'static>(ctx: Option<&egui::Context>, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    let ctx = ctx.cloned();
    std::thread::spawn(move || {
        let _ = tx.send(f());
        if let Some(c) = ctx {
            c.request_repaint();
        }
    });
    rx
}

fn with_client<T: Send + 'static>(app: &App, f: impl FnOnce(&Client) -> T + Send + 'static, err: impl FnOnce(String) -> T + Send + 'static) -> Option<Receiver<T>> {
    let s = app.remote.server.clone()?;
    Some(spawn(app.remote.ctx.as_ref(), move || match Client::connect(&s) {
        Ok(c) => f(&c),
        Err(e) => err(e),
    }))
}

fn load_docs(app: &mut App) {
    app.remote.list_rx = with_client(app, |c| c.listing(), Err);
}

/// A document was opened: follow it when it is a working copy of a remote one.
pub fn document_opened(app: &mut App, p: &Path) {
    let r = &mut app.remote;
    r.current = remote::link_for(p).map(|_| p.to_path_buf());
    r.changed = None;
    r.dismissed = None;
    r.offline = None;
    r.conflict = None;
    // check right away (a working copy opened from the recent list may be behind)
    r.polled = None;
    // and send what the last session here worked out without a save
    r.cache_pushed = None;
}

/// After a save to `p`: send it back when it is a working copy. A note for the "Saved" message.
pub fn after_save(app: &mut App, p: &Path) -> String {
    let Some(link) = remote::link_for(p) else {
        app.remote.current = None;
        return String::new();
    };
    ensure_loaded(app);
    app.remote.current = Some(p.to_path_buf());
    let host = app.remote.server.as_ref().map(|s| s.label()).unwrap_or(link.host.clone());
    if app.remote.server.is_none() {
        return format!(" here only: pair with {host} again (File > Open from another computer) to send it");
    }
    if app.remote.saving.is_some() {
        app.remote.save_again = Some(p.to_path_buf());
    } else {
        start_push(app, p.to_path_buf(), None);
    }
    " (sending it…)".into()
}

fn start_push(app: &mut App, p: PathBuf, base: Option<String>) {
    let q = p.clone();
    if let Some(rx) = with_client(app, move |c| remote::push(c, &q, base.as_deref()), |e| Err(SaveError::Other(e))) {
        app.remote.saving = Some((p, rx));
    }
}

/// Runs every frame (on the start screen too).
pub fn frame(app: &mut App, ctx: &egui::Context) {
    if app.remote.ctx.is_none() {
        app.remote.ctx = Some(ctx.clone());
    }
    poll_results(app);
    poll_remote(app, ctx);
    if app.remote.conflict.is_some() {
        conflict_window(app, ctx);
    } else if app.remote.changed.is_some() && app.remote.changed != app.remote.dismissed && app.remote.saving.is_none() {
        changed_window(app, ctx);
    }
}

fn host_name(app: &App) -> String {
    app.remote.server.as_ref().map(|s| s.label()).unwrap_or_else(|| "the other computer".into())
}

fn poll_results(app: &mut App) {
    if let Some(rx) = &app.remote.pairing {
        if let Ok(res) = rx.try_recv() {
            app.remote.pairing = None;
            match res {
                Ok((s, list)) => {
                    if let Err(e) = remote::save_server(Some(&s)) {
                        app.flash(format!("Paired, but couldn't remember it: {e}"), ToastKind::Error);
                    }
                    app.remote.server = Some(s);
                    app.remote.list = Some(Ok(list));
                    app.remote.token.clear();
                    app.remote.link_text.clear();
                }
                Err(e) => app.remote.pair_error = Some(e),
            }
        }
    }
    if let Some(rx) = &app.remote.list_rx {
        if let Ok(res) = rx.try_recv() {
            app.remote.list_rx = None;
            app.remote.list = Some(res);
        }
    }
    if let Some(rx) = &app.remote.edit_rx {
        if let Ok(res) = rx.try_recv() {
            app.remote.edit_rx = None;
            match res {
                Ok(done) => {
                    app.remote.edit = None;
                    app.remote.edit_error = None;
                    app.flash_info(done, Some(Duration::from_secs(3)));
                    load_docs(app);
                }
                Err(e) => {
                    if app.remote.edit.is_some() {
                        app.remote.edit_error = Some(e);
                    } else {
                        app.flash(e, ToastKind::Error);
                    }
                }
            }
        }
    }
    if let Some((_, rx)) = &app.remote.downloading {
        if let Ok(res) = rx.try_recv() {
            app.remote.downloading = None;
            match res {
                Ok(to) => app.flash_info(format!("Saved a copy to {}", to.display()), Some(Duration::from_secs(4))),
                Err(e) => app.flash(format!("Could not fetch it: {e}"), ToastKind::Error),
            }
        }
    }
    if let Some((_, rx)) = &app.remote.opening {
        if let Ok(res) = rx.try_recv() {
            app.remote.opening = None;
            match res {
                Ok(o) => {
                    let host = host_name(app);
                    app.guard(crate::session::Pending::OpenPath(o.local.clone()));
                    if o.kept_local {
                        app.flash_info(format!("This copy has a save that never reached {host}: it was kept, and goes over the next time you save"), Some(Duration::from_secs(6)));
                    }
                }
                Err(e) => app.flash(format!("Could not open it: {e}"), ToastKind::Error),
            }
        }
    }
    if let Some((p, rx)) = &app.remote.saving {
        if let Ok(res) = rx.try_recv() {
            let p = p.clone();
            app.remote.saving = None;
            let host = host_name(app);
            match res {
                Ok(done) => {
                    app.remote.changed = None;
                    app.remote.offline = None;
                    let mut note = String::new();
                    if done.chat_conflicts > 0 {
                        note = format!(" ({} chat file{} changed there too and kept {host}'s)", done.chat_conflicts, if done.chat_conflicts == 1 { "" } else { "s" });
                    }
                    app.flash_info(format!("Saved to {host}{note}"), Some(Duration::from_secs(3)));
                }
                Err(SaveError::Stale(theirs)) => {
                    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let me = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "mine".into());
                    app.remote.conflict = Some(Conflict { local: p.clone(), theirs, copy_name: format!("{stem} ({me})") });
                    app.remote.save_again = None;
                }
                Err(SaveError::Busy(e)) => app.flash(format!("Saved here, not on {host} yet: {e}"), ToastKind::Error),
                Err(SaveError::Other(e)) => app.flash(format!("Saved here, but not sent to {host}: {e}. It goes over the next time you save."), ToastKind::Error),
            }
            if let Some(next) = app.remote.save_again.take() {
                start_push(app, next, None);
            }
        }
    }
    if let Some(rx) = &app.remote.resolving {
        if let Ok(res) = rx.try_recv() {
            app.remote.resolving = None;
            match res {
                Ok(Some(open)) => {
                    // the user chose what to keep: no "save changes?" for what is replaced
                    app.open_path(open);
                }
                Ok(None) => {
                    app.remote.changed = None;
                    let host = host_name(app);
                    app.flash_info(format!("Saved to {host}"), Some(Duration::from_secs(3)));
                }
                Err(e) => app.flash(e, ToastKind::Error),
            }
        }
    }
    if let Some(rx) = &app.remote.polling {
        if let Ok(res) = rx.try_recv() {
            app.remote.polling = None;
            app.remote.polled = Some(Instant::now());
            match res {
                Ok(t) => {
                    app.remote.offline = None;
                    app.remote.changed = t;
                }
                Err(e) => app.remote.offline = Some(e),
            }
        }
    }
}

/// Check the open remote document for changes made over there every few seconds.
fn poll_remote(app: &mut App, ctx: &egui::Context) {
    let Some(p) = app.remote.current.clone() else { return };
    if app.path.as_deref() != Some(p.as_path()) {
        app.remote.current = None;
        return;
    }
    ensure_loaded(app);
    let busy = app.remote.polling.is_some() || app.remote.saving.is_some() || app.remote.resolving.is_some() || app.remote.conflict.is_some();
    let due = app.remote.polled.is_none_or(|t| t.elapsed() >= POLL);
    if !busy && due {
        if let Some(link) = remote::link_for(&p) {
            app.remote.polling = with_client(app, move |c| remote::check(c, &link), Err);
        }
    }
    // toolpaths, simulations and builds worked out here go back now and then (a save sends them too)
    if let Some(Ok(res)) = app.remote.cache_push.as_ref().map(|rx| rx.try_recv()) {
        app.remote.cache_push = None;
        match res {
            Ok(n) if n > 0 => log::info!("sent {n} cache entries of {}", p.display()),
            Ok(_) => {}
            Err(e) => log::info!("could not send the caches of {}: {e}", p.display()),
        }
    }
    if !busy && app.remote.cache_push.is_none() && app.remote.cache_pushed.is_none_or(|t| t.elapsed() >= CACHE_PUSH) {
        app.remote.cache_pushed = Some(Instant::now());
        app.remote.cache_push = with_client(app, move |c| remote::push_cache(c, &p), Err);
    }
    ctx.request_repaint_after(POLL);
}

fn muted(ui: &mut egui::Ui, t: impl Into<String>) {
    ui.label(RichText::new(t.into()).size(11.5).color(theme::muted()));
}

fn ago(secs: u64) -> String {
    crate::home::when(UNIX_EPOCH + Duration::from_secs(secs))
}

/// A folder of the remote computer's projects folder: its folders and projects, and the documents
/// and other files directly in it.
#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    docs: Vec<RemoteDoc>,
    /// (project id, path in the project, the file)
    files: Vec<(String, String, ProjectFile)>,
    /// This folder is a project: its id (None from a receiver that doesn't list projects) and git.
    project: Option<(Option<String>, bool)>,
    /// A folder of projects' id (from rcad serve, which can rename, move and remove it).
    folder_id: Option<String>,
}

impl Dir {
    fn at(&mut self, path: &str) -> &mut Dir {
        path.split('/').filter(|p| !p.is_empty()).fold(self, |d, p| d.dirs.entry(p.to_string()).or_default())
    }

    fn count(&self) -> usize {
        self.docs.len() + self.files.len() + self.dirs.values().map(Dir::count).sum::<usize>()
    }
}

/// The file tree of a listing: folders, projects, then documents and other files.
fn tree(l: &Listing) -> Dir {
    let mut top = Dir::default();
    for f in l.folders.iter().flatten() {
        let d = top.at(&f.path);
        if !f.id.is_empty() {
            d.folder_id = Some(f.id.clone());
        }
    }
    for p in &l.projects {
        let path = if p.folder.is_empty() { p.name.clone() } else { format!("{}/{}", p.folder, p.name) };
        let d = top.at(&path);
        d.project = Some((Some(p.id.clone()), p.git));
        for f in &p.files {
            let (dir, _) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
            d.at(dir).files.push((p.id.clone(), f.path.clone(), f.clone()));
        }
    }
    for doc in &l.documents {
        let Some(rel) = remote::id_path(&doc.id) else { continue };
        let parts: Vec<String> = rel.iter().skip(1).map(|c| c.to_string_lossy().into_owned()).collect();
        let dir = parts[..parts.len().saturating_sub(1)].join("/");
        let d = top.at(&dir);
        // from the receiver, which lists no projects: a folder holding documents is one
        if d.project.is_none() && !dir.is_empty() {
            d.project = Some((None, doc.git));
        }
        d.docs.push(doc.clone());
    }
    top
}

/// What a click in the page asked for.
#[derive(Default)]
struct Picked {
    open: Option<RemoteDoc>,
    /// (project id, path in it, file name)
    download: Option<(String, String, String)>,
    edit: Option<Edit>,
    /// An empty folder to remove: (its id, its path)
    remove: Option<(String, String)>,
}

/// A change to the server's folders being asked for in a small window.
#[derive(Clone)]
pub enum Edit {
    NewFolder { parent: String, name: String },
    Rename { id: String, path: String, name: String },
    /// A project (`project`) or a folder, into the folder `target` ("" for the top).
    Move { project: bool, id: String, path: String, target: String },
}

/// The start screen's tab of the paired computer's projects: pairing first, then the file tree.
pub fn page(app: &mut App, ui: &mut egui::Ui) {
    ensure_loaded(app);
    if app.remote.server.is_some() && app.remote.list.is_none() && app.remote.list_rx.is_none() {
        load_docs(app);
    }
    let mut pair: Option<Server> = None;
    let mut unpair = false;
    let mut reload = false;
    let mut picked = Picked::default();
    let r = &mut app.remote;
    match r.server.clone() {
        None => {
            Frame::new().fill(theme::panel()).stroke(egui::Stroke::new(1.0, theme::border())).corner_radius(10).inner_margin(Margin::same(18)).show(ui, |ui| {
                ui.set_max_width(560.0);
                ui.label(RichText::new("Pair with the computer that keeps your projects").family(theme::medium()).size(15.0).color(theme::text()));
                muted(ui, "netdash's rCAD server, the one the phone app uses. Documents open in a copy here and every save goes back to it.");
                ui.add_space(8.0);
                theme::field_style(ui);
                ui.label("Pairing link");
                ui.add(egui::TextEdit::singleline(&mut r.link_text).hint_text("rcad://pair?url=…&token=…  or  http://…:8765/pair?t=…").desired_width(f32::INFINITY));
                muted(ui, "On that computer: python3 capture/receiver/rcad_capture_receiver.py pair-url");
                ui.add_space(6.0);
                ui.label("Or its address and token");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut r.addr).hint_text("192.168.0.247").desired_width(170.0));
                    ui.add(egui::TextEdit::singleline(&mut r.token).hint_text("token (~/.config/rcad-capture/token)").password(true).desired_width(f32::INFINITY));
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let busy = r.pairing.is_some();
                    if ui.add_enabled(!busy, egui::Button::new("Connect")).clicked() {
                        let parsed = if !r.link_text.trim().is_empty() {
                            remote::parse_pair(&r.link_text)
                        } else if !r.addr.trim().is_empty() && !r.token.trim().is_empty() {
                            Ok((vec![remote::normalize_url(&r.addr)], r.token.trim().to_string()))
                        } else {
                            Err("paste the pairing link, or give the address and token".into())
                        };
                        match parsed {
                            Ok((urls, token)) => pair = Some(Server { urls, token, host: String::new() }),
                            Err(e) => r.pair_error = Some(e),
                        }
                    }
                    if busy {
                        ui.spinner();
                        muted(ui, "Connecting…");
                    }
                });
                if let Some(e) = &r.pair_error {
                    ui.label(RichText::new(e).color(theme::error()).size(11.5));
                }
            });
        }
        Some(s) => {
            ui.horizontal(|ui| {
                theme::field_style(ui);
                ui.add(icons::image("search", 14.0).tint(theme::muted()));
                ui.add(egui::TextEdit::singleline(&mut r.filter).hint_text(format!("Search {}'s files", s.label())).desired_width(240.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Unpair").on_hover_text(format!("Forget {} and its token", s.urls.join(", "))).clicked() {
                        unpair = true;
                    }
                    if ui.add_enabled(r.list_rx.is_none(), egui::Button::new("Refresh")).clicked() {
                        reload = true;
                    }
                    // folders need rcad serve behind the receiver
                    if matches!(&r.list, Some(Ok(l)) if l.folders.is_some()) && ui.button("New folder…").clicked() {
                        picked.edit = Some(Edit::NewFolder { parent: String::new(), name: String::new() });
                    }
                    if r.list_rx.is_some() && r.list.is_some() {
                        ui.spinner();
                    }
                });
            });
            ui.add_space(8.0);
            Frame::new().fill(theme::panel()).stroke(egui::Stroke::new(1.0, theme::border())).corner_radius(10).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &r.list {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            muted(ui, format!("Asking {}…", s.label()));
                        });
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("Couldn't list the files: {e}")).color(theme::error()));
                    }
                    Some(Ok(list)) => {
                        let f = r.filter.trim().to_lowercase();
                        let state = RowState { opening: r.opening.as_ref().map(|(id, _)| id.clone()), downloading: r.downloading.as_ref().map(|(k, _)| k.clone()), manage: list.folders.is_some() };
                        if f.is_empty() {
                            let top = tree(list);
                            if top.dirs.is_empty() && top.docs.is_empty() {
                                muted(ui, "No projects there yet.");
                            }
                            show_dir(ui, &top, "", &state, &mut picked);
                        } else {
                            // a search: every matching document and file, with where it is
                            let mut any = false;
                            for d in list.documents.iter().filter(|d| d.path.to_lowercase().contains(&f)) {
                                doc_row(ui, d, true, &state, &mut picked);
                                any = true;
                            }
                            for p in &list.projects {
                                for file in p.files.iter().filter(|x| format!("{}/{}/{}", p.folder, p.name, x.path).to_lowercase().contains(&f)) {
                                    let place = [p.folder.as_str(), p.name.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" / ");
                                    file_row(ui, &p.id, &file.path, file, Some(&place), &state, &mut picked);
                                    any = true;
                                }
                            }
                            if !any {
                                muted(ui, "Nothing there matches the search.");
                            }
                        }
                    }
                }
            });
            ui.add_space(6.0);
            muted(ui, format!("Documents open in a working copy in {}; every save goes back to {}.", remote::working_dir(&s.label()).map(|d| d.display().to_string()).unwrap_or_default(), s.label()));
        }
    }
    let ctx = ui.ctx().clone();
    if let Some(s) = pair {
        app.remote.pair_error = None;
        app.remote.pairing = Some(spawn(Some(&ctx), move || {
            let c = Client::connect(&s)?;
            let list = c.listing()?;
            // the address that answered first, then the others
            let mut urls = vec![c.base.clone()];
            urls.extend(s.urls.iter().filter(|u| **u != c.base).cloned());
            Ok((Server { urls, token: s.token, host: c.host.clone() }, list))
        }));
    }
    if unpair {
        let _ = remote::save_server(None);
        let r = &mut app.remote;
        r.server = None;
        r.list = None;
    }
    if reload {
        load_docs(app);
    }
    if let Some(d) = picked.open {
        open_doc(app, d);
    }
    if let Some((pid, rel, name)) = picked.download {
        download(app, pid, rel, name);
    }
    if let Some(e) = picked.edit {
        app.remote.edit = Some(e);
        app.remote.edit_error = None;
        app.remote.edit_focused = false;
    }
    if let Some((id, path)) = picked.remove {
        app.remote.edit_rx = with_client(app, move |c| c.post_json(&format!("/api/folder/{id}/remove"), &serde_json::json!({})).map(|_| format!("Removed the folder {path}")), Err);
    }
    edit_window(app, &ctx);
}

/// The small window asking for a folder's name, or which folder to move something into.
fn edit_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut edit) = app.remote.edit.clone() else { return };
    let folders: Vec<String> = match &app.remote.list {
        Some(Ok(l)) => l.folders.iter().flatten().map(|f| f.path.clone()).collect(),
        _ => vec![],
    };
    let busy = app.remote.edit_rx.is_some();
    let (title, verb) = match &edit {
        Edit::NewFolder { .. } => ("New folder".to_string(), "Make"),
        Edit::Rename { path, .. } => (format!("Rename {}", path.rsplit('/').next().unwrap_or(path)), "Rename"),
        Edit::Move { path, .. } => (format!("Move {}", path.rsplit('/').next().unwrap_or(path)), "Move"),
    };
    let mut go = false;
    let mut cancel = false;
    egui::Window::new(title).id(egui::Id::new("remote-folder-edit")).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        ui.set_min_width(320.0);
        theme::field_style(ui);
        let place = |p: &str| if p.is_empty() { "the top".to_string() } else { p.replace('/', " / ") };
        match &mut edit {
            Edit::NewFolder { parent, name } | Edit::Rename { path: parent, name, .. } => {
                if matches!(app.remote.edit, Some(Edit::NewFolder { .. })) {
                    muted(ui, format!("In {}", place(parent)));
                }
                let r = ui.add(egui::TextEdit::singleline(name).hint_text("Folder name").desired_width(f32::INFINITY));
                if !app.remote.edit_focused {
                    r.request_focus();
                    app.remote.edit_focused = true;
                }
                if (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    go = true;
                }
            }
            Edit::Move { project, path, target, .. } => {
                muted(ui, format!("Its documents keep working where they are open: saves follow the {}.", if *project { "project" } else { "folder" }));
                ui.add_space(4.0);
                // not into itself, nor into a folder inside it
                let here = path.clone();
                egui::ComboBox::from_id_salt("remote-move-target").width(300.0).selected_text(place(target)).show_ui(ui, |ui| {
                    ui.selectable_value(target, String::new(), "the top");
                    for f in folders.iter().filter(|f| **f != here && !f.starts_with(&format!("{here}/"))) {
                        ui.selectable_value(target, f.clone(), place(f));
                    }
                });
            }
        }
        if let Some(e) = &app.remote.edit_error {
            ui.label(RichText::new(e).color(theme::error()).size(11.5));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new(verb)).clicked() {
                go = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
            if busy {
                ui.spinner();
            }
        });
    });
    if cancel {
        app.remote.edit = None;
        app.remote.edit_error = None;
        return;
    }
    app.remote.edit = Some(edit.clone());
    if !go || busy {
        return;
    }
    use serde_json::json;
    let (path, body, done) = match edit {
        Edit::NewFolder { parent, name } => ("/api/folders".to_string(), json!({"name": name, "folder": parent}), format!("Made the folder {}", name.trim())),
        Edit::Rename { id, name, .. } => (format!("/api/folder/{id}/rename"), json!({"name": name}), format!("Renamed it {}", name.trim())),
        Edit::Move { project, id, path, target } => (
            format!("/api/{}/{id}/move", if project { "project" } else { "folder" }),
            json!({"folder": target}),
            format!("Moved {} to {}", path.rsplit('/').next().unwrap_or(&path), if target.is_empty() { "the top".to_string() } else { target.replace('/', " / ") }),
        ),
    };
    app.remote.edit_error = None;
    app.remote.edit_rx = with_client(app, move |c| c.post_json(&path, &body).map(|_| done), Err);
}

/// What rows show as under way.
struct RowState {
    opening: Option<String>,
    downloading: Option<String>,
    /// The server has folders (rcad serve): new, rename, move, remove.
    manage: bool,
}

fn show_dir(ui: &mut egui::Ui, dir: &Dir, path: &str, st: &RowState, picked: &mut Picked) {
    // folders first, then projects, each by name whatever the case
    let mut dirs: Vec<(&String, &Dir)> = dir.dirs.iter().collect();
    dirs.sort_by_key(|(name, d)| (d.project.is_some(), name.to_lowercase()));
    let mut docs: Vec<&RemoteDoc> = dir.docs.iter().collect();
    docs.sort_by_key(|d| d.name.to_lowercase());
    let mut files: Vec<&(String, String, ProjectFile)> = dir.files.iter().collect();
    files.sort_by_key(|(_, rel, _)| rel.to_lowercase());
    for (name, d) in dirs {
        let here = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
        let id = ui.make_persistent_id(("remote-tree", &here));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
            .show_header(ui, |ui| {
                let icon = if d.project.is_some() { "project" } else { "folder" };
                ui.add(icons::image(icon, 15.0).tint(if d.project.is_some() { theme::accent() } else { theme::muted() }));
                ui.label(RichText::new(name).strong());
                if d.project.as_ref().is_some_and(|(_, git)| *git) {
                    ui.label(RichText::new("git").size(10.5).color(theme::accent()));
                }
                let n = d.count();
                muted(ui, if d.project.is_some() { format!("{n} file{}", if n == 1 { "" } else { "s" }) } else { format!("{} item{}", d.dirs.len() + d.docs.len(), if d.dirs.len() + d.docs.len() == 1 { "" } else { "s" }) });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if st.manage {
                        dir_menu(ui, d, &here, picked);
                    }
                    // a project's own document (named after it) opens from its row
                    if let Some(main) = d.project.as_ref().and(d.docs.iter().find(|x| x.name == *name)) {
                        open_button(ui, main, st, picked);
                    }
                });
            })
            .body(|ui| show_dir(ui, d, &here, st, picked));
    }
    for d in docs {
        doc_row(ui, d, false, st, picked);
    }
    for (pid, rel, f) in files {
        file_row(ui, pid, rel, f, None, st, picked);
    }
}

/// A folder's or project's "⋯" menu: new folder inside, rename, move, remove (folders), move (projects).
fn dir_menu(ui: &mut egui::Ui, d: &Dir, path: &str, picked: &mut Picked) {
    let (id, project) = match (&d.project, &d.folder_id) {
        (Some((Some(pid), _)), _) => (pid.clone(), true),
        (None, Some(fid)) => (fid.clone(), false),
        _ => return,
    };
    let parent = path.rsplit_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
    ui.menu_image_button(icons::image("more", 15.0).tint(theme::muted()), |ui| {
        if !project {
            if ui.button("New folder inside…").clicked() {
                picked.edit = Some(Edit::NewFolder { parent: path.to_string(), name: String::new() });
                ui.close();
            }
            if ui.button("Rename…").clicked() {
                picked.edit = Some(Edit::Rename { id: id.clone(), path: path.to_string(), name: path.rsplit('/').next().unwrap_or(path).to_string() });
                ui.close();
            }
        }
        if ui.button("Move to folder…").clicked() {
            picked.edit = Some(Edit::Move { project, id: id.clone(), path: path.to_string(), target: parent.clone() });
            ui.close();
        }
        if !project {
            let empty = d.dirs.is_empty() && d.count() == 0;
            if ui.add_enabled(empty, egui::Button::new("Remove")).on_disabled_hover_text("Only an empty folder can be removed").clicked() {
                picked.remove = Some((id.clone(), path.to_string()));
                ui.close();
            }
        }
    });
}

fn open_button(ui: &mut egui::Ui, d: &RemoteDoc, st: &RowState, picked: &mut Picked) {
    if st.opening.as_deref() == Some(d.id.as_str()) {
        ui.spinner();
    } else if ui.add_enabled(st.opening.is_none(), egui::Button::new("Open")).on_hover_text(&d.path).clicked() {
        picked.open = Some(d.clone());
    }
}

/// A document: its name (and where it is, in a search), when it changed, and Open.
fn doc_row(ui: &mut egui::Ui, d: &RemoteDoc, with_place: bool, st: &RowState, picked: &mut Picked) {
    ui.horizontal(|ui| {
        ui.add(icons::image("partStudio", 15.0).tint(theme::icon()));
        let name = ui.add(egui::Label::new(RichText::new(&d.name).color(theme::text())).sense(egui::Sense::click()));
        if name.on_hover_text("Double-click to open").double_clicked() && st.opening.is_none() {
            picked.open = Some(d.clone());
        }
        if with_place {
            // "in CNC / Spindle": its folders, then its project when not named after it
            let mut place: Vec<&str> = d.folder.split('/').filter(|s| !s.is_empty()).collect();
            if d.project != d.name && !d.project.is_empty() {
                place.push(&d.project);
            }
            if !place.is_empty() {
                muted(ui, format!("in {}", place.join(" / ")));
            }
        }
        if d.busy {
            ui.label(RichText::new("Claude is working on it").size(10.5).color(theme::muted()));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            open_button(ui, d, st, picked);
            muted(ui, format!("{} · {}", ago(d.modified), size(d.size)));
        });
    });
}

/// Another file of a project (a drawing, export, render…): its size, and a copy saved here.
fn file_row(ui: &mut egui::Ui, pid: &str, rel: &str, f: &ProjectFile, place: Option<&str>, st: &RowState, picked: &mut Picked) {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
    ui.horizontal(|ui| {
        ui.add(icons::image("file", 15.0).tint(theme::muted()));
        ui.label(RichText::new(&name).color(theme::muted()));
        if let Some(p) = place.filter(|p| !p.is_empty()) {
            muted(ui, format!("in {p}"));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let key = format!("{pid}/{rel}");
            if st.downloading.as_deref() == Some(key.as_str()) {
                ui.spinner();
            } else if ui.add_enabled(st.downloading.is_none(), egui::Button::new("Save a copy…")).on_hover_text("Download it to this computer").clicked() {
                picked.download = Some((pid.to_string(), rel.to_string(), name.clone()));
            }
            muted(ui, format!("{} · {}", ago(f.modified), size(f.size)));
        });
    });
}

/// Ask where to keep a copy of a project's file, then fetch it there.
fn download(app: &mut App, pid: String, rel: String, name: String) {
    let Some(to) = rfd::FileDialog::new().set_file_name(&name).save_file() else { return };
    let key = format!("{pid}/{rel}");
    let rx = with_client(
        app,
        move |c| {
            let bytes = c.project_file(&pid, &rel)?;
            std::fs::write(&to, bytes).map_err(|e| format!("can't write {}: {e}", to.display()))?;
            Ok(to)
        },
        Err,
    );
    if let Some(rx) = rx {
        app.remote.downloading = Some((key, rx));
    }
}

fn size(b: u64) -> String {
    if b >= 1 << 20 { format!("{:.1} MB", b as f64 / (1u64 << 20) as f64) } else { format!("{} kB", (b + 1023) / 1024) }
}

fn open_doc(app: &mut App, d: RemoteDoc) {
    let host = app.remote.server.as_ref().map(|s| s.label()).unwrap_or_default();
    let local = remote::id_path(&d.id).and_then(|rel| Some(remote::working_dir(&host)?.join(rel)));
    if local.is_some() && local == app.path {
        // already open: look for changes made over there instead of downloading over it
        app.home.open = false;
        app.remote.current = local;
        app.remote.polled = None;
        app.remote.dismissed = None;
        app.flash_info(format!("{} is open already; checking {host} for changes", d.name), Some(Duration::from_secs(3)));
        return;
    }
    let id = d.id.clone();
    if let Some(rx) = with_client(app, move |c| remote::open(c, &d), Err) {
        app.remote.opening = Some((id, rx));
    }
}

fn resolve(app: &mut App, f: impl FnOnce(&Client) -> Result<Option<PathBuf>, String> + Send + 'static) {
    app.remote.resolving = with_client(app, f, Err);
}

fn conflict_window(app: &mut App, ctx: &egui::Context) {
    let host = host_name(app);
    let busy = app.remote.resolving.is_some();
    let mut choice = None;
    let c = app.remote.conflict.as_mut().unwrap();
    let name = c.local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    egui::Modal::new(egui::Id::new("remote-conflict")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.label(RichText::new(format!("{name} changed on {host}")).family(theme::medium()).size(15.0));
        ui.add_space(4.0);
        ui.label(format!(
            "Someone changed it on {host} (the phone app, Claude, or another computer) after you opened it here. Your save is kept here and wasn't sent. Which do you want?"
        ));
        ui.add_space(8.0);
        if ui.add_enabled(!busy, egui::Button::new(format!("Reload {host}'s version"))).on_hover_text("Open their copy; the changes made here are dropped").clicked() {
            choice = Some(0);
        }
        if ui.add_enabled(!busy, egui::Button::new("Keep mine")).on_hover_text(format!("Send this copy to {host}, replacing their changes")).clicked() {
            choice = Some(1);
        }
        ui.horizontal(|ui| {
            theme::field_style(ui);
            if ui
                .add_enabled(!busy && !c.copy_name.trim().is_empty(), egui::Button::new("Save mine as a copy:"))
                .on_hover_text(format!("Keep both: this copy goes to {host} as a new document beside theirs"))
                .clicked()
            {
                choice = Some(2);
            }
            ui.add(egui::TextEdit::singleline(&mut c.copy_name).desired_width(200.0));
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if busy {
                ui.spinner();
            } else if ui.button("Decide later").on_hover_text("Keep working here; the next save asks again").clicked() {
                choice = Some(3);
            }
        });
    });
    let Some(choice) = choice else { return };
    let c = app.remote.conflict.as_ref().unwrap();
    let (local, theirs, copy) = (c.local.clone(), c.theirs.clone(), c.copy_name.trim().to_string());
    match choice {
        0 => resolve(app, move |c| remote::reload(c, &local).map(|_| Some(local))),
        1 => {
            let base = theirs.unwrap_or_else(|| "*".into());
            resolve(app, move |c| remote::push(c, &local, Some(&base)).map(|_| None).map_err(|e| e.to_string()))
        }
        2 => resolve(app, move |c| remote::push_copy(c, &local, &copy).map(Some)),
        _ => {}
    }
    app.remote.conflict = None;
}

fn changed_window(app: &mut App, ctx: &egui::Context) {
    let host = host_name(app);
    let Some(p) = app.remote.current.clone() else { return };
    // (the session rehashes after edits; hashing here every frame would be slow for big documents)
    let dirty = app.is_dirty();
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut choice = None;
    egui::Window::new(format!("{name} changed on {host}"))
        .id(egui::Id::new("remote-changed"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-16.0, 56.0))
        .show(ctx, |ui| {
            ui.set_width(340.0);
            if dirty {
                ui.label(format!("It was changed on {host} (the phone app or another computer). Reloading drops your unsaved changes here; if you save instead you'll be asked which version to keep."));
            } else {
                ui.label(format!("It was changed on {host} (the phone app or another computer). Reload to see the changes."));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(app.remote.resolving.is_none(), egui::Button::new(if dirty { "Reload theirs" } else { "Reload" })).clicked() {
                    choice = Some(true);
                }
                if ui.button("Not now").clicked() {
                    choice = Some(false);
                }
            });
        });
    match choice {
        Some(true) => resolve(app, move |c| remote::reload(c, &p).map(|_| Some(p))),
        Some(false) => app.remote.dismissed = app.remote.changed.clone(),
        None => {}
    }
}

/// How to name a saved file in messages: a working copy by where it is on the other computer.
pub fn shown_path(p: &Path) -> String {
    match remote::link_for(p) {
        Some(l) if !l.remote_path.is_empty() => format!("{} on {}", l.remote_path, l.host),
        _ => p.display().to_string(),
    }
}

/// When the save of a remote document last reached it, for the status line: e.g. "netdash", or
/// "netdash (offline)". None for an ordinary document.
pub fn status(app: &App) -> Option<String> {
    let p = app.remote.current.as_ref()?;
    let host = app.remote.server.as_ref().map(|s| s.label()).or_else(|| remote::link_for(p).map(|l| l.host))?;
    Some(if app.remote.offline.is_some() { format!("on {host} (can't reach it)") } else { format!("on {host}") })
}
