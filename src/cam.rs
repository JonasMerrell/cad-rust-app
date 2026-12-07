//! CAM: Manufacture tabs with a setup (part, stock, work origin), a tool
//! library and 2.5D milling operations. Toolpaths are made in `cam_paths`
//! and turned into G-code in `cam_post`.

use serde::{Deserialize, Serialize};

use crate::doc::BodyId;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Flat (square) end mill.
    Flat,
    Ball,
    /// Bull nose: flat end mill with a corner radius.
    Bull,
    /// Tapered ball end mill: ball tip, conical sides.
    TaperedBall,
    /// Chamfer mill: conical cutter with a flat tip.
    Chamfer,
    /// V-bit engraver.
    Engrave,
    /// Slot mill (T-slot / keyseat / woodruff cutter): cuts sideways below a thin neck.
    Slot,
    /// Dovetail cutter: an inverted cone (widest at the tip) on a thin neck; cuts dovetails and back
    /// chamfers (the undersides of edges) from the side.
    Dovetail,
    /// Single-profile or multi-tooth thread mill.
    ThreadMill,
    /// Face mill (indexable, large diameter).
    FaceMill,
    Drill,
    SpotDrill,
    CenterDrill,
    Tap,
    Reamer,
    /// Touch probe (3D probe with a ball stylus): measures the work instead of cutting it.
    Probe,
}

impl ToolKind {
    pub const ALL: [ToolKind; 16] = [
        ToolKind::Flat,
        ToolKind::Ball,
        ToolKind::Bull,
        ToolKind::TaperedBall,
        ToolKind::Chamfer,
        ToolKind::Engrave,
        ToolKind::Slot,
        ToolKind::Dovetail,
        ToolKind::ThreadMill,
        ToolKind::FaceMill,
        ToolKind::Drill,
        ToolKind::SpotDrill,
        ToolKind::CenterDrill,
        ToolKind::Tap,
        ToolKind::Reamer,
        ToolKind::Probe,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ToolKind::Flat => "Flat end mill",
            ToolKind::Ball => "Ball end mill",
            ToolKind::Bull => "Bull nose end mill",
            ToolKind::TaperedBall => "Tapered ball mill",
            ToolKind::Chamfer => "Chamfer mill",
            ToolKind::Engrave => "Engraving V-bit",
            ToolKind::Slot => "Slot mill",
            ToolKind::Dovetail => "Dovetail cutter",
            ToolKind::ThreadMill => "Thread mill",
            ToolKind::FaceMill => "Face mill",
            ToolKind::Drill => "Drill",
            ToolKind::SpotDrill => "Spot drill",
            ToolKind::CenterDrill => "Center drill",
            ToolKind::Tap => "Tap",
            ToolKind::Reamer => "Reamer",
            ToolKind::Probe => "Touch probe",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ToolKind::Flat => "flat",
            ToolKind::Ball => "ball",
            ToolKind::Bull => "bull",
            ToolKind::TaperedBall => "tapered_ball",
            ToolKind::Chamfer => "chamfer",
            ToolKind::Engrave => "engrave",
            ToolKind::Slot => "slot",
            ToolKind::Dovetail => "dovetail",
            ToolKind::ThreadMill => "thread_mill",
            ToolKind::FaceMill => "face_mill",
            ToolKind::Drill => "drill",
            ToolKind::SpotDrill => "spot_drill",
            ToolKind::CenterDrill => "center_drill",
            ToolKind::Tap => "tap",
            ToolKind::Reamer => "reamer",
            ToolKind::Probe => "probe",
        }
    }

    pub fn parse(s: &str) -> Option<ToolKind> {
        let s = s.trim().to_lowercase().replace([' ', '-'], "_");
        ToolKind::ALL.into_iter().find(|k| k.key() == s || k.label().to_lowercase().replace(' ', "_") == s).or(match s.as_str() {
            "endmill" | "end_mill" | "flat_endmill" | "square" => Some(ToolKind::Flat),
            "ballmill" | "ball_mill" | "ball_endmill" => Some(ToolKind::Ball),
            "bullnose" | "bull_nose" | "corner_radius" => Some(ToolKind::Bull),
            "tapered" | "taper" | "tapered_ball_mill" => Some(ToolKind::TaperedBall),
            "vbit" | "v_bit" => Some(ToolKind::Engrave),
            "tslot" | "t_slot" | "keyseat" | "woodruff" | "slot_mill" => Some(ToolKind::Slot),
            "dovetail_mill" | "dovetail_cutter" | "back_chamfer" | "undercut" => Some(ToolKind::Dovetail),
            "threadmill" => Some(ToolKind::ThreadMill),
            "facemill" => Some(ToolKind::FaceMill),
            "spot" => Some(ToolKind::SpotDrill),
            "center" => Some(ToolKind::CenterDrill),
            "touch_probe" | "3d_probe" | "probing" | "wcs_probe" | "edge_finder" => Some(ToolKind::Probe),
            _ => None,
        })
    }

    /// Only plunges along its axis.
    pub fn is_hole_tool(self) -> bool {
        matches!(self, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::Tap | ToolKind::Reamer)
    }

    /// Cuts sideways under an overhang with a head wider than its neck (slot, dovetail and thread mills).
    pub fn is_undercut(self) -> bool {
        matches!(self, ToolKind::Slot | ToolKind::Dovetail | ToolKind::ThreadMill)
    }
}

/// Coolant: off, flood (M8) or mist (M7). `Auto` on a tool means "as the setup says"; on a setup it means
/// flood for metal stock and off for wood, plastic and foam.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum Coolant {
    #[default]
    Auto,
    Off,
    Flood,
    Mist,
}

impl Coolant {
    pub const ALL: [Coolant; 4] = [Coolant::Auto, Coolant::Off, Coolant::Flood, Coolant::Mist];

    pub fn label(self) -> &'static str {
        match self {
            Coolant::Auto => "auto",
            Coolant::Off => "off",
            Coolant::Flood => "flood (M8)",
            Coolant::Mist => "mist (M7)",
        }
    }

    pub fn is_on(self) -> bool {
        matches!(self, Coolant::Flood | Coolant::Mist)
    }
}

/// Coolant as a name, or as the true/false of older files (true = flood, false = the setup's).
fn coolant_or_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Coolant, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum C {
        B(bool),
        C(Coolant),
    }
    Ok(match C::deserialize(d)? {
        C::B(true) => Coolant::Flood,
        C::B(false) => Coolant::Auto,
        C::C(c) => c,
    })
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_default_ratio(r: &f64) -> bool {
    *r == 1.75
}

/// A cutting tool. Lengths are mm, feeds mm/min.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tool {
    pub id: u64,
    /// Tool number in the machine (T1, T2, …).
    pub number: u32,
    pub name: String,
    pub kind: ToolKind,
    /// Cutting diameter (for chamfer mills and V-bits the largest diameter;
    /// for thread mills the diameter over the teeth).
    pub diameter: f64,
    /// Corner radius of a bull nose; tip radius of a tapered ball mill.
    pub corner_radius: f64,
    /// Flat tip diameter of a chamfer mill or V-bit.
    pub tip_diameter: f64,
    /// Included angle in degrees: chamfer mill and V-bit (90 = 45° chamfer), drill point (118/135),
    /// spot drill (90/120); for a tapered ball mill the angle per side; for a dovetail cutter the angle
    /// between its flank and its flat bottom face (a "45°" or "60°" dovetail).
    pub angle: f64,
    pub flute_length: f64,
    /// Length out of the holder.
    pub stickout: f64,
    /// Diameter of the tool holder (collet nut or holder body), for collision checks.
    pub holder_diameter: f64,
    /// Holder outline from its bottom face up, as (diameter, height) points; empty = a plain
    /// cylinder of `holder_diameter`. Above the last point it carries on at that diameter (the spindle).
    pub holder: Vec<[f64; 2]>,
    /// Name of the holder preset the outline came from.
    pub holder_name: String,
    pub shank_diameter: f64,
    pub flutes: u32,
    /// Thread pitch of a thread mill or tap.
    pub pitch: f64,
    /// Cutting height of a slot mill (its thickness) or a thread mill's toothed length.
    pub cutting_width: f64,
    /// Neck diameter of a slot mill, dovetail cutter or thread mill.
    pub neck_diameter: f64,
    /// How far the neck reaches up from the tip before the full shank (Fusion's shoulder length); 0 = the
    /// neck runs all the way up to the holder.
    #[serde(skip_serializing_if = "is_zero")]
    pub neck_length: f64,
    /// "carbide", "hss" or "cobalt"
    pub material: String,
    /// Coolant for this tool; `Auto` = the setup's.
    #[serde(deserialize_with = "coolant_or_bool")]
    pub coolant: Coolant,
    /// Taps: held in a self-reversing tapping head, so the spindle keeps turning forward and the program
    /// just feeds in and out (no G84, no spindle reversal). Needed on a high-speed spindle.
    #[serde(skip_serializing_if = "is_false")]
    pub tapping_head: bool,
    /// The tapping head's reverse ratio: it unscrews the tap this many times faster than it went in,
    /// so the program pulls out that much faster.
    #[serde(skip_serializing_if = "is_default_ratio")]
    pub reverse_ratio: f64,
    pub rpm: f64,
    pub feed: f64,
    pub plunge_feed: f64,
    /// Default depth per pass.
    pub stepdown: f64,
    /// Default stepover as a fraction of the diameter.
    pub stepover: f64,
    /// Measured (tap test) first bending mode at the tip: frequency Hz, stiffness N/mm, damping ratio;
    /// 0 = worked out from the tool's geometry and the machine's holder stiffness (see docs/cutting-model.md).
    #[serde(skip_serializing_if = "is_zero")]
    pub mode_hz: f64,
    #[serde(skip_serializing_if = "is_zero")]
    pub mode_k: f64,
    #[serde(skip_serializing_if = "is_zero")]
    pub mode_zeta: f64,
}

impl Default for Tool {
    fn default() -> Self {
        Tool {
            id: 0,
            number: 1,
            name: String::new(),
            kind: ToolKind::Flat,
            diameter: 6.0,
            corner_radius: 0.0,
            tip_diameter: 0.0,
            angle: 0.0,
            flute_length: 20.0,
            stickout: 30.0,
            holder_diameter: 30.0,
            holder: vec![],
            holder_name: String::new(),
            shank_diameter: 6.0,
            flutes: 2,
            pitch: 0.0,
            cutting_width: 0.0,
            neck_diameter: 0.0,
            neck_length: 0.0,
            material: "carbide".into(),
            coolant: Coolant::Auto,
            tapping_head: false,
            reverse_ratio: 1.75,
            mode_hz: 0.0,
            mode_k: 0.0,
            mode_zeta: 0.0,
            rpm: 12000.0,
            feed: 1000.0,
            plunge_feed: 300.0,
            stepdown: 2.0,
            stepover: 0.4,
        }
    }
}

impl Tool {
    pub fn radius(&self) -> f64 {
        self.diameter / 2.0
    }

    /// Short description: "Ø6 flat end mill, 2 flutes".
    pub fn describe(&self) -> String {
        let d = fmt_mm(self.diameter);
        match self.kind {
            ToolKind::Bull => format!("Ø{d} R{} bull nose, {} flutes", fmt_mm(self.corner_radius), self.flutes),
            ToolKind::TaperedBall => format!("R{} tapered ball, {}° per side, Ø{d} shank", fmt_mm(self.corner_radius), fmt_mm(self.angle)),
            ToolKind::Chamfer | ToolKind::Engrave => format!("Ø{d} {}° {}", fmt_mm(self.angle), self.kind.label().to_lowercase()),
            ToolKind::Slot => format!("Ø{d} × {} slot mill", fmt_mm(self.cutting_width)),
            ToolKind::Dovetail => format!("Ø{d} {}° dovetail, Ø{} neck, {} flutes", fmt_mm(self.dovetail_angle()), fmt_mm(2.0 * self.neck_radius()), self.flutes),
            ToolKind::ThreadMill => format!("Ø{d} thread mill, pitch {}", fmt_mm(self.pitch)),
            ToolKind::Tap => format!("M{} × {} tap", fmt_mm(self.diameter), fmt_mm(self.pitch)),
            ToolKind::Probe => format!("touch probe, Ø{d} stylus ball"),
            ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill => format!("Ø{d} {}° {}", fmt_mm(self.angle), self.kind.label().to_lowercase()),
            _ => format!("Ø{d} {}, {} flutes", self.kind.label().to_lowercase(), self.flutes),
        }
    }

