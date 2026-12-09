use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// The bytes of a font file and the face's index within it.
#[derive(Clone, Debug)]
pub struct FontBytes {
    pub data: Arc<Vec<u8>>,
    pub index: u32,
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
}

/// The default engine: installed fonts, fonts the application registers,
/// one glyph per character with the font's advances.
#[derive(Default)]
pub struct SystemText {
    database: OnceLock<fontdb::Database>,
    extra: Mutex<Vec<Arc<Vec<u8>>>>,
    loaded: Mutex<HashMap<Option<String>, Option<FontBytes>>>,
}

impl SystemText {
    pub fn new() -> Self {
        Self::default()
    }
    /// Makes a font file's faces available by family name; call it before
    /// the first text is shaped.
    pub fn register(&self, data: Vec<u8>) {
        self.extra
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::new(data));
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

    fn font(&self, family: Option<&str>) -> Option<FontBytes> {
        let key = family.map(str::to_owned);
        let mut loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = loaded.get(&key) {
            return found.clone();
        }
        let database = self.database();
        let mut families = Vec::new();
        if let Some(name) = family {
            families.push(fontdb::Family::Name(name));
        }
        families.push(fontdb::Family::SansSerif);
        let query = fontdb::Query {
            families: &families,
            ..fontdb::Query::default()
        };
        let found = database.query(&query).and_then(|id| {
            database.with_face_data(id, |data, index| FontBytes {
                data: Arc::new(data.to_vec()),
                index,
            })
        });
        loaded.insert(key, found.clone());
        found
    }
}

impl TextEngine for SystemText {
    fn shape(&self, text: &str, family: Option<&str>, size: f64) -> Option<ShapedText> {
        let font = self.font(family)?;
        let face = ttf_parser::Face::parse(&font.data, font.index).ok()?;
        let unit = size / f64::from(face.units_per_em());
        let mut pen = 0.;
        let glyphs = text
            .chars()
            .map(|c| {
                let id = face.glyph_index(c).unwrap_or(ttf_parser::GlyphId(0));
                let at = pen;
                pen += f64::from(face.glyph_hor_advance(id).unwrap_or(0)) * unit;
                (u32::from(id.0), at)
            })
            .collect();
        Some(ShapedText {
            size,
            glyphs,
            width: pen,
            ascent: f64::from(face.ascender()) * unit,
            descent: -f64::from(face.descender()) * unit,
            font,
        })
    }
}
