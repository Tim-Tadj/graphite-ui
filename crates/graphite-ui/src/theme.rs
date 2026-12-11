//! Design tokens (palette, metrics, typography), the active theme and its
//! projection into the Kit theme.
//!
//! The active theme is resolved at run time and read through [`palette`],
//! [`metrics`] and [`typography`] while elements are built. GPUI builds and
//! paints on one thread, so the resolved theme lives in a thread-local slot:
//! the accessors stay free functions, and [`scope`] swaps that slot around a
//! subtree, or a window around its own draw.
use crate::motion::{self, Motion};
use crate::scroll::ScrollbarStyle;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, SharedString, Subscription, Window, px, rgb};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::rc::Rc;

mod file;
mod scope;

pub use file::{ThemeFileError, load, parse, save, to_toml, watch_dir};
pub(crate) use scope::init;
pub use scope::{Scoped, clear_window, scope, set_window};

const TINT: f32 = 0.14;
const TONE_TEXT: f32 = 0.3;
const STRIPE: f32 = 0.04;
const KIT_TEXT_SCALE: f32 = 0.875;
const MONO_FAMILIES: [&str; 2] = ["Cascadia Mono", "Consolas"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToneColors {
    #[serde(with = "color")]
    pub solid: Hsla,
    #[serde(with = "color")]
    pub text: Hsla,
    #[serde(with = "color")]
    pub tint: Hsla,
}

/// Opacities applied over palette colours.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alpha {
    pub disabled: f32,
    /// A disabled checkbox, which the Kit already mutes.
    pub disabled_checkbox: f32,
    /// The accent glow around a focused control.
    pub focus_ring: f32,
    /// The border of a banner, over its tone colour.
    pub tone_border: f32,
    /// Matched text in a filtered row, over the accent.
    pub mark: f32,
    /// The drop target in a tree, over the accent.
    pub drop: f32,
    /// The countdown bar of a toast, over the accent.
    pub countdown: f32,
    /// The black scrim behind modal dialogs.
    pub scrim: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    #[serde(with = "color")]
    pub background: Hsla,
    #[serde(with = "color")]
    pub surface: Hsla,
    #[serde(with = "color")]
    pub sunken: Hsla,
    #[serde(with = "color")]
    pub hover: Hsla,
    #[serde(with = "color")]
    pub pressed: Hsla,
    #[serde(with = "color")]
    pub selected: Hsla,
    #[serde(with = "color")]
    pub row_selected: Hsla,
    #[serde(with = "color")]
    pub row_inactive: Hsla,
    #[serde(with = "color")]
    pub row_stripe: Hsla,
    #[serde(with = "color")]
    pub border: Hsla,
    #[serde(with = "color")]
    pub border_strong: Hsla,
    #[serde(with = "color")]
    pub text: Hsla,
    #[serde(with = "color")]
    pub muted: Hsla,
    #[serde(with = "color")]
    pub faint: Hsla,
    #[serde(with = "color")]
    pub accent: Hsla,
    #[serde(with = "color")]
    pub accent_hover: Hsla,
    #[serde(with = "color")]
    pub accent_active: Hsla,
    #[serde(with = "color")]
    pub on_accent: Hsla,
    #[serde(with = "color")]
    pub danger_hover: Hsla,
    #[serde(with = "color")]
    pub danger_active: Hsla,
    pub neutral: ToneColors,
    pub info: ToneColors,
    pub success: ToneColors,
    pub warning: ToneColors,
    pub danger: ToneColors,
    pub alpha: Alpha,
}

/// The few colours a whole palette is derived from, as `0xRRGGBB`. Each seed
/// gives its roles their hue and colourfulness; the lightness of every role is
/// fixed, so derived palettes keep the default contrast. Theme files write
/// them as `"#rrggbb"`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Seeds {
    #[serde(with = "hex")]
    pub accent: u32,
    #[serde(with = "hex")]
    pub neutral: u32,
    #[serde(with = "hex")]
    pub info: u32,
    #[serde(with = "hex")]
    pub success: u32,
    #[serde(with = "hex")]
    pub warning: u32,
    #[serde(with = "hex")]
    pub danger: u32,
}

impl Seeds {
    pub const DEFAULT: Self = Self {
        accent: 0x2a67ad,
        neutral: 0x5c6370,
        info: 0x2a67ad,
        success: 0x237a46,
        warning: 0x9b5c10,
        danger: 0xb2313c,
    };
}

