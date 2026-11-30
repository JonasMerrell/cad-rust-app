//! Photogrammetry: a folder of photos of a part becomes a mesh reference body in a Part
//! Studio, to measure, trace and model against.
//!
//! rCAD runs open-source reconstruction programs as separate processes (it doesn't link
//! them): COLMAP (BSD) finds the cameras and, with an NVIDIA GPU, the dense surface; without
//! one, OpenMVS (AGPL, run as its own programs) makes the dense surface on the CPU. GLOMAP
//! (BSD) can stand in for COLMAP's mapper. The work files go in an `rcad-scan` folder inside
//! the photo folder, so a run that stops can carry on where it was. `photo_mesh.rs` then
//! cleans the mesh: cuts the table away, stands the part on XY, sets the scale (a reference
//! block beside the part, or two marks clicked on a ruler in a photo) and thins it.
//!
//! Photo folders from the capture app (`~/scans/<date>-<name>/`) have a `session.json` with
//! the reference object and which photos show it (CAL_*.jpg); they take part in the
//! reconstruction like the rest.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use serde::{Deserialize, Serialize};

use glam::{DMat3, DVec3};

use crate::photo_mesh::{self, Cleanup, Mesh};

/// Where the reconstruction programs are, if not on the PATH (saved in the config folder).
#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// The `colmap` program (or COLMAP.bat on Windows).
    pub colmap: String,
    /// The folder with OpenMVS's programs (DensifyPointCloud, ReconstructMesh, ...).
    pub openmvs: String,
    /// The `glomap` program (optional, a faster mapper).
    pub glomap: String,
}

fn config_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("cad-rust-app").join("photogrammetry.json"))
}

impl Settings {
    pub fn load() -> Settings {
        config_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = config_file() {
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = std::fs::write(p, serde_json::to_string_pretty(self).unwrap_or_default());
        }
    }
}

/// The programs found.
#[derive(Clone, Default, Debug)]
pub struct Tools {
    pub colmap: Option<PathBuf>,
    /// COLMAP's version line, e.g. "COLMAP 3.9.1 ... with CUDA".
    pub colmap_version: String,
    pub cuda: bool,
    /// Newer COLMAPs renamed SiftExtraction.use_gpu to FeatureExtraction.use_gpu (and
    /// matching, and max_image_size).
    pub new_options: bool,
    pub new_max_size: bool,
    /// OpenMVS's folder.
    pub openmvs: Option<PathBuf>,
    pub glomap: Option<PathBuf>,
    /// COLMAP 4 has GLOMAP built in as `global_mapper`.
    pub global_mapper: bool,
}

const EXE: &str = if cfg!(windows) { ".exe" } else { "" };

/// A program on the PATH (with .exe/.bat on Windows).
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".bat", ".cmd", ""] } else { &[""] };
    std::env::split_paths(&path).flat_map(|d| exts.iter().map(move |x| d.join(format!("{name}{x}")))).find(|p| p.is_file())
}

/// Folders next to rCAD where the programs may have been unpacked.
fn beside_rcad() -> Vec<PathBuf> {
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) else { return vec![] };
    vec![dir.join("photogrammetry"), dir.clone()]
}

pub fn find_tools(s: &Settings) -> Tools {
    let mut t = Tools::default();
    let given = |p: &str| (!p.trim().is_empty()).then(|| PathBuf::from(p.trim())).filter(|p| p.exists());
    t.colmap = given(&s.colmap).or_else(|| std::env::var_os("RCAD_COLMAP").map(PathBuf::from)).or_else(|| on_path("colmap")).or_else(|| {
        beside_rcad()
            .into_iter()
            .flat_map(|d| [d.join("colmap").join("COLMAP.bat"), d.join("colmap").join("bin").join(format!("colmap{EXE}")), d.join("colmap").join("colmap")])
            .find(|p| p.is_file())
    });
    if let Some(c) = &t.colmap {
        // "colmap -h" names the build: "... with CUDA" or "... without CUDA"
        if let Ok(o) = quiet(c).arg("-h").output() {
            let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            t.colmap_version = text.lines().take(2).collect::<Vec<_>>().join(" ").trim().to_string();
            t.cuda = text.contains("with CUDA") && !text.contains("without CUDA");
        }
        if let Ok(o) = quiet(c).args(["feature_extractor", "-h"]).output() {
            // COLMAP 4 prints its help on stderr
            let h = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            t.new_options = h.contains("FeatureExtraction.use_gpu");
            t.new_max_size = h.contains("FeatureExtraction.max_image_size");
        }
        t.global_mapper = quiet(c).args(["global_mapper", "-h"]).output().is_ok_and(|o| o.status.success());
    }
    let mvs_dir = |d: PathBuf| d.join(format!("DensifyPointCloud{EXE}")).is_file().then_some(d);
    t.openmvs = given(&s.openmvs)
        .and_then(mvs_dir)
        .or_else(|| std::env::var_os("RCAD_OPENMVS").map(PathBuf::from).and_then(mvs_dir))
        .or_else(|| on_path("DensifyPointCloud").and_then(|p| p.parent().map(Path::to_path_buf)))
        .or_else(|| ["/usr/local/bin/OpenMVS", "/usr/bin/OpenMVS", "C:\\Program Files\\OpenMVS"].iter().map(PathBuf::from).find_map(mvs_dir))
        .or_else(|| beside_rcad().into_iter().find_map(|d| mvs_dir(d.join("openmvs"))));
    t.glomap = given(&s.glomap).or_else(|| on_path("glomap"));
    t
}

/// A command with no console window on Windows and Qt told it has no screen.
fn quiet(p: &Path) -> Command {
    let mut c = Command::new(p);
    c.env("QT_QPA_PLATFORM", "offscreen").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// How the dense surface is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// COLMAP on the GPU if it has CUDA, otherwise OpenMVS, otherwise the rough sparse mesh.
    #[default]
    Auto,
    /// COLMAP's dense stereo (needs an NVIDIA GPU) and Poisson meshing.
    Colmap,
    /// OpenMVS dense point cloud and mesh (CPU).
    Openmvs,
    /// COLMAP's sparse points meshed: quick and rough, no extra programs.
    Sparse,
}

impl Method {
    pub const ALL: [Method; 4] = [Method::Auto, Method::Colmap, Method::Openmvs, Method::Sparse];

    pub fn label(self) -> &'static str {
        match self {
            Method::Auto => "Automatic",
            Method::Colmap => "COLMAP dense (NVIDIA GPU)",
            Method::Openmvs => "OpenMVS dense (CPU)",
            Method::Sparse => "Sparse points only (rough)",
        }
    }

    /// The method `Auto` stands for with these tools, or why none can run.
    pub fn resolve(self, t: &Tools) -> Result<Method, String> {
        if t.colmap.is_none() {
            return Err(
                "COLMAP isn't installed: get it from colmap.github.io (Windows: the CUDA build from its GitHub releases; Linux: `apt install colmap` or build it), or set its path"
                    .into(),
            );
        }
        Ok(match self {
            Method::Auto if t.cuda => Method::Colmap,
            Method::Auto if t.openmvs.is_some() => Method::Openmvs,
            Method::Auto => Method::Sparse,
            Method::Colmap if !t.cuda => return Err("this COLMAP was built without CUDA, so it can't make the dense surface: use OpenMVS, or a COLMAP CUDA build".into()),
            Method::Openmvs if t.openmvs.is_none() => return Err("OpenMVS isn't installed: get it from github.com/cdcseacave/openMVS/releases, or set its folder".into()),
            m => m,
        })
    }
}

/// Detail of the reconstruction (and how long it takes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Fast,
    #[default]
    Normal,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Fast, Quality::Normal, Quality::High];

    pub fn label(self) -> &'static str {
        match self {
            Quality::Fast => "Fast",
            Quality::Normal => "Normal",
            Quality::High => "High",
        }
    }

    /// Longest image side for feature finding and for the dense step.
    fn sizes(self) -> (u32, u32) {
        match self {
            Quality::Fast => (1600, 1200),
            Quality::Normal => (2400, 2000),
            Quality::High => (3200, 3200),
        }
    }
}

/// The capture app's session.json (only what rCAD uses).
#[derive(Clone, Default, Deserialize, Debug)]
#[serde(default)]
pub struct Session {
    pub name: String,
    pub notes: String,
    pub complete: Option<bool>,
    pub ruler_mm: Option<f64>,
    pub reference: Option<Reference>,
    pub calibration_photos: Vec<String>,
}

#[derive(Clone, Default, Deserialize, Debug)]
#[serde(default)]
pub struct Reference {
    /// "123-block", "246-block", "ruler", "box" or "sphere".
    pub kind: String,
    pub label: String,
    pub dims_mm: Vec<f64>,
}