    /// Holder outline as (radius, height above the holder's bottom face) points going up.
    pub fn holder_outline(&self) -> Vec<(f64, f64)> {
        if self.holder.len() >= 2 {
            self.holder.iter().map(|p| (p[0].max(0.0) / 2.0, p[1])).collect()
        } else {
            let r = (self.holder_diameter / 2.0).max(self.shank_diameter / 2.0);
            vec![(r, 0.0), (r, 1.0)]
        }
    }

    /// Height of the conical tip of a drill or spot drill.
    pub fn tip_length(&self) -> f64 {
        if matches!(self.kind, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill) && self.angle > 1.0 {
            self.radius() / (self.angle.to_radians() / 2.0).tan()
        } else {
            0.0
        }
    }

    /// Radius of the neck above the head of an undercut tool (slot, dovetail, thread mill).
    pub fn neck_radius(&self) -> f64 {
        let r = self.radius();
        if self.neck_diameter > 0.0 {
            (self.neck_diameter / 2.0).min(r)
        } else if self.kind == ToolKind::Dovetail {
            r * 0.5
        } else {
            r * 0.6
        }
    }

    /// A dovetail's flank angle from its bottom face (45 when not set).
    pub fn dovetail_angle(&self) -> f64 {
        if self.angle > 1.0 && self.angle < 89.0 {
            self.angle
        } else {
            45.0
        }
    }

    /// Height of the cutting head of an undercut tool above its tip: a slot mill's thickness, a thread
    /// mill's toothed length, a dovetail's flank from its full diameter in to the neck.
    pub fn head_height(&self) -> f64 {
        match self.kind {
            ToolKind::Dovetail => ((self.radius() - self.neck_radius()) * self.dovetail_angle().to_radians().tan()).max(0.05),
            _ => self.cutting_width.max(0.5),
        }
    }

    /// Height of an undercut tool's head above its tip at `rho` from the axis (infinite on the neck,
    /// None outside the head).
    pub fn head_top(&self, rho: f64) -> Option<f64> {
        let (r, neck) = (self.radius(), self.neck_radius());
        if rho > r + 1e-9 {
            return None;
        }
        if rho <= neck {
            return Some(f64::INFINITY);
        }
        Some(match self.kind {
            ToolKind::Dovetail => (r - rho) * self.dovetail_angle().to_radians().tan(),
            _ => self.head_height(),
        })
    }

    /// Where an undercut tool's neck ends and its shank starts: (shank radius, height above the tip),
    /// when the shank is wider than the neck and the neck length is known.
    pub fn shank_step(&self) -> Option<(f64, f64)> {
        let (neck, w) = (self.neck_radius(), self.head_height());
        let sr = self.shank_diameter / 2.0;
        (self.kind.is_undercut() && self.neck_length > w + 1e-6 && sr > neck + 1e-6).then_some((sr, self.neck_length))
    }

    /// Profile of the cutter as (radius, height above the tip) points from the tip up, for drawing and simulation.
    pub fn profile(&self) -> Vec<(f64, f64)> {
        let r = self.radius();
        let len = self.flute_length.max(r);
        match self.kind {
            ToolKind::Ball | ToolKind::Probe => {
                let mut v: Vec<(f64, f64)> = (0..=8).map(|i| i as f64 / 8.0 * std::f64::consts::FRAC_PI_2).map(|a| (r * a.sin(), r - r * a.cos())).collect();
                v.push((r, len));
                v
            }
            ToolKind::Bull => {
                let cr = self.corner_radius.clamp(0.0, r);
                let mut v = vec![(0.0, 0.0)];
                v.extend((0..=6).map(|i| i as f64 / 6.0 * std::f64::consts::FRAC_PI_2).map(|a| (r - cr + cr * a.sin(), cr - cr * a.cos())));
                v.push((r, len));
                v
            }
            ToolKind::TaperedBall => {
                let tr = self.corner_radius.max(0.01);
                let half = self.angle.to_radians().clamp(0.0, 1.4);
                let mut v: Vec<(f64, f64)> = (0..=8).map(|i| i as f64 / 8.0 * (std::f64::consts::FRAC_PI_2 - half)).map(|a| (tr * a.sin(), tr - tr * a.cos())).collect();
                let (r0, z0) = *v.last().unwrap();
                let z1 = z0 + ((r - r0).max(0.0) / half.tan().max(1e-6)).min(len);
                v.push((r, z1.max(z0)));
                v.push((r, len.max(z1)));
                v
            }
            ToolKind::Chamfer | ToolKind::Engrave | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::Drill => {
                let tip = if matches!(self.kind, ToolKind::Chamfer) { self.tip_diameter / 2.0 } else { 0.0 };
                let half = (self.angle.max(1.0) / 2.0).to_radians();
                let h = (r - tip).max(0.0) / half.tan();
                vec![(0.0, 0.0), (tip, 0.0), (r, h), (r, len.max(h))]
            }
            ToolKind::Slot | ToolKind::ThreadMill | ToolKind::Dovetail => {
                let neck = self.neck_radius();
                let w = self.head_height();
                let mut v = if self.kind == ToolKind::Dovetail { vec![(0.0, 0.0), (r, 0.0), (neck, w)] } else { vec![(0.0, 0.0), (r, 0.0), (r, w), (neck, w)] };
                match self.shank_step() {
                    Some((sr, z)) => {
                        v.push((neck, z));
                        v.push((sr, z));
                        v.push((sr, z + (len - z).max(2.0)));
                    }
                    None => v.push((neck, len.max(w * 2.0))),
                }
                v
            }
            _ => vec![(0.0, 0.0), (r, 0.0), (r, len)],
        }
    }
}

/// How far above the holder's bottom face its underside is at `rho` from the axis (None = outside it).
/// The outline carries on straight up from its last point.
pub fn holder_underside(outline: &[(f64, f64)], rho: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    let mut keep = |z: f64| best = Some(best.map(|b: f64| b.min(z)).unwrap_or(z));
    for w in outline.windows(2) {
        let ((r0, z0), (r1, z1)) = (w[0], w[1]);
        if r0 >= rho {
            keep(z0);
        } else if r1 >= rho {
            keep(z0 + (z1 - z0) * (rho - r0) / (r1 - r0));
        }
    }
    if let Some(&(r, z)) = outline.last() {
        if r >= rho {
            keep(z);
        }
    }
    best
}

/// Tool holder presets: name and outline as (diameter, height) from the bottom face up.
pub fn holder_presets() -> Vec<(&'static str, Vec<[f64; 2]>)> {
    // collet chuck nuts (DIN 6499) on a holder body, then the spindle nose
    let er = |nut: f64, len: f64, body: f64, spindle: f64| {
        vec![[nut - 4.0, 0.0], [nut, 3.0], [nut, len], [body, len], [body, len + 40.0], [spindle, len + 40.0], [spindle, len + 120.0]]
    };
    vec![
        ("ER11 collet, router spindle Ø52", er(19.0, 11.5, 19.0, 52.0)),
        ("ER11 collet chuck", er(19.0, 11.5, 25.0, 60.0)),
        ("ER16 collet chuck", er(28.0, 17.5, 32.0, 63.0)),
        ("ER20 collet, router spindle Ø80", er(34.0, 19.5, 34.0, 80.0)),
        ("ER20 collet chuck", er(34.0, 19.5, 40.0, 63.0)),
        ("ER25 collet chuck", er(42.0, 20.0, 46.0, 63.0)),
        ("ER32 collet chuck", er(50.0, 22.5, 53.0, 100.0)),
        ("Shrink-fit holder Ø6", vec![[14.0, 0.0], [24.0, 50.0], [44.0, 50.0], [44.0, 90.0], [63.0, 90.0], [63.0, 160.0]]),
        ("Shrink-fit holder Ø12", vec![[22.0, 0.0], [32.0, 50.0], [44.0, 50.0], [44.0, 90.0], [63.0, 90.0], [63.0, 160.0]]),
        ("Side-lock (Weldon) holder", vec![[40.0, 0.0], [40.0, 50.0], [63.0, 50.0], [63.0, 120.0]]),
    ]
}

/// Put a holder preset on a tool by name.
pub fn set_holder(t: &mut Tool, name: &str) -> bool {
    let Some((n, h)) = holder_presets().into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name.trim())) else { return false };
    t.holder_diameter = h[1][0];
    t.holder = h;
    t.holder_name = n.into();
    true
}

