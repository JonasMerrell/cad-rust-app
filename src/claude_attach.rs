//! Files and pictures attached to a chat request: dropped on the chat panel, pasted into the
//! request box, or picked with the Attach button (`claude_ui.rs`).
//!
//! Pictures go to Claude as images (scaled down to what it reads anyway); every attachment's path
//! is listed in the request so tools can use the file (import a model, lay a decal, …), and short
//! text files go along in full.

use std::path::{Path, PathBuf};

/// Longest picture edge sent: larger ones are scaled down before they go.
const MAX_EDGE: u32 = 1568;
/// Text files up to this size are sent in full.
const MAX_TEXT: u64 = 100_000;
/// Most attachments one request takes.
pub const MAX_FILES: usize = 20;
/// Model files: never sent as text (an ASCII STL is text), Claude imports them by path.
const MODEL_EXTS: &[&str] = &["stl", "obj", "step", "stp", "iges", "igs", "3mf"];
/// Largest STL read for its summary.
const MAX_STL: u64 = 300_000_000;

pub struct Attachment {
    pub name: String,
    /// Where the file is (pasted pictures are saved to a temporary file, so tools can use them).
    pub path: Option<PathBuf>,
    /// A picture: PNG as sent, and its thumbnail.
    pub image: Option<(Vec<u8>, egui::TextureHandle)>,
    /// A text file's contents.
    pub text: Option<String>,
    /// What else Claude is told about it (an STL's size, …).
    pub note: Option<String>,
    pub size: u64,
}

/// Attach a file from disk.
pub fn from_path(ctx: &egui::Context, p: &Path) -> Result<Attachment, String> {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
    let meta = std::fs::metadata(p).map_err(|e| format!("{name}: {e}"))?;
    if meta.is_dir() {
        return Err(format!("{name} is a folder"));
    }
    let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        if let Ok(img) = image::open(p) {
            let (png, tex) = prepare(ctx, img);
            return Ok(Attachment { name, path: Some(p.to_path_buf()), image: Some((png, tex)), text: None, note: None, size: meta.len() });
        }
    }
    if MODEL_EXTS.contains(&ext.as_str()) {
        let note = if ext == "stl" && meta.len() <= MAX_STL { std::fs::read(p).ok().and_then(|b| stl_note(&b)) } else { None };
        let note = note.unwrap_or_else(|| "a 3D model file".into()) + "; bring it into the Part Studio with import_file if it's wanted there";
        return Ok(Attachment { name, path: Some(p.to_path_buf()), image: None, text: None, note: Some(note), size: meta.len() });
    }
    let text = (meta.len() <= MAX_TEXT).then(|| std::fs::read(p).ok()).flatten().and_then(|b| String::from_utf8(b).ok()).filter(|t| !t.contains('\0'));
    Ok(Attachment { name, path: Some(p.to_path_buf()), image: None, text, note: None, size: meta.len() })
}