impl Default for Seeds {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The colours one palette is built from, as `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaletteSource {
    pub background: u32,
    pub surface: u32,
    pub sunken: u32,
    pub hover: u32,
    pub selected: u32,
    /// The fill of selected rows while their list has focus.
    pub row_selected: u32,
    /// The fill of selected rows while focus is elsewhere.
    pub row_inactive: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub muted: u32,
    pub faint: u32,
    /// Rest, hover and active.
    pub accent: [u32; 3],
    pub on_accent: u32,
    /// Info, success, warning and danger.
    pub tones: [u32; 4],
    /// The opacity of the scrim behind modal dialogs.
    pub scrim: f32,
}

impl PaletteSource {
    /// The light palette of [`Seeds::DEFAULT`], and the lightness of every role.
    pub const LIGHT: Self = Self {
        background: 0xf3f4f6,
        surface: 0xffffff,
        sunken: 0xf7f8fa,
        hover: 0xeef0f3,
        selected: 0xe2ecf9,
        row_selected: 0xcbe3ff,
        row_inactive: 0xe3e5e9,
        border: 0xe1e4e9,
        border_strong: 0xc8cdd5,
        text: 0x1c1f23,
        muted: 0x5c6370,
        faint: 0x8b929e,
        accent: [0x2a67ad, 0x22558d, 0x1e4e82],
        on_accent: 0xffffff,
        tones: [0x2a67ad, 0x237a46, 0x9b5c10, 0xb2313c],
        scrim: 0.28,
    };

    /// The dark palette of [`Seeds::DEFAULT`], and the lightness of every role.
    pub const DARK: Self = Self {
        background: 0x161718,
        surface: 0x1e1f21,
        sunken: 0x19191b,
        hover: 0x2a2c2f,
        selected: 0x22364e,
        row_selected: 0x183b6a,
        row_inactive: 0x34363a,
        border: 0x2d2f33,
        border_strong: 0x3e4146,
        text: 0xe4e5e7,
        muted: 0xa2a6ad,
        faint: 0x71757c,
        accent: [0x5a96d7, 0x78ade4, 0x3c7cc1],
        on_accent: 0x0b1420,
        tones: [0x5a96d7, 0x58a674, 0xd69e4c, 0xcf5b62],
        scrim: 0.5,
    };

    /// The light palette of [`Contrast::High`]: black text, dark borders.
    pub const LIGHT_HIGH_CONTRAST: Self = Self {
        background: 0xffffff,
        surface: 0xffffff,
        sunken: 0xf2f2f2,
        hover: 0xe3e3e3,
        selected: 0xd3e3fd,
        row_selected: 0xb3d1ff,
        row_inactive: 0xd9d9d9,
        border: 0x5c5c5c,
        border_strong: 0x1a1a1a,
        text: 0x000000,
        muted: 0x262626,
        faint: 0x4d4d4d,
        accent: [0x003e99, 0x002f75, 0x00245c],
        on_accent: 0xffffff,
        tones: [0x003e99, 0x005c29, 0x703c00, 0x9e0012],
        scrim: 0.5,
    };

    /// The dark palette of [`Contrast::High`]: white text, light borders.
    pub const DARK_HIGH_CONTRAST: Self = Self {
        background: 0x000000,
        surface: 0x000000,
        sunken: 0x0d0d0d,
        hover: 0x262626,
        selected: 0x0b2e5c,
        row_selected: 0x0f3a73,
        row_inactive: 0x333333,
        border: 0xa6a6a6,
        border_strong: 0xe6e6e6,
        text: 0xffffff,
        muted: 0xe6e6e6,
        faint: 0xbfbfbf,
        accent: [0x7cc0ff, 0xa8d5ff, 0x5aaaf5],
        on_accent: 0x000000,
        tones: [0x7cc0ff, 0x6fdc8c, 0xffc561, 0xff8f8f],
        scrim: 0.6,
    };

    /// The light or dark palette for `seeds`: each role of the default palette
    /// moved with the change from [`Seeds::DEFAULT`] to its seed.
    pub fn from_seeds(seeds: &Seeds, dark: bool) -> Self {
        let base = if dark { Self::DARK } else { Self::LIGHT };
        let d = Seeds::DEFAULT;
        let neutral = |role| retint(role, d.neutral, seeds.neutral);
        let accent = |role| retint(role, d.accent, seeds.accent);
        let [info, success, warning, danger] = base.tones;
        Self {
            background: neutral(base.background),
            surface: neutral(base.surface),
            sunken: neutral(base.sunken),
            hover: neutral(base.hover),
            selected: accent(base.selected),
            row_selected: accent(base.row_selected),
            row_inactive: neutral(base.row_inactive),
            border: neutral(base.border),
            border_strong: neutral(base.border_strong),
            text: neutral(base.text),
            muted: neutral(base.muted),
            faint: neutral(base.faint),
            accent: base.accent.map(accent),
            on_accent: accent(base.on_accent),
            tones: [
                retint(info, d.info, seeds.info),
                retint(success, d.success, seeds.success),
                retint(warning, d.warning, seeds.warning),
                retint(danger, d.danger, seeds.danger),
            ],
            scrim: base.scrim,
        }
    }
}

fn to_hsl(hex: u32) -> [f64; 3] {
    let [r, g, b] = [16, 8, 0].map(|shift| f64::from((hex >> shift) & 0xff) / 255.);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.;
    let d = max - min;
    if d == 0. {
        return [0., 0., l];
    }
    let s = d / (1. - (2. * l - 1.).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    [h * 60., s, l]
}

fn from_hsl([h, s, l]: [f64; 3]) -> u32 {
    let c = (1. - (2. * l - 1.).abs()) * s;
    let x = c * (1. - ((h / 60.).rem_euclid(2.) - 1.).abs());
    let (r, g, b) = match (h.rem_euclid(360.) / 60.) as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = l - c / 2.;
    [r, g, b]
        .map(|v| ((v + m) * 255.).round().clamp(0., 255.) as u32)
        .into_iter()
        .fold(0, |hex, v| hex << 8 | v)
}

/// `role` with the hue shift and saturation ratio that turn `from` into `to`.
fn retint(role: u32, from: u32, to: u32) -> u32 {
    if from == to {
        return role;
    }
    let ([rh, rs, rl], [fh, fs, _], [th, ts, _]) = (to_hsl(role), to_hsl(from), to_hsl(to));
    let s = if fs > 0. { rs * ts / fs } else { ts };
    from_hsl([rh + th - fh, s.clamp(0., 1.), rl])
}

fn mix(base: Rgba, over: Rgba, amount: f32) -> Rgba {
    let channel = |a: f32, b: f32| a + (b - a) * amount;
    Rgba {
        r: channel(base.r, over.r),
        g: channel(base.g, over.g),
        b: channel(base.b, over.b),
        a: 1.,
    }
}

impl Palette {
    pub fn new(s: &PaletteSource) -> Self {
        let (surface, text) = (rgb(s.surface), rgb(s.text));
        let tone = |hex: u32| ToneColors {
            solid: rgb(hex).into(),
            text: mix(rgb(hex), text, TONE_TEXT).into(),
            tint: mix(surface, rgb(hex), TINT).into(),
        };
        let danger = rgb(s.tones[3]);
        Self {
            background: rgb(s.background).into(),
            surface: surface.into(),
            sunken: rgb(s.sunken).into(),
            hover: rgb(s.hover).into(),
            pressed: mix(rgb(s.hover), text, 0.08).into(),
            selected: rgb(s.selected).into(),
            row_selected: rgb(s.row_selected).into(),
            row_inactive: rgb(s.row_inactive).into(),
            row_stripe: mix(surface, text, STRIPE).into(),
            border: rgb(s.border).into(),
            border_strong: rgb(s.border_strong).into(),
            text: text.into(),
            muted: rgb(s.muted).into(),
            faint: rgb(s.faint).into(),
            accent: rgb(s.accent[0]).into(),
            accent_hover: rgb(s.accent[1]).into(),
            accent_active: rgb(s.accent[2]).into(),
            on_accent: rgb(s.on_accent).into(),
            danger_hover: mix(danger, text, 0.18).into(),
            danger_active: mix(danger, text, 0.3).into(),
            neutral: ToneColors {
                solid: rgb(s.faint).into(),
                text: rgb(s.muted).into(),
                tint: rgb(s.hover).into(),
            },
            info: tone(s.tones[0]),
            success: tone(s.tones[1]),
            warning: tone(s.tones[2]),
            danger: tone(s.tones[3]),
            alpha: Alpha {
                disabled: 0.45,
                disabled_checkbox: 0.65,
                focus_ring: 0.35,
                tone_border: 0.35,
                mark: 0.16,
                drop: 0.12,
                countdown: 0.6,
                scrim: s.scrim,
            },
        }
    }

    /// The built-in high-contrast palette: borders as strong as text allows,
    /// and focus rings and banner borders drawn solid.
    pub fn high_contrast(dark: bool) -> Self {
        let mut palette = Self::new(&if dark {
            PaletteSource::DARK_HIGH_CONTRAST
        } else {
            PaletteSource::LIGHT_HIGH_CONTRAST
        });
        palette.alpha.focus_ring = 1.;
        palette.alpha.tone_border = 1.;
        palette
    }

    pub fn tone(&self, tone: Tone) -> ToneColors {
        match tone {
            Tone::Neutral => self.neutral,
            Tone::Info => self.info,
            Tone::Success => self.success,
            Tone::Warning => self.warning,
            Tone::Danger => self.danger,
        }
    }
}

macro_rules! metrics {
    (
        dense { $($(#[$da:meta])* $d:ident: $dv:expr,)* }
        fixed { $($(#[$fa:meta])* $f:ident: $fv:expr,)* }
    ) => {
        /// Sizes in pixels at a `ui_scale` of 1. Heights and spacing above
        /// `icon` follow [`Density`] too.
        #[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct Metrics {
            $($(#[$da])* pub $d: f32,)*
            $($(#[$fa])* pub $f: f32,)*
        }

        impl Metrics {
            pub const DEFAULT: Self = Self { $($d: $dv,)* $($f: $fv,)* };

            fn resolve(mut self, density: Density, scale: f32) -> Self {
                let density = density.factor();
                $(self.$d = (self.$d * density).round() * scale;)*
                $(self.$f *= scale;)*
                self
            }
        }
    };
}

metrics! {
    dense {
        control: 28.,
        control_sm: 24.,
        row: 28.,
        row_two: 40.,
        top_bar: 40.,
        page_bar: 44.,
        panel_header: 36.,
        status_bar: 24.,
        section_band: 24.,
        s2: 2.,
        s4: 4.,
        s6: 6.,
        s8: 8.,
        s12: 12.,
        s16: 16.,
    }
    fixed {
        icon: 16.,
        icon_md: 20.,
        icon_sm: 14.,
        icon_lg: 32.,
        form_label: 200.,
        radius: 5.,
        panel_radius: 6.,
        segment_inset: 2.,
        tab_indicator: 2.,
        palette_width: 520.,
        palette_top: 96.,
        large_button_min: 52.,
        key: 18.,
        fact_label: 96.,
        skeleton_line: 10.,
        error_icon: 12.,
        index_column: 20.,
        empty_icon: 24.,
        log_row: 18.,
        stepper: 18.,
        stepper_chevron: 10.,
        number_width: 120.,
        readout: 48.,
        toast_travel: 12.,
        toast_edge: 3.,
        toast_countdown: 2.,
        grip: 12.,
        tool_window_min_width: 200.,
        tool_window_min_height: 120.,
        /// How much of a tool window stays on screen when dragged off it.
        keep_visible: 48.,
        fill_min_height: 240.,
        sheet_width: 380.,
        /// The width below which a window is [`Breakpoint::Compact`](crate::Breakpoint).
        compact_width: 720.,
        /// The width from which a window is [`Breakpoint::Wide`](crate::Breakpoint).
        wide_width: 1200.,
        /// The expanded width of a [`Sidebar`](crate::Sidebar).
        sidebar: 208.,
        row_bar: 2.,
        check_box: 20.,
        check_mark: 12.,
        chevron: 20.,
        chevron_icon: 12.,
        badge: 20.,
        status_chip: 18.,
        progress_bar: 4.,
        badge_icon: 12.,
        column_width: 120.,
        column_min: 48.,
        resize_handle: 5.,
        header_divider: 14.,
        sort_icon: 12.,
        tag_chip: 20.,
        tag_inset: 3.,
        tag_remove: 10.,
        tag_entry_min: 96.,
        indent: 16.,
        name_column: 168.,
        drop_line: 2.,
        task_bar: 64.,
        task_popover: 320.,
        /// The thickness of a horizontal [`Ruler`](crate::Ruler).
        ruler: 20.,
        /// The width of a vertical [`Ruler`](crate::Ruler), whose labels are level.
        ruler_wide: 44.,
        ruler_tick: 5.,
        /// The widest a document tab grows before its title is cut short.
        tab_max: 200.,
        /// The width of the tab that follows the cursor while one is dragged.
        tab_drag: 120.,
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Font sizes and line heights in pixels at a `ui_scale` of 1, and the
/// interface and monospace families.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Typography {
    pub title: f32,
    pub body: f32,
    pub small: f32,
    pub mono: f32,
    pub title_line: f32,
    pub body_line: f32,
    pub small_line: f32,
    /// The line of a ribbon group's label.
    pub label_line: f32,
    pub stat_value: f32,
    pub stat_line: f32,
    /// Segoe UI's ink sits below the middle of its line box; single lines are
    /// moved by this so they read as centred beside icons and inside controls.
    pub ink_lift: f32,
    /// In preference order: the first one installed is used, else the last.
    #[serde(with = "families")]
    pub mono_families: &'static [&'static str],
    /// The interface font in preference order: the first one installed is
    /// used, else the Kit's system font. Empty keeps the system font.
    #[serde(with = "families")]
    pub ui_families: &'static [&'static str],
}

impl Typography {
    pub const DEFAULT: Self = Self {
        title: 15.,
        body: 13.,
        small: 11.5,
        mono: 12.,
        title_line: 20.,
        body_line: 18.,
        small_line: 16.,
        label_line: 16.,
        stat_value: 22.,
        stat_line: 28.,
        ink_lift: -1.,
        mono_families: &MONO_FAMILIES,
        ui_families: &[],
    };

    fn resolve(self, scale: f32) -> Self {
        Self {
            title: self.title * scale,
            body: self.body * scale,
            small: self.small * scale,
            mono: self.mono * scale,
            title_line: self.title_line * scale,
            body_line: self.body_line * scale,
            small_line: self.small_line * scale,
            label_line: self.label_line * scale,
            stat_value: self.stat_value * scale,
            stat_line: self.stat_line * scale,
            ink_lift: self.ink_lift * scale,
            mono_families: self.mono_families,
            ui_families: self.ui_families,
        }
    }
}

impl Default for Typography {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How much room controls, rows and spacing take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Regular,
    Comfortable,
}

impl Density {
    fn factor(self) -> f32 {
        match self {
            Self::Compact => 0.85,
            Self::Regular => 1.,
            Self::Comfortable => 1.15,
        }
    }
}

/// Light, dark, or whichever the operating system uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub fn from_dark(dark: bool) -> Self {
        if dark { Self::Dark } else { Self::Light }
    }
}

/// Standard colours, or the built-in high-contrast palettes in place of
/// `light` and `dark`. GPUI does not report the operating system's
/// high-contrast setting, so the application chooses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Contrast {
    #[default]
    Standard,
    High,
}

/// Sizes of one component in pixels at a `ui_scale` of 1. `None` follows the
/// metric named on each field; [`components`] gives them resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    default,
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de> + Default")
)]
pub struct ButtonTokens<T = Option<f32>> {
    /// `radius`.
    pub radius: T,
    /// `control`, for regular buttons and icon buttons; follows density.
    pub height: T,
    /// `s12`, the side inset of a regular button; follows density.
    pub padding: T,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    default,
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de> + Default")
)]
pub struct PanelTokens<T = Option<f32>> {
    /// `panel_radius`.
    pub radius: T,
    /// `s12`, around a `panel_body`; follows density.
    pub padding: T,
    /// `panel_header`; follows density.
    pub header: T,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    default,
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de> + Default")
)]
pub struct TableTokens<T = Option<f32>> {
    /// `row`, for body and header rows; follows density.
    pub row: T,
}

/// Per-component looks that override the shared metrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    default,
    deny_unknown_fields,
    bound(deserialize = "T: Deserialize<'de> + Default")
)]
pub struct ComponentTokens<T = Option<f32>> {
    pub button: ButtonTokens<T>,
    pub panel: PanelTokens<T>,
    pub table: TableTokens<T>,
    /// Every scrolling component's bars, unless the component sets its own.
    pub scrollbar: ScrollbarStyle,
}

impl ComponentTokens {
    fn resolve(&self, m: &Metrics, density: Density, scale: f32) -> ComponentTokens<f32> {
        let dense =
            |v: Option<f32>, metric| v.map_or(metric, |v| (v * density.factor()).round() * scale);
        let fixed = |v: Option<f32>, metric| v.map_or(metric, |v| v * scale);
        let (b, p, t) = (self.button, self.panel, self.table);
        ComponentTokens {
            button: ButtonTokens {
                radius: fixed(b.radius, m.radius),
                height: dense(b.height, m.control),
                padding: dense(b.padding, m.s12),
            },
            panel: PanelTokens {
                radius: fixed(p.radius, m.panel_radius),
                padding: dense(p.padding, m.s12),
                header: dense(p.header, m.panel_header),
            },
            table: TableTokens {
                row: dense(t.row, m.row),
            },
            scrollbar: self.scrollbar,
        }
    }
}

/// Everything a theme is made of; change any field and pass it to [`set`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSpec {
    pub light: Palette,
    pub dark: Palette,
    pub metrics: Metrics,
    pub typography: Typography,
    /// Durations, curves and who decides on reduced motion.
    pub motion: Motion,
    pub density: Density,
    /// Multiplies every size, font and line.
    pub ui_scale: f32,
    pub appearance: Appearance,
    pub contrast: Contrast,
    pub components: ComponentTokens,
}

impl ThemeSpec {
    /// The default theme with both palettes derived from `seeds`.
    pub fn from_seeds(seeds: Seeds) -> Self {
        Self {
            light: Palette::new(&PaletteSource::from_seeds(&seeds, false)),
            dark: Palette::new(&PaletteSource::from_seeds(&seeds, true)),
            metrics: Metrics::DEFAULT,
            typography: Typography::DEFAULT,
            motion: Motion::default(),
            density: Density::Regular,
            ui_scale: 1.,
            appearance: Appearance::System,
            contrast: Contrast::Standard,
            components: ComponentTokens::default(),
        }
    }
}

impl Default for ThemeSpec {
    fn default() -> Self {
        Self::from_seeds(Seeds::DEFAULT)
    }
}

/// The spec in force and the tokens resolved from it.
struct Active {
    spec: ThemeSpec,
    dark: bool,
    palette: Palette,
    metrics: Metrics,
    typography: Typography,
    components: ComponentTokens<f32>,
    mono_family: SharedString,
    ui_family: SharedString,
}

impl Active {
    /// `spec` resolved against the installed fonts; `dark` is used when its
    /// appearance follows the system.
    fn resolve(spec: ThemeSpec, dark: bool) -> Self {
        let dark = match spec.appearance {
            Appearance::System => dark,
            appearance => appearance == Appearance::Dark,
        };
        let typography = spec.typography.resolve(spec.ui_scale);
        let metrics = spec.metrics.resolve(spec.density, spec.ui_scale);
        let (mono, ui) = FONTS.with(|fonts| {
            let fonts = fonts.borrow();
            (
                fonts.pick(typography.mono_families),
                fonts.pick(typography.ui_families),
            )
        });
        let fallback_mono = typography.mono_families.last().unwrap_or(&MONO_FAMILIES[1]);
        Self {
            dark,
            palette: match (spec.contrast, dark) {
                (Contrast::High, dark) => Palette::high_contrast(dark),
                (Contrast::Standard, true) => spec.dark,
                (Contrast::Standard, false) => spec.light,
            },
            components: spec
                .components
                .resolve(&metrics, spec.density, spec.ui_scale),
            metrics,
            mono_family: mono.unwrap_or_else(|| SharedString::new_static(fallback_mono)),
            ui_family: ui.unwrap_or_else(|| FONTS.with(|fonts| fonts.borrow().system.clone())),
            typography,
            spec,
        }
    }
}

/// The installed font families, and the Kit's own interface font, as of the
/// last [`set`].
struct Fonts {
    installed: Vec<String>,
    system: SharedString,
}

impl Fonts {
    fn pick(&self, families: &[&'static str]) -> Option<SharedString> {
        families
            .iter()
            .find(|name| self.installed.iter().any(|font| font == *name))
            .map(|name| SharedString::new_static(name))
    }
}

thread_local! {
    static ACTIVE: RefCell<Rc<Active>> =
        RefCell::new(Rc::new(Active::resolve(ThemeSpec::default(), false)));
    static FONTS: RefCell<Fonts> = const { RefCell::new(Fonts {
        installed: Vec::new(),
        system: SharedString::new_static(".SystemUIFont"),
    }) };
}

fn read<T>(f: impl FnOnce(&Active) -> T) -> T {
    ACTIVE.with(|active| f(&active.borrow()))
}

pub fn palette() -> Palette {
    read(|a| a.palette)
}

pub fn metrics() -> Metrics {
    read(|a| a.metrics)
}

pub fn typography() -> Typography {
    read(|a| a.typography)
}

/// The per-component sizes, resolved against metrics, density and scale.
pub fn components() -> ComponentTokens<f32> {
    read(|a| a.components)
}

pub fn motion() -> Motion {
    read(|a| a.spec.motion)
}

pub fn is_dark() -> bool {
    read(|a| a.dark)
}

pub fn mono_family() -> SharedString {
    read(|a| a.mono_family.clone())
}

/// The interface font family in force.
pub fn ui_family() -> SharedString {
    read(|a| a.ui_family.clone())
}

/// The spec in force, to change and pass back to [`set`].
pub fn spec() -> ThemeSpec {
    read(|a| a.spec)
}

/// Make `spec` the theme and project it onto the Kit theme, refreshing every
/// window. [`crate::init`] sets the default, which follows the system.
pub fn set(spec: ThemeSpec, cx: &mut App) {
    apply(spec, None, cx);
}

/// Change the active spec in place, as [`set`] does.
pub fn update(cx: &mut App, edit: impl FnOnce(&mut ThemeSpec)) {
    let mut spec = spec();
    edit(&mut spec);
    set(spec, cx);
}

pub fn set_appearance(appearance: Appearance, cx: &mut App) {
    update(cx, |spec| spec.appearance = appearance);
}

/// Keep [`Appearance::System`] in step with `window`'s appearance while the
/// returned subscription lives.
pub fn follow_system(window: &Window) -> Subscription {
    window.observe_window_appearance(|window, cx| {
        let spec = spec();
        if spec.appearance == Appearance::System {
            apply(spec, Some(window), cx);
        }
    })
}

fn apply(spec: ThemeSpec, window: Option<&mut Window>, cx: &mut App) {
    // Unset visibility hands the Kit's scrollbar mode back to the system.
    let visibility = |spec: &ThemeSpec| spec.components.scrollbar.visibility;
    if visibility(&spec).is_none() && read(|a| visibility(&a.spec)).is_some() {
        Theme::sync_scrollbar_appearance(cx);
    }
    match spec.appearance {
        Appearance::System => Theme::sync_system_appearance(window, cx),
        Appearance::Light => Theme::change(ThemeMode::Light, window, cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, window, cx),
    }
    motion::apply(spec.motion.reduce, cx);
    let installed = cx.text_system().all_font_names();
    FONTS.with(|fonts| {
        let mut fonts = fonts.borrow_mut();
        // The Kit's family before any theme names one is its system font.
        if fonts.installed.is_empty() {
            fonts.system = Theme::global(cx).font_family.clone();
        }
        fonts.installed = installed;
    });
    let active = Rc::new(Active::resolve(spec, Theme::global(cx).is_dark()));
    ACTIVE.with(|slot| *slot.borrow_mut() = active.clone());
    Theme::update(cx, |theme| project(theme, &active));
}

/// The Kit rem that makes Kit text, 0.875rem, land on the body size exactly.
fn kit_rem(t: &Typography) -> f32 {
    t.body / KIT_TEXT_SCALE
}

/// Writes the resolved tokens over the Kit theme's.
fn project(theme: &mut Theme, a: &Active) {
    let (p, m, t) = (a.palette, a.metrics, a.typography);
    theme.font_family = a.ui_family.clone();
    theme.mono_font_family = a.mono_family.clone();
    theme.font_size = px(kit_rem(&t));
    theme.mono_font_size = px(t.mono);
    theme.radius = px(m.radius);
    theme.radius_lg = px(m.panel_radius);
    theme.focus_ring = true;
    a.spec.motion.project(&mut theme.motion);
    if let Some(visibility) = a.spec.components.scrollbar.visibility {
        theme.scrollbar_mode = visibility.into();
    }
    theme.sheet.margin_top = px(0.);
    let c = &mut theme.colors;
    c.background = p.surface;
    c.foreground = p.text;
    c.border = p.border;
    c.input = p.border_strong;
    c.caret = p.accent;
    c.ring = p.accent;
    c.selection = p.selected;
    c.muted = p.hover;
    c.muted_foreground = p.muted;
    c.accent = p.hover;
    c.accent_foreground = p.text;
    c.secondary = p.hover;
    c.secondary_foreground = p.text;
    c.secondary_hover = p.pressed;
    c.secondary_active = p.selected;
    c.list = p.surface;
    c.list_even = p.surface;
    c.list_hover = p.hover;
    c.list_active = p.selected;
    c.list_active_border = p.accent;
    c.button = p.surface;
    c.button_foreground = p.text;
    c.button_hover = p.hover;
    c.button_active = p.pressed;
    c.primary = p.accent;
    c.primary_foreground = p.on_accent;
    c.primary_hover = p.accent_hover;
    c.primary_active = p.accent_active;
    c.button_primary = p.accent;
    c.button_primary_foreground = p.on_accent;
    c.button_primary_hover = p.accent_hover;
    c.button_primary_active = p.accent_active;
    c.danger = p.danger.solid;
    c.danger_foreground = p.on_accent;
    c.danger_hover = p.danger_hover;
    c.danger_active = p.danger_active;
    c.button_danger = p.danger.solid;
    c.button_danger_foreground = p.on_accent;
    c.button_danger_hover = p.danger_hover;
    c.button_danger_active = p.danger_active;
    c.success = p.success.solid;
    c.warning = p.warning.solid;
    c.info = p.info.solid;
    c.overlay = gpui_kit::hsla(0., 0., 0., p.alpha.scrim);
    c.popover = p.surface;
    c.popover_foreground = p.text;
    c.sidebar = p.surface;
    c.sidebar_foreground = p.text;
    c.sidebar_border = p.border;
    c.sidebar_accent = p.hover;
    c.sidebar_accent_foreground = p.text;
    c.status_bar = p.surface;
    c.status_bar_border = p.border;
    c.title_bar = p.surface;
    c.title_bar_border = p.border;
    c.scrollbar = p.surface.opacity(0.);
    c.scrollbar_thumb = p.border_strong;
    c.scrollbar_thumb_hover = p.faint;
    c.switch = p.border_strong;
    c.switch_thumb = p.surface;
    c.progress_bar = p.accent;
    c.slider_bar = p.accent;
    c.slider_thumb = p.surface;
    c.skeleton = p.pressed;
    c.chart_1 = p.accent;
    c.chart_2 = p.success.text;
    c.chart_3 = p.warning.text;
    c.chart_4 = p.danger.text;
    c.chart_5 = p.faint;
    c.chart_grid = p.border;
    c.link = p.accent;
    c.link_hover = p.accent_hover;
    c.link_active = p.accent_active;
}

/// Colours exactly as `{ h, s, l, a }`, or read from `"#rrggbb"` or
/// `"#rrggbbaa"` in a theme file.
mod color {
    use gpui_kit::{Hsla, Rgba};
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Exact {
        h: f32,
        s: f32,
        l: f32,
        a: f32,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Hex(String),
        Exact(Exact),
    }

    pub fn serialize<S: Serializer>(c: &Hsla, s: S) -> Result<S::Ok, S::Error> {
        let (h, s_, l, a) = (c.h, c.s, c.l, c.a);
        Exact { h, s: s_, l, a }.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Hsla, D::Error> {
        match Written::deserialize(d)? {
            Written::Exact(Exact { h, s, l, a }) => Ok(Hsla { h, s, l, a }),
            Written::Hex(text) => parse(&text)
                .ok_or_else(|| D::Error::custom(format!("`{text}` is not #rrggbb or #rrggbbaa"))),
        }
    }

    pub fn parse(text: &str) -> Option<Hsla> {
        let digits = text.strip_prefix('#')?;
        let value = u32::from_str_radix(digits, 16).ok()?;
        match digits.len() {
            6 => Some(gpui_kit::rgb(value).into()),
            8 => Some(gpui_kit::rgba(value).into()),
            _ => None,
        }
    }

    pub fn hex(c: Hsla) -> String {
        let c = Rgba::from(c);
        let byte = |v: f32| (v * 255.).round().clamp(0., 255.) as u8;
        let [r, g, b, a] = [c.r, c.g, c.b, c.a].map(byte);
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }
}

/// Seeds as `"#rrggbb"`.
mod hex {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &u32, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("#{value:06x}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let text = String::deserialize(d)?;
        text.strip_prefix('#')
            .filter(|digits| digits.len() == 6)
            .and_then(|digits| u32::from_str_radix(digits, 16).ok())
            .ok_or_else(|| D::Error::custom(format!("`{text}` is not #rrggbb")))
    }
}

/// Font family lists. Families read from files are kept for the life of the
/// program, once per distinct list, so the spec stays `Copy`.
mod families {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Mutex;

    static KNOWN: Mutex<Vec<&'static [&'static str]>> = Mutex::new(Vec::new());

    pub fn serialize<S: Serializer>(names: &&[&str], s: S) -> Result<S::Ok, S::Error> {
        names.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<&'static [&'static str], D::Error> {
        let names = Vec::<String>::deserialize(d)?;
        let mut known = KNOWN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(found) = known.iter().find(|list| list.iter().eq(names.iter())) {
            return Ok(found);
        }
        let list: &'static [&'static str] =
            Vec::leak(names.into_iter().map(|name| &*String::leak(name)).collect());
        known.push(list);
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Hsla) -> f32 {
        let c = Rgba::from(color);
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_pairs_meet_contrast_targets() {
        for (theme, p, high) in [
            ("light", Palette::new(&PaletteSource::LIGHT), false),
            ("dark", Palette::new(&PaletteSource::DARK), false),
            ("high light", Palette::high_contrast(false), true),
            ("high dark", Palette::high_contrast(true), true),
        ] {
            let mut pairs = vec![
                ("on accent", p.on_accent, p.accent, 4.5),
                ("on accent hover", p.on_accent, p.accent_hover, 4.5),
                ("on danger", p.on_accent, p.danger.solid, 4.5),
                ("accent on surface", p.accent, p.surface, 4.5),
                ("faint on surface", p.faint, p.surface, 3.0),
                ("cursor on selected row", p.accent, p.row_selected, 3.0),
                ("danger on surface", p.danger.solid, p.surface, 3.0),
            ];
            for (name, ground) in [
                ("background", p.background),
                ("surface", p.surface),
                ("sunken", p.sunken),
                ("hover", p.hover),
                ("pressed", p.pressed),
                ("selected", p.selected),
                ("selected row", p.row_selected),
                ("inactive selected row", p.row_inactive),
                ("striped row", p.row_stripe),
            ] {
                pairs.push((name, p.text, ground, 4.5));
                pairs.push((name, p.muted, ground, 4.5));
            }
            for tone in [
                Tone::Neutral,
                Tone::Info,
                Tone::Success,
                Tone::Warning,
                Tone::Danger,
            ] {
                let colors = p.tone(tone);
                pairs.push(("tone text on tint", colors.text, colors.tint, 4.5));
                pairs.push(("tone text on surface", colors.text, p.surface, 4.5));
                pairs.push(("tone solid on surface", colors.solid, p.surface, 3.0));
            }
            if high {
                pairs.push(("text on surface", p.text, p.surface, 7.0));
                pairs.push(("muted on surface", p.muted, p.surface, 7.0));
                pairs.push(("border on surface", p.border, p.surface, 3.0));
                pairs.push(("border on hover", p.border, p.hover, 3.0));
                pairs.push(("focus ring on surface", p.accent, p.surface, 3.0));
            }
            for (name, fg, bg, minimum) in pairs {
                let ratio = contrast(fg, bg);
                assert!(ratio >= minimum, "{theme} {name}: {ratio:.2} < {minimum}");
            }
        }
    }

    #[test]
    fn seeds_derive_palettes() {
        let purple = Seeds {
            accent: 0x7a3fb0,
            ..Seeds::DEFAULT
        };
        for (name, seeds, dark, check) in [
            ("default light", Seeds::DEFAULT, false, PaletteSource::LIGHT),
            ("default dark", Seeds::DEFAULT, true, PaletteSource::DARK),
            ("purple light", purple, false, PaletteSource::LIGHT),
            ("purple dark", purple, true, PaletteSource::DARK),
        ] {
            let derived = PaletteSource::from_seeds(&seeds, dark);
            let neutrals = |s: &PaletteSource| (s.background, s.surface, s.border, s.text, s.tones);
            assert_eq!(neutrals(&derived), neutrals(&check), "{name}");
            assert_eq!(derived == check, seeds == Seeds::DEFAULT, "{name}");
            let hue = |hex| to_hsl(hex)[0];
            let shift = hue(derived.accent[0]) - hue(check.accent[0]);
            let expected = hue(seeds.accent) - hue(Seeds::DEFAULT.accent);
            assert!((shift - expected).abs() < 1., "{name}: hue moved {shift}");
        }
    }

    #[test]
    fn density_and_scale_resolve_metrics() {
        for (density, scale, control, s8, icon) in [
            (Density::Regular, 1., 28., 8., 16.),
            (Density::Compact, 1., 24., 7., 16.),
            (Density::Comfortable, 1., 32., 9., 16.),
            (Density::Regular, 1.5, 42., 12., 24.),
        ] {
            let m = Metrics::DEFAULT.resolve(density, scale);
            assert_eq!(
                (m.control, m.s8, m.icon),
                (control, s8, icon),
                "{density:?} {scale}"
            );
        }
    }

    #[test]
    fn theme_files_layer_over_a_base() {
        let d = ThemeSpec::default();
        let purple = ThemeSpec::from_seeds(Seeds {
            accent: 0x7a3fb0,
            ..Seeds::DEFAULT
        });
        let with = |edit: fn(&mut ThemeSpec)| {
            let mut spec = d;
            edit(&mut spec);
            spec
        };
        let saved = with(|s| {
            s.density = Density::Compact;
            s.metrics.radius = 3.;
            s.components.table.row = Some(22.);
            s.components.scrollbar = crate::ScrollbarStyle::classic();
            s.typography.ui_families = &["Inter"];
        });
        for (name, text, base, expected) in [
            ("empty", String::new(), d, d),
            ("empty over seeds", String::new(), purple, purple),
            (
                "one metric",
                "[metrics]
radius = 2"
                    .into(),
                d,
                with(|s| s.metrics.radius = 2.),
            ),
            (
                "integer as float",
                "ui_scale = 2".into(),
                d,
                with(|s| s.ui_scale = 2.),
            ),
            (
                "density",
                "density = \"compact\"".into(),
                d,
                with(|s| s.density = Density::Compact),
            ),
            (
                "contrast",
                "contrast = \"high\"".into(),
                d,
                with(|s| s.contrast = Contrast::High),
            ),
            (
                "seeds",
                "[seeds]
accent = \"#7a3fb0\""
                    .into(),
                d,
                purple,
            ),
            (
                "one colour",
                "[light]
accent = \"#ff0000\""
                    .into(),
                d,
                with(|s| s.light.accent = rgb(0xff0000).into()),
            ),
            (
                "component token",
                "[components.button]
radius = 0"
                    .into(),
                d,
                with(|s| s.components.button.radius = Some(0.)),
            ),
            (
                "scrollbar style",
                "[components.scrollbar]
placement = \"reserved\"
visibility = \"on_hover\""
                    .into(),
                d,
                with(|s| {
                    s.components.scrollbar.placement = Some(crate::ScrollbarPlacement::Reserved);
                    s.components.scrollbar.visibility = Some(crate::ScrollbarVisibility::OnHover);
                }),
            ),
            (
                "motion in ms",
                "[motion]
fast = 0"
                    .into(),
                d,
                with(|s| s.motion.fast = std::time::Duration::ZERO),
            ),
            ("saved file", to_toml(&saved), d, saved),
        ] {
            assert_eq!(parse(&text, base), Ok(expected), "{name}");
        }
    }

    #[test]
    fn bad_theme_files_report_errors() {
        for (name, text, mentions) in [
            ("syntax", "[metrics", ""),
            (
                "unknown key",
                "[metrics]
radiuss = 2",
                "radiuss",
            ),
            (
                "unknown section",
                "[metric]
radius = 2",
                "metric",
            ),
            (
                "wrong type",
                "[metrics]
radius = \"big\"",
                "big",
            ),
            (
                "bad colour",
                "[light]
accent = \"#zz0000\"",
                "#zz0000",
            ),
            (
                "short colour",
                "[dark]
text = \"#fff\"",
                "#fff",
            ),
            (
                "unknown seed",
                "[seeds]
brand = \"#7a3fb0\"",
                "brand",
            ),
            ("unknown density", "density = \"tiny\"", "tiny"),
        ] {
            let error = parse(text, ThemeSpec::default()).expect_err(name);
            assert!(error.message.contains(mentions), "{name}: {error}");
        }
        let missing = load("no/such/theme.toml", ThemeSpec::default()).expect_err("missing");
        assert!(missing.path.is_some(), "{missing}");
    }

    #[test]
    fn scopes_nest_and_restore() {
        let red: Hsla = rgb(0xff0000).into();
        let outer = (
            metrics().control,
            components().button.height,
            palette().accent,
        );
        scope::layered(
            |s| s.density = Density::Compact,
            || {
                assert_eq!((metrics().control, components().button.height), (24., 24.));
                scope::layered(
                    |s| {
                        s.light.accent = red;
                        s.components.button.height = Some(40.);
                    },
                    || {
                        assert_eq!(palette().accent, red, "inner accent");
                        assert_eq!(metrics().control, 24., "outer density kept");
                        assert_eq!(components().button.height, 34., "token follows density");
                    },
                );
                assert_ne!(palette().accent, red, "inner scope restored");
            },
        );
        let after = (
            metrics().control,
            components().button.height,
            palette().accent,
        );
        assert_eq!(after, outer, "outer scope restored");
    }
}
