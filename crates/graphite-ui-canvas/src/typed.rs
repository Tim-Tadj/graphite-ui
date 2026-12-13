//! Typed input while a shape is in progress: the entry's two parts, the
//! keys that edit it, and the solve that holds the next point to what is
//! typed, snapped, locked or tracked.
use glam::DVec2;
use graphite_ui::gpui_kit::SharedString;
use std::sync::Arc;

/// Degrees from a polar step within which polar tracking holds a segment.
const POLAR_REACH: f64 = 3.;

/// What a typed entry fixes about the next segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Constraint {
    /// Its length, in real units: the tool's scale turns it into canvas units.
    Length(f64),
    /// Its direction, in degrees counter-clockwise from +X as the page
    /// shows it (world y grows down).
    Angle(f64),
}

/// The part of a typed entry that keys edit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Field {
    #[default]
    Length,
    Angle,
}

/// Turns typed text into a number; `None` for text that does not parse.
pub type Parse = Arc<dyn Fn(&str) -> Option<f64>>;

pub(crate) fn plain_number() -> Parse {
    Arc::new(|text: &str| text.trim().parse().ok())
}

/// The entry as the pill shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TypedShown {
    pub length: SharedString,
    /// Shown once the angle part has been reached.
    pub angle: Option<SharedString>,
    pub field: Field,
    pub unit: SharedString,
    pub error: bool,
}

/// The readout beside the pointer, with the typed entry in its first line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pill {
    /// The free end's world point, which the pill sits beside.
    pub at: DVec2,
    /// The last point placed, whose segment the pill keeps clear of.
    pub from: Option<DVec2>,
    pub lines: Vec<crate::measure::ReadoutLine>,
    pub entry: Option<TypedShown>,
}

/// What a key did to an open entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryKey {
    /// Not the entry's: offer it to the gesture.
    Pass,
    Edited,
    /// The entry closed and the gesture goes on.
    Closed,
    /// Enter with an entry that parses: place the point it fixes.
    Commit,
}

/// An open typed entry: `5`, `5<45` or `<45`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Typing {
    pub length: String,
    pub angle: String,
    pub field: Field,
    pub error: bool,
}

impl Typing {
    /// The entry a first character opens: a digit, a sign, a decimal
    /// separator or `<` for the angle (UI-ME-301).
    pub fn open(text: &str) -> Option<Self> {
        let first = text.chars().next()?;
        if !(first.is_ascii_digit() || matches!(first, '-' | '+' | '.' | ',' | '<')) {
            return None;
        }
        let mut typing = Self::default();
        typing.text(text);
        Some(typing)
    }
    pub fn text(&mut self, text: &str) {
        self.error = false;
        for c in text.chars() {
            match (c, self.field) {
                ('<', Field::Length) => self.field = Field::Angle,
                ('<', Field::Angle) => {}
                (c, Field::Length) => self.length.push(c),
                (c, Field::Angle) => self.angle.push(c),
            }
        }
    }
    fn part(&mut self) -> &mut String {
        match self.field {
            Field::Length => &mut self.length,
            Field::Angle => &mut self.angle,
        }
    }
    /// A named key: Enter, Tab, Backspace or Esc.
    pub fn key(&mut self, key: &str, parse: &Parse) -> EntryKey {
        match key {
            "enter" => match self.constraints(parse) {
                Some(fixed) if !fixed.is_empty() => EntryKey::Commit,
                _ => {
                    self.error = true;
                    EntryKey::Edited
                }
            },
            "tab" => {
                self.field = match self.field {
                    Field::Length => Field::Angle,
                    Field::Angle => Field::Length,
                };
                EntryKey::Edited
            }
            "backspace" => {
                self.error = false;
                if self.part().pop().is_some() {
                    return EntryKey::Edited;
                }
                if self.length.is_empty() && self.angle.is_empty() {
                    return EntryKey::Closed;
                }
                // An empty part steps back to the other, as deleting a `<` would.
                self.field = match self.field {
                    Field::Length => Field::Angle,
                    Field::Angle => Field::Length,
                };
                EntryKey::Edited
            }
            "escape" => EntryKey::Closed,
            _ => EntryKey::Pass,
        }
    }
    /// What the entry fixes; `None` while a part does not parse.
    pub fn constraints(&self, parse: &Parse) -> Option<Vec<Constraint>> {
        let mut fixed = Vec::new();
        if !self.length.trim().is_empty() {
            fixed.push(Constraint::Length(parse(&self.length)?));
        }
        let angle = self.angle.trim().trim_end_matches('°');
        if !angle.is_empty() {
            fixed.push(Constraint::Angle(angle.trim().parse().ok()?));
        }
        Some(fixed)
    }
    pub fn shown(&self, unit: &SharedString) -> TypedShown {
        let angled = self.field == Field::Angle || !self.angle.is_empty();
        TypedShown {
            length: self.length.clone().into(),
            angle: angled.then(|| self.angle.clone().into()),
            field: self.field,
            unit: unit.clone(),
            error: self.error,
        }
    }
}

/// The world direction of `degrees` counter-clockwise from +X on the page.
pub(crate) fn page_direction(degrees: f64) -> DVec2 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    DVec2::new(cos, -sin)
}