/// An STL's triangle count and bounding box, in words.
fn stl_note(b: &[u8]) -> Option<String> {
    let tris = crate::import::read_stl(b).ok()?;
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in tris.iter().flatten() {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    if tris.is_empty() {
        return Some("an STL mesh with no triangles".into());
    }
    let d = |k: usize| format!("{:.2}", hi[k] - lo[k]);
    Some(format!(
        "an STL mesh: {} triangle{}, {} × {} × {} (X × Y × Z, file units, usually mm), from ({:.2}, {:.2}, {:.2})",
        tris.len(),
        if tris.len() == 1 { "" } else { "s" },
        d(0),
        d(1),
        d(2),
        lo[0],
        lo[1],
        lo[2]
    ))
}

/// What Ctrl+V finds on the clipboard when it didn't paste as text: files (copied in a file
/// manager), or a picture, saved to a temporary file so tools can use it too.
pub enum Clip {
    Files(Vec<PathBuf>),
    Image(Attachment),
    Text(String),
}

#[cfg(not(target_os = "android"))]
pub fn from_clipboard(ctx: &egui::Context) -> Option<Clip> {
    read_clipboard(ctx, false)
}

/// The clipboard for the right-click Paste: files, else a picture, else text.
#[cfg(not(target_os = "android"))]
pub fn clipboard_any(ctx: &egui::Context) -> Option<Clip> {
    read_clipboard(ctx, true)
}

#[cfg(target_os = "android")]
pub fn clipboard_any(_: &egui::Context) -> Option<Clip> {
    None
}

#[cfg(not(target_os = "android"))]
fn read_clipboard(ctx: &egui::Context, text: bool) -> Option<Clip> {
    let mut cb = arboard::Clipboard::new().ok()?;
    if let Ok(files) = cb.get().file_list() {
        let files: Vec<PathBuf> = files.into_iter().filter(|p| p.is_file()).collect();
        if !files.is_empty() {
            return Some(Clip::Files(files));
        }
    }
    // a picture copied in a browser also comes as HTML, which reads as text: the picture wins
    let Ok(data) = cb.get_image() else {
        return if text { cb.get_text().ok().filter(|t| !t.is_empty()).map(Clip::Text) } else { None };
    };
    let rgba = image::RgbaImage::from_raw(data.width as u32, data.height as u32, data.bytes.into_owned())?;
    let (png, tex) = prepare(ctx, image::DynamicImage::ImageRgba8(rgba));
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let dir = std::env::temp_dir().join("rcad-chat");
    let path = std::fs::create_dir_all(&dir).ok().map(|_| dir.join(format!("pasted-{stamp}.png"))).filter(|p| std::fs::write(p, &png).is_ok());
    let size = png.len() as u64;
    Some(Clip::Image(Attachment { name: "Pasted image".into(), path, image: Some((png, tex)), text: None, note: None, size }))
}

#[cfg(target_os = "android")]
pub fn from_clipboard(_: &egui::Context) -> Option<Clip> {
    None
}

/// Scale a picture to what is sent, as PNG, and make its thumbnail.
fn prepare(ctx: &egui::Context, img: image::DynamicImage) -> (Vec<u8>, egui::TextureHandle) {
    let img = if img.width().max(img.height()) > MAX_EDGE { img.resize(MAX_EDGE, MAX_EDGE, image::imageops::FilterType::Triangle) } else { img };
    let rgba = img.to_rgba8();
    let mut png = vec![];
    let _ = image::DynamicImage::ImageRgba8(rgba.clone()).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
    let ci = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    (png, ctx.load_texture("claude-attachment", ci, Default::default()))
}

/// Pasted text that is only file paths or `file://` URIs (files copied in a file manager), as
/// those files. None for anything else, which pastes as text.
pub fn paths_in(text: &str) -> Option<Vec<PathBuf>> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if lines.is_empty() {
        return None;
    }
    lines
        .iter()
        .map(|l| {
            let p = match l.strip_prefix("file://") {
                Some(rest) => {
                    let d = percent_decode(rest.trim_start_matches("localhost"));
                    // file:///C:/dir/f on Windows: drop the slash before the drive letter
                    let b = d.as_bytes();
                    let d = if cfg!(windows) && b.len() > 2 && b[0] == b'/' && b[2] == b':' { d[1..].to_string() } else { d };
                    PathBuf::from(d)
                }
                None if Path::new(l).is_absolute() => PathBuf::from(l),
                None => return None,
            };
            p.is_file().then_some(p)
        })
        .collect()
}