impl Reference {
    /// A block's sizes (a ball as d × d × d) for finding it in the mesh; None for a ruler.
    pub fn block(&self) -> Option<[f64; 3]> {
        match (self.kind.as_str(), self.dims_mm.as_slice()) {
            ("ruler", _) => None,
            ("sphere", [d, ..]) => Some([*d; 3]),
            (_, [a, b, c, ..]) => Some([*a, *b, *c]),
            ("123-block", _) => Some([25.4, 50.8, 76.2]),
            ("246-block", _) => Some([50.8, 101.6, 152.4]),
            _ => None,
        }
    }
}

pub fn read_session(photos: &Path) -> Option<Session> {
    serde_json::from_str(&std::fs::read_to_string(photos.join("session.json")).ok()?).ok()
}

/// The photos in a folder (JPEG, PNG, TIFF), sorted by name.
pub fn photos_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            [".jpg", ".jpeg", ".png", ".tif", ".tiff"].iter().any(|x| l.ends_with(x))
        })
        .collect();
    v.sort();
    v
}

// ------------------------------------------------------------------ photo sizes

/// Photos with the same pixel size, as stored and as EXIF says to turn them. One COLMAP camera
/// can't take photos of different sizes (it drops the odd ones with CAMERA_SINGLE_DIM_ERROR),
/// so each group gets its own camera.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SizeGroup {
    /// Upright size in pixels (after the EXIF rotation); 0 × 0 when rCAD couldn't read it.
    pub width: u32,
    pub height: u32,
    /// Stored a quarter turn from upright (EXIF orientation 5 to 8).
    pub turned: bool,
    pub names: Vec<String>,
}

impl SizeGroup {
    pub fn label(&self) -> String {
        if self.width == 0 {
            format!("{} of a size rCAD can't read (one camera each)", self.names.len())
        } else {
            format!("{} at {} × {}{}", self.names.len(), self.width, self.height, if self.turned { " (turned by EXIF)" } else { "" })
        }
    }
}

/// A photo's upright pixel size and whether EXIF turns it a quarter, from its header.
pub fn photo_size(p: &Path) -> Option<(u32, u32, bool)> {
    use image::ImageDecoder;
    use image::metadata::Orientation as O;
    // the header is at the start: read the first megabyte, and the whole file only if that
    // wasn't enough
    let head = {
        use std::io::Read;
        let mut b = vec![];
        std::fs::File::open(p).ok()?.take(1 << 20).read_to_end(&mut b).ok()?;
        b
    };
    let from = |b: Vec<u8>| image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_decoder().ok();
    let mut d = match from(head) {
        Some(d) => d,
        None => from(std::fs::read(p).ok()?)?,
    };
    let (w, h) = d.dimensions();
    let turned = matches!(d.orientation().unwrap_or(O::NoTransforms), O::Rotate90 | O::Rotate270 | O::Rotate90FlipH | O::Rotate270FlipH);
    Some(if turned { (h, w, true) } else { (w, h, false) })
}

/// Group the photos by size, biggest group first.
pub fn size_groups(dir: &Path, names: &[String]) -> Vec<SizeGroup> {
    let mut groups: Vec<SizeGroup> = vec![];
    for n in names {
        let (width, height, turned) = photo_size(&dir.join(n)).unwrap_or((0, 0, false));
        match groups.iter_mut().find(|g| (g.width, g.height, g.turned) == (width, height, turned)) {
            Some(g) => g.names.push(n.clone()),
            None => groups.push(SizeGroup { width, height, turned, names: vec![n.clone()] }),
        }
    }
    groups.sort_by_key(|g| (g.width == 0, std::cmp::Reverse(g.names.len())));
    groups
}

// ------------------------------------------------------------------ the run

/// What to reconstruct, and how.
#[derive(Clone, Debug)]
pub struct Job {
    pub photos: PathBuf,
    pub method: Method,
    pub quality: Quality,
    /// Use the GPU for feature finding and matching (COLMAP with CUDA).
    pub gpu: bool,
    /// Solve all the cameras at once (COLMAP 4's global mapper, or GLOMAP) when available.
    pub glomap: bool,
    /// Longest side of the photos the depth maps are made from, in pixels (None: from the
    /// quality). With OpenMVS this is the size it works at.
    pub dense_size: Option<u32>,
}

impl Job {
    pub fn work(&self) -> PathBuf {
        self.photos.join("rcad-scan")
    }

    /// The depth-map size the run uses: the one chosen, or the quality's.
    pub fn depth_size(&self) -> u32 {
        self.dense_size.unwrap_or(self.quality.sizes().1)
    }
}

/// Depth-map sizes to choose from.
pub const DENSE_SIZES: [u32; 6] = [1200, 1600, 2000, 2400, 3200, 4000];

/// Progress of a run, sent as it goes.
#[derive(Clone, Debug)]
pub enum Progress {
    /// Step index, number of steps, step name.
    Step(usize, usize, String),
    /// Fraction done of the current step, when the program says.
    Fraction(f32),
    Line(String),
    /// Something rCAD decided or found (a retry and why, photos skipped, ...): worth showing.
    Note(String),
    /// Each step's estimated time in seconds (0 for steps an earlier run finished).
    Plan(Vec<(String, f64)>),
}

struct Step {
    name: &'static str,
    program: PathBuf,
    /// The program runs once per argument list (feature finding: once per photo size).
    runs: Vec<Vec<String>>,
    cwd: PathBuf,
    /// For the time estimate: what the step's time grows with, and the key of its rate.
    units: f64,
    rate: String,
}

/// Why a photo isn't in the camera solution.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    pub name: String,
    pub reason: String,
}

/// How many photos the camera solution used, and why the rest were left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoReport {
    pub total: usize,
    pub used: usize,
    pub skipped: Vec<Skipped>,
    /// The size groups, e.g. "97 at 4000 × 3000".
    pub sizes: Vec<String>,
}

impl PhotoReport {
    /// "97 of 121 photos used, 24 skipped (24: the camera solve couldn't place it)".
    pub fn summary(&self) -> String {
        let mut s = format!("{} of {} photos used", self.used, self.total);
        if self.skipped.is_empty() {
            s += ", none skipped";
            return s;
        }
        let mut why: Vec<(String, usize)> = vec![];
        for k in &self.skipped {
            match why.iter_mut().find(|w| w.0 == k.reason) {
                Some(w) => w.1 += 1,
                None => why.push((k.reason.clone(), 1)),
            }
        }
        why.sort_by_key(|w| std::cmp::Reverse(w.1));
        let parts: Vec<String> = why.iter().map(|(r, n)| format!("{n}: {r}")).collect();
        s += &format!(", {} skipped ({})", self.skipped.len(), parts.join("; "));
        s
    }
}

/// What the run left behind, for the finishing step.
#[derive(Clone, Debug)]
pub struct Reconstruction {
    pub work: PathBuf,
    /// The mesh the dense step made.
    pub mesh: PathBuf,
    /// The undistorted photos and their camera model (for clicking ruler marks).
    pub images: PathBuf,
    pub model: PathBuf,
    pub method: Method,
    /// Photos used and skipped.
    pub report: PhotoReport,
    /// What rCAD decided on the way (retries and why).
    pub notes: Vec<String>,
    /// The camera solution as JSON (intrinsics, poses, and the scan's frame once it has one).
    pub cameras_json: PathBuf,
}

/// The run's settings, kept so a re-run with the same photos and settings carries on.
#[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default)]
struct State {
    photos: Vec<String>,
    method: String,
    quality: String,
    /// Depth-map size (0 in runs from before it was a choice: taken as unchanged).
    dense_size: u32,
    done: Vec<String>,
    /// Photos the feature finder complained about: name, reason.
    problems: Vec<Skipped>,
    report: Option<PhotoReport>,
    /// Seconds each step took.
    took: Vec<(String, f64)>,
}

const SOLVES: [&str; 3] = ["Solving cameras", "Solving cameras (GLOMAP)", "Solving cameras (global)"];

/// Seconds per unit of work for each step, before this computer has run it (from a scan of
/// 97 photos at 2000 px on an RTX 4070 Ti Super, and CPU runs here).
fn default_rate(key: &str) -> f64 {
    match key {
        "features-gpu" => 0.15,
        "features-cpu" => 0.8,
        "matching-gpu" => 0.012,
        "matching-cpu" => 0.08,
        "solve-global" => 0.4,
        "solve-incremental" => 1.0,
        "undistort" => 0.12,
        "patch-match" => 5.7,
        "fusion" => 0.4,
        "poisson" => 90.0,
        "openmvs-prepare" => 0.3,
        "openmvs-densify" => 12.0,
        "openmvs-mesh" => 1.0,
        "sparse-mesh" => 0.3,
        _ => 1.0,
    }
}