pub fn fmt_mm(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

// ---------------------------------------------------------------- feeds and speeds

/// Stock materials with a cutting speed (m/min, carbide) and a chip load factor.
pub const MATERIALS: [(&str, f64, f64); 9] = [
    ("Aluminium", 300.0, 1.0),
    ("Brass", 200.0, 0.9),
    ("Copper", 150.0, 0.7),
    ("Mild steel", 120.0, 0.6),
    ("Stainless steel", 80.0, 0.45),
    ("Plastic", 250.0, 1.3),
    ("Hardwood", 400.0, 1.6),
    ("Softwood / MDF", 500.0, 2.0),
    ("Foam", 600.0, 3.0),
];

fn material(name: &str) -> (f64, f64) {
    MATERIALS.iter().find(|m| m.0.eq_ignore_ascii_case(name)).map(|m| (m.1, m.2)).unwrap_or((300.0, 1.0))
}

/// The cutting speed (m/min) a tool is made for in a stock material: carbide's, or about a third of it for HSS
/// and cobalt.
pub fn cutting_speed(tool: &Tool, stock: &str) -> f64 {
    let vc = material(stock).0;
    if tool.material != "carbide" {
        vc * 0.35
    } else {
        vc
    }
}

/// Suggested spindle speed, feed, plunge feed, stepdown and stepover for a tool in a stock material.
/// `max_rpm` is the spindle's limit, `min_rpm` the slowest it keeps its torque at (0: no limit).
pub fn suggest(tool: &mut Tool, stock: &str, max_rpm: f64, min_rpm: f64) {
    let (vc, k) = material(stock);
    let d = tool.diameter.max(0.1);
    let hss = tool.material != "carbide";
    let vc = if hss { vc * 0.35 } else { vc };
    let rpm = (vc * 1000.0 / (std::f64::consts::PI * d)).min(max_rpm.max(1000.0)).max(1000.0).max(min_rpm.min(max_rpm));
    // chip load per tooth grows roughly with diameter
    let fz = (0.008 * d.powf(0.8)).clamp(0.005, 0.12) * k;
    let flutes = tool.flutes.max(1) as f64;
    tool.rpm = (rpm / 100.0).round() * 100.0;
    if tool.kind == ToolKind::Probe {
        // a probe doesn't spin: its feed is the fast search, its plunge feed the slow second touch
        tool.rpm = 0.0;
        tool.feed = 300.0;
        tool.plunge_feed = 25.0;
        return;
    }
    match tool.kind {
        ToolKind::Tap => {
            tool.rpm = (tool.rpm * 0.08).clamp(100.0, 800.0).round();
            tool.feed = tool.rpm * tool.pitch;
            tool.plunge_feed = tool.feed;
        }
        ToolKind::Drill | ToolKind::Reamer | ToolKind::SpotDrill | ToolKind::CenterDrill => {
            tool.rpm = ((tool.rpm * 0.5 / 100.0).round().max(5.0) * 100.0).max(min_rpm.min(max_rpm));
            let f = tool.rpm * (0.02 * d).clamp(0.02, 0.3) * k.min(1.5);
            tool.feed = f.round();
            tool.plunge_feed = tool.feed;
        }
        ToolKind::ThreadMill => {
            tool.feed = (tool.rpm * fz * 0.5 * flutes).round();
            tool.plunge_feed = (tool.feed * 0.5).round();
        }
        ToolKind::Dovetail => {
            // the head cuts on a thin neck: the chip load of a tool the size of the neck, halved
            let neck = 2.0 * tool.neck_radius();
            let fz = (0.008 * neck.max(0.5).powf(0.8)).clamp(0.003, 0.08) * k * 0.5;
            tool.feed = (tool.rpm * fz * flutes).round();
            tool.plunge_feed = (tool.feed * 0.5).round();
        }
        _ => {
            tool.feed = (tool.rpm * fz * flutes).round();
            tool.plunge_feed = (tool.feed * 0.3).round();
        }
    }
    tool.stepdown = match tool.kind {
        ToolKind::FaceMill => (d * 0.05).clamp(0.5, 2.0),
        ToolKind::Ball | ToolKind::TaperedBall => (d * 0.25).max(0.2),
        _ => (d * 0.5 * k.min(1.5)).clamp(0.2, d * 1.5),
    };
    tool.stepdown = (tool.stepdown * 10.0).round() / 10.0;
    tool.stepover = match tool.kind {
        ToolKind::FaceMill => 0.7,
        ToolKind::Ball | ToolKind::TaperedBall => 0.15,
        _ => 0.4,
    };
}

// ---------------------------------------------------------------- library

/// ISO metric coarse threads: (major diameter, pitch).
pub const METRIC_COARSE: [(f64, f64); 13] =
    [(2.0, 0.4), (2.5, 0.45), (3.0, 0.5), (4.0, 0.7), (5.0, 0.8), (6.0, 1.0), (8.0, 1.25), (10.0, 1.5), (12.0, 1.75), (14.0, 2.0), (16.0, 2.0), (20.0, 2.5), (24.0, 3.0)];

/// The built-in tool library: the most common sizes of each kind.
pub fn presets() -> Vec<Tool> {
    let mut v = vec![];
    let mut add = |kind: ToolKind, d: f64, f: &dyn Fn(&mut Tool)| {
        let mut t =
            Tool { kind, diameter: d, shank_diameter: d.max(3.0).min(12.0), flute_length: (d * 3.0).clamp(3.0, 40.0), stickout: (d * 4.0).clamp(15.0, 60.0), ..Default::default() };
        f(&mut t);
        if t.name.is_empty() {
            t.name = t.describe();
        }
        v.push(t);
    };
    for d in [1.0, 2.0, 3.0, 3.175, 4.0, 6.0, 6.35, 8.0, 10.0, 12.0] {
        add(ToolKind::Flat, d, &|t| t.flutes = if t.diameter < 3.0 { 2 } else { 3 });
    }
    for d in [1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 10.0] {
        add(ToolKind::Ball, d, &|t| {
            t.flutes = 2;
            t.corner_radius = t.diameter / 2.0;
        });
    }
    for (d, r) in [(6.0, 0.5), (8.0, 1.0), (10.0, 1.0), (12.0, 2.0)] {
        add(ToolKind::Bull, d, &|t| {
            t.corner_radius = r;
            t.flutes = 4;
        });
    }
    for (tip_r, per_side, shank) in [(0.25, 1.0, 3.175), (0.5, 1.5, 3.175), (0.5, 3.6, 6.0), (1.0, 5.0, 6.0)] {
        add(ToolKind::TaperedBall, shank, &|t| {
            t.corner_radius = tip_r;
            t.angle = per_side;
            t.flutes = 2;
            t.flute_length = 25.0;
        });
    }
    for (d, a, tip) in [(6.0, 90.0, 0.5), (10.0, 90.0, 1.0), (12.0, 60.0, 1.0), (12.0, 120.0, 1.0)] {
        add(ToolKind::Chamfer, d, &|t| {
            t.angle = a;
            t.tip_diameter = tip;
            t.flutes = 4;
        });
    }
    for (d, a) in [(3.175, 30.0), (6.35, 60.0), (6.35, 90.0)] {
        add(ToolKind::Engrave, d, &|t| {
            t.angle = a;
            t.flutes = 1;
        });
    }
    for (d, w, neck) in [(12.0, 1.0, 6.0), (16.0, 3.0, 8.0), (20.0, 5.0, 10.0), (25.0, 6.0, 12.0)] {
        add(ToolKind::Slot, d, &|t| {
            t.cutting_width = w;
            t.neck_diameter = neck;
            t.flutes = 6;
            t.shank_diameter = neck.max(6.0);
        });
    }
    // dovetails: diameter, angle, neck Ø, neck length
    for (d, a, neck, reach) in [(4.0, 45.0, 2.0, 6.0), (6.0, 45.0, 3.0, 8.0), (6.35, 60.0, 3.0, 10.0), (10.0, 60.0, 4.0, 12.0)] {
        add(ToolKind::Dovetail, d, &|t| {
            t.angle = a;
            t.neck_diameter = neck;
            t.neck_length = reach;
            t.flutes = 4;
            t.shank_diameter = d.max(4.0).min(12.0);
            t.flute_length = t.head_height();
            t.stickout = (reach + 10.0).max(15.0);
        });
    }
    for (major, pitch) in [(3.0_f64, 0.5_f64), (4.0, 0.7), (5.0, 0.8), (6.0, 1.0), (8.0, 1.25), (10.0, 1.5), (12.0, 1.75)] {
        // a thread mill must fit in the tap drill hole
        let d = ((major - pitch) * 0.75 * 10.0).floor() / 10.0;
        add(ToolKind::ThreadMill, d, &|t| {
            t.pitch = pitch;
            t.cutting_width = pitch * 2.0;
            t.neck_diameter = d * 0.7;
            t.flutes = 3;
            t.name = format!("M{} × {} thread mill (Ø{})", fmt_mm(major), fmt_mm(pitch), fmt_mm(d));
        });
    }
    for d in [40.0, 50.0, 63.0] {
        add(ToolKind::FaceMill, d, &|t| {
            t.flutes = 4;
            t.shank_diameter = 22.0;
            t.flute_length = 6.0;
        });
    }
    // jobber drills: the usual sizes and the metric tap drills
    for d in [1.0, 1.5, 2.0, 2.5, 3.0, 3.3, 3.5, 4.0, 4.2, 5.0, 5.5, 6.0, 6.8, 8.0, 8.5, 10.0, 10.2, 12.0] {
        add(ToolKind::Drill, d, &|t| {
            t.angle = 118.0;
            t.flutes = 2;
            t.flute_length = (t.diameter * 8.0).clamp(10.0, 100.0);
            t.stickout = t.flute_length + 10.0;
            t.material = "hss".into();
        });
    }
    for d in [6.0, 10.0] {
        add(ToolKind::SpotDrill, d, &|t| {
            t.angle = 90.0;
            t.flutes = 2;
        });
    }
    add(ToolKind::CenterDrill, 3.15, &|t| {
        t.angle = 60.0;
        t.material = "hss".into();
    });
    for (major, pitch) in METRIC_COARSE.into_iter().filter(|m| m.0 >= 3.0 && m.0 <= 12.0) {
        add(ToolKind::Tap, major, &|t| {
            t.pitch = pitch;
            t.flutes = 3;
            t.material = "hss".into();
            t.flute_length = major * 2.0;
        });
    }
    for d in [3.0, 4.0, 5.0, 6.0, 8.0, 10.0] {
        add(ToolKind::Reamer, d, &|t| {
            t.flutes = 6;
            t.material = "carbide".into();
            t.name = format!("Ø{} H7 reamer", fmt_mm(t.diameter));
        });
    }
    // a touch probe with a Ø2 ruby ball on a 20 mm stylus, the probe body Ø25 above it
    add(ToolKind::Probe, 2.0, &|t| {
        t.flutes = 1;
        t.shank_diameter = 1.5;
        t.flute_length = 20.0;
        t.stickout = 40.0;
        t.holder_diameter = 25.0;
        t.coolant = Coolant::Off;
        t.name = "Touch probe (Ø2 ruby)".into();
    });
    for t in v.iter_mut() {
        suggest(t, "Aluminium", 24000.0, 0.0);
    }
    v
}

pub(crate) fn library_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(std::path::PathBuf::from))?;
    Some(base.join("cad-rust-app").join("tools.json"))
}

/// The user's own tools, kept in ~/.config/cad-rust-app/tools.json.
pub fn load_library() -> Vec<Tool> {
    library_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_library(tools: &[Tool]) {
    if let Some(p) = library_path() {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, serde_json::to_string_pretty(tools).unwrap_or_default());
    }
}

// ---------------------------------------------------------------- operations

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    /// Flatten the top of the stock down to the part's top.
    Face,
    /// Clear all the stock around the part, level by level (roughing).
    Clear,
    /// Clear closed pockets.
    Pocket,
    /// Profile the outline (outside or inside walls).
    Contour,
    /// Chamfer or deburr edges with a chamfer mill, V-bit or spot drill.
    Chamfer,
    /// Drill, spot or ream holes, with optional pecking.
    Drill,
    /// Helical boring of holes larger than the end mill.
    Bore,
    /// Internal threads with a thread mill.
    Thread,
    /// Tapping (rigid or floating).
    Tap,
    /// 3D roughing that grows the cleared area a stepover at a time, so the tool's engagement stays constant.
    Adaptive,
    /// 3D finishing along parallel lines.
    Parallel,
    /// 3D finishing at constant heights (steep walls).
    Waterline,
    /// 3D finishing with a constant stepover measured over the surface.
    Scallop,
    /// Chamfer or break every sharp edge in 3D (or the picked ones).
    Deburr,
    /// 3D clean-up of the corners and fillets a bigger tool couldn't reach.
    Pencil,
    /// Follow sketch curves at a depth below the surface (engraving lines, cutting along a drawing).
    Trace,
    /// Carve the closed shapes of a sketch (text, logos) with a V-bit: deeper where they are wider,
    /// so the walls meet in sharp corners.
    VCarve,
    /// Find the stock or the part with a touch probe and set the work zero from it.
    Probe,
}

