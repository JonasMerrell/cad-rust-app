//! The viewer window: a toolbar (back, forward, reload, address, open in the browser) over a notebook
//! with one WebKit view per page. Cookies and site storage are kept in
//! `~/.local/share/cad-rust-app/web`, the window size in `~/.config/cad-rust-app/web-viewer.json`.

use std::cell::RefCell;
use std::io::BufRead;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use webkit2gtk::{
    CookieManagerExt, CookiePersistentStorage, LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, PolicyDecisionExt, PolicyDecisionType, SettingsExt, URIRequestExt,
    WebContext, WebView, WebViewExt, WebsiteDataManager, WebsiteDataManagerExt,
};

const USAGE: &str = "usage: rcad-web [--standalone] [--page NAME URL]... [URL]\n\n\
  rCAD's web page viewer. rCAD starts it and sends it pages on stdin, one JSON object per line:\n\
  {\"name\": \"Printer — Mainsail\", \"url\": \"http://192.168.0.169/\"}. It closes when stdin does,\n\
  unless --standalone is given (then it shows the pages given as arguments).";

struct Tab {
    name: String,
    /// The address it was opened with (opening it again with another one goes there).
    url: String,
    view: WebView,
}

struct Viewer {
    window: gtk::Window,
    notebook: gtk::Notebook,
    entry: gtk::Entry,
    back: gtk::Button,
    forward: gtk::Button,
    context: WebContext,
    tabs: RefCell<Vec<Tab>>,
}