fn timings_file() -> Option<PathBuf> {
    config_file().map(|p| p.with_file_name("photogrammetry-timings.json"))
}

/// Seconds per unit each step took on this computer (learned from earlier runs).
fn learned_rates() -> std::collections::BTreeMap<String, f64> {
    timings_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn learn_rate(key: &str, rate: f64) {
    if !(rate.is_finite() && rate > 0.0) {
        return;
    }
    let mut m = learned_rates();
    let r = m.get(key).map(|old| 0.5 * old + 0.5 * rate).unwrap_or(rate);
    m.insert(key.into(), r);
    if let Some(p) = timings_file() {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, serde_json::to_string_pretty(&m).unwrap_or_default());
    }
}

fn rate(key: &str, learned: &std::collections::BTreeMap<String, f64>) -> f64 {
    learned.get(key).copied().unwrap_or_else(|| default_rate(key))
}

/// "55 min", "1 h 5 min", "40 s".
pub fn duration_text(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", (s + 30) / 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600 + 30) / 60)
    }
}

/// Megapixels of a photo whose longest side is scaled down to `side` (never up).
fn megapixels(groups: &[SizeGroup], side: u32) -> f64 {
    let g = groups.iter().find(|g| g.width > 0);
    let (long, short) = g.map(|g| (g.width.max(g.height) as f64, g.width.min(g.height) as f64)).unwrap_or((4000.0, 3000.0));
    let s = (side as f64).min(long);
    s * s * short / long / 1e6
}

fn plan(job: &Job, t: &Tools, method: Method, groups: &[SizeGroup]) -> Result<Vec<Step>, String> {
    let colmap = t.colmap.clone().ok_or("COLMAP isn't installed")?;
    let w = job.work();
    let p = |x: &Path| x.display().to_string();
    let (feat_size, _) = job.quality.sizes();
    let dense_size = job.depth_size();
    let use_gpu = job.gpu && t.cuda;
    let gpu = if use_gpu { "1" } else { "0" };
    let (fe, fm) = if t.new_options { ("FeatureExtraction", "FeatureMatching") } else { ("SiftExtraction", "SiftMatching") };
    let n: usize = groups.iter().map(|g| g.names.len()).sum();
    let nf = n as f64;
    // one camera per photo size: COLMAP's single_camera drops photos of any other size
    let runs: Vec<Vec<String>> = groups
        .iter()
        .enumerate()
        .map(|(k, g)| {
            let list = if groups.len() == 1 { w.join("photos.txt") } else { w.join(format!("photos-{}.txt", k + 1)) };
            vec![
                "feature_extractor".into(),
                "--database_path".into(),
                p(&w.join("database.db")),
                "--image_path".into(),
                p(&job.photos),
                "--image_list_path".into(),
                p(&list),
                "--ImageReader.single_camera".into(),
                if g.width == 0 { "0" } else { "1" }.into(),
                "--ImageReader.camera_model".into(),
                "OPENCV".into(),
                format!("--{fe}.use_gpu"),
                gpu.into(),
                if t.new_max_size { "--FeatureExtraction.max_image_size" } else { "--SiftExtraction.max_image_size" }.into(),
                feat_size.to_string(),
            ]
        })
        .collect();
    let mut steps = vec![Step {
        name: "Finding features",
        program: colmap.clone(),
        runs,
        cwd: w.clone(),
        units: nf * megapixels(groups, feat_size),
        rate: if use_gpu { "features-gpu" } else { "features-cpu" }.into(),
    }];
    // many photos taken walking round the part: match neighbours (and loop closures) only
    let (matcher, pairs) = if n > 150 { ("sequential_matcher", nf * 15.0) } else { ("exhaustive_matcher", nf * (nf - 1.0) / 2.0) };
    steps.push(Step {
        name: "Matching photos",
        program: colmap.clone(),
        runs: vec![vec![matcher.into(), "--database_path".into(), p(&w.join("database.db")), format!("--{fm}.use_gpu"), gpu.into()]],
        cwd: w.clone(),
        units: pairs,
        rate: if use_gpu { "matching-gpu" } else { "matching-cpu" }.into(),
    });
    steps.push(match (job.glomap, t.global_mapper, &t.glomap) {
        (true, true, _) => solve_step(job, "Solving cameras (global)", colmap.clone(), "global_mapper", nf),
        (true, false, Some(g)) => solve_step(job, "Solving cameras (GLOMAP)", g.clone(), "mapper", nf),
        _ => solve_step(job, "Solving cameras", colmap.clone(), "mapper", nf),
    });
    let dense = w.join("dense");
    let dense_mp = megapixels(groups, dense_size);
    // sparse/0 is the main model (the biggest one is picked before this step runs)
    steps.push(Step {
        name: "Undistorting photos",
        program: colmap.clone(),
        runs: vec![vec![
            "image_undistorter".into(),
            "--image_path".into(),
            p(&job.photos),
            "--input_path".into(),
            p(&w.join("sparse").join("0")),
            "--output_path".into(),
            p(&dense),
            "--output_type".into(),
            "COLMAP".into(),
            "--max_image_size".into(),
            dense_size.to_string(),
        ]],
        cwd: w.clone(),
        units: nf * dense_mp,
        rate: "undistort".into(),
    });
    match method {
        Method::Colmap => {
            // the geometric-consistency pass runs every photo a second time: about twice as
            // long for a cleaner surface, so Fast leaves it out
            let geom = job.quality != Quality::Fast;
            steps.push(Step {
                name: "Dense stereo (GPU)",
                program: colmap.clone(),
                runs: vec![vec!["patch_match_stereo".into(), "--workspace_path".into(), p(&dense), "--PatchMatchStereo.geom_consistency".into(), geom.to_string()]],
                cwd: w.clone(),
                units: nf * dense_mp * if geom { 2.0 } else { 1.0 },
                rate: "patch-match".into(),
            });
            steps.push(Step {
                name: "Fusing depth maps",
                program: colmap.clone(),
                runs: vec![vec![
                    "stereo_fusion".into(),
                    "--workspace_path".into(),
                    p(&dense),
                    "--input_type".into(),
                    if geom { "geometric" } else { "photometric" }.into(),
                    "--output_path".into(),
                    p(&dense.join("fused.ply")),
                ]],
                cwd: w.clone(),
                units: nf * dense_mp,
                rate: "fusion".into(),
            });
            steps.push(Step {
                name: "Meshing",
                program: colmap.clone(),
                runs: vec![vec!["poisson_mesher".into(), "--input_path".into(), p(&dense.join("fused.ply")), "--output_path".into(), p(&dense.join("mesh.ply"))]],
                cwd: w.clone(),
                units: 1.0,
                rate: "poisson".into(),
            });
        }
        Method::Openmvs => {
            let mvs = t.openmvs.clone().ok_or("OpenMVS isn't installed")?;
            // a chosen size is the size OpenMVS works at; otherwise the quality halves the
            // undistorted photos (Normal) or quarters them (Fast)
            let level: u32 = match (job.dense_size, job.quality) {
                (Some(_), _) | (None, Quality::High) => 0,
                (None, Quality::Normal) => 1,
                (None, Quality::Fast) => 2,
            };
            let mvs_mp = megapixels(groups, dense_size >> level);
            steps.push(Step {
                name: "Preparing OpenMVS",
                program: mvs.join(format!("InterfaceCOLMAP{EXE}")),
                runs: vec![vec!["-i".into(), ".".into(), "-o".into(), "scene.mvs".into(), "--image-folder".into(), "images".into()]],
                cwd: dense.clone(),
                units: nf,
                rate: "openmvs-prepare".into(),
            });
            steps.push(Step {
                name: "Dense point cloud (CPU)",
                program: mvs.join(format!("DensifyPointCloud{EXE}")),
                runs: vec![vec!["scene.mvs".into(), "--resolution-level".into(), level.to_string(), "-w".into(), ".".into()]],
                cwd: dense.clone(),
                units: nf * mvs_mp,
                rate: "openmvs-densify".into(),
            });
            steps.push(Step {
                name: "Meshing",
                program: mvs.join(format!("ReconstructMesh{EXE}")),
                runs: vec![vec!["scene_dense.mvs".into(), "-p".into(), "scene_dense.ply".into(), "-o".into(), "mesh.ply".into(), "-w".into(), ".".into()]],
                cwd: dense.clone(),
                units: nf * mvs_mp,
                rate: "openmvs-mesh".into(),
            });
        }
        _ => {
            steps.push(Step {
                name: "Meshing sparse points",
                program: colmap.clone(),
                runs: vec![vec![
                    "delaunay_mesher".into(),
                    "--input_path".into(),
                    p(&dense),
                    "--input_type".into(),
                    "sparse".into(),
                    "--output_path".into(),
                    p(&dense.join("mesh.ply")),
                ]],
                cwd: w.clone(),
                units: nf,
                rate: "sparse-mesh".into(),
            });
        }
    }
    Ok(steps)
}