impl OpKind {
    pub const ALL: [OpKind; 18] = [
        OpKind::Face,
        OpKind::Clear,
        OpKind::Pocket,
        OpKind::Contour,
        OpKind::Chamfer,
        OpKind::Drill,
        OpKind::Bore,
        OpKind::Thread,
        OpKind::Tap,
        OpKind::Adaptive,
        OpKind::Parallel,
        OpKind::Waterline,
        OpKind::Scallop,
        OpKind::Deburr,
        OpKind::Pencil,
        OpKind::Trace,
        OpKind::VCarve,
        OpKind::Probe,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OpKind::Face => "Face",
            OpKind::Clear => "Clearing",
            OpKind::Pocket => "Pocket",
            OpKind::Contour => "Contour",
            OpKind::Chamfer => "Chamfer",
            OpKind::Drill => "Drill",
            OpKind::Bore => "Bore",
            OpKind::Thread => "Thread",
            OpKind::Tap => "Tap",
            OpKind::Adaptive => "Adaptive",
            OpKind::Parallel => "Parallel",
            OpKind::Waterline => "Waterline",
            OpKind::Scallop => "Scallop",
            OpKind::Deburr => "Deburr",
            OpKind::Pencil => "Pencil",
            OpKind::Trace => "Trace",
            OpKind::VCarve => "V-carve",
            OpKind::Probe => "Probe",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            OpKind::Face => "face",
            OpKind::Clear => "clear",
            OpKind::Pocket => "pocket",
            OpKind::Contour => "contour",
            OpKind::Chamfer => "chamfer",
            OpKind::Drill => "drill",
            OpKind::Bore => "bore",
            OpKind::Thread => "thread",
            OpKind::Tap => "tap",
            OpKind::Adaptive => "adaptive",
            OpKind::Parallel => "parallel",
            OpKind::Waterline => "waterline",
            OpKind::Scallop => "scallop",
            OpKind::Deburr => "deburr",
            OpKind::Pencil => "pencil",
            OpKind::Trace => "trace",
            OpKind::VCarve => "vcarve",
            OpKind::Probe => "probe",
        }
    }

    pub fn parse(s: &str) -> Option<OpKind> {
        let s = s.trim().to_lowercase();
        OpKind::ALL.into_iter().find(|k| k.key() == s || k.label().to_lowercase() == s).or(match s.as_str() {
            "facing" => Some(OpKind::Face),
            "rough" | "roughing" | "clearing" => Some(OpKind::Clear),
            "adaptive_clear" | "trochoidal" | "cycloidal" | "hsm" => Some(OpKind::Adaptive),
            "raster" | "parallel_finish" => Some(OpKind::Parallel),
            "z_level" | "zlevel" | "contour_3d" => Some(OpKind::Waterline),
            "constant_stepover" => Some(OpKind::Scallop),
            "chamfer_3d" | "3d_chamfer" | "edge_break" => Some(OpKind::Deburr),
            "corner" | "corners" | "rest_finish" | "rest_finishing" | "cleanup" | "corner_cleanup" => Some(OpKind::Pencil),
            "profile" | "outline" => Some(OpKind::Contour),
            "spot" | "ream" | "peck" => Some(OpKind::Drill),
            "helix" | "helical" | "circular" => Some(OpKind::Bore),
            "thread_mill" | "threadmill" => Some(OpKind::Thread),
            "tapping" => Some(OpKind::Tap),
            "engrave" | "engraving" | "follow" | "sketch" | "2d_contour" => Some(OpKind::Trace),
            "v_carve" | "v-carve" | "vcarving" | "v_carving" | "carve" => Some(OpKind::VCarve),
            "probing" | "wcs" | "wcs_probe" | "work_zero" | "touch_off" | "probe_wcs" => Some(OpKind::Probe),
            _ => None,
        })
    }

    pub fn description(self) -> &'static str {
        match self {
            OpKind::Face => "Flattens the top of the stock down to the top of the part.",
            OpKind::Clear => "Removes all the stock around the part, level by level, leaving the stock to leave for finishing.",
            OpKind::Pocket => "Clears closed pockets down to their floors, spiralling out from the middle.",
            OpKind::Contour => "Follows the part's outline (outside walls, inside walls or both), with optional holding tabs.",
            OpKind::Chamfer => "Runs a chamfer mill or V-bit along the top edges to break or chamfer them.",
            OpKind::Drill => "Drills the holes it finds (or the points given), with pecking for deep holes.",
            OpKind::Bore => "Helically interpolates holes bigger than the end mill.",
            OpKind::Thread => "Mills internal threads in holes with a thread mill.",
            OpKind::Tap => "Taps holes; rigid tapping on LinuxCNC/Fanuc, floating on GRBL.",
            OpKind::Adaptive => "3D roughing level by level: the passes follow the cleared area outwards a small stepover at a time, also along walls and into corners, so the tool can cut deep and fast.",
            OpKind::Parallel => "3D finishing along parallel lines at an angle, optionally only on shallow or steep areas.",
            OpKind::Waterline => "3D finishing at constant heights; best on steep walls.",
            OpKind::Scallop => "3D finishing with a constant stepover measured over the surface, working in from the outline.",
            OpKind::Deburr => "Chamfers or breaks every sharp convex edge in 3D with a chamfer mill or V-bit (or only the picked edges).",
            OpKind::Pencil => "3D clean-up with a small tool along the inside corners and fillets that a bigger (reference) tool left material in.",
            OpKind::Trace => "Follows the curves of sketches at a depth below the surface: engraved lines, or cutting along a drawing (on the line, or beside closed shapes).",
            OpKind::VCarve => "Carves the closed shapes of sketches (text, logos) with a V-bit, deeper where they are wider so the walls meet in sharp corners.",
            OpKind::Probe => "Touches the stock or the part with a touch probe and sets the work zero from it: the top (Z), an edge, a corner, or the centre of a bore or boss.",
        }
    }

    /// Whether it can machine only what earlier operations left (rest machining).
    pub fn uses_stock(self) -> bool {
        matches!(self, OpKind::Clear | OpKind::Pocket | OpKind::Adaptive | OpKind::Parallel | OpKind::Waterline | OpKind::Scallop | OpKind::Pencil)
    }

    /// Whether a tool kind suits the operation.
    pub fn accepts(self, k: ToolKind) -> bool {
        match self {
            OpKind::Face => matches!(k, ToolKind::Flat | ToolKind::Bull | ToolKind::FaceMill),
            OpKind::Clear | OpKind::Pocket => matches!(k, ToolKind::Flat | ToolKind::Bull | ToolKind::Ball | ToolKind::FaceMill),
            OpKind::Contour => matches!(k, ToolKind::Flat | ToolKind::Bull | ToolKind::Ball | ToolKind::TaperedBall | ToolKind::Slot | ToolKind::Dovetail),
            OpKind::Chamfer => matches!(k, ToolKind::Chamfer | ToolKind::Engrave | ToolKind::SpotDrill | ToolKind::CenterDrill),
            OpKind::Drill => matches!(k, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::Reamer | ToolKind::Flat),
            OpKind::Bore => matches!(k, ToolKind::Flat | ToolKind::Bull | ToolKind::Ball),
            OpKind::Thread => k == ToolKind::ThreadMill,
            OpKind::Tap => k == ToolKind::Tap,
            OpKind::Adaptive => matches!(k, ToolKind::Flat | ToolKind::Bull | ToolKind::Ball),
            OpKind::Parallel | OpKind::Waterline | OpKind::Scallop | OpKind::Pencil => matches!(k, ToolKind::Flat | ToolKind::Bull | ToolKind::Ball | ToolKind::TaperedBall),
            OpKind::Deburr => matches!(k, ToolKind::Chamfer | ToolKind::Engrave | ToolKind::SpotDrill | ToolKind::CenterDrill),
            OpKind::Trace => matches!(k, ToolKind::Flat | ToolKind::Ball | ToolKind::Bull | ToolKind::TaperedBall | ToolKind::Chamfer | ToolKind::Engrave),
            OpKind::VCarve => matches!(k, ToolKind::Engrave | ToolKind::Chamfer),
            OpKind::Probe => k == ToolKind::Probe,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Outside,
    Inside,
    Both,
}

/// One machining operation. Heights are in work coordinates (relative to the setup's origin).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Operation {
    pub id: u64,
    pub name: String,
    pub kind: OpKind,
    pub tool: u64,
    pub suppressed: bool,
    /// Top of the cut; None = top of the stock.
    pub top: Option<f64>,
    /// Bottom of the cut; None = found from the part (its top for facing, its bottom for contours,
    /// pocket floors, hole bottoms).
    pub bottom: Option<f64>,
    /// Depth per pass; None = the tool's.
    pub stepdown: Option<f64>,
    /// Stepover as a fraction of the tool diameter; None = the tool's.
    pub stepover: Option<f64>,
    /// Material left on walls.
    pub leave: f64,
    /// Material left on floors.
    pub leave_floor: f64,
    /// Climb milling (with a clockwise spindle); false for conventional.
    pub climb: bool,
    pub side: Side,
    /// Ramp angle into material, degrees.
    pub ramp_angle: f64,
    /// Holding tabs on contours: count, width and height (mm).
    pub tabs: u32,
    pub tab_width: f64,
    pub tab_height: f64,
    /// Only the pocket (or holes) around this XY point in work coordinates.
    pub at: Option<[f64; 2]>,
    /// Explicit hole positions in work coordinates; empty = the holes found in the part.
    pub points: Vec<[f64; 2]>,
    /// Hole diameter range to use; None = suited to the tool.
    pub hole_min: Option<f64>,
    pub hole_max: Option<f64>,
    /// Peck depth for drilling (0 = none).
    pub peck: f64,
    /// Dwell at the bottom of holes, seconds.
    pub dwell: f64,
    /// Extra depth through the bottom of through holes and cut-outs.
    pub breakthrough: f64,
    /// Chamfer width.
    pub chamfer: f64,
    /// Chamfer: how far the chamfer mill's tip goes below the chamfer, so it cuts with the cone above its
    /// weak, slow point for a better finish (the path moves out to keep the same chamfer); 0 = the standard 0.3 mm.
    #[serde(skip_serializing_if = "is_zero")]
    pub tip_offset: f64,
    /// Thread major diameter and pitch; None = from the hole and tool.
    pub thread_diameter: Option<f64>,
    pub pitch: Option<f64>,
    pub left_hand: bool,
    /// Radial depth of a slot mill cut into the wall.
    pub slot_depth: f64,
    /// Coolant on (overrides the tool's setting when true).
    pub coolant: bool,
    /// Adaptive: radius of the helix into material the tool can't reach from the side, mm (0 = 40% of the
    /// tool diameter). It was the cycloidal loops' radius, hence the name.
    pub trochoid: f64,
    /// Parallel: direction of the passes, degrees from X.
    pub angle: f64,
    /// 3D finishing: only where the surface slopes between these angles (degrees from horizontal).
    pub slope_min: f64,
    pub slope_max: f64,
    /// Deburr: points (work coordinates) on the edges to chamfer; empty (with `edge_picks`) = every sharp edge.
    pub edges: Vec<[f64; 3]>,
    /// Deburr: points picked on the edges in the view, in the part's own coordinates, so they stay on
    /// the part when the stock, the work zero or the setup's orientation changes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub edge_picks: Vec<[f64; 3]>,
    /// Deburr: edges sharper than this angle between faces, degrees.
    pub edge_angle: f64,
    /// Rest machining: only cut where the earlier operations (and setups) left material.
    pub rest: bool,
    /// Pencil: diameter of the bigger tool whose leftovers to clean up (0 = the largest tool used before it).
    pub ref_diameter: f64,
    /// Trace and V-carve: the sketches (feature ids in the Part Studio) whose curves to follow.
    pub sketches: Vec<u64>,
    /// 3D finishing (parallel, waterline, scallop, pencil): sketches whose closed shapes the tool centre stays
    /// inside, seen from above (none: the whole part). Keeps a finish on one feature off every other face whose
    /// slope is in range (a chamfer, the edges of holes and pockets).
    pub boundary: Vec<u64>,
    /// Trace: depth below the surface; V-carve: deepest cut (0 = as deep as the V-bit goes).
    pub depth: f64,
    /// Contour: radius of the arcs that lead onto and off the wall (0 = ramp straight along it). New contours
    /// get half the tool's diameter; where that doesn't fit, smaller arcs are tried before ramping.
    pub lead: f64,
    /// Contour with leads: how far the pass runs on past where it started before it leads off, mm, so its end
    /// blends over its start instead of leaving a step (the seam's witness mark).
    pub overlap: f64,
    /// Contour with leads, cutting to size (leave 0): a light last lap. The lap before it stays this much
    /// outside the wall (mm), so the last one takes almost nothing and the tool hardly bends: 0 = no lap.
    pub finish_lap: f64,
    /// Contour: go round the last lap a second time at the same size (a spring pass).
    #[serde(skip_serializing_if = "is_false")]
    pub spring_pass: bool,
    /// Contour with leads: where passes start and end (work X/Y): on the side nearest this point. None: in the
    /// middle of the loop's longest straight side, away from corners and arcs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seam: Option<[f64; 2]>,
    /// The spindle speed this operation runs at instead of its tool's (None: the tool's). For test cuts and
    /// calibration passes that change one thing at a time with one tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rpm: Option<f64>,
    /// The cutting feed (mm/min) instead of the tool's (None: the tool's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed: Option<f64>,
    /// The plunge feed (mm/min) instead of the tool's (None: the tool's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plunge_feed: Option<f64>,
    /// Contour: the most any pass may take radially, as a fraction of the tool diameter (None = 25 %). Where the
    /// stock reaches further out than that, extra passes outside the wall take it down first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_engagement: Option<f64>,
    /// Adaptive: raise the feed for radial chip thinning (the passes take a thin cut, so the chips are thinner
    /// than the feed per tooth); capped at ×1.5, see `chip_thinning`.
    #[serde(skip_serializing_if = "is_false")]
    pub chip_thinning: bool,
    /// Adaptive roughing from the spindle's power budget: the stepover is chosen (within what the tool takes)
    /// so the steady cut uses this much power at the shaft, W (the cutting model's power; 0 = 60 % of what the
    /// spindle has at the op's speed), at the feed; and the feed comes down on any move whose cut would take
    /// more than `power_cap` (default the spindle's caution at that speed, never over its never-exceed):
    /// corners and entries, rather than a narrower stepover everywhere. See `cam_paths::power_budget`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_target: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_cap: Option<f64>,
    /// Feed scheduling for this roughing operation (None: the setup's `feed_schedule`): every cutting move's
    /// feed set from the simulated cut so the spindle runs at the target (`power_target`, else the setup's
    /// `feed_target`), faster where the tool is lightly engaged and slower ahead of walls and corners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_schedule: Option<bool>,
    /// The most the schedule may raise a move's feed, × the programmed feed (default 2; never past the
    /// machine's top feed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_max_scale: Option<f64>,
    /// Probe: what to touch and which work zero axes to set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probing: Option<ProbeOp>,
    /// A stop for the operator before this operation, with this message (e.g. "Blow the chips out of the two
    /// carrier bores"): the tool goes up, spindle and coolant go off, the message shows, M0; the operation then
    /// starts the spindle and coolant again as after a tool change (and the rcnc post's dwell in air). Empty: none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pause: String,
}

/// What a probing operation finds.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProbeCycle {
    /// The top surface: sets Z.
    #[default]
    Z,
    /// One side: sets X (left, right) or Y (front, back).
    Edge,
    /// An outside corner: sets X and Y (and Z with `with_z`).
    Corner,
    /// The middle of a round hole, touching its wall four times: sets X and Y.
    Bore,
    /// The middle of a block (the stock, or the part's outline) or of a round boss, touching it from
    /// outside on all four sides: sets X and Y.
    Boss,
}

impl ProbeCycle {
    pub const ALL: [ProbeCycle; 5] = [ProbeCycle::Z, ProbeCycle::Edge, ProbeCycle::Corner, ProbeCycle::Bore, ProbeCycle::Boss];

    pub fn label(self) -> &'static str {
        match self {
            ProbeCycle::Z => "Z surface",
            ProbeCycle::Edge => "Edge",
            ProbeCycle::Corner => "Outside corner",
            ProbeCycle::Bore => "Bore centre",
            ProbeCycle::Boss => "Block or boss centre",
        }
    }
}