pub fn main() -> i32 {
    let mut standalone = false;
    let mut pages: Vec<(String, String)> = vec![];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--standalone" => standalone = true,
            "--page" => match (args.next(), args.next()) {
                (Some(n), Some(u)) => pages.push((n, with_scheme(&u))),
                _ => {
                    eprintln!("rcad-web: --page needs a name and an address\n\n{USAGE}");
                    return 2;
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return 0;
            }
            a if a.starts_with('-') => {
                eprintln!("rcad-web: unknown option {a}\n\n{USAGE}");
                return 2;
            }
            u => pages.push((host_of(u), with_scheme(u))),
        }
    }
    if standalone && pages.is_empty() {
        eprintln!("rcad-web: no page to show\n\n{USAGE}");
        return 2;
    }
    // WebKit's DMA-BUF renderer leaves the page blank on some drivers (NVIDIA, some virtual displays)
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: no other thread is running yet
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
    // the window groups with rCAD's in the task bar (Wayland app id / X11 class) and takes its icon
    glib::set_prgname(Some("rcad"));
    glib::set_application_name("rCAD");
    if let Err(e) = gtk::init() {
        eprintln!("rcad-web: could not open a window: {e}");
        return 3;
    }
    let v = Viewer::new();
    for (n, u) in &pages {
        v.open(n, u);
    }
    if !standalone {
        // pages rCAD sends; when it exits, stdin closes and so does the viewer
        let (tx, rx) = mpsc::channel::<Option<(String, String)>>();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let Ok(j) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                let s = |k: &str| j.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                let (name, url) = (s("name"), s("url"));
                if !url.is_empty() && tx.send(Some((if name.is_empty() { host_of(&url) } else { name }, with_scheme(&url)))).is_err() {
                    return;
                }
            }
            let _ = tx.send(None);
        });
        let weak = Rc::downgrade(&v);
        glib::timeout_add_local(Duration::from_millis(80), move || {
            let Some(v) = weak.upgrade() else { return glib::ControlFlow::Break };
            while let Ok(m) = rx.try_recv() {
                match m {
                    Some((n, u)) => v.open(&n, &u),
                    None => {
                        v.quit();
                        return glib::ControlFlow::Break;
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }
    gtk::main();
    0
}

impl Viewer {
    fn new() -> Rc<Viewer> {
        let data = data_dir().join("web");
        let cache = cache_dir().join("web");
        let _ = std::fs::create_dir_all(&data);
        let manager = WebsiteDataManager::builder().base_data_directory(data.to_string_lossy().to_string()).base_cache_directory(cache.to_string_lossy().to_string()).build();
        // logins (Mainsail behind Moonraker's auth, a router page) stay signed in between runs
        if let Some(c) = manager.cookie_manager() {
            c.set_persistent_storage(&data.join("cookies.sqlite").to_string_lossy(), CookiePersistentStorage::Sqlite);
        }
        let context = WebContext::with_website_data_manager(&manager);

        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title("rCAD web pages");
        let (w, h) = load_size().unwrap_or((1280, 880));
        window.set_default_size(w, h);
        if let Some(icon) = app_icon() {
            window.set_icon(Some(&icon));
        }
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.set_border_width(4);
        let button = |label: &str, tip: &str| {
            let b = gtk::Button::with_label(label);
            b.set_tooltip_text(Some(tip));
            b.set_relief(gtk::ReliefStyle::None);
            b
        };
        let back = button("←", "Back (Alt+Left)");
        let forward = button("→", "Forward (Alt+Right)");
        let reload = button("↻", "Reload (F5 or Ctrl+R)");
        let entry = gtk::Entry::new();
        entry.set_tooltip_text(Some("Address (Ctrl+L)"));
        let browser = button("Open in browser", "Open this page in the default web browser");
        bar.pack_start(&back, false, false, 0);
        bar.pack_start(&forward, false, false, 0);
        bar.pack_start(&reload, false, false, 0);
        bar.pack_start(&entry, true, true, 0);
        bar.pack_start(&browser, false, false, 0);
        let notebook = gtk::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_border(false);
        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        vbox.pack_start(&bar, false, false, 0);
        vbox.pack_start(&notebook, true, true, 0);
        window.add(&vbox);

        let v = Rc::new(Viewer { window, notebook, entry, back, forward, context, tabs: RefCell::new(vec![]) });
        let w = Rc::downgrade(&v);
        let with = move |f: fn(&Viewer, &WebView)| {
            let w = w.clone();
            move || {
                if let Some(v) = w.upgrade() {
                    if let Some(view) = v.current() {
                        f(&v, &view);
                    }
                }
            }
        };
        let go_back = with(|_, view| view.go_back());
        v.back.connect_clicked(move |_| go_back());
        let go_forward = with(|_, view| view.go_forward());
        v.forward.connect_clicked(move |_| go_forward());
        let do_reload = with(|_, view| view.reload());
        reload.connect_clicked(move |_| do_reload());
        let in_browser = with(|_, view| {
            if let Some(u) = view.uri() {
                open_external(&u);
            }
        });
        browser.connect_clicked(move |_| in_browser());
        let go = with(|v, view| {
            let t = v.entry.text();
            if !t.trim().is_empty() {
                view.load_uri(&with_scheme(&t));
                view.grab_focus();
            }
        });
        v.entry.connect_activate(move |_| go());
        let w = Rc::downgrade(&v);
        v.notebook.connect_switch_page(move |_, page, _| {
            if let (Some(v), Some(view)) = (w.upgrade(), page.downcast_ref::<WebView>()) {
                v.show_state(view);
            }
        });
        let w = Rc::downgrade(&v);
        v.window.connect_key_press_event(move |_, ev| match w.upgrade() {
            Some(v) if v.key(ev) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        let w = Rc::downgrade(&v);
        v.window.connect_delete_event(move |_, _| {
            if let Some(v) = w.upgrade() {
                v.quit();
            }
            glib::Propagation::Proceed
        });
        v
    }

    /// Show the page `name` (a new tab, or its tab) at `url`, and bring the window up.
    fn open(self: &Rc<Self>, name: &str, url: &str) {
        let known = self.tabs.borrow_mut().iter_mut().find(|t| t.name == name).map(|t| {
            let moved = t.url != url;
            t.url = url.to_string();
            (t.view.clone(), moved)
        });
        let view = match known {
            Some((view, moved)) => {
                // the list's address changed: go there; otherwise leave it where the user took it
                if moved {
                    view.load_uri(url);
                }
                view
            }
            None => self.add_tab(name, url),
        };
        if let Some(n) = self.notebook.page_num(&view) {
            self.notebook.set_current_page(Some(n));
        }
        self.show_state(&view);
        self.window.show_all();
        self.window.present();
    }

    fn add_tab(self: &Rc<Self>, name: &str, url: &str) -> WebView {
        let view = WebView::with_context(&self.context);
        if let Some(s) = WebViewExt::settings(&view) {
            // right click → Inspect Element
            s.set_enable_developer_extras(true);
        }
        let label = gtk::Label::new(Some(name));
        let close = gtk::Button::with_label("×");
        close.set_relief(gtk::ReliefStyle::None);
        close.set_tooltip_text(Some("Close this page (Ctrl+W)"));
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        head.pack_start(&label, false, false, 0);
        head.pack_start(&close, false, false, 0);
        head.show_all();
        self.notebook.append_page(&view, Some(&head));
        self.notebook.set_tab_reorderable(&view, true);
        self.tabs.borrow_mut().push(Tab { name: name.to_string(), url: url.to_string(), view: view.clone() });

        let w = Rc::downgrade(self);
        close.connect_clicked(glib::clone!(@weak view => move |_| {
            if let Some(v) = w.upgrade() {
                v.close_tab(&view);
            }
        }));
        let refresh = |w: &Weak<Viewer>| {
            let w = w.clone();
            move |view: &WebView| {
                if let Some(v) = w.upgrade() {
                    if v.current().as_ref() == Some(view) {
                        v.show_state(view);
                    }
                }
            }
        };
        let w = Rc::downgrade(self);
        view.connect_uri_notify(refresh(&w));
        let r = refresh(&w);
        view.connect_load_changed(move |view, _: LoadEvent| r(view));
        view.connect_load_failed(|view, _, uri, err| {
            // a load replaced by another one, or a download, is not a failure to show
            if err.matches(webkit2gtk::NetworkError::Cancelled) || err.matches(webkit2gtk::PolicyError::FrameLoadInterruptedByPolicyChange) {
                return false;
            }
            view.load_alternate_html(&error_page(uri, err.message()), uri, None);
            true
        });
        // links that open a new window (docs, GitHub) go to the browser
        view.connect_decide_policy(|_, decision, kind| {
            if kind != PolicyDecisionType::NewWindowAction {
                return false;
            }
            if let Some(uri) = decision.downcast_ref::<NavigationPolicyDecision>().and_then(|d| d.navigation_action()).and_then(|a| a.request()).and_then(|r| r.uri()) {
                open_external(&uri);
            }
            decision.ignore();
            true
        });
        // the page's process crashed or ran out of memory: load it again
        view.connect_web_process_terminated(|view, _| view.reload());
        view.load_uri(url);
        view.show();
        view
    }

    fn close_tab(&self, view: &WebView) {
        if let Some(n) = self.notebook.page_num(view) {
            self.notebook.remove_page(Some(n));
        }
        self.tabs.borrow_mut().retain(|t| &t.view != view);
        if self.tabs.borrow().is_empty() {
            self.quit();
        } else if let Some(v) = self.current() {
            self.show_state(&v);
        }
    }

    fn current(&self) -> Option<WebView> {
        self.notebook.nth_page(self.notebook.current_page()).and_then(|w| w.downcast::<WebView>().ok())
    }

    /// The address bar, back/forward and the title for `view`.
    fn show_state(&self, view: &WebView) {
        if !self.entry.has_focus() {
            self.entry.set_text(view.uri().as_deref().unwrap_or(""));
        }
        self.back.set_sensitive(view.can_go_back());
        self.forward.set_sensitive(view.can_go_forward());
        if let Some(t) = self.tabs.borrow().iter().find(|t| &t.view == view) {
            self.window.set_title(&format!("{} — rCAD", t.name));
        }
    }

    /// The viewer's own shortcuts; true when `ev` was one.
    fn key(&self, ev: &gdk::EventKey) -> bool {
        use gdk::keys::constants as k;
        let st = ev.state();
        let ctrl = st.contains(gdk::ModifierType::CONTROL_MASK);
        let alt = st.contains(gdk::ModifierType::MOD1_MASK);
        let shift = st.contains(gdk::ModifierType::SHIFT_MASK);
        let key = ev.keyval().to_lower();
        let Some(view) = self.current() else { return false };
        if key == k::F5 || (ctrl && key == k::r) {
            if shift { view.reload_bypass_cache() } else { view.reload() }
        } else if ctrl && key == k::l {
            self.entry.grab_focus();
        } else if ctrl && key == k::w {
            self.close_tab(&view);
        } else if alt && key == k::Left {
            view.go_back();
        } else if alt && key == k::Right {
            view.go_forward();
        } else if ctrl && (key == k::plus || key == k::equal || key == k::KP_Add) {
            view.set_zoom_level((view.zoom_level() * 1.1).min(4.0));
        } else if ctrl && (key == k::minus || key == k::KP_Subtract) {
            view.set_zoom_level((view.zoom_level() / 1.1).max(0.3));
        } else if ctrl && (key == k::_0 || key == k::KP_0) {
            view.set_zoom_level(1.0);
        } else if key == k::Escape && self.entry.has_focus() {
            self.show_state(&view);
            view.grab_focus();
        } else {
            return false;
        }
        true
    }

    fn quit(&self) {
        if self.window.is_visible() {
            let (w, h) = self.window.size();
            save_size(w, h);
        }
        gtk::main_quit();
    }
}

/// `192.168.0.169` → `http://192.168.0.169`; addresses with a scheme stay as they are.
fn with_scheme(u: &str) -> String {
    let u = u.trim();
    if u.contains("://") || u.starts_with("about:") || u.starts_with("data:") { u.to_string() } else { format!("http://{u}") }
}

/// The host of an address, as the name of a page given without one.
fn host_of(u: &str) -> String {
    let rest = u.trim().split_once("://").map(|(_, r)| r).unwrap_or(u.trim());
    rest.split(['/', '?', '#']).next().filter(|h| !h.is_empty()).unwrap_or(rest).to_string()
}

fn open_external(uri: &str) {
    if let Err(e) = gio::AppInfo::launch_default_for_uri(uri, None::<&gio::AppLaunchContext>) {
        eprintln!("rcad-web: could not open {uri} in the browser: {e}");
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// Shown in place of a page that could not be loaded (the printer is off, a wrong address).
fn error_page(uri: &str, msg: &str) -> String {
    let (u, m) = (escape(uri), escape(msg));
    format!(
        "<!doctype html><meta charset=utf-8><title>Not reachable</title>\
<style>body{{font:15px system-ui,sans-serif;color:#333;background:#f4f4f2;display:flex;align-items:center;justify-content:center;height:90vh;margin:0}}\
div{{max-width:560px}}h1{{font-size:20px;font-weight:600}}code{{background:#e6e6e2;padding:1px 5px;border-radius:4px}}\
a{{display:inline-block;margin-top:12px;padding:6px 14px;border-radius:6px;background:#2f6fde;color:#fff;text-decoration:none}}\
@media(prefers-color-scheme:dark){{body{{background:#1e1f22;color:#ddd}}code{{background:#33353a}}}}</style>\
<div><h1>Could not open this page</h1><p><code>{u}</code> did not answer: {m}.</p>\
<p>Is the machine switched on and on the network? Its address can be changed in rCAD's list of web pages.</p>\
<a href=\"{u}\">Try again</a></div>"
    )
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(fallback))
}

fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("cad-rust-app")
}

fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("cad-rust-app")
}

fn state_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("cad-rust-app").join("web-viewer.json")
}

fn load_size() -> Option<(i32, i32)> {
    let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(state_path()).ok()?).ok()?;
    let s = j.get("size")?.as_array()?;
    let (w, h) = (s.first()?.as_i64()?, s.get(1)?.as_i64()?);
    (w >= 300 && h >= 200).then_some((w as i32, h as i32))
}

fn save_size(w: i32, h: i32) {
    let p = state_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, serde_json::to_string_pretty(&serde_json::json!({"size": [w, h]})).unwrap_or_default());
}

fn app_icon() -> Option<gdk_pixbuf::Pixbuf> {
    let loader = gdk_pixbuf::PixbufLoader::new();
    loader.write(include_bytes!("../../../assets/icon/rcad-small-256.png")).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(with_scheme(" 192.168.0.169 "), "http://192.168.0.169");
        assert_eq!(with_scheme("https://cnc.local/x"), "https://cnc.local/x");
        assert_eq!(host_of("http://192.168.0.169:7125/server/info"), "192.168.0.169:7125");
        assert_eq!(host_of("printer.local"), "printer.local");
        assert!(error_page("http://a/?x=<b>", "no route").contains("http://a/?x=&lt;b&gt;"));
    }
}
