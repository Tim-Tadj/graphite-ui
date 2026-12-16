use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::item::{EditableText, Handle, Item, PaintCx, Part, box_handles, drag_box};
use crate::paint::{Align, Baseline, Length, Paint, Path, ShapeStyle, TextStyle};
use glam::DVec2;
use graphite_ui::gpui_kit::SharedString;
use graphite_ui_view::Modifiers;
use rustybuzz::ttf_parser;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

/// The bytes of a font file and the face's index within it.
#[derive(Clone, Debug)]
pub struct FontBytes {
    pub data: Arc<Vec<u8>>,
    pub index: u32,
}

impl PartialEq for FontBytes {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data) && self.index == other.index
    }
}

/// Glyphs of one font by id, as a document that embeds its fonts gives
/// them: no shaping and no installed font is involved. Each glyph's origin
/// is on its baseline, from the run's anchor, in the units of `size`.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    pub font: FontBytes,
    /// The em size, in the coordinates the run is painted in.
    pub size: f64,
    pub paint: Paint,
    pub glyphs: Arc<[(u32, DVec2)]>,
}

impl GlyphRun {
    pub fn new(
        font: FontBytes,
        size: f64,
        paint: impl Into<Paint>,
        glyphs: impl Into<Arc<[(u32, DVec2)]>>,
    ) -> Self {
        Self {
            font,
            size,
            paint: paint.into(),
            glyphs: glyphs.into(),
        }
    }
    /// The glyphs of a shaped line, starting at its baseline.
    pub fn from_shaped(shaped: &ShapedText, paint: impl Into<Paint>) -> Self {
        let glyphs: Vec<_> = shaped
            .glyphs
            .iter()
            .map(|&(id, x)| (id, DVec2::new(x, 0.)))
            .collect();
        Self::new(shaped.font.clone(), shaped.size, paint, glyphs)
    }
    /// The outlines of its glyphs, relative to the anchor, as vector
    /// output writes them; `None` when the font does not parse.
    pub fn outlines(&self) -> Option<Path> {
        let face = ttf_parser::Face::parse(&self.font.data, self.font.index).ok()?;
        let unit = self.size / f64::from(face.units_per_em());
        let mut pen = Outline {
            path: Path::new(),
            at: DVec2::ZERO,
            unit,
        };
        for &(id, at) in self.glyphs.iter() {
            pen.at = at;
            face.outline_glyph(ttf_parser::GlyphId(id as u16), &mut pen);
        }
        Some(pen.path)
    }
}

/// Font outlines, y up in font units, to a path with y down.
struct Outline {
    path: Path,
    at: DVec2,
    unit: f64,
}

impl Outline {
    fn point(&self, x: f32, y: f32) -> DVec2 {
        self.at + DVec2::new(f64::from(x), -f64::from(y)) * self.unit
    }
}

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path = std::mem::take(&mut self.path).move_to(self.point(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path = std::mem::take(&mut self.path).line_to(self.point(x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, to) = (self.point(x1, y1), self.point(x, y));
        self.path = std::mem::take(&mut self.path).quad_to(c, to);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, to) = (self.point(x1, y1), self.point(x2, y2), self.point(x, y));
        self.path = std::mem::take(&mut self.path).cubic_to(a, b, to);
    }
    fn close(&mut self) {
        self.path = std::mem::take(&mut self.path).close();
    }
}

/// One line of text laid out in a single font, in pixels from the start of
/// the baseline.
#[derive(Clone, Debug)]
pub struct ShapedText {
    pub font: FontBytes,
    pub size: f64,
    /// Glyph ids and their pen positions along the baseline.
    pub glyphs: Vec<(u32, f64)>,
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
}

/// Shapes and measures the text that rasterisers draw: rotated labels and
/// text in a rotated view. Level text on screen is drawn by GPUI instead.
pub trait TextEngine: Send + Sync {
    /// `family` names a font; `None` or an unknown one falls back to sans-serif.
    fn shape(&self, text: &str, family: Option<&str>, size: f64) -> Option<ShapedText>;
    /// The advance of `text` laid out on one line, by byte: each cluster's
    /// at its first byte, zero elsewhere. By default each character is
    /// shaped alone, without kerning.
    fn advances(&self, text: &str, family: Option<&str>, size: f64, out: &mut Vec<f64>) {
        out.clear();
        out.resize(text.len(), 0.);
        let mut buffer = [0; 4];
        for (at, c) in text.char_indices() {
            if let Some(shaped) = self.shape(c.encode_utf8(&mut buffer), family, size) {
                out[at] = shaped.width;
            }
        }
    }
}