/// The settings of a probing operation. Points and heights are work coordinates; the work zero it sets is
/// the setup's own (where the feature is in the setup), in G54.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProbeOp {
    pub cycle: ProbeCycle,
    /// Edge: "left", "right", "front" or "back"; corner: "front_left", "front_right", "back_left" or "back_right".
    pub side: String,
    /// Find the edge, corner or top on the part instead of the stock (e.g. after flipping a machined part).
    pub on_part: bool,
    /// Bore or boss diameter, with `Operation::at` its middle; 0 = found: the part's round hole (or boss) nearest
    /// `at` (or the biggest), the block's sides for a block.
    pub size: f64,
    /// How far below the top to touch walls and edges, mm.
    pub depth: f64,
    /// Gap between the stylus ball and the surface where each touch starts, mm.
    pub clearance: f64,
    /// How far past the expected surface the probe may go before giving up, mm.
    pub overtravel: f64,
    /// Corner: how far in from the corner the two sides are touched, mm.
    pub inset: f64,
    /// Corner: touch the top too and set Z.
    pub with_z: bool,
    /// rcnc, the stock's top or middle: how far the size rcnc's Find stock measures may differ from the
    /// stock's before it stops, mm.
    pub tolerance: f64,
    /// rcnc, two bores: how far the part may be turned before rcnc stops, degrees.
    pub max_turn: f64,
    /// rcnc Find stock: take X from the fixed vise jaw on this side of the stock (-1 = −X, 1 = +X, 0 = from
    /// the stock's two X faces), touched beside the stock at work Z `jaw_z` (between the parallels and the
    /// jaw's top).
    #[serde(skip_serializing_if = "is_zero")]
    pub jaw_x: f64,
    /// The stock's middle (block or boss centre on the stock): take X from the stock's face on this side
    /// alone (-1 = −X, 1 = +X, 0 = from both X faces) and the stock's X size; the other X face is not touched.
    /// For stock with one end out of the probe's reach (a plate at the edge of the table). rcnc: `XFACE=`.
    #[serde(skip_serializing_if = "is_zero")]
    pub x_face: f64,
    #[serde(skip_serializing_if = "is_zero")]
    pub jaw_z: f64,
    /// rcnc Find stock with `jaw_x`: work X of the face that lies against the fixed jaw, when it isn't the
    /// stock's (a wall an earlier setup machined, gripped below a wider raw band).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jaw_at: Option<f64>,
    /// rcnc Find stock: the X and Y size to check instead of the stock box's (e.g. ends an earlier setup
    /// machined to length).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub find_size: Option<[f64; 2]>,
}

impl Default for ProbeOp {
    fn default() -> Self {
        ProbeOp { cycle: ProbeCycle::Z, side: "left".into(), on_part: false, size: 0.0, depth: 4.0, clearance: 5.0, overtravel: 5.0, inset: 8.0, with_z: false, tolerance: 1.0, max_turn: 0.2, jaw_x: 0.0, x_face: 0.0, jaw_z: 0.0, jaw_at: None, find_size: None }
    }
}

impl Default for Operation {
    fn default() -> Self {
        Operation {
            id: 0,
            name: String::new(),
            kind: OpKind::Contour,
            tool: 0,
            suppressed: false,
            top: None,
            bottom: None,
            stepdown: None,
            stepover: None,
            leave: 0.0,
            leave_floor: 0.0,
            climb: true,
            side: Side::Outside,
            ramp_angle: 3.0,
            tabs: 0,
            tab_width: 6.0,
            tab_height: 2.0,
            at: None,
            points: vec![],
            hole_min: None,
            hole_max: None,
            peck: 0.0,
            dwell: 0.0,
            breakthrough: 0.5,
            chamfer: 0.5,
            tip_offset: 0.0,
            thread_diameter: None,
            pitch: None,
            left_hand: false,
            slot_depth: 0.0,
            coolant: false,
            trochoid: 0.0,
            angle: 0.0,
            slope_min: 0.0,
            slope_max: 90.0,
            edges: vec![],
            edge_picks: vec![],
            edge_angle: 30.0,
            rest: false,
            ref_diameter: 0.0,
            sketches: vec![],
            boundary: vec![],
            depth: 0.0,
            lead: 0.0,
            overlap: 1.5,
            finish_lap: 0.03,
            spring_pass: false,
            seam: None,
            max_engagement: None,
            rpm: None,
            feed: None,
            plunge_feed: None,
            chip_thinning: false,
            power_target: None,
            power_cap: None,
            feed_schedule: None,
            feed_max_scale: None,
            probing: None,
            pause: String::new(),
        }
    }
}

/// Round to 0.1 mm.
fn fmt_round(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

// ---------------------------------------------------------------- setup

/// Where the work coordinate origin (G54 zero) is.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Top of the stock, front-left corner.
    #[default]
    StockTopCorner,
    StockTopCenter,
    StockBottomCorner,
    /// Top of the part, front-left corner of its bounding box.
    PartTopCorner,
    /// The part's own origin.
    Model,
    /// The middle of the stock, at its bottom: what sits on the vise's parallels.
    StockBottomCenter,
    /// The middle of the stock, at the part's bottom: what sits on the parallels in a setup that follows a
    /// facing of the other side.
    PartBottomCenter,
}

impl Origin {
    pub const ALL: [Origin; 7] = [
        Origin::StockTopCorner,
        Origin::StockTopCenter,
        Origin::StockBottomCorner,
        Origin::StockBottomCenter,
        Origin::PartBottomCenter,
        Origin::PartTopCorner,
        Origin::Model,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Origin::StockTopCorner => "Stock top, front-left corner",
            Origin::StockTopCenter => "Stock top, centre",
            Origin::StockBottomCorner => "Stock bottom, front-left corner",
            Origin::PartTopCorner => "Part top, front-left corner",
            Origin::Model => "Part origin",
            Origin::StockBottomCenter => "Stock bottom, centre (on the vise)",
            Origin::PartBottomCenter => "Part bottom, stock centre (on the vise)",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Origin::StockTopCorner => "stock_top_corner",
            Origin::StockTopCenter => "stock_top_center",
            Origin::StockBottomCorner => "stock_bottom_corner",
            Origin::PartTopCorner => "part_top_corner",
            Origin::Model => "model",
            Origin::StockBottomCenter => "stock_bottom_center",
            Origin::PartBottomCenter => "part_bottom_center",
        }
    }
    pub fn parse(s: &str) -> Option<Origin> {
        Origin::ALL.into_iter().find(|o| o.key() == s.trim())
    }
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero3(t: &[f64; 3]) -> bool {
    t.iter().all(|v| *v == 0.0)
}

fn is_zero2(t: &[f64; 2]) -> bool {
    t[0] == 0.0 && t[1] == 0.0
}

/// The `tilt` (about X, then Y, degrees) that turns part direction `axis` up onto the spindle from the "top" orientation.
pub fn tilt_for_axis(axis: [f64; 3]) -> [f64; 2] {
    let (x, y, z) = (axis[0], axis[1], axis[2]);
    let a = y.atan2(z);
    let z1 = (y * y + z * z).sqrt();
    let b = (-x).atan2(z1);
    [a.to_degrees(), b.to_degrees()]
}

/// Which way the part faces the spindle: the part direction that points up (+Z) on the machine.
pub const ORIENTS: [&str; 6] = ["top", "bottom", "front", "back", "left", "right"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Stock {
    /// Extra stock around the part's bounding box: sides (X and Y), top and bottom.
    pub side: f64,
    pub top: f64,
    pub bottom: f64,
    /// Fixed stock size (X, Y, Z) centred on the part in X/Y and sitting `bottom` below it; overrides the margins.
    pub size: Option<[f64; 3]>,
    /// Stock material, for feeds and speeds.
    pub material: String,
    /// For a setup that carries on from another: that setup's stock box in part coordinates
    /// (kept up to date from it; overrides the margins and size).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried: Option<[[f64; 3]; 2]>,
}

impl Default for Stock {
    fn default() -> Self {
        Stock { side: 2.0, top: 1.0, bottom: 0.0, size: None, material: "Aluminium".into(), carried: None }
    }
}

/// A milling machine: work envelope and limits.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Machine {
    pub name: String,
    /// Travel along X, Y and Z, mm.
    pub travel: [f64; 3],
    /// Highest feed, mm/min.
    pub max_feed: f64,
    /// Feed for G1 moves that cut nothing (links through cleared ground, moves in air), mm/min; 0 = `max_feed`.
    /// Cutting moves stay at or under `max_feed`. (G0 rapids run at the controller's own speed; `Cam::rapid_rate`
    /// and `rapid_z` are only for the time estimates.)
    #[serde(default, skip_serializing_if = "is_zero")]
    pub link_feed: f64,
    /// Rapid rate along Z when it differs from X/Y (0 = the same).
    pub rapid_z: f64,
    /// Automatic tool changer; without one the program pauses (M0) for each tool change.
    pub tool_changer: bool,
    /// Seconds to wait after starting the spindle before cutting (a VFD spindle needs a few to come up to speed).
    pub spin_up: f64,
    /// The machine's own geometry for the simulation (a machine in ~/.config/cad-rust-app/machines, or a
    /// path to a machine file); empty = none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// The spindle's rated (electrical input) power, W, at `spindle_rated_rpm`; 0 = not known (the load
    /// check then assumes 1.5 kW at 24000 rpm, a common VFD spindle, and says so).
    pub spindle_power: f64,
    /// Share of the input power that reaches the shaft.
    pub spindle_efficiency: f64,
    pub spindle_rated_rpm: f64,
    /// The most sideways force the machine takes at the tool, N; 0 = not known (700 assumed).
    pub max_cut_force: f64,
    /// How chips are cleared: "flood-low" (low-pressure flood, the default), "flood", "air", "none".
    pub chip_clearing: String,
    /// Holder and spindle stiffness at the tool, N/mm (in series with the tool's own bending; a guess until
    /// a tap test), and the damping ratio of the tool's mode.
    pub holder_stiffness: f64,
    pub tool_damping: f64,
    /// Scales the chatter margin to observations (0: `cam_cutting::CHATTER_SCALE`); set from a cut log.
    pub chatter_scale: f64,
    /// The spindle's speed droop at its rated load (a VFD spindle without speed feedback slows with
    /// torque), share; a microphone's measured droop gives the load from it.
    pub spindle_rated_slip: f64,
    /// Share of the spindle's power (power x efficiency, best set to what it measurably stalls at) that a
    /// cut must never exceed, and the share past which it's a caution. 1.0 / 0.85 unless set.
    #[serde(default)]
    pub spindle_never_exceed: f64,
    #[serde(default)]
    pub spindle_caution: f64,
    /// Under the rated speed the spindle's pull-out torque falls to `spindle_low_torque` of the rated torque at
    /// `spindle_low_rpm`, in a straight line (0: constant torque). The DMC2: 0.51 at 12000.
    #[serde(default)]
    pub spindle_low_rpm: f64,
    #[serde(default)]
    pub spindle_low_torque: f64,
    /// Over `spindle_rated_rpm` the power falls as (rated / rpm) to this power (0: constant power). A VFD that can't
    /// give the motor more voltage there: 1 in theory; the DMC2 (H100 at F004 = 150: rated 9000, 1118 W): 0.76.
    #[serde(default)]
    pub spindle_above_rated: f64,
    /// The most a chamfer cut may take in one pass, mm (chamfer mills, V-bits and spot drills in chamfer and
    /// deburr ops): the chamfer's width as the op gives it, the cone's depth into the material times the tan of
    /// its half angle. More is a problem in the simulation. 0 = no check. The DMC2: 0.75.
    pub max_chamfer_cut: f64,
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            name: String::new(),
            travel: [0.0; 3],
            max_feed: 0.0,
            link_feed: 0.0,
            rapid_z: 0.0,
            tool_changer: false,
            spin_up: 5.0,
            model: String::new(),
            spindle_power: 0.0,
            spindle_efficiency: 0.78,
            spindle_rated_rpm: 0.0,
            max_cut_force: 0.0,
            chip_clearing: "flood-low".into(),
            holder_stiffness: 20_000.0,
            tool_damping: 0.03,
            chatter_scale: 0.0,
            spindle_rated_slip: 0.04,
            spindle_never_exceed: 0.0,
            spindle_caution: 0.0,
            spindle_low_rpm: 0.0,
            spindle_low_torque: 0.0,
            spindle_above_rated: 0.0,
            max_chamfer_cut: 0.75,
        }
    }
}