/// Degrees counter-clockwise from +X on the page of the world vector `v`.
pub(crate) fn page_angle(v: DVec2) -> f64 {
    (-v.y).atan2(v.x).to_degrees()
}

/// `at` held from `from` by ortho (horizontal or vertical) or, within
/// three degrees of a step, by polar tracking; and whether either held it.
pub(crate) fn hold(from: DVec2, at: DVec2, ortho: bool, polar: &[f32]) -> (DVec2, bool) {
    let reach = at - from;
    if reach == DVec2::ZERO {
        return (at, false);
    }
    if ortho {
        let held = if reach.x.abs() >= reach.y.abs() {
            DVec2::new(reach.x, 0.)
        } else {
            DVec2::new(0., reach.y)
        };
        return (from + held, true);
    }
    let angle = page_angle(reach);
    let nearest = polar
        .iter()
        .map(|step| f64::from(*step))
        .filter(|step| *step > 0.)
        .map(|step| (angle / step).round() * step)
        .min_by(|a, b| (a - angle).abs().total_cmp(&(b - angle).abs()));
    match nearest {
        Some(step) if (step - angle).abs() <= POLAR_REACH => {
            let along = page_direction(step);
            (from + along * reach.dot(along), true)
        }
        _ => (at, false),
    }
}

/// `at` held from `from` to what was typed: an angle sets the direction, a
/// length (in real units, `per_unit` real units to a canvas unit on each
/// axis) the distance; an angle alone keeps the pointer's distance along it.
pub(crate) fn fix(from: DVec2, at: DVec2, fixed: &[Constraint], per_unit: DVec2) -> DVec2 {
    let reach = at - from;
    let mut along = reach.try_normalize().unwrap_or(DVec2::X);
    let mut length = None;
    for constraint in fixed {
        match *constraint {
            Constraint::Angle(degrees) => along = page_direction(degrees),
            Constraint::Length(real) => length = Some(real),
        }
    }
    match length {
        Some(real) => {
            let per = (along * per_unit).length();
            if per > 0. {
                from + along * (real / per)
            } else {
                at
            }
        }
        None => from + along * reach.dot(along),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_me_302_507_entries_parse_and_holds_apply() {
        let parse = plain_number();
        let typed = |text: &str| Typing::open(text).and_then(|t| t.constraints(&parse));
        // (typed, what it fixes; `None` when it opens no entry or does not parse)
        let rows: [(&str, Option<Vec<Constraint>>); 7] = [
            ("5", Some(vec![Constraint::Length(5.)])),
            (
                "5<45",
                Some(vec![Constraint::Length(5.), Constraint::Angle(45.)]),
            ),
            ("<45°", Some(vec![Constraint::Angle(45.)])),
            ("-2.5", Some(vec![Constraint::Length(-2.5)])),
            ("<", Some(vec![])),
            ("5x", None),
            ("x5", None),
        ];
        for (text, fixed) in rows {
            assert_eq!(typed(text), fixed, "{text}");
        }
        let p = DVec2::new;
        let from = p(10., 10.);
        // (pointer, ortho, polar steps, held point, held)
        let rows: [(DVec2, bool, &[f32], DVec2, bool); 6] = [
            (p(40., 14.), true, &[], p(40., 10.), true),
            (p(13., -30.), true, &[], p(10., -30.), true),
            (p(40., 14.), false, &[], p(40., 14.), false),
            // 2 degrees off 45: held to it; 10 off: left alone.
            (
                from + page_direction(47.) * 10.,
                false,
                &[45.],
                from + page_direction(45.) * 10. * 2f64.to_radians().cos(),
                true,
            ),
            (
                from + page_direction(55.) * 10.,
                false,
                &[45.],
                from + page_direction(55.) * 10.,
                false,
            ),
            (
                from + page_direction(31.) * 10.,
                false,
                &[45., 15.],
                from + page_direction(30.) * 10. * 1f64.to_radians().cos(),
                true,
            ),
        ];
        for (at, ortho, polar, held, holds) in rows {
            let (got, did) = hold(from, at, ortho, polar);
            assert!(got.distance(held) < 1e-9 && did == holds, "{at}: {got}");
        }
        // UI-ME-008: a typed length measures as typed on a stretched scale.
        let per_unit = p(0.02, 0.05);
        for (fixed, at) in [
            (vec![Constraint::Length(4.5)], p(90., 47.)),
            (
                vec![Constraint::Length(4.5), Constraint::Angle(120.)],
                p(0., 0.),
            ),
            (
                vec![Constraint::Angle(120.), Constraint::Length(0.3)],
                p(3., 3.),
            ),
        ] {
            let point = fix(from, at, &fixed, per_unit);
            let real = ((point - from) * per_unit).length();
            let Some(Constraint::Length(typed)) = fixed
                .iter()
                .find(|c| matches!(c, Constraint::Length(_)))
                .copied()
            else {
                unreachable!()
            };
            assert!((real - typed).abs() <= typed * 1e-9, "{fixed:?}: {real}");
        }
        // An angle alone keeps the pointer's distance along it.
        let up = fix(from, p(25., -20.), &[Constraint::Angle(90.)], DVec2::ONE);
        assert!(up.distance(p(10., -20.)) < 1e-9, "{up}");
    }
}
