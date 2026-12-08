//! Colours and egui styling. A theme is a complete description of the look: the UI palette,
//! the viewport palette (background, edges, selection, sketch and toolpath colours) and the
//! layout (card gaps, corner radii, spacing, text sizes, fonts, how the feature tree marks
//! the selected row). Classic Light (the default) and Classic Dark are the original two looks;
//! the rest are candidates to choose from in Preferences → Theme.
//! Colours are read through functions so the whole UI follows a theme switch.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use egui::{Color32, CornerRadius, Stroke, Visuals};

pub const fn hex(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

const fn rgba(c: u32, a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(((c >> 16) as u8 as u32 * a as u32 / 255) as u8, ((c >> 8) as u8 as u32 * a as u32 / 255) as u8, (c as u8 as u32 * a as u32 / 255) as u8, a)
}

/// `c` with alpha `a` (premultiplied).
fn alpha(c: Color32, a: u8) -> Color32 {
    rgba(((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32, a)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub panel_2: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub ok_green: Color32,
    pub error: Color32,
    pub error_soft: Color32,
    pub finish: Color32,
    pub active_text: Color32,
    pub toast: Color32,
    pub toast_err: Color32,
    pub toast_err_border: Color32,
    /// Top header strip (document name, menus).
    pub header: Color32,
    /// Bottom tab bar background and inactive tabs.
    pub tabbar: Color32,
    /// Floating dialogs over the viewport.
    pub window: Color32,
    /// Background behind text labels drawn in the viewport.
    pub label_bg: Color32,
    pub sel_fill: Color32,
    pub active_fill: Color32,
    pub active_stroke: Color32,
    /// Feature tree rollback bar.
    pub rollbar: Color32,
}

#[derive(Clone, Copy)]
pub struct ViewPalette {
    pub background: Color32,
    /// Bottom of the background gradient (the same as `background` for a flat one).
    pub background_2: Color32,
    pub body: Color32,
    pub edge: Color32,
    pub hover: Color32,
    pub picked: Color32,
    pub plane: Color32,
    pub sketch: Color32,
    pub construction: Color32,
    pub geometry: Color32,
    pub under_defined: Color32,
    pub preview: Color32,
    pub snap: Color32,
    pub fixed: Color32,
    pub dim: Color32,
    pub grid_minor: Color32,
    pub grid_major: Color32,
    pub axis_x: Color32,
    pub axis_y: Color32,
    pub axis_z: Color32,
    /// Toolpath feed, plunge and rapid moves.
    pub tp_cut: Color32,
    pub tp_plunge: Color32,
    pub tp_rapid: Color32,
    /// View cube faces and their outline.
    pub cube: Color32,
    pub cube_edge: Color32,
    /// Width of model edges in points.
    pub edge_w: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Font {
    /// Inter, bundled (Regular and Medium).
    Inter,
    /// Ubuntu Light, egui's bundled default.
    Ubuntu,
    /// Hack, egui's bundled monospace.
    Hack,
}

/// How the feature tree marks the selected row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TreeSel {
    /// A tinted rounded fill.
    Fill,
    /// A tinted fill with an accent bar on the left.
    Bar,
    /// An accent outline.
    Outline,
}

/// Sizes and shapes: everything about a theme that isn't a colour.
#[derive(Clone, Copy)]
pub struct Look {
    /// Gap around the panel cards (0: panels sit flush, divided by lines).
    pub card_gap: i8,
    pub card_radius: u8,
    /// Buttons, fields, tree rows.
    pub radius: u8,
    pub window_radius: u8,
    /// Card shadow strength (black alpha); 0 for none.
    pub shadow: u8,
    /// Outline the cards with the border colour.
    pub card_stroke: bool,
    pub item_spacing: [f32; 2],
    pub button_padding: [f32; 2],
    pub interact_h: f32,
    /// Feature tree row height.
    pub row_h: f32,
    pub body: f32,
    pub small: f32,
    pub heading: f32,
    pub font: Font,
    /// Font for titles, section headers and the document name.
    pub heading_font: Font,
    pub tree_sel: TreeSel,
    /// Feature tree icons in the accent colour rather than grey.
    pub accent_tree_icons: bool,
}

const CLASSIC_LOOK: Look = Look {
    card_gap: 8,
    card_radius: 14,
    radius: 8,
    window_radius: 14,
    shadow: 22,
    card_stroke: false,
    item_spacing: [6.0, 5.0],
    button_padding: [6.0, 4.0],
    interact_h: 28.0,
    row_h: 28.0,
    body: 12.5,
    small: 11.0,
    heading: 16.0,
    font: Font::Inter,
    heading_font: Font::Inter,
    tree_sel: TreeSel::Fill,
    accent_tree_icons: false,
};

pub struct Theme {
    /// Saved in the preferences file.
    pub id: &'static str,
    pub name: &'static str,
    /// One line on what it is for.
    pub blurb: &'static str,
    pub dark: bool,
    /// The theme the sun/moon button switches to, until another of the other mode is picked.
    pub partner: &'static str,
    pub pal: Palette,
    pub vp: ViewPalette,
    /// Behind the panel cards.
    pub canvas: Color32,
    /// Text fields and combo boxes.
    pub input: Color32,
    /// Toolbar and menu icons.
    pub icon: Color32,
    pub look: Look,
}

const DARK_PAL: Palette = Palette {
    bg: hex(0x131518),
    panel: hex(0x1b1d21),
    panel_2: hex(0x26292e),
    border: hex(0x2c2f35),
    text: hex(0xe3e6ea),
    // at least 4.5:1 on the panels
    muted: hex(0x969da7),
    accent: hex(0x4c9bff),
    ok_green: hex(0x5cc47a),
    error: hex(0xff7a7a),
    error_soft: hex(0xff8a8a),
    finish: hex(0x2c8a4f),
    active_text: hex(0xb9d8ff),
    toast: hex(0x24272c),
    toast_err: hex(0x3d2324),
    toast_err_border: hex(0x6e3436),
    header: hex(0x1b1d21),
    tabbar: hex(0x161819),
    window: rgba(0x1e2125, 0xfa),
    label_bg: rgba(0x1b1d21, 0xe0),
    sel_fill: rgba(0x4c9bff, 0x2e),
    active_fill: rgba(0x4c9bff, 0x29),
    active_stroke: rgba(0x4c9bff, 0x00),
    rollbar: hex(0x50565f),
};

const LIGHT_PAL: Palette = Palette {
    bg: hex(0xffffff),
    panel: hex(0xffffff),
    panel_2: hex(0xf0f2f5),
    border: hex(0xe2e5e9),
    text: hex(0x1f2329),
    // at least 4.5:1 on the panels
    muted: hex(0x636b77),
    accent: hex(0x1a6fd9),
    ok_green: hex(0x1f8a4c),
    error: hex(0xd03a3a),
    error_soft: hex(0xc8413f),
    finish: hex(0x22894c),
    active_text: hex(0x0f5bb5),
    toast: hex(0xffffff),
    toast_err: hex(0xfdeeee),
    toast_err_border: hex(0xeab1b1),
    header: hex(0xffffff),
    tabbar: hex(0xf6f7f9),
    window: rgba(0xffffff, 0xfc),
    label_bg: rgba(0xffffff, 0xeb),
    sel_fill: rgba(0x1a6fd9, 0x21),
    active_fill: rgba(0x1a6fd9, 0x1c),
    active_stroke: rgba(0x1a6fd9, 0x00),
    rollbar: hex(0xc3c8ce),
};

const DARK_VP: ViewPalette = ViewPalette {
    background: hex(0x26292e),
    background_2: hex(0x1b1d21),
    body: hex(0xa4b2c1),
    edge: hex(0x1c2026),
    hover: hex(0xffb547),
    // selection: a cyan blue, apart from error red, the amber hover and the sketch blue
    picked: hex(0x2ed3ff),
    plane: hex(0x6f8fb3),
    sketch: hex(0x56b6ff),
    construction: hex(0x7d8a99),
    geometry: hex(0xe8ecf0),
    under_defined: hex(0x8cc4ff),
    preview: hex(0x7fd3c8),
    snap: hex(0xffe066),
    fixed: hex(0xff7a7a),
    dim: hex(0xffd27f),
    grid_minor: hex(0x2c3035),
    grid_major: hex(0x3a3f46),
    axis_x: hex(0xe05555),
    axis_y: hex(0x55c26a),
    axis_z: hex(0x5588ee),
    tp_cut: hex(0x2f6fe0),
    tp_plunge: hex(0x1fb34a),
    tp_rapid: hex(0xf5c518),
    cube: hex(0x46505d),
    cube_edge: hex(0x7a8696),
    edge_w: 1.4,
};

const LIGHT_VP: ViewPalette = ViewPalette {
    background: hex(0xfcfcfd),
    background_2: hex(0xeef1f5),
    body: hex(0x8a9eb1),
    edge: hex(0x1b2630),
    hover: hex(0xf3a73b),
    picked: hex(0x009ee0),
    plane: hex(0x8fb2d9),
    sketch: hex(0x1a73d9),
    construction: hex(0x8a96a3),
    geometry: hex(0x1d2733),
    under_defined: hex(0x2f86e8),
    preview: hex(0x139c8f),
    snap: hex(0xd99a00),
    fixed: hex(0xd64545),
    dim: hex(0xb36b00),
    grid_minor: hex(0xedf0f4),
    grid_major: hex(0xd8dee6),
    axis_x: hex(0xd23c3c),
    axis_y: hex(0x2f9e4a),
    axis_z: hex(0x2f6fdc),
    tp_cut: hex(0x2f6fe0),
    tp_plunge: hex(0x1fb34a),
    tp_rapid: hex(0xf5c518),
    cube: hex(0xeef1f5),
    cube_edge: hex(0x9aa5b2),
    edge_w: 1.4,
};

/// The colours a palette is built from; the rest are mixed from these.
struct Seeds {
    dark: bool,
    bg: u32,
    panel: u32,
    panel_2: u32,
    border: u32,
    text: u32,
    muted: u32,
    accent: u32,
    ok: u32,
    error: u32,
    canvas: u32,
}

fn palette(s: &Seeds) -> Palette {
    let (panel, panel_2, text, accent, error, ok) = (hex(s.panel), hex(s.panel_2), hex(s.text), hex(s.accent), hex(s.error), hex(s.ok));
    let canvas = hex(s.canvas);
    let d = s.dark;
    Palette {
        bg: hex(s.bg),
        panel,
        panel_2,
        border: hex(s.border),
        text,
        muted: hex(s.muted),
        accent,
        ok_green: ok,
        error,
        error_soft: lerp(error, text, 0.1),
        finish: if d { lerp(ok, Color32::BLACK, 0.35) } else { ok },
        active_text: if d { lerp(accent, Color32::WHITE, 0.55) } else { lerp(accent, Color32::BLACK, 0.2) },
        toast: if d { panel_2 } else { panel },
        toast_err: lerp(panel, error, if d { 0.18 } else { 0.08 }),
        toast_err_border: lerp(panel, error, 0.45),
        header: panel,
        tabbar: lerp(canvas, panel, 0.5),
        window: alpha(panel, 0xfa),
        label_bg: alpha(panel, 0xe0),
        sel_fill: alpha(accent, if d { 0x30 } else { 0x22 }),
        active_fill: alpha(accent, if d { 0x29 } else { 0x1c }),
        active_stroke: alpha(accent, 0),
        rollbar: lerp(hex(s.border), hex(s.muted), 0.4),
    }
}

/// The themes, the default first.
pub static THEMES: LazyLock<Vec<Theme>> = LazyLock::new(build_themes);

fn build_themes() -> Vec<Theme> {
    let mut t = vec![
        Theme {
            id: "classic-light",
            name: "Classic Light",
            blurb: "Today's look: white cards on a grey canvas, blue accent.",
            dark: false,
            partner: "classic-dark",
            pal: LIGHT_PAL,
            vp: LIGHT_VP,
            canvas: hex(0xe3e6ea),
            input: hex(0xf3f4f6),
            icon: LIGHT_PAL.text,
            look: CLASSIC_LOOK,
        },
        Theme {
            id: "classic-dark",
            name: "Classic Dark",
            blurb: "Today's dark mode: charcoal cards, blue accent.",
            dark: true,
            partner: "classic-light",
            pal: DARK_PAL,
            vp: DARK_VP,
            canvas: hex(0x0b0c0e),
            input: DARK_PAL.bg,
            icon: DARK_PAL.text,
            look: Look { shadow: 90, ..CLASSIC_LOOK },
        },
    ];

    // Refined: the same idea, tightened. Cooler neutrals, a deeper indigo-blue accent,
    // smaller gaps and radii, the selected tree row marked with a bar.
    let refined_look = Look { card_gap: 6, card_radius: 10, radius: 6, window_radius: 10, shadow: 18, row_h: 26.0, tree_sel: TreeSel::Bar, ..CLASSIC_LOOK };
    let s = Seeds {
        dark: false,
        bg: 0xffffff,
        panel: 0xffffff,
        panel_2: 0xf1f3f6,
        border: 0xdfe3e8,
        text: 0x161a21,
        muted: 0x5b6472,
        accent: 0x3056d3,
        ok: 0x1c8247,
        error: 0xc9372c,
        canvas: 0xe6e9ee,
    };
    t.push(Theme {
        id: "refined-light",
        name: "Refined Light",
        blurb: "The classic look tightened: smaller gaps and radii, darker text, indigo accent.",
        dark: false,
        partner: "refined-dark",
        pal: palette(&s),
        vp: ViewPalette {
            background: hex(0xffffff),
            background_2: hex(0xe9edf3),
            body: hex(0x93a5b8),
            edge: hex(0x18212c),
            picked: hex(0x0095e8),
            sketch: hex(0x3056d3),
            under_defined: hex(0x4a7ff0),
            ..LIGHT_VP
        },
        canvas: hex(s.canvas),
        input: hex(0xf2f4f7),
        icon: hex(0x2a313c),
        look: refined_look,
    });
    let s = Seeds {
        dark: true,
        bg: 0x111317,
        panel: 0x1a1d22,
        panel_2: 0x242830,
        border: 0x2e333b,
        text: 0xe8ebef,
        muted: 0x9aa2ae,
        accent: 0x6d8bff,
        ok: 0x5cc47a,
        error: 0xff7b72,
        canvas: 0x0c0d10,
    };
    t.push(Theme {
        id: "refined-dark",
        name: "Refined Dark",
        blurb: "Classic Dark tightened, with a softer periwinkle accent.",
        dark: true,
        partner: "refined-light",
        pal: palette(&s),
        vp: ViewPalette { background: hex(0x2a2e35), background_2: hex(0x191c21), body: hex(0xa9b5c3), picked: hex(0x36d1ff), sketch: hex(0x7c9bff), under_defined: hex(0xa8bcff), ..DARK_VP },
        canvas: hex(s.canvas),
        input: hex(0x111317),
        icon: hex(0xd2d7de),
        look: Look { shadow: 80, ..refined_look },
    });

    // Graphite: a dark pro-CAD look. Neutral greys with no blue cast, an orange accent,
    // small radii and a little denser; the viewport a deep studio gradient.
    let s = Seeds {
        dark: true,
        bg: 0x161718,
        panel: 0x222326,
        panel_2: 0x2d2f33,
        border: 0x383a3f,
        text: 0xe8e8e8,
        muted: 0xa3a6ab,
        accent: 0xff8a3d,
        ok: 0x6fcf7f,
        error: 0xff6b81,
        canvas: 0x151618,
    };
    t.push(Theme {
        id: "graphite",
        name: "Graphite Pro",
        blurb: "Dark neutral greys with an orange accent, like a pro CAD package; denser, small radii.",
        dark: true,
        partner: "paper",
        pal: palette(&s),
        vp: ViewPalette {
            background: hex(0x45484e),
            background_2: hex(0x1d1e21),
            body: hex(0xb4bac2),
            edge: hex(0x101113),
            hover: hex(0x67d4ff),
            picked: hex(0xff9a3c),
            sketch: hex(0x5ab4ff),
            under_defined: hex(0x9ccfff),
            grid_minor: hex(0x34363a),
            grid_major: hex(0x46494e),
            cube: hex(0x4a4c51),
            cube_edge: hex(0x85888e),
            ..DARK_VP
        },
        canvas: hex(s.canvas),
        input: hex(0x18191b),
        icon: hex(0xcfd1d4),
        look: Look {
            card_gap: 4,
            card_radius: 6,
            radius: 4,
            window_radius: 6,
            shadow: 110,
            item_spacing: [5.0, 4.0],
            button_padding: [6.0, 3.0],
            interact_h: 26.0,
            row_h: 24.0,
            body: 12.0,
            tree_sel: TreeSel::Bar,
            ..CLASSIC_LOOK
        },
    });

    // Paper: warm off-white like a drafting sheet, ink-blue accent and ink edges,
    // outlined cards instead of shadows.
    let s = Seeds {
        dark: false,
        bg: 0xfbf8f1,
        panel: 0xfbf8f1,
        panel_2: 0xf0e9dc,
        border: 0xd9cfbc,
        text: 0x2b2620,
        muted: 0x6a6052,
        accent: 0x2a5d9f,
        ok: 0x2f7d3b,
        error: 0xb83227,
        canvas: 0xe7dfcf,
    };
    t.push(Theme {
        id: "paper",
        name: "Drafting Paper",
        blurb: "Warm paper tones, ink-blue accent and ink edges, outlined cards; easy on the eyes in daylight.",
        dark: false,
        partner: "graphite",
        pal: palette(&s),
        vp: ViewPalette {
            background: hex(0xfaf6ec),
            background_2: hex(0xefe7d6),
            body: hex(0xbdb3a1),
            edge: hex(0x2d2720),
            hover: hex(0xe8890c),
            picked: hex(0xc2257a),
            plane: hex(0x9fb3c8),
            sketch: hex(0x1f4f96),
            construction: hex(0x9a8f7e),
            geometry: hex(0x2b2620),
            under_defined: hex(0x3d78c9),
            preview: hex(0x2c8c7c),
            snap: hex(0xc98500),
            dim: hex(0x8a4b00),
            grid_minor: hex(0xece3d1),
            grid_major: hex(0xd8cbb2),
            cube: hex(0xf3ecdd),
            cube_edge: hex(0xa89b84),
            edge_w: 1.6,
            ..LIGHT_VP
        },
        canvas: hex(s.canvas),
        input: hex(0xf3ede1),
        icon: hex(0x3f372d),
        look: Look { card_radius: 8, radius: 5, window_radius: 8, shadow: 0, card_stroke: true, heading_font: Font::Ubuntu, ..CLASSIC_LOOK },
    });

    // High contrast: black, white and yellow; bigger text, outlined everything, thick edges.
    let s = Seeds {
        dark: true,
        bg: 0x000000,
        panel: 0x000000,
        panel_2: 0x1f1f1f,
        border: 0xb0b0b0,
        text: 0xffffff,
        muted: 0xd6d6d6,
        accent: 0xffd60a,
        ok: 0x4dff88,
        error: 0xff6464,
        canvas: 0x000000,
    };
    let mut pal = palette(&s);
    pal.sel_fill = alpha(hex(s.accent), 0x55);
    pal.active_text = hex(0xffe766);
    t.push(Theme {
        id: "high-contrast",
        name: "High Contrast",
        blurb: "Pure black and white with a yellow accent, larger text and thick edges, for bright rooms and tired eyes.",
        dark: true,
        partner: "classic-light",
        pal,
        vp: ViewPalette {
            background: hex(0x000000),
            background_2: hex(0x000000),
            body: hex(0x8d939b),
            edge: hex(0xffffff),
            hover: hex(0xffd60a),
            picked: hex(0x00e5ff),
            plane: hex(0x9ab8ff),
            sketch: hex(0x66c2ff),
            construction: hex(0xb0b0b0),
            geometry: hex(0xffffff),
            under_defined: hex(0x99d6ff),
            snap: hex(0xfff066),
            fixed: hex(0xff6464),
            dim: hex(0xffd27f),
            grid_minor: hex(0x262626),
            grid_major: hex(0x4d4d4d),
            tp_cut: hex(0x4da3ff),
            tp_plunge: hex(0x4dff88),
            tp_rapid: hex(0xffd60a),
            cube: hex(0x262626),
            cube_edge: hex(0xffffff),
            edge_w: 2.0,
            ..DARK_VP
        },
        canvas: hex(s.canvas),
        input: hex(0x141414),
        icon: hex(0xffffff),
        look: Look { card_gap: 6, card_radius: 8, radius: 6, window_radius: 8, shadow: 0, card_stroke: true, body: 13.5, small: 12.0, heading: 17.0, interact_h: 30.0, row_h: 30.0, tree_sel: TreeSel::Outline, ..CLASSIC_LOOK },
    });

    // Blueprint: engineering blue with white linework; technical monospace headings.
    let s = Seeds {
        dark: true,
        bg: 0x0a2142,
        panel: 0x0f2c55,
        panel_2: 0x173a6b,
        border: 0x2a5089,
        text: 0xeef4ff,
        muted: 0xa9c0e0,
        accent: 0x8fd6ff,
        ok: 0x7be0a0,
        error: 0xff8f87,
        canvas: 0x081a35,
    };
    t.push(Theme {
        id: "blueprint",
        name: "Blueprint",
        blurb: "Engineering blue with white linework and monospace headings; parts drawn as pale shapes on a blueprint grid.",
        dark: true,
        partner: "mono",
        pal: palette(&s),
        vp: ViewPalette {
            background: hex(0x1d4f91),
            background_2: hex(0x173f77),
            body: hex(0xc9dbf2),
            edge: hex(0x0a2142),
            hover: hex(0xff7ae0),
            picked: hex(0xffe14d),
            plane: hex(0x9cc3ee),
            sketch: hex(0xffffff),
            construction: hex(0x9cb6d8),
            geometry: hex(0xffffff),
            under_defined: hex(0xbfe4ff),
            preview: hex(0x8ff0d8),
            snap: hex(0xffe14d),
            fixed: hex(0xff8f87),
            dim: hex(0xffd88a),
            grid_minor: hex(0x2759a0),
            grid_major: hex(0x3a6fb8),
            axis_x: hex(0xff7a7a),
            axis_y: hex(0x7be0a0),
            axis_z: hex(0xd9ecff),
            tp_cut: hex(0x9be7ff),
            tp_plunge: hex(0x7be0a0),
            tp_rapid: hex(0xffe14d),
            cube: hex(0x2a5f9e),
            cube_edge: hex(0xbcd6f5),
            edge_w: 1.4,
        },
        canvas: hex(s.canvas),
        input: hex(0x0a2142),
        icon: hex(0xd6e6ff),
        look: Look { card_gap: 6, card_radius: 3, radius: 3, window_radius: 4, shadow: 70, heading_font: Font::Hack, accent_tree_icons: true, tree_sel: TreeSel::Outline, ..CLASSIC_LOOK },
    });

    // Mono: flat white and greys, one red accent; no cards, panels divided by hairlines.
    let s = Seeds {
        dark: false,
        bg: 0xffffff,
        panel: 0xffffff,
        panel_2: 0xf2f2f2,
        border: 0xdedede,
        text: 0x111111,
        muted: 0x616161,
        accent: 0xd12e1e,
        ok: 0x23793d,
        error: 0xb3261e,
        canvas: 0xffffff,
    };
    let mut pal = palette(&s);
    // errors are told apart from the accent by an icon and wording, and by a darker red
    pal.error_soft = hex(0x9c1c15);
    t.push(Theme {
        id: "mono",
        name: "Mono",
        blurb: "Minimal and flat: white, greys and one red accent, no cards or shadows, hairline dividers.",
        dark: false,
        partner: "blueprint",
        pal,
        vp: ViewPalette {
            background: hex(0xf6f6f6),
            background_2: hex(0xf6f6f6),
            body: hex(0xc2c2c2),
            edge: hex(0x111111),
            hover: hex(0xf2a10c),
            picked: hex(0x7b3fe4),
            plane: hex(0xb0b0b0),
            sketch: hex(0x1d63c9),
            construction: hex(0x9a9a9a),
            geometry: hex(0x111111),
            under_defined: hex(0x4b8ae6),
            grid_minor: hex(0xececec),
            grid_major: hex(0xd6d6d6),
            cube: hex(0xf2f2f2),
            cube_edge: hex(0x9a9a9a),
            ..LIGHT_VP
        },
        canvas: hex(s.canvas),
        input: hex(0xf2f2f2),
        icon: hex(0x111111),
        look: Look { card_gap: 0, card_radius: 0, radius: 2, window_radius: 4, shadow: 0, card_stroke: true, tree_sel: TreeSel::Bar, ..CLASSIC_LOOK },
    });

    // Machine shop: amber on charcoal like a machine controller; square corners, monospace headings.
    let s = Seeds {
        dark: true,
        bg: 0x141413,
        panel: 0x201f1d,
        panel_2: 0x2b2926,
        border: 0x3b3833,
        text: 0xf2ebde,
        muted: 0xaaa190,
        accent: 0xffb000,
        ok: 0x9ccc65,
        error: 0xff5b4a,
        canvas: 0x121211,
    };
    t.push(Theme {
        id: "machine-shop",
        name: "Machine Shop",
        blurb: "Amber on charcoal like a machine controller: square corners, monospace headings, steel-grey parts.",
        dark: true,
        partner: "soft",
        pal: palette(&s),
        vp: ViewPalette {
            background: hex(0x34322e),
            background_2: hex(0x181716),
            body: hex(0x9ea4aa),
            edge: hex(0x0c0c0b),
            hover: hex(0x4fc3f7),
            picked: hex(0xffb000),
            plane: hex(0x8c8270),
            sketch: hex(0x4fc3f7),
            construction: hex(0x8a8476),
            geometry: hex(0xf2ebde),
            under_defined: hex(0x9ad8f7),
            snap: hex(0xfff176),
            dim: hex(0xffcc80),
            grid_minor: hex(0x2d2b28),
            grid_major: hex(0x423f3a),
            tp_cut: hex(0x5aa0ff),
            cube: hex(0x3e3b36),
            cube_edge: hex(0x8f877a),
            ..DARK_VP
        },
        canvas: hex(s.canvas),
        input: hex(0x141413),
        icon: hex(0xe8d9b8),
        look: Look { card_gap: 6, card_radius: 2, radius: 2, window_radius: 2, shadow: 100, heading_font: Font::Hack, tree_sel: TreeSel::Bar, ..CLASSIC_LOOK },
    });

    // Soft: rounded and airy, larger text and spacing, a periwinkle accent.
    let s = Seeds {
        dark: false,
        bg: 0xffffff,
        panel: 0xffffff,
        panel_2: 0xf2f3fa,
        border: 0xe3e5f0,
        text: 0x252938,
        muted: 0x5d6378,
        accent: 0x4f5bd5,
        ok: 0x1d8a5b,
        error: 0xd0414b,
        canvas: 0xeceef6,
    };
    t.push(Theme {
        id: "soft",
        name: "Soft",
        blurb: "Rounded and airy: big radii, more spacing, larger text and a periwinkle accent.",
        dark: false,
        partner: "machine-shop",
        pal: palette(&s),
        vp: ViewPalette {
            background: hex(0xffffff),
            background_2: hex(0xe7e9f6),
            body: hex(0x9da7c9),
            edge: hex(0x2b3150),
            hover: hex(0xff9f43),
            picked: hex(0x00a3e0),
            sketch: hex(0x4f5bd5),
            under_defined: hex(0x7d88f0),
            grid_minor: hex(0xedeef7),
            grid_major: hex(0xdadcec),
            cube: hex(0xf2f3fa),
            cube_edge: hex(0xa3a8c3),
            ..LIGHT_VP
        },
        canvas: hex(s.canvas),
        input: hex(0xf3f4fa),
        icon: hex(0x3a4058),
        look: Look {
            card_gap: 12,
            card_radius: 20,
            radius: 12,
            window_radius: 20,
            shadow: 20,
            item_spacing: [8.0, 7.0],
            button_padding: [10.0, 6.0],
            interact_h: 32.0,
            row_h: 32.0,
            body: 13.5,
            small: 11.5,
            heading: 17.0,
            accent_tree_icons: true,
            ..CLASSIC_LOOK
        },
    });

    // Compact: the classic colours, packed for small screens and laptops.
    t.push(Theme {
        id: "compact",
        name: "Compact",
        blurb: "Classic Light colours packed tight for small screens: smaller text, rows and gaps.",
        dark: false,
        partner: "classic-dark",
        pal: LIGHT_PAL,
        vp: LIGHT_VP,
        canvas: hex(0xe3e6ea),
        input: hex(0xf3f4f6),
        icon: LIGHT_PAL.text,
        look: Look {
            card_gap: 3,
            card_radius: 6,
            radius: 4,
            window_radius: 6,
            shadow: 16,
            item_spacing: [4.0, 3.0],
            button_padding: [4.0, 2.0],
            interact_h: 22.0,
            row_h: 21.0,
            body: 11.5,
            small: 10.0,
            heading: 14.0,
            ..CLASSIC_LOOK
        },
    });
    t
}

static CUR: AtomicUsize = AtomicUsize::new(0);
/// The last theme used of the other mode (light/dark), for the sun/moon button.
static OTHER: AtomicUsize = AtomicUsize::new(1);

pub fn themes() -> &'static [Theme] {
    &THEMES
}

pub fn current() -> &'static Theme {
    &THEMES[CUR.load(Ordering::Relaxed)]
}

pub fn current_index() -> usize {
    CUR.load(Ordering::Relaxed)
}

pub fn index_of(id: &str) -> Option<usize> {
    THEMES.iter().position(|t| t.id.eq_ignore_ascii_case(id))
}

pub fn is_dark() -> bool {
    current().dark
}

pub fn pal() -> &'static Palette {
    &current().pal
}