impl Machine {
    /// What the load check holds cuts to, and whether any of it is assumed rather than set.
    pub fn cut_limits(&self) -> (crate::cam_cutting::Limits, bool) {
        let assumed = !(self.spindle_power > 0.0) || !(self.max_cut_force > 0.0);
        let power = if self.spindle_power > 0.0 { self.spindle_power } else { 1500.0 };
        let eff = if self.spindle_efficiency > 0.0 { self.spindle_efficiency.min(1.0) } else { 0.78 };
        let rated = if self.spindle_rated_rpm > 0.0 { self.spindle_rated_rpm } else { 24000.0 };
        // (the DMC2 took 576 N on a 1 mm × 12.5 mm finishing pass without complaint: the spindle runs out first)
        let force = if self.max_cut_force > 0.0 { self.max_cut_force } else { 700.0 };
        let never_exceed = if self.spindle_never_exceed > 0.0 { self.spindle_never_exceed.min(1.0) } else { 1.0 };
        let caution = if self.spindle_caution > 0.0 { self.spindle_caution.min(never_exceed) } else { 0.85 * never_exceed };
        (
            crate::cam_cutting::Limits { power: power * eff, rated_rpm: rated, low_rpm: self.spindle_low_rpm, low_torque: self.spindle_low_torque, above: self.spindle_above_rated, never_exceed, caution, force, deflection: 0.06 },
            assumed,
        )
    }
}

/// Something holding the work that the tool must keep clear of (a clamp, a vise jaw, a screw head),
/// as a box in work coordinates (relative to the work zero).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Fixture {
    pub name: String,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Default for Fixture {
    fn default() -> Self {
        Fixture { name: "Clamp".into(), min: [0.0, 0.0, 0.0], max: [20.0, 40.0, 12.0] }
    }
}

/// Fixture presets: name and size (X, Y, Z).
pub const FIXTURES: [(&str, [f64; 3]); 5] = [
    ("Toe clamp", [20.0, 40.0, 12.0]),
    ("Strap clamp", [25.0, 60.0, 20.0]),
    ("Screw head", [10.0, 10.0, 6.0]),
    ("Vise jaw", [150.0, 20.0, 40.0]),
    ("Bolt and washer", [24.0, 24.0, 15.0]),
];

/// How the G-code measures each tool after it is loaded.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Probe {
    /// "off", "plate" (a touch plate on the work sets the work Z zero) or "setter" (a fixed tool setter
    /// measures each tool's length against the first one; needs LinuxCNC, Mach3 or Fanuc).
    pub mode: String,
    /// Where the touch plate lies (work X, Y) and the work Z of the surface under it.
    pub plate_at: [f64; 3],
    pub plate_thickness: f64,
    /// Tool setter position in machine coordinates (G53): X, Y and the Z to start probing from.
    pub setter: [f64; 3],
    /// How far to probe down (for the touch plate from the top of the Z travel; for the setter from
    /// its start Z), and the fast and slow probing feeds (mm/min).
    pub travel: f64,
    pub fast: f64,
    pub slow: f64,
    /// rcnc: the Z reference every tool is zeroed on (e.g. "Vise": the vise's built-in parallels, where the
    /// part sits); the work zero's Z must be that surface. Empty: Z from probing the stock's top.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub z_reference: String,
}

impl Default for Probe {
    fn default() -> Self {
        Probe {
            mode: "off".into(),
            plate_at: [0.0, 0.0, 0.0],
            plate_thickness: 15.0,
            setter: [0.0, 0.0, -10.0],
            travel: 100.0,
            fast: 300.0,
            slow: 25.0,
            z_reference: String::new(),
        }
    }
}

/// G-code the user adds: at the start (after the units and work offset), in place of the standard
/// tool change, and at the end (before M30). Placeholders: {tool} {name} {desc} {diameter} {rpm} {program} {setup}.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PostText {
    pub header: String,
    pub tool_change: String,
    pub footer: String,
}

/// Requests the `rcnc` post writes for Jonas's rcnc mill controller (other posts leave them out).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rcnc {
    /// `(RCNC REQUIRE_GUARD …)`: rcnc refuses Cycle Start unless its bog guard (feed hold when the heard
    /// spindle speed sags) is armed. For cuts beyond the ones already proven on the machine.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub require_guard: bool,
    /// `(RCNC RECORD_AUDIO …)`: rcnc records the run's sound beside the program (calibration passes).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub record_audio: bool,
    /// Seconds in air after each spindle start or speed change, before the tool goes near the work (`G4 P`):
    /// rcnc's bog guard learns that speed's no-load speed there. None: 3; 0: none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_dwell: Option<f64>,
    /// A `(STOCK …)` line under the title, e.g. "26.6 x 101 x 12.34 6061 as measured 2026-11-20", so an old
    /// program can't pass for one made for other stock.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stock_note: String,
    /// Find stock from the vise location rcnc saved (`FIND_STOCK VISE=`): "left" (the station left of the
    /// fixed centre block, its jaw on the stock's +X side: VISE=1) or "right" (jaw on the -X side: VISE=-1).
    /// X then comes from the saved jaw, with no touch and no jog to the stock. Empty: not used.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub vise: String,
    /// With `vise`: the work X of the fixed jaw's face (`JAWAT=`), where the face the jaw grips isn't the
    /// stock's side (op 2 gripping op 1's finished walls under a wider raw band). None: from the fixtures (the
    /// nearest box on the jaw's side), written only when it differs from the stock's side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jaw_at: Option<f64>,
}

impl Rcnc {
    pub fn speed_dwell(&self) -> f64 {
        self.speed_dwell.unwrap_or(3.0).max(0.0)
    }

    /// The `VISE=` side: 1 for the left station, -1 for the right, None when not used.
    pub fn vise_side(&self) -> Option<i8> {
        match self.vise.trim().to_ascii_lowercase().as_str() {
            "left" => Some(1),
            "right" => Some(-1),
            _ => None,
        }
    }

    fn is_default(&self) -> bool {
        *self == Rcnc::default()
    }
}

/// A fixture preset placed against the stock (`lo`, `hi` in setup coordinates): vise jaws along the
/// front and back faces, clamps and screws over the edges in turn (left, right, front, back), each
/// overlapping the stock by a quarter of its size. Returned in work coordinates.
pub fn place_fixture(name: &str, size: [f64; 3], (lo, hi): (glam::DVec3, glam::DVec3), origin: glam::DVec3, n: usize) -> Fixture {
    use glam::DVec3;
    let s = DVec3::from(size);
    let mid = (lo + hi) / 2.0;
    let (a, b) = if name.contains("jaw") {
        let y = if n % 2 == 0 { lo.y - s.y } else { hi.y };
        (DVec3::new(mid.x - s.x / 2.0, y, lo.z), DVec3::new(mid.x + s.x / 2.0, y + s.y, lo.z + s.z))
    } else {
        // lies on top of the stock, over an edge
        let (w, d) = if n % 4 < 2 { (s.x, s.y) } else { (s.y, s.x) };
        let (x, y) = match n % 4 {
            0 => (lo.x - w * 0.75, mid.y - d / 2.0),
            1 => (hi.x - w * 0.25, mid.y - d / 2.0),
            2 => (mid.x - w / 2.0, lo.y - d * 0.75),
            _ => (mid.x - w / 2.0, hi.y - d * 0.25),
        };
        (DVec3::new(x, y, hi.z), DVec3::new(x + w, y + d, hi.z + s.z))
    };
    let r = |v: DVec3| [(v.x * 100.0).round() / 100.0, (v.y * 100.0).round() / 100.0, (v.z * 100.0).round() / 100.0];
    Fixture { name: name.into(), min: r(a - origin), max: r(b - origin) }
}

/// Soft jaws: vise jaw blanks with a pocket machined to the shape of what the setup holds (see cam_jaws).
/// The vise closes along Y: one jaw in front of the part, one behind.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SoftJaws {
    /// Jaw blank size: along the vise (X), front to back (Y) and height (Z).
    pub width: f64,
    pub thickness: f64,
    pub height: f64,
    /// How deep the part sits in the jaws.
    pub grip: f64,
    /// Opening between the jaw faces while the pocket is cut (the spacer between them).
    pub gap: f64,
    /// Room around the part in the pocket.
    pub clearance: f64,
    /// Diameter of the end mill that cuts the pocket: corners it can't reach get reliefs for it.
    pub cutter: f64,
    /// Jaw material, for feeds and speeds.
    pub material: String,
    /// 3D printed instead of machined: no reliefs for a cutter (the printer makes sharp corners), and the
    /// jaws go to a Part Studio to export (STEP) rather than to a machining setup.
    pub printed: bool,
    /// 3D printed as one block instead of two jaws: it goes in between the vise jaws, sits on the vise bed and
    /// is squeezed round the part. The gap is a slit down the middle, open at the ends with `flare` radius
    /// rounds, that stops `web` above the bottom so the halves stay joined (0: two halves).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub one_piece: bool,
    pub web: f64,
    pub flare: f64,
    /// How the jaws bolt into the vise: screw holes, and the vise steel around them (None: plain blanks).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount: Option<JawMount>,
}

/// Screw holes that hold soft jaws in the vise, and the vise around them. Holes run down through the
/// jaw, counterbored from the top, the same on both jaws.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct JawMount {
    pub name: String,
    /// Hole centres along the jaw (X), from the middle of the jaw.
    pub holes: Vec<f64>,
    /// Hole centres from the jaw's grip face (the face toward the part).
    pub inset: f64,
    /// Through hole and counterbore diameters.
    pub drill: f64,
    pub cbore: f64,
    /// Material left under the counterbore for the screw head to seat on, and the head's height.
    pub seat: f64,
    pub head: f64,
    /// Front-to-back size the vise takes (a channel the jaw sits in); 0: any.
    pub fit: f64,
    /// The vise steel the jaws sit in: a lip in front of each jaw (toward the part) `lip` deep and
    /// `lip_height` above the jaw bottom, and the vise jaw behind it, `back` deep and `back_height` high.
    pub lip: f64,
    pub lip_height: f64,
    pub back: f64,
    pub back_height: f64,
}

impl Default for JawMount {
    fn default() -> Self {
        JawMount::gen3_insert_bar()
    }
}

impl JawMount {
    /// In place of a Gen3 Smooth Insert Bar (95.5 × 12.7 × 8.7, in a 12.7 wide channel 4.57 deep, held by
    /// four screws on a 25.4 pitch) on an M12 dual-station vise's fixed side and top jaws.
    pub fn gen3_insert_bar() -> JawMount {
        JawMount {
            name: "Gen3 insert bar".into(),
            holes: vec![-38.1, -12.7, 12.7, 38.1],
            inset: 6.35,
            drill: 5.25,
            cbore: 8.74,
            seat: 4.13,
            // #10 socket head
            head: 4.83,
            fit: 12.7,
            lip: 1.9,
            lip_height: 4.57,
            back: 33.0,
            back_height: 6.22,
        }
    }

    /// In place of an M12 adjustable base's Top Jaw (95.5 along the vise, 48 deep), held by two M8 socket
    /// head screws 56.4 apart, 29.6 back from the grip face.
    pub fn top_jaw() -> JawMount {
        JawMount {
            name: "Top jaw".into(),
            holes: vec![-28.2, 28.2],
            inset: 29.6,
            drill: 9.0,
            cbore: 14.0,
            seat: 6.0,
            head: 8.0,
            fit: 0.0,
            lip: 0.0,
            lip_height: 0.0,
            back: 0.0,
            back_height: 0.0,
        }
    }
}

/// Jaw mounting presets: name, key for the agent, and the blank (along the vise, front to back) it comes with.
pub const JAW_MOUNTS: [(&str, &str, f64, f64); 2] = [("Gen3 insert bar", "gen3_insert_bar", 95.5, 12.7), ("Top jaw", "top_jaw", 95.5, 48.0)];

/// A mounting preset by name or key, with its blank length and thickness.
pub fn jaw_mount(name: &str) -> Option<(JawMount, f64, f64)> {
    let n = name.trim();
    let m = JAW_MOUNTS.iter().find(|m| m.0.eq_ignore_ascii_case(n) || m.1.eq_ignore_ascii_case(n))?;
    Some((if m.1 == "top_jaw" { JawMount::top_jaw() } else { JawMount::gen3_insert_bar() }, m.2, m.3))
}

impl Default for SoftJaws {
    fn default() -> Self {
        SoftJaws { width: 150.0, thickness: 25.0, height: 40.0, grip: 6.0, gap: 4.0, clearance: 0.05, cutter: 6.0, material: "Aluminium".into(), printed: false, one_piece: false, web: 1.5, flare: 5.0, mount: None }
    }
}