type Face<'a> = rustybuzz::Face<'a>;

self_cell::self_cell!(
    /// A font parsed once: parsing costs ten times the shaping of a label.
    struct Parsed {
        owner: Arc<Vec<u8>>,
        #[covariant]
        dependent: Face,
    }
);

type PlanKey = (
    rustybuzz::Direction,
    rustybuzz::Script,
    Option<rustybuzz::Language>,
);

struct Loaded {
    bytes: FontBytes,
    face: Parsed,
    /// Plans by direction, script and language: making one costs three
    /// times the shaping of a label.
    plans: RwLock<Vec<(PlanKey, Arc<rustybuzz::ShapePlan>)>>,
}

impl Loaded {
    fn plan(&self, buffer: &rustybuzz::UnicodeBuffer) -> Arc<rustybuzz::ShapePlan> {
        let key = (buffer.direction(), buffer.script(), buffer.language());
        let find = |plans: &[(PlanKey, Arc<rustybuzz::ShapePlan>)]| {
            plans
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, plan)| plan.clone())
        };
        if let Some(plan) = find(&self.plans.read().unwrap_or_else(PoisonError::into_inner)) {
            return plan;
        }
        let mut plans = self.plans.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(plan) = find(&plans) {
            return plan;
        }
        let (direction, script, language) = key.clone();
        let plan = Arc::new(rustybuzz::ShapePlan::new(
            self.face.borrow_dependent(),
            direction,
            Some(script),
            language.as_ref(),
            &[],
        ));
        plans.push((key, plan.clone()));
        plan
    }
}

/// The default engine: installed fonts and fonts the application registers,
/// shaped with kerning and ligatures.
#[derive(Default)]
pub struct SystemText {
    database: OnceLock<fontdb::Database>,
    extra: Mutex<Vec<Arc<Vec<u8>>>>,
    /// By family name, `""` for the default.
    loaded: RwLock<HashMap<String, Option<Arc<Loaded>>>>,
}

impl SystemText {
    pub fn new() -> Self {
        Self::default()
    }
    /// One engine for the process, loaded at first use: what a
    /// [`TextItem`] measures with unless it is given another.
    pub fn shared() -> Arc<dyn TextEngine> {
        static SHARED: OnceLock<Arc<SystemText>> = OnceLock::new();
        SHARED.get_or_init(|| Arc::new(Self::new())).clone()
    }
    /// Makes a font file's faces available by family name; call it before
    /// the first text is shaped.
    pub fn register(&self, data: Vec<u8>) {
        self.extra
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::new(data));
    }

    /// Whether a family of that name is installed or registered.
    pub fn has_family(&self, name: &str) -> bool {
        self.database()
            .faces()
            .any(|face| face.families.iter().any(|(family, _)| family == name))
    }

    fn database(&self) -> &fontdb::Database {
        self.database.get_or_init(|| {
            let mut database = fontdb::Database::new();
            database.load_system_fonts();
            for data in self
                .extra
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
            {
                database.load_font_source(fontdb::Source::Binary(data.clone()));
            }
            database
        })
    }

    fn font(&self, family: Option<&str>) -> Option<Arc<Loaded>> {
        let key = family.unwrap_or_default();
        let read = self.loaded.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = read.get(key) {
            return found.clone();
        }
        drop(read);
        let mut loaded = self.loaded.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = loaded.get(key) {
            return found.clone();
        }
        let database = self.database();
        let mut families = Vec::new();
        if !key.is_empty() {
            families.push(fontdb::Family::Name(key));
        }
        families.push(fontdb::Family::SansSerif);
        let query = fontdb::Query {
            families: &families,
            ..fontdb::Query::default()
        };
        let found = database
            .query(&query)
            .and_then(|id| {
                database.with_face_data(id, |data, index| FontBytes {
                    data: Arc::new(data.to_vec()),
                    index,
                })
            })
            .and_then(|bytes| {
                let face = Parsed::try_new(bytes.data.clone(), |data| {
                    Face::from_slice(data, bytes.index).ok_or(())
                })
                .ok()?;
                Some(Arc::new(Loaded {
                    bytes,
                    face,
                    plans: RwLock::default(),
                }))
            });
        loaded.insert(key.to_owned(), found.clone());
        found
    }
}