fn solve_step(job: &Job, name: &'static str, program: PathBuf, cmd: &str, n: f64) -> Step {
    let w = job.work();
    let p = |x: &Path| x.display().to_string();
    let global = name != "Solving cameras";
    Step {
        name,
        program,
        runs: vec![vec![cmd.into(), "--database_path".into(), p(&w.join("database.db")), "--image_path".into(), p(&job.photos), "--output_path".into(), p(&w.join("sparse"))]],
        cwd: w.clone(),
        // adding photos one by one gets slower as the model grows
        units: if global { n } else { n * (1.0 + n / 100.0) },
        rate: if global { "solve-global" } else { "solve-incremental" }.into(),
    }
}

/// Each step's estimated time in seconds (from this computer's earlier runs when it has
/// any), for the photos in these size groups.
pub fn estimate(job: &Job, tools: &Tools, groups: &[SizeGroup]) -> Result<Vec<(String, f64)>, String> {
    let method = job.method.resolve(tools)?;
    let learned = learned_rates();
    Ok(plan(job, tools, method, groups)?.iter().map(|s| (s.name.to_string(), s.units * rate(&s.rate, &learned))).collect())
}

/// The time each depth-map size would take for the dense steps (undistorting onwards).
pub fn dense_estimates(job: &Job, tools: &Tools, groups: &[SizeGroup]) -> Vec<(u32, f64)> {
    DENSE_SIZES
        .iter()
        .filter_map(|&px| {
            let j = Job { dense_size: Some(px), ..job.clone() };
            let e = estimate(&j, tools, groups).ok()?;
            Some((px, e.iter().skip(3).map(|s| s.1).sum()))
        })
        .collect()
}

/// A line in the run's log.txt (and to the window or agent as a note).
struct Log {
    file: Option<std::fs::File>,
    notes: Vec<String>,
}

impl Log {
    fn line(&mut self, s: &str) {
        use std::io::Write;
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "{s}");
        }
    }

    fn note(&mut self, progress: &Sender<Progress>, s: String) {
        self.line(&format!("rCAD: {s}"));
        let _ = progress.send(Progress::Note(s.clone()));
        self.notes.push(s);
    }
}

/// Run the reconstruction (in a background thread: it takes minutes to hours). Steps a
/// previous run with the same photos and settings finished are skipped.
pub fn run(job: &Job, tools: &Tools, progress: &Sender<Progress>, cancel: &Arc<AtomicBool>) -> Result<Reconstruction, String> {
    let method = job.method.resolve(tools)?;
    let photos = photos_in(&job.photos);
    if photos.len() < 3 {
        return Err(format!("{} has {} photos: take at least 20, all the way round the part", job.photos.display(), photos.len()));
    }
    if let Some(s) = read_session(&job.photos)
        && s.complete == Some(false)
    {
        return Err("this capture session is still uploading from the phone: wait until it's finished".into());
    }
    let w = job.work();
    std::fs::create_dir_all(&w).map_err(|e| format!("can't make {}: {e}", w.display()))?;
    let mut log = Log { file: std::fs::OpenOptions::new().create(true).append(true).open(w.join("log.txt")).ok(), notes: vec![] };
    let groups = size_groups(&job.photos, &photos);
    let steps = plan(job, tools, method, &groups)?;
    let solve_name = steps[2].name;
    let state_path = w.join("state.json");
    let mut state: State = std::fs::read_to_string(&state_path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let (m, q, ds) = (format!("{method:?}"), format!("{:?}", job.quality), job.depth_size());
    let old_solve = state.done.iter().find(|d| SOLVES.contains(&d.as_str())).cloned();
    log.line(&format!(
        "\n== {}: rCAD run on {} photos: {}, quality {}, depth maps at {ds} px, {}, {}",
        crate::workspace::now_string(),
        photos.len(),
        method.label(),
        job.quality.label(),
        if job.gpu && tools.cuda { "GPU" } else { "CPU" },
        solve_name
    ));
    let why = if state.photos.is_empty() {
        "first run on these photos".to_string()
    } else if state.photos != photos {
        format!("the photos changed ({} before, {} now): starting again", state.photos.len(), photos.len())
    } else if old_solve.as_deref().is_some_and(|o| o != solve_name) {
        format!("the camera solve changed ({} before, {solve_name} now): solving the cameras again", old_solve.clone().unwrap_or_default())
    } else if state.method != m || state.quality != q || (state.dense_size != 0 && state.dense_size != ds) {
        let mut what = vec![];
        if state.method != m {
            what.push(format!("surface {} → {m}", state.method));
        }
        if state.quality != q {
            what.push(format!("quality {} → {q}", state.quality));
        }
        if state.dense_size != 0 && state.dense_size != ds {
            what.push(format!("depth maps {} → {ds} px", state.dense_size));
        }
        format!("the dense settings changed ({}): keeping the cameras, redoing the dense surface", what.join(", "))
    } else if let Some(last) = state.done.last() {
        if state.done.len() >= steps.len() { "everything was done already: reading the result".to_string() } else { format!("carrying on after \"{last}\"") }
    } else {
        "starting again (no step had finished)".to_string()
    };
    log.line(&format!("   why: {why}"));
    if state.photos != photos {
        // new or changed photos: start again (the database would mix old and new)
        state = State::default();
        let _ = std::fs::remove_file(w.join("database.db"));
        let _ = std::fs::remove_dir_all(w.join("sparse"));
        let _ = std::fs::remove_dir_all(w.join("dense"));
    } else if old_solve.as_deref().is_some_and(|o| o != solve_name) {
        state.done.retain(|d| ["Finding features", "Matching photos"].contains(&d.as_str()));
        state.report = None;
        let _ = std::fs::remove_dir_all(w.join("sparse"));
        let _ = std::fs::remove_dir_all(w.join("dense"));
    } else if state.method != m || state.quality != q || (state.dense_size != 0 && state.dense_size != ds) {
        // the cameras still hold; redo the dense part
        state.done.retain(|d| ["Finding features", "Matching photos"].contains(&d.as_str()) || SOLVES.contains(&d.as_str()));
        let _ = std::fs::remove_dir_all(w.join("dense"));
    }
    state.photos = photos.clone();
    state.method = m;
    state.quality = q;
    state.dense_size = ds;
    if groups.len() > 1 {
        log.note(
            progress,
            format!(
                "the photos come in {} sizes ({}): each size gets its own camera, so none is dropped",
                groups.len(),
                groups.iter().map(|g| g.label()).collect::<Vec<_>>().join(", ")
            ),
        );
    }
    std::fs::write(w.join("photos.txt"), photos.join("\n") + "\n").map_err(|e| e.to_string())?;
    if groups.len() > 1 {
        for (k, g) in groups.iter().enumerate() {
            std::fs::write(w.join(format!("photos-{}.txt", k + 1)), g.names.join("\n") + "\n").map_err(|e| e.to_string())?;
        }
    }
    std::fs::create_dir_all(w.join("sparse")).map_err(|e| e.to_string())?;
    let learned = learned_rates();
    let est: Vec<(String, f64)> =
        steps.iter().map(|s| (s.name.to_string(), if state.done.iter().any(|d| d == s.name) { 0.0 } else { s.units * rate(&s.rate, &learned) })).collect();
    log.line(&format!(
        "   estimate: {} (total {})",
        est.iter().filter(|e| e.1 > 0.0).map(|(n, s)| format!("{n} {}", duration_text(*s))).collect::<Vec<_>>().join(", "),
        duration_text(est.iter().map(|e| e.1).sum())
    ));
    let _ = progress.send(Progress::Plan(est));
    let save = |state: &State| {
        let _ = std::fs::write(&state_path, serde_json::to_string_pretty(state).unwrap_or_default());
    };
    let started = std::time::Instant::now();
    for (i, s) in steps.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            log.line(&format!("== stopped by the user before \"{}\" after {}", s.name, duration_text(started.elapsed().as_secs_f64())));
            return Err("stopped".into());
        }
        let _ = progress.send(Progress::Step(i, steps.len(), s.name.into()));
        if !state.done.iter().any(|d| d == s.name) {
            std::fs::create_dir_all(&s.cwd).map_err(|e| e.to_string())?;
            if s.name == "Meshing sparse points" {
                // COLMAP up to 3.12 reads the model from <input>/sparse, newer ones from <input>
                // itself: give it both
                for e in std::fs::read_dir(w.join("dense").join("sparse")).into_iter().flatten().flatten() {
                    if e.path().extension().is_some_and(|x| x == "bin") {
                        let _ = std::fs::copy(e.path(), w.join("dense").join(e.file_name()));
                    }
                }
            }
            let t0 = std::time::Instant::now();
            let r = if SOLVES.contains(&s.name) && s.name != "Solving cameras" {
                solve_with_fallback(job, tools, s, progress, cancel, &mut log, photos.len() - state.problems.len())
            } else {
                run_step(s, progress, cancel, &mut log, photos.len()).map(|lines| {
                    if s.name == "Finding features" {
                        state.problems = extraction_problems(&lines, &photos);
                    }
                })
            };
            if let Err(e) = r {
                if e == "stopped" {
                    log.line(&format!("== stopped by the user during \"{}\" after {}", s.name, duration_text(t0.elapsed().as_secs_f64())));
                } else {
                    log.line(&format!("== failed in \"{}\": {e}", s.name));
                }
                return Err(e);
            }
            let secs = t0.elapsed().as_secs_f64();
            log.line(&format!("   \"{}\" took {}", s.name, duration_text(secs)));
            learn_rate(&s.rate, secs / s.units.max(1e-9));
            state.took.retain(|t| t.0 != s.name);
            state.took.push((s.name.into(), secs));
            state.done.push(s.name.into());
            save(&state);
        }
        if SOLVES.contains(&s.name) {
            pick_main_model(&w.join("sparse"), photos.len())?;
            let report = photo_report(&w.join("sparse"), &photos, &state.problems, &groups);
            if state.report.as_ref() != Some(&report) {
                log.note(progress, report.summary());
                for k in &report.skipped {
                    log.line(&format!("   skipped {}: {}", k.name, k.reason));
                }
                state.report = Some(report);
                save(&state);
            }
            let _ = write_cameras_json(&w);
        }
    }
    let dense = w.join("dense");
    let mesh = dense.join("mesh.ply");
    if !mesh.is_file() {
        log.line("== finished without a mesh");
        return Err("the reconstruction finished without a mesh: see rcad-scan/log.txt".into());
    }
    let report = state.report.clone().unwrap_or_default();
    if report.total > 0 && report.used < report.total && !log.notes.iter().any(|n| n == &report.summary()) {
        // said again at the end of a run that carried on
        let _ = progress.send(Progress::Note(report.summary()));
        log.notes.push(report.summary());
    }
    let cameras_json = write_cameras_json(&w).unwrap_or_else(|_| w.join("cameras.json"));
    log.line(&format!("== finished in {}: {}", duration_text(started.elapsed().as_secs_f64()), report.summary()));
    Ok(Reconstruction { work: w.clone(), mesh, images: dense.join("images"), model: dense.join("sparse"), method, report, notes: log.notes, cameras_json })
}