/// Machine presets: name, travel, max rpm, max feed, rapid XY, rapid Z, tool changer.
pub const MACHINES: [(&str, [f64; 3], f64, f64, f64, f64, bool); 10] = [
    ("Desktop router (3018 class)", [300.0, 180.0, 45.0], 10000.0, 1000.0, 1500.0, 600.0, false),
    ("Hobby router, 600 × 400", [600.0, 400.0, 100.0], 24000.0, 5000.0, 6000.0, 3000.0, false),
    ("Large router, 1200 × 1200", [1220.0, 1220.0, 150.0], 24000.0, 10000.0, 15000.0, 5000.0, false),
    ("Shapeoko 4 XXL", [838.0, 838.0, 95.0], 30000.0, 5000.0, 10000.0, 3000.0, false),
    ("Carbide 3D Nomad 3", [203.0, 203.0, 76.0], 24000.0, 2540.0, 2540.0, 2540.0, false),
    ("Tormach PCNC 440", [254.0, 159.0, 254.0], 10000.0, 2540.0, 3430.0, 3430.0, true),
    ("Tormach 770M", [356.0, 191.0, 330.0], 10000.0, 3430.0, 3430.0, 3430.0, true),
    ("Haas Mini Mill", [406.0, 305.0, 254.0], 6000.0, 12700.0, 15200.0, 15200.0, true),
    ("Haas VF-2", [762.0, 406.0, 508.0], 8100.0, 16500.0, 25400.0, 25400.0, true),
    ("Generic VMC", [500.0, 400.0, 400.0], 12000.0, 10000.0, 24000.0, 24000.0, true),
];

/// Apply a machine preset to a setup by name.
pub fn set_machine(c: &mut Cam, name: &str) -> bool {
    let Some(m) = MACHINES.iter().find(|m| m.0.eq_ignore_ascii_case(name.trim())) else { return false };
    c.machine = Machine { name: m.0.into(), travel: m.1, max_feed: m.3, rapid_z: m.5, tool_changer: m.6, spin_up: c.machine.spin_up, model: c.machine.model.clone(), ..c.machine.clone() };
    c.max_rpm = m.2;
    c.rapid_rate = m.4;
    true
}

/// G-code dialects.
pub const POSTS: [(&str, &str); 5] = [("grbl", "GRBL"), ("linuxcnc", "LinuxCNC"), ("fanuc", "Fanuc / Haas"), ("mach3", "Mach3 / Mach4"), ("rcnc", "rcnc")];

/// A Manufacture tab: one setup with its tools and operations.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Cam {
    pub name: String,
    /// Part Studio the parts come from.
    pub studio: usize,
    /// Parts to machine; empty = every visible part of the studio.
    pub bodies: Vec<BodyId>,
    /// One of ORIENTS.
    pub orient: String,
    /// 3+2 tilt after `orient`, degrees: about the setup's X axis, then its Y axis (angle blocks,
    /// tilting vises, a bore at a compound angle). Zero for a plain setup.
    #[serde(skip_serializing_if = "is_zero2")]
    pub tilt: [f64; 2],
    pub stock: Stock,
    pub origin: Origin,
    /// Rapid height above the stock top.
    pub clearance: f64,
    /// Height above the material where rapids stop and feeds start.
    pub retract: f64,
    /// Machine rapid rate (mm/min), for the cycle time.
    pub rapid_rate: f64,
    pub max_rpm: f64,
    /// Slowest useful spindle speed (a high-speed spindle loses torque below it); 0 = no limit.
    /// Suggested speeds stay above it.
    #[serde(skip_serializing_if = "is_zero")]
    pub min_rpm: f64,
    /// Post processor key from POSTS.
    pub post: String,
    pub program: u32,
    /// The machine it runs on (travel, feed limit, tool changer).
    pub machine: Machine,
    /// Coolant for the tools that don't set their own (`Auto`: flood for metal stock, off otherwise).
    #[serde(deserialize_with = "coolant_or_bool")]
    pub coolant: Coolant,
    /// Name of the setup (Manufacture tab) whose leftover stock this one starts from; empty = fresh stock.
    /// Use it to flip the part and machine the other side.
    pub follows: String,
    /// Write arcs (G2/G3) where the toolpath runs along circles, instead of many short lines.
    pub arcs: bool,
    /// Clamps, vise jaws, screws: boxes the tool keeps clear of (toolpaths lift over them).
    pub fixtures: Vec<Fixture>,
    /// How far above a fixture's top the toolpaths lift where the tool would pass over it, mm; 0 = the
    /// retract height (at least 1 mm). Smaller lets the tool cut down close beside low vise jaws.
    #[serde(skip_serializing_if = "is_zero")]
    pub fixture_clearance: f64,
    /// Travel between cuts only as high as the stock still there needs (`cam_paths::tighten_links`): stay down
    /// through cleared space, rapid down close to the stock before an entry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stay_down: bool,
    /// Feed scheduling (`cam_feed_schedule`) for the roughing operations that don't say: each cutting move's
    /// feed is set from the simulated cut so the spindle runs at `feed_target`, up or down.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub feed_schedule: bool,
    /// The power the feed schedule aims for, W at the shaft (the cutting model's power), for ops without a
    /// `power_target`; None = the power budget's default (60 % of what the spindle has at the tool's speed,
    /// 671 W at 9000 on the DMC2; never over its caution).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_target: Option<f64>,
    /// Work offset the program runs in: 1 = G54 (default) … 6 = G59, e.g. one per vise station so two setups
    /// can be merged into one program. Probing writes to it.
    #[serde(skip_serializing_if = "is_one_u8")]
    pub work_offset: u8,
    /// Other setups (by name) machined in the same program as this one, each at its own station on the
    /// machine (its own `on_table` and `work_offset`): this setup leads the job (see cam_job).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<String>,
    /// Lines a job's combined setup puts first on its setup sheet (one per station).
    #[serde(skip)]
    pub job_notes: Vec<String>,
    /// Where the setup sits on the machine's table, from the table's middle (mm): the middle of the stock,
    /// at the bottom of the stock or of the lowest fixture.
    #[serde(skip_serializing_if = "is_zero3")]
    pub on_table: [f64; 3],
    /// Hold the part in soft jaws shaped to it (they act as fixtures).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_jaws: Option<SoftJaws>,
    /// Name of the setup whose soft jaws this one machines (instead of the Part Studio's parts).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jaws_of: String,
    /// Measuring tools after a change: touch plate or tool setter.
    pub probe: Probe,
    /// The user's own G-code for the start, tool changes and end of the program.
    pub post_text: PostText,
    /// rcnc requests (bog guard, sound recording, dwell after speed changes, stock line, Find stock from the
    /// saved vise location); only the rcnc post writes them.
    #[serde(skip_serializing_if = "Rcnc::is_default")]
    pub rcnc: Rcnc,
    /// The vise station of the machine model that holds the work (`cam_vise`): its jaws and shims become
    /// fixtures, it places the work on the table, and the model's moving jaw closes on the work.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vise: Option<crate::cam_vise::ViseSetup>,
    /// A job's combined setup: every station's vise closing (station, width), for the machine model.
    #[serde(skip)]
    pub job_vise: Vec<(String, f64)>,
    pub tools: Vec<Tool>,
    pub ops: Vec<Operation>,
    pub next_id: u64,
}

fn is_one_u8(v: &u8) -> bool {
    *v == 1
}

impl Cam {
    /// The vise stations to close on the work in the machine model: (station, width).
    pub fn vise_closings(&self) -> Vec<(String, f64)> {
        if !self.job_vise.is_empty() {
            return self.job_vise.clone();
        }
        self.vise.iter().filter(|v| v.closed_width > 0.0).map(|v| (v.station.clone(), v.closed_width)).collect()
    }

    /// The work offset's number, 1 (G54) to 6 (G59).
    pub fn wcs(&self) -> u8 {
        self.work_offset.clamp(1, 6)
    }

    /// The height over a fixture's top that toolpaths lift to.
    pub fn fixture_lift(&self) -> f64 {
        if self.fixture_clearance > 0.0 {
            self.fixture_clearance
        } else {
            self.retract.max(1.0)
        }
    }
}

impl Default for Cam {
    fn default() -> Self {
        Cam {
            name: "Manufacture 1".into(),
            studio: 0,
            bodies: vec![],
            orient: "top".into(),
            tilt: [0.0; 2],
            stock: Stock::default(),
            origin: Origin::default(),
            clearance: 10.0,
            retract: 2.0,
            rapid_rate: 3000.0,
            max_rpm: 24000.0,
            min_rpm: 0.0,
            post: "grbl".into(),
            program: 1000,
            machine: Machine::default(),
            coolant: Coolant::Auto,
            follows: String::new(),
            arcs: true,
            fixtures: vec![],
            fixture_clearance: 0.0,
            stay_down: false,
            feed_schedule: false,
            feed_target: None,
            work_offset: 1,
            with: vec![],
            job_notes: vec![],
            on_table: [0.0; 3],
            soft_jaws: None,
            jaws_of: String::new(),
            probe: Probe::default(),
            post_text: PostText::default(),
            rcnc: Rcnc::default(),
            vise: None,
            job_vise: vec![],
            tools: vec![],
            ops: vec![],
            next_id: 1,
        }
    }
}

impl Cam {
    pub fn new_id(&mut self) -> u64 {
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn tool(&self, id: u64) -> Option<&Tool> {
        self.tools.iter().find(|t| t.id == id)
    }

    /// Add a tool (a copy of `t`), giving it an id and the next free tool number when its own is taken.
    pub fn add_tool(&mut self, mut t: Tool) -> u64 {
        t.id = self.new_id();
        if t.number == 0 || self.tools.iter().any(|x| x.number == t.number) {
            t.number = self.tools.iter().map(|x| x.number).max().unwrap_or(0) + 1;
        }
        let id = t.id;
        self.tools.push(t);
        id
    }

    /// Add an operation with sensible defaults for its kind; picks a suitable tool when `tool` is 0.
    pub fn add_op(&mut self, kind: OpKind, tool: u64) -> u64 {
        let tool = if tool != 0 { tool } else { self.tools.iter().find(|t| kind.accepts(t.kind)).map(|t| t.id).unwrap_or(0) };
        let id = self.new_id();
        let n = self.ops.iter().filter(|o| o.kind == kind).count() + 1;
        let mut op = Operation { id, name: format!("{} {n}", kind.label()), kind, tool, ..Default::default() };
        if kind == OpKind::Chamfer {
            op.side = Side::Both;
        }
        if kind == OpKind::Clear {
            op.leave = 0.3;
            op.leave_floor = 0.2;
        }
        // roughing after other roughing only cuts what is left
        if matches!(kind, OpKind::Clear | OpKind::Adaptive | OpKind::Pocket)
            && self.ops.iter().any(|o| matches!(o.kind, OpKind::Clear | OpKind::Adaptive | OpKind::Pocket | OpKind::Face))
        {
            op.rest = true;
        }
        let tl = self.tool(tool).cloned();
        match kind {
            OpKind::Adaptive => {
                op.leave = 0.3;
                op.leave_floor = 0.2;
                op.ramp_angle = 2.0;
                op.stepover = Some(0.1);
                if let Some(t) = &tl {
                    op.stepdown = Some(fmt_round((t.diameter * 1.5).min(t.flute_length * 0.9).max(t.stepdown)));
                }
            }
            OpKind::Parallel | OpKind::Scallop => op.stepover = Some(0.1),
            OpKind::Waterline => op.stepdown = Some(0.3),
            // arcs onto and off the wall, the seam overlapped and a light last lap (see `lead_loop`)
            OpKind::Contour => op.lead = tl.as_ref().map(|t| fmt_round(t.diameter * 0.5)).unwrap_or(3.0),
            OpKind::Deburr => op.chamfer = 0.3,
            OpKind::Pencil => {
                op.stepover = Some(0.1);
                op.leave = 0.0;
            }
            OpKind::Trace => {
                op.side = Side::Both;
                op.depth = 0.5;
            }
            OpKind::VCarve => op.stepover = Some(0.02),
            OpKind::Probe => {
                // the first probing sets Z on the stock top, the next ones the corner the work zero is at
                let corner = match self.origin {
                    Origin::StockTopCenter => None,
                    _ => Some("front_left"),
                };
                let cycle = if n == 1 { ProbeCycle::Z } else if corner.is_some() { ProbeCycle::Corner } else { ProbeCycle::Boss };
                op.probing = Some(ProbeOp { cycle, side: corner.unwrap_or("front_left").into(), on_part: self.origin == Origin::PartTopCorner, ..Default::default() });
                op.name = match cycle {
                    ProbeCycle::Z => "Probe top".into(),
                    ProbeCycle::Corner => "Probe corner".into(),
                    _ => "Probe centre".into(),
                };
            }
            _ => {}
        }
        if kind == OpKind::Drill && self.tool(tool).map(|t| t.kind == ToolKind::Drill && t.diameter > 0.0).unwrap_or(false) {
            op.peck = self.tool(tool).map(|t| t.diameter).unwrap_or(0.0);
        }
        self.ops.push(op);
        id
    }

    pub fn op(&self, id: u64) -> Option<&Operation> {
        self.ops.iter().find(|o| o.id == id)
    }

    pub fn op_mut(&mut self, id: u64) -> Option<&mut Operation> {
        self.ops.iter_mut().find(|o| o.id == id)
    }

    /// The tool as an operation runs it: with the operation's own speed and feeds where it sets them.
    pub fn tool_for(&self, op: &Operation) -> Option<std::borrow::Cow<'_, Tool>> {
        let t = self.tool(op.tool)?;
        if op.rpm.is_none() && op.feed.is_none() && op.plunge_feed.is_none() {
            return Some(std::borrow::Cow::Borrowed(t));
        }
        let mut t = t.clone();
        if let Some(r) = op.rpm.filter(|r| *r > 0.0) {
            t.rpm = r;
        }
        if let Some(f) = op.feed.filter(|f| *f > 0.0) {
            t.feed = f;
        }
        if let Some(f) = op.plunge_feed.filter(|f| *f > 0.0) {
            t.plunge_feed = f;
        }
        Some(std::borrow::Cow::Owned(t))
    }