impl SystemText {
    fn shaped(
        &self,
        text: &str,
        family: Option<&str>,
        size: f64,
    ) -> Option<(Arc<Loaded>, f64, rustybuzz::GlyphBuffer)> {
        let font = self.font(family)?;
        let face = font.face.borrow_dependent();
        let unit = size / f64::from(face.units_per_em());
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let shaped = rustybuzz::shape_with_plan(face, &font.plan(&buffer), buffer);
        Some((font, unit, shaped))
    }
}

impl TextEngine for SystemText {
    fn advances(&self, text: &str, family: Option<&str>, size: f64, out: &mut Vec<f64>) {
        out.clear();
        out.resize(text.len(), 0.);
        let Some((_, unit, shaped)) = self.shaped(text, family, size) else {
            return;
        };
        for (info, position) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            if let Some(advance) = out.get_mut(info.cluster as usize) {
                *advance += f64::from(position.x_advance) * unit;
            }
        }
    }
    fn shape(&self, text: &str, family: Option<&str>, size: f64) -> Option<ShapedText> {
        let (font, unit, shaped) = self.shaped(text, family, size)?;
        let face = font.face.borrow_dependent();
        let mut pen = 0.;
        let glyphs = shaped
            .glyph_infos()
            .iter()
            .zip(shaped.glyph_positions())
            .map(|(info, position)| {
                let at = pen + f64::from(position.x_offset) * unit;
                pen += f64::from(position.x_advance) * unit;
                (info.glyph_id, at)
            })
            .collect();
        Some(ShapedText {
            size,
            glyphs,
            width: pen,
            ascent: f64::from(face.ascender()) * unit,
            descent: -f64::from(face.descender()) * unit,
            font: font.bytes.clone(),
        })
    }
}

/// How a text box sizes itself to its text, in item units. Its width
/// starts at `min_width` and grows with the longest line up to
/// `max_width`, then the text wraps; its height always fits the lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoFit {
    /// Widths of the box, padding included.
    pub min_width: f64,
    pub max_width: f64,
    /// Between the box's edge and its text on every side, border included.
    pub padding: f64,
    /// The line pitch, in text sizes.
    pub line_height: f64,
    /// The point of the box that stays put as it grows, as a fraction of
    /// its size: zero for its top left, [`Side::anchor`](crate::leader::Side::anchor)
    /// for a callout's.
    pub anchor: DVec2,
}

impl AutoFit {
    /// A box for text `size` high: 3 to 20 em wide, 0.35 em but at least
    /// 2 of padding, lines 1.2 apart, growing from its top left.
    pub fn ems(size: f64) -> Self {
        Self {
            min_width: 3. * size,
            max_width: 20. * size,
            padding: (0.35 * size).max(2.),
            line_height: 1.2,
            anchor: DVec2::ZERO,
        }
    }
    /// Whether `item` is the size auto-fit gives it, within half a unit:
    /// an auto box grows as it is typed into, any other keeps its width.
    pub fn is_auto(item: &TextItem) -> bool {
        (item.fit.width_for(item.natural) - item.rect.size().x).abs() <= 0.5
    }
    fn width_for(&self, natural: f64) -> f64 {
        (natural + 2. * self.padding).clamp(self.min_width, self.max_width.max(self.min_width))
    }
}

thread_local! {
    /// Advances of the text being laid out, kept between layouts.
    static ADVANCES: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
}

/// The width of the widest line of `text` unwrapped; trailing spaces do not count.
fn natural_width(text: &str, advances: &[f64]) -> f64 {
    let (mut widest, mut line, mut ink) = (0_f64, 0., 0.);
    for (at, c) in text.char_indices() {
        match c {
            '\n' => {
                widest = widest.max(ink);
                (line, ink) = (0., 0.);
            }
            ' ' => line += advances[at],
            _ => {
                line += advances[at];
                ink = line;
            }
        }
    }
    widest.max(ink)
}

