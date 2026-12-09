//! Design tokens, the layered palette and its projection into the Kit theme.
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, SharedString, px, rgb};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

pub const TITLE: f32 = 15.;
pub const BODY: f32 = 13.;
pub const SMALL: f32 = 11.5;
pub const MONO: f32 = 12.;

pub const CONTROL: f32 = 28.;
pub const CONTROL_SM: f32 = 24.;
pub const ROW: f32 = 28.;
pub const ROW_TWO: f32 = 40.;
pub const TOP_BAR: f32 = 40.;
pub const PAGE_BAR: f32 = 44.;
pub const PANEL_HEADER: f32 = 36.;
pub const STATUS_BAR: f32 = 24.;
pub const ICON: f32 = 16.;
pub const ICON_MD: f32 = 20.;
pub const ICON_SM: f32 = 14.;
pub const ICON_LG: f32 = 32.;
pub const FORM_LABEL: f32 = 200.;

pub const S2: f32 = 2.;
pub const S4: f32 = 4.;
pub const S6: f32 = 6.;
pub const S8: f32 = 8.;
pub const S12: f32 = 12.;
pub const S16: f32 = 16.;

pub const RADIUS: f32 = 5.;
pub const PANEL_RADIUS: f32 = 6.;
pub const DISABLED: f32 = 0.45;

const TINT: f32 = 0.14;
const TONE_TEXT: f32 = 0.3;
const STRIPE: f32 = 0.04;
const KIT_TEXT_SCALE: f32 = 0.875;
/// Opacity of the black scrim behind modal dialogs, light and dark.
const SCRIM: [f32; 2] = [0.28, 0.5];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Copy)]
pub struct ToneColors {
    pub solid: Hsla,
    pub text: Hsla,
    pub tint: Hsla,
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub surface: Hsla,
    pub sunken: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub selected: Hsla,
    pub row_selected: Hsla,
    pub row_inactive: Hsla,
    pub row_stripe: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_active: Hsla,
    pub on_accent: Hsla,
    pub danger_hover: Hsla,
    pub danger_active: Hsla,
    pub neutral: ToneColors,
    pub info: ToneColors,
    pub success: ToneColors,
    pub warning: ToneColors,
    pub danger: ToneColors,
}

/// The hand-picked colours one palette is derived from, as `0xRRGGBB`.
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
}

impl PaletteSource {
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
    };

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
    };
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
        }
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

/// The colours and monospace families an application chooses with [`install`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeSpec {
    pub light: PaletteSource,
    pub dark: PaletteSource,
    /// In preference order: the first one installed is used, else the last.
    pub mono_families: &'static [&'static str],
}

impl Default for ThemeSpec {
    fn default() -> Self {
        Self {
            light: PaletteSource::LIGHT,
            dark: PaletteSource::DARK,
            mono_families: &MONO_FAMILIES,
        }
    }
}

struct Installed {
    palettes: [Palette; 2],
    mono_families: &'static [&'static str],
}

impl Installed {
    fn new(spec: ThemeSpec) -> Self {
        Self {
            palettes: [Palette::new(&spec.light), Palette::new(&spec.dark)],
            mono_families: spec.mono_families,
        }
    }
    fn fallback_mono(&self) -> &'static str {
        self.mono_families.last().unwrap_or(&MONO_FAMILIES[1])
    }
}

static IS_DARK: AtomicBool = AtomicBool::new(false);
static INSTALLED: OnceLock<Installed> = OnceLock::new();
static MONO_FAMILY: OnceLock<SharedString> = OnceLock::new();
const MONO_FAMILIES: [&str; 2] = ["Cascadia Mono", "Consolas"];

/// Replace the default palettes and monospace families. Call it before the
/// first [`palette`] or [`apply`], which settle on the defaults; a later call
/// changes nothing and returns `false`.
pub fn install(spec: ThemeSpec) -> bool {
    INSTALLED.set(Installed::new(spec)).is_ok()
}

fn installed() -> &'static Installed {
    INSTALLED.get_or_init(|| Installed::new(ThemeSpec::default()))
}

pub fn is_dark() -> bool {
    IS_DARK.load(Ordering::Relaxed)
}

pub fn palette() -> &'static Palette {
    &installed().palettes[usize::from(is_dark())]
}

pub fn mono_family() -> SharedString {
    MONO_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| installed().fallback_mono().into())
}

/// Switch the Kit theme, then project the palette onto its semantic colours.
pub fn apply(dark: bool, cx: &mut App) {
    IS_DARK.store(dark, Ordering::Relaxed);
    let mono = MONO_FAMILY
        .get_or_init(|| {
            let theme = installed();
            let fonts = cx.text_system().all_font_names();
            theme
                .mono_families
                .iter()
                .copied()
                .find(|name| fonts.iter().any(|font| font == name))
                .unwrap_or(theme.fallback_mono())
                .into()
        })
        .clone();
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let p = *palette();
    Theme::update(cx, |theme| {
        // Kit text is 0.875rem; this rem makes it land on BODY exactly.
        theme.font_size = px(BODY / KIT_TEXT_SCALE);
        theme.mono_font_size = px(MONO);
        theme.mono_font_family = mono;
        theme.radius = px(RADIUS);
        theme.radius_lg = px(PANEL_RADIUS);
        theme.focus_ring = true;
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
        c.overlay = gpui_kit::hsla(0., 0., 0., SCRIM[usize::from(dark)]);
        c.popover = p.surface;
        c.popover_foreground = p.text;
        c.sidebar = p.surface;
        c.sidebar_foreground = p.text;
        c.sidebar_border = p.border;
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
    });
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
        for (theme, source) in [
            ("light", PaletteSource::LIGHT),
            ("dark", PaletteSource::DARK),
        ] {
            let p = Palette::new(&source);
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
            for (name, fg, bg, minimum) in pairs {
                let ratio = contrast(fg, bg);
                assert!(ratio >= minimum, "{theme} {name}: {ratio:.2} < {minimum}");
            }
        }
    }
}