pub fn vpal() -> &'static ViewPalette {
    &current().vp
}

pub fn look() -> &'static Look {
    &current().look
}

macro_rules! getters {
    ($src:ident: $($f:ident),*) => { $(pub fn $f() -> Color32 { $src().$f })* };
}
getters!(pal: bg, panel, panel_2, border, text, muted, accent, ok_green, error, error_soft, finish, active_text, toast, toast_err, toast_err_border, header, tabbar, window, label_bg, sel_fill, active_fill, active_stroke, rollbar);

/// Viewport palette.
pub mod vp {
    use super::vpal;
    use egui::Color32;
    getters!(vpal: background, background_2, body, edge, hover, picked, plane, sketch, construction, geometry, under_defined, preview, snap, fixed, dim, grid_minor, grid_major, axis_x, axis_y, axis_z, tp_cut, tp_plunge, tp_rapid, cube, cube_edge);
    pub fn edge_w() -> f32 {
        vpal().edge_w
    }
}

/// Amber for warnings (built with problems), readable on light and dark panels.
pub fn warn() -> Color32 {
    if is_dark() { hex(0xe0a83a) } else { hex(0xb26a00) }
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

pub fn to_rgba(c: Color32, a: f32) -> [f32; 4] {
    [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, a]
}

/// Panels are cards floating on the canvas, with this gap around them.
pub fn card_gap() -> i8 {
    look().card_gap
}

pub fn card_radius() -> u8 {
    look().card_radius
}

/// Corner radius of buttons, fields and tree rows.
pub fn radius() -> u8 {
    look().radius
}

/// Behind the panel cards.
pub fn canvas() -> Color32 {
    current().canvas
}

/// Toolbar and menu icons.
pub fn icon() -> Color32 {
    current().icon
}

/// A panel drawn as a card: rounded, with a soft shadow (or an outline), inset from its neighbours by the card gap.
pub fn card(fill: Color32, inner: egui::Margin) -> egui::Frame {
    let l = look();
    let f = egui::Frame::new().fill(fill).inner_margin(inner).outer_margin(egui::Margin::same(l.card_gap)).corner_radius(l.card_radius).shadow(card_shadow());
    if l.card_stroke { f.stroke(Stroke::new(1.0, border())) } else { f }
}

pub fn card_shadow() -> egui::Shadow {
    egui::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(look().shadow) }
}