/// The global solve, and if it fails or places fewer than half the photos, the incremental
/// one (slower, but it often places more): the model with more photos is kept.
fn solve_with_fallback(job: &Job, tools: &Tools, s: &Step, progress: &Sender<Progress>, cancel: &Arc<AtomicBool>, log: &mut Log, photos: usize) -> Result<(), String> {
    let w = job.work();
    let sparse = w.join("sparse");
    let first = run_step(s, progress, cancel, log, photos);
    if first.as_ref().err().is_some_and(|e| e == "stopped") {
        return Err("stopped".into());
    }
    let placed = |dir: &Path| -> usize {
        std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| photo_mesh::read_model(&e.path()).ok()).map(|m| m.images.len()).max().unwrap_or(0)
    };
    let got = if first.is_ok() { placed(&sparse) } else { 0 };
    if first.is_ok() && got * 2 >= photos {
        return Ok(());
    }
    let Some(colmap) = tools.colmap.clone() else { return first.map(|_| ()) };
    let why = match &first {
        Err(e) => format!("the global camera solve failed ({e})"),
        Ok(_) => format!("the global camera solve placed only {got} of {photos} photos"),
    };
    log.note(progress, format!("{why}: trying the incremental solve, which is slower but often places more"));
    let aside = w.join("sparse-global");
    let _ = std::fs::remove_dir_all(&aside);
    let _ = std::fs::rename(&sparse, &aside);
    std::fs::create_dir_all(&sparse).map_err(|e| e.to_string())?;
    let inc = solve_step(job, s.name, colmap, "mapper", photos as f64);
    let second = run_step(&inc, progress, cancel, log, photos);
    if second.as_ref().err().is_some_and(|e| e == "stopped") {
        let _ = std::fs::remove_dir_all(&sparse);
        let _ = std::fs::rename(&aside, &sparse);
        return Err("stopped".into());
    }
    let got2 = if second.is_ok() { placed(&sparse) } else { 0 };
    if got2 >= got && got2 > 0 {
        log.note(progress, format!("the incremental solve placed {got2} photos: using it"));
        let _ = std::fs::remove_dir_all(&aside);
        Ok(())
    } else {
        let _ = std::fs::remove_dir_all(&sparse);
        let _ = std::fs::rename(&aside, &sparse);
        if got > 0 {
            log.note(progress, format!("the incremental solve placed {got2}: keeping the global solve's {got}"));
            Ok(())
        } else {
            Err(second.err().or(first.err()).unwrap_or_else(|| "the camera solve placed no photos".into()))
        }
    }
}

/// Photos the feature finder complained about, from its output lines (each photo's block
/// starts with "Name: ..."; problems are ERROR or "Failed" lines).
fn extraction_problems(lines: &[String], photos: &[String]) -> Vec<Skipped> {
    let mut out: Vec<Skipped> = vec![];
    let mut current: Option<String> = None;
    for l in lines {
        if let Some(i) = l.find("Name:") {
            let n = l[i + 5..].trim();
            current = photos.iter().find(|p| n == p.as_str() || n.ends_with(&format!("/{p}")) || n.ends_with(&format!("\\{p}"))).cloned();
            continue;
        }
        if !is_problem(l) || l.contains("already extracted") {
            continue;
        }
        let named = photos.iter().find(|p| l.contains(p.as_str())).cloned();
        let Some(name) = named.or_else(|| current.clone()) else { continue };
        // strip glog's "E20261130 12:00:00.000 123 file.cc:45] " prefix
        let text = l.rsplit_once("] ").map(|x| x.1).unwrap_or(l).trim().trim_start_matches("ERROR:").trim();
        let reason = if text.contains("CAMERA_SINGLE_DIM") {
            "a different pixel size from the other photos of its camera (CAMERA_SINGLE_DIM_ERROR)".to_string()
        } else {
            format!("the feature finder couldn't use it: {text}")
        };
        if !out.iter().any(|s| s.name == name) {
            out.push(Skipped { name, reason });
        }
    }
    out
}

fn is_problem(l: &str) -> bool {
    // glog's error lines start "E20261130 ..."
    let glog_error = l.starts_with('E') && l[1..].starts_with(|c: char| c.is_ascii_digit());
    l.contains("ERROR") || l.contains("Failed") || l.contains("failed") || glog_error
}

/// Which photos the main model has, and why each of the others isn't in it.
fn photo_report(sparse: &Path, photos: &[String], problems: &[Skipped], groups: &[SizeGroup]) -> PhotoReport {
    let main = photo_mesh::read_model(&sparse.join("0")).unwrap_or_default();
    let used: std::collections::HashSet<&str> = main.images.iter().map(|i| i.name.as_str()).collect();
    let mut others: Vec<(String, usize)> = vec![];
    for e in std::fs::read_dir(sparse).into_iter().flatten().flatten() {
        if e.file_name() == "0" {
            continue;
        }
        if let Ok(m) = photo_mesh::read_model(&e.path()) {
            let n = m.images.len();
            others.extend(m.images.into_iter().map(|i| (i.name, n)));
        }
    }
    let skipped = photos
        .iter()
        .filter(|p| !used.contains(p.as_str()))
        .map(|p| {
            let reason = if let Some(k) = problems.iter().find(|k| &k.name == p) {
                k.reason.clone()
            } else if let Some((_, n)) = others.iter().find(|o| &o.0 == p) {
                format!("in a separate group of {n} photos the camera solve couldn't join to the rest")
            } else {
                "the camera solve couldn't place it (too little overlap with the others, too little texture, or blurred)".to_string()
            };
            Skipped { name: p.clone(), reason }
        })
        .collect();
    PhotoReport { total: photos.len(), used: photos.iter().filter(|p| used.contains(p.as_str())).count(), skipped, sizes: groups.iter().map(|g| g.label()).collect() }
}