/// Breaks `text` into lines no wider than `width` at spaces, inside a word
/// only when it is wider than a line, and at every newline. A line keeps
/// its trailing spaces, which hang past `width`.
fn wrap(text: &str, advances: &[f64], width: f64, lines: &mut Vec<Range<usize>>) {
    lines.clear();
    let mut start = 0;
    let mut line = 0.;
    // After the last run of spaces: where a line may break, and the width up to it.
    let mut space: Option<(usize, f64)> = None;
    for (at, c) in text.char_indices() {
        if c == '\n' {
            lines.push(start..at);
            (start, line, space) = (at + 1, 0., None);
            continue;
        }
        let advance = advances[at];
        if c == ' ' {
            line += advance;
            space = Some((at + 1, line));
            continue;
        }
        if line + advance > width + 1e-9 && at > start {
            match space.take() {
                Some((after, before)) => {
                    lines.push(start..after);
                    (start, line) = (after, line - before);
                }
                None => {
                    lines.push(start..at);
                    (start, line) = (at, 0.);
                }
            }
        }
        line += advance;
    }
    lines.push(start..text.len());
}

/// Text in a box that fits it: a text box, or the box of a callout or note.
/// Sized in item units, it lays out with a [`TextEngine`] so that the same
/// text and font wrap the same way everywhere.
#[derive(Clone)]
pub struct TextItem {
    text: SharedString,
    /// The anchor point, which stays put as the box grows.
    at: DVec2,
    rect: WorldRect,
    style: TextStyle,
    frame: ShapeStyle,
    fit: AutoFit,
    engine: Arc<dyn TextEngine>,
    lines: Vec<Range<usize>>,
    /// The width of its widest line unwrapped, as auto-fit sizes by.
    natural: f64,
}

impl std::fmt::Debug for TextItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextItem")
            .field("text", &self.text)
            .field("rect", &self.rect)
            .field("fit", &self.fit)
            .finish_non_exhaustive()
    }
}

impl TextItem {
    /// An auto-fit box of [`AutoFit::ems`] anchored at `at`, its top left
    /// until [`Self::auto_fit`] says otherwise; the style's size is in item
    /// units and its alignment and baseline are the box's.
    pub fn new(text: impl Into<SharedString>, at: DVec2, style: TextStyle) -> Self {
        let size = match style.size {
            Length::World(size) | Length::Pixels(size) => size,
        };
        let mut item = Self {
            text: text.into(),
            at,
            rect: WorldRect::new(at, at),
            style: style
                .size(Length::World(size))
                .align(Align::Start)
                .baseline(Baseline::Top),
            frame: ShapeStyle::default(),
            fit: AutoFit::ems(size),
            engine: SystemText::shared(),
            lines: Vec::new(),
            natural: 0.,
        };
        item.layout(None);
        item
    }
    /// Measures with `engine`, such as one holding the document's fonts.
    pub fn engine(mut self, engine: Arc<dyn TextEngine>) -> Self {
        let width = self.kept_width();
        self.engine = engine;
        self.layout(width);
        self
    }
    /// The box's fill and border.
    pub fn frame(mut self, frame: ShapeStyle) -> Self {
        self.frame = frame;
        self
    }
    /// Sizes the box by `fit` to its text about its anchor point.
    pub fn auto_fit(mut self, fit: AutoFit) -> Self {
        self.fit = fit;
        self.layout(None);
        self
    }
    /// Fixes the width; the height still fits the text.
    pub fn width(mut self, width: f64) -> Self {
        self.layout(Some(width));
        self
    }
    /// Puts the box at the top left of `rect` and fixes its width to
    /// `rect`'s, as a stored box is read; [`AutoFit::is_auto`] then says
    /// whether that is what auto-fit gives.
    pub fn in_rect(mut self, rect: WorldRect) -> Self {
        self.layout(Some(rect.size().x));
        let extent = self.rect.size();
        self.at = rect.min + self.fit.anchor * extent;
        self.rect = WorldRect::new(rect.min, rect.min + extent);
        self
    }
    /// The box with other text: an auto box refits, a fixed one keeps its
    /// width; either grows away from its anchor.
    pub fn with_text(&self, text: impl Into<SharedString>) -> Self {
        let mut item = self.clone();
        item.text = text.into();
        item.layout(self.kept_width());
        item
    }
    pub fn text(&self) -> &SharedString {
        &self.text
    }
    pub fn rect(&self) -> WorldRect {
        self.rect
    }
    pub fn fit(&self) -> &AutoFit {
        &self.fit
    }
    pub fn style(&self) -> &TextStyle {
        &self.style
    }
    /// The text of each line, trailing spaces included.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(|line| &self.text[line.clone()])
    }
    /// The point that stays put as the box grows.
    pub fn anchor_point(&self) -> DVec2 {
        self.at
    }

    fn size(&self) -> f64 {
        match self.style.size {
            Length::World(size) | Length::Pixels(size) => size,
        }
    }
    fn pitch(&self) -> f64 {
        self.fit.line_height * self.size()
    }
    /// `None` while auto-fit, else the width to keep.
    fn kept_width(&self) -> Option<f64> {
        (!AutoFit::is_auto(self)).then(|| self.rect.size().x)
    }
    /// Lays the text out at `width`, or auto-fit, keeping the anchor point.
    fn layout(&mut self, width: Option<f64>) {
        let padding = self.fit.padding;
        let size = self.size();
        let family = self.style.family.as_deref();
        let width = ADVANCES.with_borrow_mut(|advances| {
            self.engine.advances(&self.text, family, size, advances);
            self.natural = natural_width(&self.text, advances);
            let width = width
                .unwrap_or_else(|| self.fit.width_for(self.natural))
                .max(2. * padding);
            wrap(&self.text, advances, width - 2. * padding, &mut self.lines);
            width
        });
        let extent = DVec2::new(width, self.lines.len() as f64 * self.pitch() + 2. * padding);
        let min = self.at - self.fit.anchor * extent;
        self.rect = WorldRect::new(min, min + extent);
    }
}

