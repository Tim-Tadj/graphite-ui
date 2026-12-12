use super::*;
use gpui_kit::{Hsla, Rgba, rgb};
use serde::{Deserialize, Serialize};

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
    /// Eight distinguishable series colours, each at least 3:1 against the
    /// surface and the background of its theme.
    #[serde(with = "categorical")]
    pub categorical: [Hsla; 8],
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
    pub categorical: [u32; 8],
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
        categorical: [
            0x2a67ad, 0xb8590f, 0x2e7d3a, 0x8f6fd6, 0x12808a, 0xb5327f, 0x6e7a12, 0x3a4756,
        ],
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
        tones: [0x5a96d7, 0x58a674, 0xd69e4c, 0xdc6b73],
        scrim: 0.5,
        categorical: [
            0x4f8fdc, 0xe8995a, 0x6cc08a, 0xb9a0f0, 0x4fc3c9, 0xe27cb4, 0xc4cc5a, 0x8496ad,
        ],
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
        categorical: Self::LIGHT.categorical,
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
        categorical: Self::DARK.categorical,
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
            categorical: base.categorical,
        }
    }
}

pub(super) fn to_hsl(hex: u32) -> [f64; 3] {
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

pub(super) fn from_hsl([h, s, l]: [f64; 3]) -> u32 {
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
pub(super) fn retint(role: u32, from: u32, to: u32) -> u32 {
    if from == to {
        return role;
    }
    let ([rh, rs, rl], [fh, fs, _], [th, ts, _]) = (to_hsl(role), to_hsl(from), to_hsl(to));
    let s = if fs > 0. { rs * ts / fs } else { ts };
    from_hsl([rh + th - fh, s.clamp(0., 1.), rl])
}

/// WCAG relative luminance of `color`, with alpha ignored.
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

/// The WCAG contrast ratio of two colours, from 1 (equal) to 21 (black on white).
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

mod categorical {
    use super::*;
    use serde::{Deserializer, Serializer};

    #[derive(Clone, Copy, Serialize, Deserialize)]
    struct Swatch(#[serde(with = "color")] Hsla);

    pub fn serialize<S: Serializer>(colors: &[Hsla; 8], s: S) -> Result<S::Ok, S::Error> {
        colors.map(Swatch).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[Hsla; 8], D::Error> {
        Ok(<[Swatch; 8]>::deserialize(d)?.map(|Swatch(color)| color))
    }
}

pub(super) fn mix(base: Rgba, over: Rgba, amount: f32) -> Rgba {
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
            categorical: s.categorical.map(|hex| rgb(hex).into()),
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
