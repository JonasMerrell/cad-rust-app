//! rcad-web: rCAD's web page viewer. One window with a tab per page (the printer's Mainsail, the CNC's
//! page, ...), each a live WebKitGTK view, so the webcam, websockets and buttons work as in a browser.
//!
//! rCAD starts it and sends it the pages to show, one JSON object per line on stdin:
//! `{"name": "Printer — Mainsail", "url": "http://192.168.0.169/"}` opens that page (or switches to
//! its tab) and brings the window up. When rCAD exits, stdin closes and the viewer closes with it.
//! `rcad-web --standalone [--page NAME URL]... [URL]` runs it on its own (`rcad web` does this).
//!
//! It is a program of its own rather than a panel inside rCAD's window: rCAD draws with wgpu on a
//! winit window, which on Wayland has no GTK container a WebKit view could sit in, and keeping WebKitGTK
//! out of `rcad` lets rCAD start on computers that don't have it.

#[cfg(target_os = "linux")]
mod viewer;

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(viewer::main());
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("rcad-web: the built-in web viewer is only on Linux; rCAD opens pages in the browser instead");
    std::process::exit(2);
}