/// Round the corners of a flush area (the viewport) by painting the canvas over them.
pub fn round_corners(painter: &egui::Painter, rect: egui::Rect, r: f32) {
    use std::f32::consts::{FRAC_PI_2, PI};
    if r <= 0.0 {
        if look().card_stroke {
            painter.rect_stroke(rect, 0.0, Stroke::new(1.0, border()), egui::StrokeKind::Inside);
        }
        return;
    }
    let col = canvas();
    let mut m = egui::Mesh::default();
    let n = 8;
    for (corner, centre, a0) in [
        (rect.left_top(), rect.left_top() + egui::vec2(r, r), PI),
        (rect.right_top(), rect.right_top() + egui::vec2(-r, r), 1.5 * PI),
        (rect.right_bottom(), rect.right_bottom() + egui::vec2(-r, -r), 0.0),
        (rect.left_bottom(), rect.left_bottom() + egui::vec2(r, -r), FRAC_PI_2),
    ] {
        let base = m.vertices.len() as u32;
        m.colored_vertex(corner, col);
        for i in 0..=n {
            let a = a0 + FRAC_PI_2 * i as f32 / n as f32;
            m.colored_vertex(centre + r * egui::vec2(a.cos(), a.sin()), col);
        }
        for i in 0..n {
            m.add_triangle(base, base + 1 + i, base + 2 + i);
        }
    }
    painter.add(m);
    if look().card_stroke {
        painter.rect_stroke(rect, r, Stroke::new(1.0, border()), egui::StrokeKind::Inside);
    }
}