/// COLMAP may split a scene it can't join into several models (sparse/0, sparse/1, ...):
/// make the one with the most photos sparse/0, and say if most photos didn't fit.
fn pick_main_model(sparse: &Path, photos: usize) -> Result<(), String> {
    let mut models: Vec<(PathBuf, usize)> = std::fs::read_dir(sparse)
        .map_err(|_| "the camera solve made no model: the photos may not overlap enough".to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("images.bin").is_file())
        .map(|p| {
            let n = photo_mesh::read_model(&p).map(|c| c.images.len()).unwrap_or(0);
            (p, n)
        })
        .collect();
    models.sort_by_key(|m| std::cmp::Reverse(m.1));
    let Some((best, n)) = models.first().cloned() else {
        return Err("the camera solve placed no photos: they need to overlap more (move a little between shots) and the part needs texture".into());
    };
    if n * 2 < photos {
        log::warn!("photogrammetry: only {n} of {photos} photos were placed");
    }
    let zero = sparse.join("0");
    if best != zero {
        let tmp = sparse.join("main");
        std::fs::rename(&best, &tmp).map_err(|e| e.to_string())?;
        if zero.exists() {
            std::fs::rename(&zero, &best).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, &zero).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Run a step's program (once per argument list). Returns the output lines that name a photo
/// or a problem, for working out which photos were skipped.
fn run_step(s: &Step, progress: &Sender<Progress>, cancel: &Arc<AtomicBool>, log: &mut Log, photos: usize) -> Result<Vec<String>, String> {
    let mut kept = vec![];
    let runs = s.runs.len().max(1);
    for (k, args) in s.runs.iter().enumerate() {
        kept.extend(run_once(s, args, (k as f32 / runs as f32, 1.0 / runs as f32), progress, cancel, log, photos)?);
    }
    Ok(kept)
}

fn run_once(s: &Step, args: &[String], span: (f32, f32), progress: &Sender<Progress>, cancel: &Arc<AtomicBool>, log: &mut Log, photos: usize) -> Result<Vec<String>, String> {
    log.line(&format!("\n== {}: {} {}", s.name, s.program.display(), args.join(" ")));
    let mut child =
        quiet(&s.program).args(args).current_dir(&s.cwd).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("can't start {}: {e}", s.program.display()))?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for out in
        [child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>)].into_iter().flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            // OpenMVS rewrites its progress line with \r
            let mut r = BufReader::new(out);
            let mut buf = vec![];
            while let Ok(n) = r.read_until(b'\n', &mut buf) {
                if n == 0 {
                    break;
                }
                for part in String::from_utf8_lossy(&buf).split('\r') {
                    let l = part.trim();
                    if !l.is_empty() {
                        let _ = tx.send(l.to_string());
                    }
                }
                buf.clear();
            }
        });
    }
    drop(tx);
    let mut tail: Vec<String> = vec![];
    let mut kept = vec![];
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(l) => {
                if let Some(f) = fraction(&l, photos) {
                    let _ = progress.send(Progress::Fraction(span.0 + span.1 * f));
                }
                log.line(&l);
                if l.contains("Name:") || is_problem(&l) {
                    kept.push(l.clone());
                }
                let _ = progress.send(Progress::Line(l.clone()));
                tail.push(l);
                if tail.len() > 12 {
                    tail.remove(0);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("stopped".into());
        }
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    if !st.success() {
        let why = tail
            .iter()
            .rev()
            .find(|l| l.contains("rror") || l.contains("ERROR") || l.contains("failed") || l.contains("Check failed"))
            .cloned()
            .or_else(|| tail.last().cloned())
            .unwrap_or_default();
        return Err(format!("{} failed ({st}): {why}", s.name));
    }
    Ok(kept)
}

/// A fraction done from a program's progress line: COLMAP's "[12/40]" and "Registering
/// image #5 (12)", OpenMVS's "(45.67%".
fn fraction(l: &str, photos: usize) -> Option<f32> {
    if let Some(i) = l.find('%') {
        let head = &l[..i];
        let num: String = head.chars().rev().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<Vec<_>>().into_iter().rev().collect();
        if let Ok(v) = num.parse::<f32>() {
            return Some((v / 100.0).clamp(0.0, 1.0));
        }
    }
    if let Some(a) = l.find('[') {
        let inner = &l[a + 1..l[a..].find(']').map(|b| a + b)?];
        let first = inner.split(',').next()?;
        let (x, y) = first.split_once('/')?;
        let (x, y) = (x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?);
        return (y > 0.0).then(|| (x / y).clamp(0.0, 1.0));
    }
    if l.starts_with("Registering image") {
        let n: f32 = l.rsplit('(').next()?.trim_end_matches(')').trim().parse().ok()?;
        return Some((n / photos.max(1) as f32).clamp(0.0, 1.0));
    }
    None
}

// ------------------------------------------------------------------ the scan's frame and the camera export

/// How the scan's model units map to the Part Studio's millimetres: `x_mm = mm_per_unit *
/// rotation * (x - origin)`, x in COLMAP's world (the camera poses' frame). Kept in
/// `rcad-scan/frame.json`, so later steps (measuring in a photo, the overlay) work in mm.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    /// Millimetres per model unit (None: not scaled yet).
    pub mm_per_unit: Option<f64>,
    /// Rows of the levelling rotation.
    pub rotation: [[f64; 3]; 3],
    /// The point (COLMAP world) that becomes the origin.
    pub origin: [f64; 3],
    /// Where the scale came from, e.g. "reference block 25.4 × 50.8 × 76.2 mm".
    pub scale_from: String,
    /// Where the level came from, e.g. "table plane".
    pub level_from: String,
}

impl Default for Frame {
    fn default() -> Self {
        Frame { mm_per_unit: None, rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], origin: [0.0; 3], scale_from: String::new(), level_from: String::new() }
    }
}

impl Frame {
    pub fn rot(&self) -> DMat3 {
        DMat3::from_cols_array_2d(&self.rotation).transpose()
    }

    pub fn set_rot(&mut self, r: DMat3) {
        self.rotation = r.transpose().to_cols_array_2d();
    }

    pub fn scale(&self) -> f64 {
        self.mm_per_unit.unwrap_or(1.0)
    }

    /// A COLMAP world point in the Part Studio (mm once scaled).
    pub fn to_mm(&self, x: DVec3) -> DVec3 {
        self.rot() * (x - DVec3::from(self.origin)) * self.scale()
    }

    /// A Part Studio point back in COLMAP's world.
    pub fn from_mm(&self, x: DVec3) -> DVec3 {
        DVec3::from(self.origin) + self.rot().transpose() * (x / self.scale())
    }
}

pub fn read_frame(work: &Path) -> Option<Frame> {
    serde_json::from_str(&std::fs::read_to_string(work.join("frame.json")).ok()?).ok()
}

pub fn write_frame(work: &Path, f: &Frame) -> Result<(), String> {
    std::fs::write(work.join("frame.json"), serde_json::to_string_pretty(f).unwrap_or_default()).map_err(|e| format!("can't write {}: {e}", work.join("frame.json").display()))?;
    let _ = write_cameras_json(work);
    Ok(())
}

/// Write `rcad-scan/cameras.json`: the camera solution in plain JSON (the photos' cameras
/// with lens distortion, the undistorted pinhole cameras of `dense/images`, every photo's
/// pose), which photos were used and skipped, and the scan's frame (scale and level) once
/// it has one. Returns its path.
pub fn write_cameras_json(work: &Path) -> Result<PathBuf, String> {
    use serde_json::json;
    let main = photo_mesh::read_model(&work.join("sparse").join("0"))?;
    let undist = photo_mesh::read_model(&work.join("dense").join("sparse")).ok();
    let state: Option<State> = std::fs::read_to_string(work.join("state.json")).ok().and_then(|s| serde_json::from_str(&s).ok());
    let cam = |c: &photo_mesh::ModelCamera| json!({"id": c.id, "model": c.model_name(), "width": c.width, "height": c.height, "params": c.params});
    let images: Vec<serde_json::Value> = main
        .images
        .iter()
        .map(|i| {
            let r = i.rotation();
            let centre = -(r.transpose() * i.t);
            let u = undist.as_ref().and_then(|m| m.images.iter().find(|j| j.name == i.name));
            json!({
                "name": i.name,
                "camera_id": i.camera,
                "undistorted_camera_id": u.map(|j| j.camera),
                "qvec": i.q,
                "tvec": [i.t.x, i.t.y, i.t.z],
                "rotation": r.transpose().to_cols_array_2d(),
                "centre": [centre.x, centre.y, centre.z],
            })
        })
        .collect();
    let frame = read_frame(work);
    let v = json!({
        "format": "rcad-scan-cameras",
        "version": 1,
        "conventions": "COLMAP's: x_cam = rotation * x_world + tvec (rotation as rows, qvec = w, x, y, z); pixel = (fx * x/z + cx, fy * y/z + cy) with the origin at the top-left corner of the top-left pixel; frame: x_mm = mm_per_unit * frame.rotation * (x_world - frame.origin)",
        "photos": state.as_ref().and_then(|s| s.report.clone()),
        "cameras": main.cameras.iter().map(cam).collect::<Vec<_>>(),
        "undistorted": undist.as_ref().map(|m| json!({"folder": "dense/images", "cameras": m.cameras.iter().map(cam).collect::<Vec<_>>()})),
        "images": images,
        "frame": frame,
    });
    let p = work.join("cameras.json");
    std::fs::write(&p, serde_json::to_string_pretty(&v).unwrap_or_default()).map_err(|e| format!("can't write {}: {e}", p.display()))?;
    Ok(p)
}

