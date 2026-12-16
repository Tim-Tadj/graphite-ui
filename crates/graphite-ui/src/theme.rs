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
use gpui_kit::{App, SharedString, Subscription, Window, px};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::rc::Rc;
mod palette;
#[cfg(test)]
mod tests;
pub use self::palette::*;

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
        panel_header: 28.,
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
        /// The right-aligned gutter of a tree row, such as a page number.
        gutter: 44.,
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
        /// The narrowest a document tab shrinks before its strip scrolls.
        tab_min: 64.,
        /// The width of the tab that follows the cursor while one is dragged.
        tab_drag: 120.,
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Panel geometry at density `Regular` and a `ui_scale` of 1, for layouts
/// that need the numbers; each is read from [`Metrics::DEFAULT`].
pub mod panel {
    use super::Metrics;

    /// `s8`: the side inset of headers, bodies and rows.
    pub const PAD_X: f32 = Metrics::DEFAULT.s8;
    /// `panel_header`.
    pub const HEADER_H: f32 = Metrics::DEFAULT.panel_header;
    /// A `control` with `s2` above and below, as in `panel_toolbar`.
    pub const TOOLBAR_H: f32 = Metrics::DEFAULT.control + 2. * Metrics::DEFAULT.s2;
    /// `row`.
    pub const ROW_H: f32 = Metrics::DEFAULT.row;
    /// `status_bar`.
    pub const FOOTER_H: f32 = Metrics::DEFAULT.status_bar;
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
    /// `s8`, around a `panel_body`; follows density.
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
                padding: dense(p.padding, m.s8),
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