/// Switch to theme `i` (an index into `themes()`) and restyle egui.
/// The previous theme is remembered for the sun/moon button when its mode differs.
pub fn set_theme(ctx: &egui::Context, i: usize) {
    let i = i.min(THEMES.len() - 1);
    let old = CUR.swap(i, Ordering::Relaxed);
    if THEMES[old].dark != THEMES[i].dark {
        OTHER.store(old, Ordering::Relaxed);
    } else if THEMES[OTHER.load(Ordering::Relaxed)].dark == THEMES[i].dark {
        OTHER.store(index_of(THEMES[i].partner).unwrap_or(0), Ordering::Relaxed);
    }
    install_fonts(ctx);
    apply(ctx);
}

/// The theme the sun/moon button goes to: the last one used of the other mode, or the partner.
pub fn other_mode() -> usize {
    let o = OTHER.load(Ordering::Relaxed);
    if THEMES[o].dark != is_dark() { o } else { index_of(current().partner).unwrap_or(0) }
}

/// Switch between light and dark: to the other mode's theme when `dark` differs from the current one.
pub fn set_dark(ctx: &egui::Context, dark: bool) {
    if dark != is_dark() {
        set_theme(ctx, other_mode());
    } else {
        apply(ctx);
    }
}

/// Load the saved theme: `CAD_THEME=<id>|dark|light` wins, then the preferences file
/// (`~/.config/cad-rust-app/theme`: the theme's id, then the other mode's on a second line;
/// older files say just `dark` or `light`); Classic Light by default.
pub fn load_pref(ctx: &egui::Context) {
    let parse = |t: &str| -> Option<usize> {
        match t.trim().to_ascii_lowercase().as_str() {
            "dark" => index_of("classic-dark"),
            "light" => index_of("classic-light"),
            id => index_of(id),
        }
    };
    let file = pref_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let mut lines = file.lines();
    let saved = lines.next().and_then(parse);
    let other = lines.next().and_then(parse);
    let cur = std::env::var("CAD_THEME").ok().and_then(|t| parse(&t)).or(saved).unwrap_or(0);
    CUR.store(cur, Ordering::Relaxed);
    let other = other.filter(|&o| THEMES[o].dark != THEMES[cur].dark).or_else(|| index_of(THEMES[cur].partner)).unwrap_or(0);
    OTHER.store(other, Ordering::Relaxed);
    install_fonts(ctx);
    apply(ctx);
}