// ------------------------------------------------------------------ finishing

/// How to scale the mesh.
#[derive(Clone, Debug, Default)]
pub enum Scale {
    /// Leave it in the reconstruction's units (fix it later with the Import's scale).
    #[default]
    None,
    /// Millimetres per unit.
    Factor(f64),
    /// Two marks clicked on a photo (undistorted, pixels) that are `mm` apart.
    Clicks { photo: String, a: [f64; 2], b: [f64; 2], mm: f64 },
    /// Find the session's reference block (or these sizes) beside the part.
    Reference(Option<[f64; 3]>),
}

/// A finished scan, ready to become an Import feature.
pub struct Scan {
    /// Levelled, cleaned and thinned, in reconstruction units.
    pub mesh: Mesh,
    /// Millimetres per unit (the Import's scale), 1 when unknown.
    pub scale: f64,
    pub scaled: bool,
    pub notes: Vec<String>,
    /// How COLMAP's world maps to the Part Studio (also saved as rcad-scan/frame.json).
    pub frame: Frame,
}

/// Clean the reconstructed mesh and work out its scale.
pub fn finish(r: &Reconstruction, photos: &Path, cleanup: &Cleanup, scale: &Scale) -> Result<Scan, String> {
    let mut raw = photo_mesh::read_ply(&std::fs::read(&r.mesh).map_err(|e| format!("can't read {}: {e}", r.mesh.display()))?)?;
    let mut trim_note = None;
    let fused = r.work.join("dense").join("fused.ply");
    if r.method == Method::Colmap && cleanup.remove_table {
        // Poisson closes the surface over what the photos never saw: trim it back to the points
        if let Ok(pts) = std::fs::read(&fused).map_err(|e| e.to_string()).and_then(|b| photo_mesh::read_points(&b)) {
            let before = raw.t.len();
            let trimmed = photo_mesh::trim_to_points(&raw, &pts, 2.0 * raw.median_edge());
            if trimmed.t.len() > 100 {
                trim_note = Some(format!("trimmed the surface to the {:.0}% that has photo points under it", 100.0 * trimmed.t.len() as f64 / before.max(1) as f64));
                raw = trimmed;
            }
        }
    }
    let cams = photo_mesh::read_cameras(&r.model).unwrap_or_default();
    // where the photos were taken from and which way they look (towards the part)
    let rig: Vec<(glam::DVec3, glam::DVec3)> = cams.iter().map(|c| (c.centre(), c.r.transpose() * glam::DVec3::Z)).collect();
    let mut c = cleanup.clone();
    if let Scale::Reference(dims) = scale {
        c.reference = dims.or_else(|| read_session(photos).and_then(|s| s.reference).and_then(|r| r.block()));
        if c.reference.is_none() {
            return Err("no reference block to look for: give its sizes, or click two ruler marks".into());
        }
    }
    let mut cleaned = photo_mesh::clean(&raw, &c, &rig);
    // a block "found" that makes the part bigger than a room is a false match
    if let Some(s) = cleaned.scale {
        let (lo, hi) = cleaned.mesh.bbox();
        let size = (hi - lo).max_element() * s;
        if size > 3000.0 {
            cleaned.notes.push(format!("ignored the reference match: it would make the part {:.1} m across. Set the scale another way", size / 1000.0));
            cleaned.scale = None;
        }
    }
    let mut notes: Vec<String> = trim_note.into_iter().chain(cleaned.notes.clone()).collect();
    let factor = match scale {
        Scale::None => None,
        Scale::Factor(f) => Some(*f),
        Scale::Reference(_) => cleaned.scale,
        Scale::Clicks { photo, a, b, mm } => {
            let cam = cams.iter().find(|c| &c.name == photo).ok_or_else(|| format!("{photo} isn't one of the placed photos"))?;
            let s = photo_mesh::scale_from_clicks(&raw, cleaned.table, cam, *a, *b, *mm)?;
            notes.push(format!("scale from the marks clicked on {photo}: {s:.4} mm per unit"));
            Some(s)
        }
    };
    // keep the full-detail cleaned mesh next to the photos
    let _ = std::fs::write(r.work.join("part.ply"), photo_mesh::write_ply(&cleaned.mesh));
    // the scan's frame: how COLMAP's world maps to the Part Studio, for the camera export and
    // for measuring in the photos later
    let mut frame = Frame { mm_per_unit: factor, ..Frame::default() };
    if let Some((rot, origin)) = cleaned.frame {
        frame.set_rot(rot);
        frame.origin = origin.to_array();
        frame.level_from = "the table plane".into();
    }
    frame.scale_from = match scale {
        Scale::None => String::new(),
        Scale::Factor(f) => format!("a number ({f} mm per unit)"),
        Scale::Reference(_) => {
            if factor.is_some() {
                format!("a reference block {}", c.reference.map(|d| format!("{} × {} × {} mm", d[0], d[1], d[2])).unwrap_or_default())
            } else {
                String::new()
            }
        }
        Scale::Clicks { photo, mm, .. } => format!("two marks {mm} mm apart clicked on {photo}"),
    };
    let _ = write_frame(&r.work, &frame);
    Ok(Scan { mesh: cleaned.mesh, scale: factor.unwrap_or(1.0), scaled: factor.is_some(), notes, frame })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_fractions() {
        assert_eq!(fraction("Processed file [12/40]", 40), Some(0.3));
        assert_eq!(fraction("Matching block [1/4, 1/4]", 40), Some(0.25));
        assert_eq!(fraction("Registering image #3 (20)", 40), Some(0.5));
        assert!((fraction("Estimated depth-maps 12 (31.58%, 1m2s, ETA 2m)...", 40).unwrap() - 0.3158).abs() < 1e-4);
        assert_eq!(fraction("Elapsed time: 0.843 [minutes]", 40), None);
    }

    #[test]
    fn session_reference() {
        let s: Session = serde_json::from_str(r#"{"name":"bracket","complete":true,"reference":{"kind":"123-block","label":"1-2-3 block","dims_mm":[25.4,50.8,76.2]},"calibration_photos":["CAL_0007.jpg"],"camera":{"iso":100}}"#).unwrap();
        assert_eq!(s.reference.unwrap().block(), Some([25.4, 50.8, 76.2]));
        let r = Reference { kind: "sphere".into(), label: String::new(), dims_mm: vec![25.0] };
        assert_eq!(r.block(), Some([25.0; 3]));
        let r = Reference { kind: "ruler".into(), label: String::new(), dims_mm: vec![100.0] };
        assert_eq!(r.block(), None);
    }

    /// A JPEG of w × h, with EXIF orientation `orient` when given.
    fn jpeg(w: u32, h: u32, orient: Option<u16>) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7) as u8, (y * 5) as u8, 90]));
        let mut b = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut b).encode_image(&img).unwrap();
        if let Some(o) = orient {
            let mut tiff = b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00".to_vec();
            tiff.extend(o.to_le_bytes());
            tiff.extend([0, 0, 0, 0, 0, 0]);
            let mut app1 = b"Exif\0\0".to_vec();
            app1.extend(tiff);
            let mut seg = vec![0xff, 0xe1];
            seg.extend(((app1.len() + 2) as u16).to_be_bytes());
            seg.extend(app1);
            b.splice(2..2, seg);
        }
        b
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rcad-pg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn photos_grouped_by_size() {
        let d = temp("sizes");
        std::fs::write(d.join("a.jpg"), jpeg(64, 48, None)).unwrap();
        std::fs::write(d.join("b.jpg"), jpeg(64, 48, Some(1))).unwrap();
        std::fs::write(d.join("c.jpg"), jpeg(48, 64, None)).unwrap();
        std::fs::write(d.join("d.jpg"), jpeg(64, 48, Some(6))).unwrap();
        std::fs::write(d.join("e.jpg"), b"not a photo").unwrap();
        assert_eq!(photo_size(&d.join("d.jpg")), Some((48, 64, true)));
        let names = photos_in(&d);
        let g = size_groups(&d, &names);
        let sizes: Vec<(u32, u32, bool, usize)> = g.iter().map(|g| (g.width, g.height, g.turned, g.names.len())).collect();
        // c (stored portrait) and d (stored landscape, turned by EXIF) look the same upright
        // but COLMAP may read either way: they stay apart
        assert_eq!(sizes, vec![(64, 48, false, 2), (48, 64, false, 1), (48, 64, true, 1), (0, 0, false, 1)]);
        assert_eq!(g[0].label(), "2 at 64 × 48");
        assert_eq!(g[2].label(), "1 at 48 × 64 (turned by EXIF)");
        // one feature run per size, one camera each (one per photo for the unreadable one)
        let tools = Tools { colmap: Some("colmap".into()), new_options: true, new_max_size: true, ..Default::default() };
        let job = Job { photos: d.clone(), method: Method::Sparse, quality: Quality::Normal, gpu: false, glomap: false, dense_size: None };
        let steps = plan(&job, &tools, Method::Sparse, &g).unwrap();
        assert_eq!(steps[0].runs.len(), 4);
        let single: Vec<&str> = steps[0].runs.iter().map(|r| r[r.iter().position(|a| a == "--ImageReader.single_camera").unwrap() + 1].as_str()).collect();
        assert_eq!(single, ["1", "1", "1", "0"]);
        assert!(steps[0].runs[1].iter().any(|a| a.ends_with("photos-2.txt")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn extraction_problems_name_the_photo() {
        let photos: Vec<String> = ["IMG_1.jpg", "IMG_2.jpg", "IMG_3.jpg"].iter().map(|s| s.to_string()).collect();
        let lines: Vec<String> = [
            "I20261130 10:00:00.000 1 feature_extraction.cc:250]   Name:            IMG_1.jpg",
            "I20261130 10:00:00.000 1 feature_extraction.cc:250]   SKIP: Features for image already extracted.",
            "I20261130 10:00:00.000 1 feature_extraction.cc:250]   Name:            IMG_2.jpg",
            "E20261130 10:00:00.000 1 feature_extraction.cc:270]   ERROR: CAMERA_SINGLE_DIM_ERROR: Single camera specified, but images have different dimensions.",
            "I20261130 10:00:00.000 1 feature_extraction.cc:250]   Name:            IMG_3.jpg",
            "E20261130 10:00:00.000 1 feature_extraction.cc:270]   Failed to read image file format.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let p = extraction_problems(&lines, &photos);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].name, "IMG_2.jpg");
        assert!(p[0].reason.contains("CAMERA_SINGLE_DIM_ERROR"), "{}", p[0].reason);
        assert_eq!(p[1].name, "IMG_3.jpg");
        assert!(p[1].reason.contains("Failed to read image file format"), "{}", p[1].reason);
        assert!(!is_problem("Elapsed time: 0.843 [minutes]"));
    }

    fn model(names: &[&str]) -> photo_mesh::Model {
        photo_mesh::Model {
            cameras: vec![photo_mesh::ModelCamera { id: 1, model: 4, width: 800, height: 600, params: vec![640.0, 641.0, 400.0, 300.0, 0.01, -0.002, 0.0, 0.0] }],
            images: names
                .iter()
                .enumerate()
                .map(|(i, n)| photo_mesh::ModelImage { id: i as u32 + 1, name: n.to_string(), q: [1.0, 0.0, 0.0, 0.0], t: DVec3::new(i as f64, 0.0, 5.0), camera: 1 })
                .collect(),
        }
    }

    #[test]
    fn report_says_why_photos_were_skipped() {
        let w = temp("report");
        let sparse = w.join("sparse");
        photo_mesh::write_model(&sparse.join("0"), &model(&["a.jpg", "b.jpg", "c.jpg"]));
        photo_mesh::write_model(&sparse.join("1"), &model(&["d.jpg", "e.jpg"]));
        let photos: Vec<String> = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg", "f.jpg", "g.jpg"].iter().map(|s| s.to_string()).collect();
        let problems = vec![Skipped { name: "g.jpg".into(), reason: "the feature finder couldn't use it: Failed to read image file format.".into() }];
        let r = photo_report(&sparse, &photos, &problems, &[]);
        assert_eq!((r.total, r.used, r.skipped.len()), (7, 3, 4));
        let s = r.summary();
        assert!(s.starts_with("3 of 7 photos used, 4 skipped (2: in a separate group of 2 photos"), "{s}");
        assert!(s.contains("1: the camera solve couldn't place it"), "{s}");
        assert!(s.contains("1: the feature finder couldn't use it"), "{s}");
        // the camera export: intrinsics, poses, the photo report and the frame
        std::fs::write(w.join("state.json"), serde_json::to_string(&State { report: Some(r.clone()), ..Default::default() }).unwrap()).unwrap();
        let mut f = Frame { mm_per_unit: Some(12.5), origin: [1.0, 2.0, 3.0], scale_from: "test".into(), ..Frame::default() };
        f.set_rot(DMat3::from_rotation_z(0.3) * DMat3::from_rotation_x(-0.2));
        write_frame(&w, &f).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(w.join("cameras.json")).unwrap()).unwrap();
        assert_eq!(v["cameras"][0]["model"], "OPENCV");
        assert_eq!(v["cameras"][0]["params"].as_array().unwrap().len(), 8);
        assert_eq!(v["images"].as_array().unwrap().len(), 3);
        assert_eq!(v["images"][1]["tvec"][0], 1.0);
        assert_eq!(v["images"][1]["centre"][2], -5.0);
        assert_eq!(v["photos"]["used"], 3);
        assert_eq!(v["frame"]["mm_per_unit"], 12.5);
        let back = read_frame(&w).unwrap();
        assert_eq!((back.mm_per_unit, back.origin, &back.scale_from), (f.mm_per_unit, f.origin, &f.scale_from));
        assert!(back.rot().abs_diff_eq(f.rot(), 1e-12));
        // the frame maps COLMAP's world to mm and back
        let x = DVec3::new(0.4, -1.2, 2.5);
        assert!((f.from_mm(f.to_mm(x)) - x).length() < 1e-12);
        assert!((f.to_mm(DVec3::from(f.origin))).length() < 1e-12);
        let _ = std::fs::remove_dir_all(&w);
    }

    #[test]
    fn estimates_match_the_field_report() {
        // 97 photos of 4000 × 3000 at 2000 px with the geometric pass took about 55 min of
        // dense stereo on an RTX 4070 Ti Super
        let g = vec![SizeGroup { width: 4000, height: 3000, turned: false, names: (0..97).map(|i| format!("{i}.jpg")).collect() }];
        let tools = Tools { colmap: Some("colmap".into()), cuda: true, new_options: true, new_max_size: true, ..Default::default() };
        let job = Job { photos: "/x".into(), method: Method::Colmap, quality: Quality::Normal, gpu: true, glomap: true, dense_size: None };
        let steps = plan(&job, &tools, Method::Colmap, &g).unwrap();
        let ps = steps.iter().find(|s| s.name == "Dense stereo (GPU)").unwrap();
        let mins = ps.units * default_rate(&ps.rate) / 60.0;
        assert!((50.0..60.0).contains(&mins), "{mins}");
        // a chosen size goes to the undistorter, and doubling it costs about four times
        let big = plan(&Job { dense_size: Some(4000), ..job.clone() }, &tools, Method::Colmap, &g).unwrap();
        let u = big.iter().find(|s| s.name == "Undistorting photos").unwrap();
        assert!(u.runs[0].windows(2).any(|w| w[0] == "--max_image_size" && w[1] == "4000"));
        let ps4 = big.iter().find(|s| s.name == "Dense stereo (GPU)").unwrap();
        assert!((ps4.units / ps.units - 4.0).abs() < 1e-9);
        assert_eq!(duration_text(3300.0), "55 min");
        assert_eq!(duration_text(3900.0), "1 h 5 min");
        assert_eq!(duration_text(40.0), "40 s");
    }

    #[test]
    fn old_state_files_still_load() {
        let s: State = serde_json::from_str(r#"{"photos":["a.jpg"],"method":"Colmap","quality":"Normal","done":["Finding features"]}"#).unwrap();
        assert_eq!(s.dense_size, 0);
        assert_eq!(s.done, ["Finding features"]);
    }

    #[test]
    fn methods_resolve() {
        let none = Tools::default();
        assert!(Method::Auto.resolve(&none).is_err());
        let cpu = Tools { colmap: Some("colmap".into()), ..Default::default() };
        assert_eq!(Method::Auto.resolve(&cpu).unwrap(), Method::Sparse);
        assert!(Method::Colmap.resolve(&cpu).is_err());
        let mvs = Tools { openmvs: Some("mvs".into()), ..cpu.clone() };
        assert_eq!(Method::Auto.resolve(&mvs).unwrap(), Method::Openmvs);
        let gpu = Tools { cuda: true, ..mvs };
        assert_eq!(Method::Auto.resolve(&gpu).unwrap(), Method::Colmap);
    }
}