impl Item for TextItem {
    fn bounds(&self) -> WorldRect {
        self.rect
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        painter.rect(self.rect, &self.frame);
        let start = self.rect.min + DVec2::splat(self.fit.padding);
        for (i, line) in self.lines().enumerate() {
            let line = line.trim_end();
            if !line.is_empty() {
                let at = start + DVec2::new(0., i as f64 * self.pitch());
                painter.text(SharedString::from(line.to_owned()), at, &self.style);
            }
        }
    }
    fn handles(&self) -> Vec<Handle> {
        box_handles(&self.rect)
    }
    /// A side or corner handle fixes the width; the height keeps fitting.
    fn with_handle(
        &self,
        part: Part,
        to: DVec2,
        modifiers: Modifiers,
        _speed: Option<f64>,
    ) -> Option<Arc<dyn Item>> {
        if matches!(part.0, 5 | 7) {
            return None;
        }
        let dragged = drag_box(&self.rect, part, to, modifiers)?;
        let least = 2. * self.fit.padding + self.size();
        let (left, right) = if modifiers.alt {
            let centre = self.rect.center().x;
            let width = (dragged.max.x - dragged.min.x).max(least);
            (centre - width / 2., centre + width / 2.)
        } else if matches!(part.0, 1 | 4 | 8) {
            (dragged.min.x.min(self.rect.max.x - least), self.rect.max.x)
        } else {
            (self.rect.min.x, dragged.max.x.max(self.rect.min.x + least))
        };
        let rect = WorldRect::new(
            DVec2::new(left, self.rect.min.y),
            DVec2::new(right, self.rect.max.y),
        );
        Some(Arc::new(self.clone().in_rect(rect)))
    }
    fn editable_text(&self, part: Part) -> Option<EditableText> {
        let padding = self.fit.padding;
        let width = self.rect.size().x - 2. * padding;
        Some(
            EditableText::new(
                part,
                self.text.clone(),
                self.rect.min + DVec2::splat(padding),
                self.style.clone(),
            )
            .wrap(width, self.fit.line_height, padding),
        )
    }
    fn retyped(&self, _: Part, text: &str) -> Option<Arc<dyn Item>> {
        Some(Arc::new(self.with_text(text.to_owned())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaping_kerns_pairs() {
        let text = SystemText::new();
        let Some(pair) = text.shape("AV", None, 100.) else {
            return;
        };
        let apart = |s: &str| text.shape(s, None, 100.).map_or(0., |t| t.width);
        assert!(
            pair.width < apart("A") + apart("V"),
            "AV is kerned: {} vs {}",
            pair.width,
            apart("A") + apart("V")
        );
    }

    /// Characters half a size wide and spaces a quarter: widths are exact.
    struct Mono;

    impl TextEngine for Mono {
        fn shape(&self, _: &str, _: Option<&str>, _: f64) -> Option<ShapedText> {
            None
        }
        fn advances(&self, text: &str, _: Option<&str>, size: f64, out: &mut Vec<f64>) {
            out.clear();
            out.resize(text.len(), 0.);
            for (at, c) in text.char_indices() {
                out[at] = size * if c == ' ' { 0.25 } else { 0.5 };
            }
        }
    }

    fn boxed(text: &str) -> TextItem {
        let style = TextStyle::default().size(Length::World(10.));
        TextItem::new(text, DVec2::new(100., 50.), style).engine(Arc::new(Mono))
    }

    /// UI-MK-501, 502: the width starts at 3 em and grows with the text to
    /// 20 em, then lines wrap at spaces, inside a word only when it is wider
    /// than a line; the height fits the lines 1.2 apart, with 0.35 em of
    /// padding. At size 10 a character is 5 wide and a space 2.5.
    #[test]
    fn ui_mk_501_502_auto_fit_grows_then_wraps() {
        let words = ["word"; 10].join(" ");
        let long = "x".repeat(50);
        // (name, text, width, lines)
        let cases: [(&str, &str, f64, &[&str]); 6] = [
            ("empty", "", 30., &[""]),
            ("short", "ab", 30., &["ab"]),
            ("grows", "abcdefgh", 47., &["abcdefgh"]),
            (
                "newlines",
                "a
bb",
                30.,
                &["a", "bb"],
            ),
            (
                "wraps at spaces",
                &words,
                200.,
                &["word word word word word word word word ", "word word"],
            ),
            (
                "breaks a long word",
                &long,
                200.,
                &[&long[..38], &long[38..]],
            ),
        ];
        for (name, text, width, lines) in cases {
            let item = boxed(text);
            assert_eq!(item.lines().collect::<Vec<_>>(), lines, "{name}");
            let height = lines.len() as f64 * 12. + 7.;
            assert_eq!(item.rect().size(), DVec2::new(width, height), "{name}");
            assert!(AutoFit::is_auto(&item), "{name}");
        }
        assert_eq!(AutoFit::ems(4.).padding, 2., "at least 2 of padding");
    }

    /// UI-MK-503, 504, 505, 506: a box grows away from its anchor; a
    /// dragged side fixes its width while the height fits; auto or fixed is
    /// only whether the size is what auto-fit gives, within half a unit.
    #[test]
    fn ui_mk_503_506_boxes_grow_from_their_anchor_and_keep_a_fixed_width() {
        let left = crate::leader::Side::Left.anchor();
        let right = crate::leader::Side::Right.anchor();
        let below = crate::leader::Side::Bottom.anchor();
        let at = DVec2::new(100., 50.);
        let fit = |anchor| AutoFit {
            anchor,
            ..AutoFit::ems(10.)
        };
        // (name, anchor, the box after "abcdefgh" grows from "ab")
        let cases = [
            (
                "top left",
                DVec2::ZERO,
                WorldRect::new(at, at + DVec2::new(47., 19.)),
            ),
            (
                "rightwards from a leader on the left",
                left,
                WorldRect::new(DVec2::new(100., 40.5), DVec2::new(147., 59.5)),
            ),
            (
                "leftwards",
                right,
                WorldRect::new(DVec2::new(53., 40.5), DVec2::new(100., 59.5)),
            ),
            (
                "up from a leader below",
                below,
                WorldRect::new(DVec2::new(76.5, 31.), DVec2::new(123.5, 50.)),
            ),
        ];
        for (name, anchor, grown) in cases {
            let item = boxed("ab").auto_fit(fit(anchor));
            assert_eq!(item.anchor_point(), at, "{name}");
            assert_eq!(item.with_text("abcdefgh").rect(), grown, "{name}");
        }
        let auto = boxed("ab");
        let fixed = auto.clone().width(80.);
        assert!(!AutoFit::is_auto(&fixed));
        let typed = fixed.with_text("abcdefgh abcdefgh");
        assert_eq!(typed.rect().size(), DVec2::new(80., 31.), "keeps its width");
        assert_eq!(auto.with_text("abcdefgh").rect().size().x, 47., "refits");
        let dragged = auto
            .with_handle(Part(6), DVec2::new(160., 0.), Modifiers::NONE, None)
            .unwrap();
        assert_eq!(
            dragged.bounds().size(),
            DVec2::new(60., 19.),
            "a side fixes the width"
        );
        let back = fixed.clone().auto_fit(*fixed.fit());
        assert!(AutoFit::is_auto(&back), "auto again");
        // Read back from a stored rectangle.
        let stored =
            |width: f64| boxed("ab").in_rect(WorldRect::new(at, at + DVec2::new(width, 9.)));
        assert!(AutoFit::is_auto(&stored(30.4)), "within half a unit");
        assert!(!AutoFit::is_auto(&stored(30.6)));
        assert_eq!(stored(30.4).rect().size().y, 19., "the height fits");
    }
}