pub fn save_pref() {
    if let Some(p) = pref_path() {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, format!("{}\n{}\n", current().id, THEMES[other_mode()].id));
    }
}

fn pref_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
    Some(base.join("cad-rust-app").join("theme"))
}

/// The UI fonts for the current theme: its body font (Inter Regular, Ubuntu Light or Hack) as
/// the proportional family and its heading font as the `medium()` family, with egui's bundled
/// fonts kept as fallbacks for symbols.
pub fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut f = FontDefinitions::default();
    f.font_data.insert("inter".into(), std::sync::Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf"))));
    f.font_data.insert("inter-medium".into(), std::sync::Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-Medium.ttf"))));
    let fallbacks = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let l = look();
    let key = |font: Font, heading: bool| match font {
        Font::Inter if heading => "inter-medium",
        Font::Inter => "inter",
        Font::Ubuntu => "Ubuntu-Light",
        Font::Hack => "Hack",
    };
    let family = |first: &str| -> Vec<String> { std::iter::once(first.to_string()).chain(fallbacks.iter().filter(|k| k.as_str() != first).cloned()).collect() };
    f.families.insert(FontFamily::Proportional, family(key(l.font, false)));
    f.families.insert(FontFamily::Name("medium".into()), family(key(l.heading_font, true)));
    ctx.set_fonts(f);
}

/// The heading font (Inter Medium by default), for titles and the document name.
pub fn medium() -> egui::FontFamily {
    egui::FontFamily::Name("medium".into())
}

/// Body text size of the current theme.
pub fn body_size() -> f32 {
    look().body
}

/// Background of text fields and combo boxes.
pub fn input_fill() -> Color32 {
    current().input
}

/// Behind a hovered button: a light accent tint, visible on panels and toolbar chips alike.
pub fn hover_fill() -> Color32 {
    let p = pal();
    lerp(p.panel_2, p.accent, if is_dark() { 0.20 } else { 0.12 })
}

/// Outline of a hovered button.
pub fn hover_stroke() -> Color32 {
    let p = pal();
    lerp(p.border, p.accent, 0.55)
}

/// Make combo boxes in `ui` look like filled input fields rather than flat buttons.
pub fn field_style(ui: &mut egui::Ui) {
    let w = &mut ui.visuals_mut().widgets;
    w.inactive.weak_bg_fill = input_fill();
    w.hovered.weak_bg_fill = lerp(input_fill(), text(), 0.05);
}

pub fn apply(ctx: &egui::Context) {
    let p = pal();
    let l = look();
    let dark = is_dark();
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.muted);
    v.panel_fill = p.panel;
    v.window_fill = p.window;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(l.window_radius);
    v.menu_corner_radius = CornerRadius::same(l.radius);
    // inputs are filled, not outlined; focus draws the accent ring
    let input = input_fill();
    v.extreme_bg_color = input;
    v.text_edit_bg_color = Some(input);
    v.faint_bg_color = p.panel_2;
    v.code_bg_color = p.panel_2;
    v.selection.bg_fill = alpha(p.accent, if dark { 0x45 } else { 0x38 });
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;
    let shadow = if l.card_stroke && l.shadow == 0 { if dark { 60 } else { 18 } } else if dark { 110 } else { 28 };
    v.window_shadow = egui::Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(shadow) };
    v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(shadow) };
    v.striped = false;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;

    let r = CornerRadius::same(l.radius);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    // separators stay faint; the cards and the canvas between them do the dividing
    w.noninteractive.bg_stroke = Stroke::new(1.0, if l.card_gap == 0 { p.border } else { lerp(p.border, p.panel, 0.55) });
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = r;
    w.inactive.bg_fill = lerp(p.panel_2, p.text, if dark { 0.03 } else { 0.025 });
    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = p.panel_2;
    // a hovered button is tinted and outlined, so it stands out on a panel and on a toolbar chip
    w.hovered.weak_bg_fill = hover_fill();
    w.hovered.bg_stroke = Stroke::new(1.0, hover_stroke());
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;
    w.active.bg_fill = lerp(p.panel_2, p.text, if dark { 0.06 } else { 0.03 });
    w.active.weak_bg_fill = lerp(p.panel_2, p.accent, if dark { 0.30 } else { 0.20 });
    w.active.bg_stroke = Stroke::new(1.0, hover_stroke());
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;
    w.open.bg_fill = p.panel_2;
    w.open.weak_bg_fill = p.panel_2;
    w.open.bg_stroke = Stroke::NONE;
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = r;
    let theme = if dark { egui::Theme::Dark } else { egui::Theme::Light };
    ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    ctx.set_visuals_of(theme, v);

    ctx.style_mut_of(theme, |s| {
        s.spacing.item_spacing = egui::vec2(l.item_spacing[0], l.item_spacing[1]);
        // tooltips come up quickly once the pointer rests on a tool
        s.interaction.tooltip_delay = 0.25;
        s.spacing.button_padding = egui::vec2(l.button_padding[0], l.button_padding[1]);
        s.spacing.interact_size.y = l.interact_h;
        s.spacing.menu_margin = egui::Margin::same(6);
        s.spacing.window_margin = egui::Margin::same(10);
        s.spacing.combo_width = 120.0;
        s.spacing.icon_width = 14.0;
        s.spacing.icon_width_inner = 8.0;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        use egui::{FontId, TextStyle};
        s.text_styles.insert(TextStyle::Heading, FontId::new(l.heading, medium()));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(l.body));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(l.body));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(l.small));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(l.body - 0.5));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! check {
        ($e:ident, $c:expr, $($f:tt)*) => {
            if !$c {
                $e.push(format!($($f)*));
            }
        };
    }

    /// WCAG relative luminance.
    fn lum(c: Color32) -> f64 {
        let ch = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    }

    pub fn contrast(a: Color32, b: Color32) -> f64 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Rough perceptual distance (redmean) between two colours, 0 to ~765.
    fn dist(a: Color32, b: Color32) -> f64 {
        let rm = (a.r() as f64 + b.r() as f64) / 2.0;
        let (dr, dg, db) = (a.r() as f64 - b.r() as f64, a.g() as f64 - b.g() as f64, a.b() as f64 - b.b() as f64);
        ((2.0 + rm / 256.0) * dr * dr + 4.0 * dg * dg + (2.0 + (255.0 - rm) / 256.0) * db * db).sqrt()
    }

    #[test]
    fn ids_unique_and_partners_exist() {
        let t = themes();
        for (i, a) in t.iter().enumerate() {
            assert!(t.iter().skip(i + 1).all(|b| b.id != a.id), "{} twice", a.id);
            let p = index_of(a.partner).unwrap_or_else(|| panic!("{}: no partner {}", a.id, a.partner));
            assert_ne!(t[p].dark, a.dark, "{}: partner {} is the same mode", a.id, a.partner);
        }
        assert_eq!(t[0].id, "classic-light", "the default stays first");
    }

    #[test]
    fn text_is_readable() {
        let mut errs: Vec<String> = vec![];
        for t in themes() {
            let p = &t.pal;
            for (what, bg) in [("panel", p.panel), ("panel_2", p.panel_2), ("canvas", t.canvas), ("input", t.input)] {
                let c = contrast(p.text, bg);
                check!(errs, c >= 7.0, "{}: text on {what} {c:.2}", t.id);
                let c = contrast(p.muted, bg);
                // muted text sits on panels and inputs; on panel_2 (hover, chips) large-text AA is enough
                // (Classic Light's grey canvas falls a little short, 4.3:1; kept as it is today)
                let need = if what == "panel_2" { 3.0 } else if what == "canvas" && (t.id == "classic-light" || t.id == "compact") { 4.25 } else { 4.5 };
                check!(errs, c >= need, "{}: muted on {what} {c:.2}", t.id);
            }
            for (what, c) in [("accent", p.accent), ("error", p.error), ("ok", p.ok_green), ("active_text", p.active_text)] {
                let k = contrast(c, p.panel);
                check!(errs, k >= 3.0, "{}: {what} on panel {k:.2}", t.id);
            }
            check!(errs, contrast(p.error_soft, p.panel) >= 4.5, "{}: error text on panel {:.2}", t.id, contrast(p.error_soft, p.panel));
            check!(errs, contrast(t.icon, p.panel) >= 4.5, "{}: icons on panel", t.id);
        }
        assert!(errs.is_empty(), "\n{}", errs.join("\n"));
    }

    #[test]
    fn cad_states_distinguishable() {
        let mut errs: Vec<String> = vec![];
        for t in themes() {
            let v = &t.vp;
            let bgs = [v.background, v.background_2];
            // selection, hover, sketch and edges must stand out from the background and the body
            for (what, c) in [("picked", v.picked), ("hover", v.hover), ("sketch", v.sketch), ("geometry", v.geometry), ("fixed", v.fixed)] {
                for bg in bgs {
                    let k = contrast(c, bg).max(dist(c, bg) / 100.0);
                    check!(errs, k >= 1.8, "{}: {what} vs background {k:.2}", t.id);
                }
            }
            check!(errs, contrast(v.edge, v.body) >= 2.5, "{}: edge vs body {:.2}", t.id, contrast(v.edge, v.body));
            for (what, c) in [("picked", v.picked), ("hover", v.hover)] {
                check!(errs, dist(c, v.body) >= 150.0, "{}: {what} vs body {:.0}", t.id, dist(c, v.body));
            }
            let pairs = [("picked/hover", v.picked, v.hover), ("picked/error", v.picked, t.pal.error), ("hover/error", v.hover, t.pal.error), ("sketch/picked", v.sketch, v.picked), ("cut/plunge", v.tp_cut, v.tp_plunge), ("cut/rapid", v.tp_cut, v.tp_rapid), ("plunge/rapid", v.tp_plunge, v.tp_rapid)];
            for (what, a, b) in pairs {
                // sketch lines are thin and picked items glow, so those two may sit closer
                let need = if what == "sketch/picked" { 80.0 } else { 120.0 };
                check!(errs, dist(a, b) >= need, "{}: {what} too close ({:.0})", t.id, dist(a, b));
            }
            for (what, c) in [("cut", v.tp_cut), ("plunge", v.tp_plunge), ("rapid", v.tp_rapid)] {
                for bg in bgs {
                    check!(errs, dist(c, bg) >= 150.0, "{}: toolpath {what} vs background {:.0}", t.id, dist(c, bg));
                }
            }
            // suppressed rows are faded text; they must still read as text
            let faded = lerp(t.pal.panel, t.pal.text, 0.6);
            check!(errs, contrast(faded, t.pal.panel) >= 3.0, "{}: suppressed row {:.2}", t.id, contrast(faded, t.pal.panel));
        }
        assert!(errs.is_empty(), "\n{}", errs.join("\n"));
    }
}