/// Pasted text that is a browser's HTML for a copied picture (an `<img>` and little else).
pub fn is_html_image(t: &str) -> bool {
    let t = t.trim_start();
    let lower = t.get(..t.len().min(2000)).unwrap_or(t).to_ascii_lowercase();
    (lower.starts_with("<meta") || lower.starts_with("<img") || lower.starts_with("<html")) && lower.contains("<img")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What Claude is told about the attachments, after the editor context.
pub fn context(atts: &[Attachment]) -> String {
    if atts.is_empty() {
        return String::new();
    }
    let mut s = String::from("\nFiles the user attached to this message (pictures are also shown to you as images):\n");
    for a in atts {
        let path = a.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "not saved".into());
        let kind = if a.image.is_some() { "picture" } else if a.text.is_some() { "text" } else if a.note.is_some() { "model" } else { "file" };
        let note = a.note.as_ref().map(|n| format!("; {n}")).unwrap_or_default();
        s.push_str(&format!("- {} ({kind}, {}, path: {path}{note})\n", a.name, human_size(a.size)));
    }
    for a in atts {
        if let Some(t) = &a.text {
            s.push_str(&format!("\nContents of {}:\n```\n{}\n```\n", a.name, t.trim_end()));
        }
    }
    s
}

pub fn human_size(n: u64) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.0} KB", n as f64 / 1024.0),
        n => format!("{:.1} MB", n as f64 / (1024.0 * 1024.0)),
    }
}

/// The attachments above the request box, each with an ✕ to take it off.
pub fn chips(ui: &mut egui::Ui, atts: &mut Vec<Attachment>) {
    use crate::theme;
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        for (i, a) in atts.iter().enumerate() {
            egui::Frame::new().fill(theme::panel_2()).corner_radius(6).inner_margin(egui::Margin::symmetric(5, 3)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    match &a.image {
                        Some((_, tex)) => {
                            let s = tex.size_vec2();
                            ui.add(egui::Image::new(tex).fit_to_exact_size(egui::vec2(36.0 * s.x / s.y.max(1.0), 36.0).min(egui::vec2(72.0, 36.0))).corner_radius(3));
                        }
                        None => {
                            ui.add(crate::icons::image("file", 15.0).tint(theme::muted()));
                        }
                    }
                    let name = if a.name.chars().count() > 24 { format!("{}…", a.name.chars().take(23).collect::<String>()) } else { a.name.clone() };
                    let hover = a.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| a.name.clone());
                    ui.label(egui::RichText::new(name).size(11.5)).on_hover_text(hover);
                    if ui.add(egui::Button::image(crate::icons::image("close", 11.0).tint(theme::muted())).frame(false)).on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
    });
    if let Some(i) = remove {
        atts.remove(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_paths_and_uris_become_files() {
        let dir = std::env::temp_dir().join("rcad-attach-test");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a b.txt");
        std::fs::write(&f, "hi").unwrap();
        let uri = format!("file://{}", f.display().to_string().replace(' ', "%20"));
        assert_eq!(paths_in(&uri), Some(vec![f.clone()]));
        if cfg!(windows) {
            let uri = format!("file:///{}", f.display().to_string().replace('\\', "/").replace(' ', "%20"));
            assert_eq!(paths_in(&uri).map(|v| v[0].canonicalize().unwrap()), Some(f.canonicalize().unwrap()));
        }
        assert_eq!(paths_in(&format!("{}\n", f.display())), Some(vec![f.clone()]));
        // ordinary text, or a path that isn't there, pastes as text
        assert_eq!(paths_in("make it 5 mm thicker"), None);
        assert_eq!(paths_in("/no/such/file.step"), None);
        assert_eq!(paths_in(&format!("{}\nand some words", f.display())), None);
    }

    #[test]
    fn browser_picture_html() {
        assert!(is_html_image("<meta http-equiv=\"content-type\" content=\"text/html; charset=utf-8\"><img src=\"https://x/y.jpg\">"));
        assert!(!is_html_image("make the <img> tag bigger"));
        assert!(!is_html_image("<meta charset=utf-8><p>some copied text</p>"));
    }

    #[test]
    fn stl_summary() {
        let stl = "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 10 0 0\nvertex 0 20 5\nendloop\nendfacet\nendsolid t\n";
        let n = stl_note(stl.as_bytes()).unwrap();
        assert!(n.contains("1 triangle,") && n.contains("10.00 × 20.00 × 5.00"), "{n}");
    }
}
