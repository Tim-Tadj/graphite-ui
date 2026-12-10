use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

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

impl TextEngine for SystemText {
    fn shape(&self, text: &str, family: Option<&str>, size: f64) -> Option<ShapedText> {
        let font = self.font(family)?;
        let face = font.face.borrow_dependent();
        let unit = size / f64::from(face.units_per_em());
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let shaped = rustybuzz::shape_with_plan(face, &font.plan(&buffer), buffer);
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
}