    /// The tool a toolpath was made with, as its operation runs it (see `tool_for`).
    pub fn path_tool(&self, op: u64, tool: u64) -> Option<std::borrow::Cow<'_, Tool>> {
        match self.op(op) {
            Some(o) if o.tool == tool => self.tool_for(o),
            _ => self.tool(tool).map(std::borrow::Cow::Borrowed),
        }
    }

    /// The speed a tool really runs at: its own, capped at the spindle's maximum.
    pub fn spindle_rpm(&self, t: &Tool) -> f64 {
        if self.max_rpm > 0.0 && t.rpm > self.max_rpm {
            self.max_rpm
        } else {
            t.rpm
        }
    }

    /// The cutting and plunge feeds a tool really runs at: scaled with its speed when the spindle caps it
    /// (same chip load), then capped at the machine's top feed.
    pub fn feeds(&self, t: &Tool) -> (f64, f64) {
        let slow = if t.rpm > 0.0 { self.spindle_rpm(t) / t.rpm } else { 1.0 };
        let cap = |f: f64| if self.machine.max_feed > 0.0 { f.min(self.machine.max_feed) } else { f };
        (cap((t.feed * slow).max(1.0)), cap((t.plunge_feed * slow).max(1.0)))
    }

    /// The coolant an operation runs with: the operation's (when it asks for it), else the tool's, else the setup's.
    pub fn coolant_for(&self, t: &Tool, op: Option<&Operation>) -> Coolant {
        let setup = match self.coolant {
            Coolant::Auto if is_metal(&self.stock.material) => Coolant::Flood,
            Coolant::Auto => Coolant::Off,
            c => c,
        };
        let c = if t.coolant == Coolant::Auto { setup } else { t.coolant };
        if !c.is_on() && op.map(|o| o.coolant).unwrap_or(false) {
            Coolant::Flood
        } else {
            c
        }
    }

    /// What the operator does before running the program: how the part sits (the side up, a 3+2 tilt) and
    /// what holds it. Plain lines for the G-code header and the setup sheet.
    pub fn setup_notes(&self) -> Vec<String> {
        let mut v = self.job_notes.clone();
        if !self.jaws_of.is_empty() {
            v.push(format!("clamp both soft jaw blanks of {} in the vise on a spacer, tops level", self.jaws_of));
        } else if !self.follows.is_empty() {
            v.push(format!("carries on from {}: clamp the part it left with its {} side up", self.follows, self.orient));
        } else if self.orient != "top" {
            v.push(format!("clamp the part with its {} side up", self.orient));
        }
        if self.tilt != [0.0; 2] {
            let mut t = vec![];
            if self.tilt[0] != 0.0 {
                t.push(format!("{}° about X ({} edge raised)", fmt_mm(self.tilt[0].abs()), if self.tilt[0] > 0.0 { "back" } else { "front" }));
            }
            if self.tilt[1] != 0.0 {
                t.push(format!("{}° about Y ({} edge raised)", fmt_mm(self.tilt[1].abs()), if self.tilt[1] > 0.0 { "left" } else { "right" }));
            }
            v.push(format!("3+2 setup: tilt the part {} on an angle block or tilting vise before running", t.join(", then ")));
        }
        if let Some(sj) = &self.soft_jaws {
            v.push(format!("hold the part {} mm deep in the soft jaws (vise closing along Y)", fmt_mm(sj.grip)));
        }
        for f in &self.fixtures {
            v.push(format!(
                "fixture {}: X{} to {}, Y{} to {}, Z{} to {} (work)",
                f.name,
                fmt_mm(f.min[0]),
                fmt_mm(f.max[0]),
                fmt_mm(f.min[1]),
                fmt_mm(f.max[1]),
                fmt_mm(f.min[2]),
                fmt_mm(f.max[2])
            ));
        }
        v
    }
}

/// Metal stock, which wants coolant.
pub fn is_metal(material: &str) -> bool {
    !["Plastic", "Hardwood", "Softwood / MDF", "Foam"].iter().any(|m| m.eq_ignore_ascii_case(material.trim()))
}

/// Feed factor for radial chip thinning at a radial engagement of `ae` × the tool diameter: the chip is thinner
/// than the feed per tooth when the tool takes less than half its width. Capped at 1.5 to stay on the safe side.
pub fn chip_thinning(ae: f64) -> f64 {
    let a = ae.clamp(0.01, 1.0);
    if a >= 0.5 {
        1.0
    } else {
        (1.0 / (2.0 * (a * (1.0 - a)).sqrt())).min(1.5)
    }
}

// ---------------------------------------------------------------- saved machine

/// The machine side of a setup: controller, spindle, machine limits, coolant, probing and custom G-code.
/// New setups start from the document's last setup or from the one the user saved.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MachineSettings {
    pub post: String,
    pub max_rpm: f64,
    pub min_rpm: f64,
    pub rapid_rate: f64,
    pub clearance: f64,
    pub retract: f64,
    pub arcs: bool,
    pub coolant: Coolant,
    pub machine: Machine,
    pub probe: Probe,
    pub post_text: PostText,
    /// The rcnc requests that belong to the machine (bog guard, recording, dwell); the setup's own (vise
    /// station, jaw face, stock line) are left out.
    pub rcnc: Rcnc,
}

impl Default for MachineSettings {
    fn default() -> Self {
        MachineSettings::of(&Cam::default())
    }
}

impl MachineSettings {
    pub fn of(c: &Cam) -> MachineSettings {
        MachineSettings {
            post: c.post.clone(),
            max_rpm: c.max_rpm,
            min_rpm: c.min_rpm,
            rapid_rate: c.rapid_rate,
            clearance: c.clearance,
            retract: c.retract,
            arcs: c.arcs,
            coolant: c.coolant,
            machine: c.machine.clone(),
            probe: c.probe.clone(),
            post_text: c.post_text.clone(),
            rcnc: Rcnc { vise: String::new(), jaw_at: None, stock_note: String::new(), ..c.rcnc.clone() },
        }
    }

    pub fn apply(&self, c: &mut Cam) {
        c.post = self.post.clone();
        c.max_rpm = self.max_rpm;
        c.min_rpm = self.min_rpm;
        c.rapid_rate = self.rapid_rate;
        c.clearance = self.clearance;
        c.retract = self.retract;
        c.arcs = self.arcs;
        c.coolant = self.coolant;
        c.machine = self.machine.clone();
        c.probe = self.probe.clone();
        c.post_text = self.post_text.clone();
        c.rcnc = Rcnc { vise: c.rcnc.vise.clone(), jaw_at: c.rcnc.jaw_at, stock_note: c.rcnc.stock_note.clone(), ..self.rcnc.clone() };
    }
}

fn machine_path() -> Option<std::path::PathBuf> {
    library_path().map(|p| p.with_file_name("machine.json"))
}

/// The machine the user saved (~/.config/cad-rust-app/machine.json).
pub fn load_machine() -> Option<MachineSettings> {
    machine_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok())
}

pub fn save_machine(m: &MachineSettings) -> Result<std::path::PathBuf, String> {
    let p = machine_path().ok_or("no config folder (HOME isn't set)")?;
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&p, serde_json::to_string_pretty(m).unwrap_or_default()).map_err(|e| e.to_string())?;
    Ok(p)
}

/// A new setup: its machine settings come from the document's last setup, else from `saved`, else the defaults.
pub fn new_setup(name: String, studio: usize, cams: &[Cam], saved: Option<MachineSettings>) -> Cam {
    let mut c = Cam { name, studio, ..Default::default() };
    if let Some(m) = cams.iter().rev().find(|c| c.jaws_of.is_empty()).map(MachineSettings::of).or(saved) {
        m.apply(&mut c);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feeds_follow_the_capped_spindle_and_the_top_feed() {
        let mut c = Cam { max_rpm: 24000.0, ..Default::default() };
        c.machine.max_feed = 0.0;
        let t = Tool { rpm: 30000.0, feed: 2000.0, plunge_feed: 500.0, ..Default::default() };
        assert_eq!(c.feeds(&t), (1600.0, 400.0));
        c.machine.max_feed = 1500.0;
        assert_eq!(c.feeds(&t), (1500.0, 400.0));
        let slow = Tool { rpm: 10000.0, feed: 800.0, plunge_feed: 200.0, ..Default::default() };
        assert_eq!(c.feeds(&slow), (800.0, 200.0));
    }

    #[test]
    fn coolant_reads_old_files_and_follows_the_setup() {
        // older files keep coolant as true/false
        let t: Tool = serde_json::from_str(r#"{"coolant": true}"#).unwrap();
        assert_eq!(t.coolant, Coolant::Flood);
        let t: Tool = serde_json::from_str(r#"{"coolant": false}"#).unwrap();
        assert_eq!(t.coolant, Coolant::Auto);
        let t: Tool = serde_json::from_str(r#"{"coolant": "mist"}"#).unwrap();
        assert_eq!(t.coolant, Coolant::Mist);
        let back: Tool = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
        // a tool that leaves it to the setup: flood on metal, off on wood, or what the setup says
        let mut c = Cam::default();
        let t = Tool::default();
        assert_eq!(c.coolant_for(&t, None), Coolant::Flood);
        c.stock.material = "Hardwood".into();
        assert_eq!(c.coolant_for(&t, None), Coolant::Off);
        let op = Operation { coolant: true, ..Default::default() };
        assert_eq!(c.coolant_for(&t, Some(&op)), Coolant::Flood);
        c.coolant = Coolant::Mist;
        assert_eq!(c.coolant_for(&t, None), Coolant::Mist);
        assert_eq!(c.coolant_for(&Tool { coolant: Coolant::Off, ..Default::default() }, None), Coolant::Off);
    }

    #[test]
    fn new_setups_keep_the_machine() {
        let saved = MachineSettings { post: "mach3".into(), min_rpm: 12000.0, machine: Machine { spin_up: 6.0, ..Default::default() }, ..Default::default() };
        // an empty document: the saved machine
        let c = new_setup("A".into(), 0, &[], Some(saved.clone()));
        assert_eq!((c.post.as_str(), c.min_rpm, c.machine.spin_up, c.machine.tool_changer), ("mach3", 12000.0, 6.0, false));
        // otherwise the last setup's
        let mut prev = Cam { post: "linuxcnc".into(), max_rpm: 18000.0, ..Default::default() };
        prev.machine.tool_changer = true;
        let c = new_setup("B".into(), 0, &[prev], Some(saved));
        assert_eq!((c.post.as_str(), c.max_rpm, c.machine.tool_changer, c.name.as_str()), ("linuxcnc", 18000.0, true, "B"));
        assert!(c.tools.is_empty() && c.ops.is_empty());
        // nothing to go on: GRBL defaults, no tool changer
        assert!(!new_setup("C".into(), 0, &[], None).machine.tool_changer);
    }

    #[test]
    fn chip_thinning_is_capped() {
        assert_eq!(chip_thinning(0.5), 1.0);
        assert!((chip_thinning(0.2) - 1.25).abs() < 1e-9);
        assert_eq!(chip_thinning(0.1), 1.5);
    }
}
