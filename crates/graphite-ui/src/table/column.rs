//! Column definitions, the typed values their editors commit, and the pure
//! width and cell-stepping maths the table lays out and navigates with.
use crate::NumberText;
use crate::strings::Text;
use gpui_kit::SharedString;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// The column a table is sorted by; the application orders its own rows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Sort {
    pub column: SharedString,
    pub descending: bool,
}

/// What a committed cell holds, typed by its column's editor.
#[derive(Clone, PartialEq, Debug)]
pub enum CellValue {
    Text(SharedString),
    Number(f64),
    Bool(bool),
    /// The index of the chosen option.
    Choice(usize),
}

type Validator = Rc<dyn Fn(&str) -> Result<(), SharedString>>;

#[derive(Clone)]
pub(crate) enum Editor {
    None,
    Text,
    Number(NumberText),
    Path,
    Choice(Rc<[SharedString]>),
    Checkbox,
    Switch,
}

#[derive(Clone)]
pub struct Column {
    pub(crate) id: SharedString,
    pub(crate) label: SharedString,
    pub(super) width: f32,
    pub(super) flex: bool,
    pub(super) min: f32,
    pub(super) align: Align,
    pub(super) numeric: bool,
    pub(super) sortable: bool,
    pub(super) resizable: bool,
    pub(crate) editor: Editor,
    validator: Option<Validator>,
}

impl Column {
    /// A read-only, left-aligned, resizable column 120px wide.
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            width: crate::theme::metrics().column_width,
            flex: false,
            min: crate::theme::metrics().column_min,
            align: Align::Start,
            numeric: false,
            sortable: false,
            resizable: true,
            editor: Editor::None,
            validator: None,
        }
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    /// Takes the width the other columns leave, until the user resizes it.
    pub fn flex(mut self) -> Self {
        self.flex = true;
        self
    }
    pub fn min_width(mut self, min: f32) -> Self {
        self.min = min;
        self
    }
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
    /// Right-aligned with tabular figures.
    pub fn numeric(mut self) -> Self {
        self.numeric = true;
        self.align(Align::End)
    }
    pub fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }
    fn editor(mut self, editor: Editor) -> Self {
        self.editor = editor;
        self
    }
    /// Cells edit in place as text and commit [`CellValue::Text`].
    pub fn text(self) -> Self {
        self.editor(Editor::Text)
    }
    pub fn number(self) -> Self {
        self.number_with(NumberText::point())
    }
    /// Numeric cells read with `reader`.
    pub fn number_with(self, reader: NumberText) -> Self {
        self.numeric().editor(Editor::Number(reader))
    }
    /// Text cells with a browse button revealed on hover.
    pub fn path(self) -> Self {
        self.editor(Editor::Path)
    }
    /// Cells that read as text and open a menu of `options`.
    pub fn choice<S: Into<SharedString>>(self, options: impl IntoIterator<Item = S>) -> Self {
        self.editor(Editor::Choice(
            options.into_iter().map(Into::into).collect(),
        ))
    }
    /// A centred, always-live checkbox committing [`CellValue::Bool`].
    pub fn checkbox(self) -> Self {
        self.align(Align::Center).editor(Editor::Checkbox)
    }
    /// A centred, always-live switch committing [`CellValue::Bool`].
    pub fn switch(self) -> Self {
        self.align(Align::Center).editor(Editor::Switch)
    }
    /// Rejects a typed value with the reason shown on the cell.
    pub fn validate(mut self, f: impl Fn(&str) -> Result<(), SharedString> + 'static) -> Self {
        self.validator = Some(Rc::new(f));
        self
    }

    /// This column's presentation and editor under the identity of `column`.
    pub(super) fn within(&self, column: &Column) -> Self {
        Self {
            id: column.id.clone(),
            label: column.label.clone(),
            ..self.clone()
        }
    }

    pub(crate) fn editable(&self) -> bool {
        !matches!(self.editor, Editor::None)
    }

    /// Whether the cell is edited by typing into the shared input.
    pub(super) fn typed(&self) -> bool {
        matches!(self.editor, Editor::Text | Editor::Number(_) | Editor::Path)
    }

    /// The value `text` commits as, or why it is rejected.
    pub(crate) fn parse(&self, text: &str) -> Result<CellValue, SharedString> {
        let value = match &self.editor {
            Editor::Number(reader) => reader
                .parse(text)
                .map(|(value, _)| CellValue::Number(value))
                .ok_or_else(|| Text::EnterNumber.get())?,
            _ => CellValue::Text(text.to_owned().into()),
        };
        if let Some(validator) = &self.validator {
            validator(text)?;
        }
        Ok(value)
    }
}

/// Each column's width in a `viewport`: a resized or declared width never
/// goes under the minimum, and flex columns the user has not resized share
/// the width left over.
pub(super) fn column_widths(
    columns: &[Column],
    resized: &[Option<f32>],
    viewport: f32,
) -> Vec<f32> {
    let resized = |index: usize| resized.get(index).copied().flatten();
    let mut widths: Vec<f32> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| resized(index).unwrap_or(column.width).max(column.min))
        .collect();
    let flexing: Vec<usize> = (0..columns.len())
        .filter(|index| columns[*index].flex && resized(*index).is_none())
        .collect();
    let spare = viewport - widths.iter().sum::<f32>();
    if spare > 0. {
        for index in &flexing {
            widths[*index] += spare / flexing.len() as f32;
        }
    }
    widths
}

/// The width a divider drag of `delta` leaves a column that started at `start`.
pub(super) fn resized_width(start: f32, delta: f32, min: f32) -> f32 {
    (start + delta).max(min)
}

/// How an editor moves on after a commit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Step {
    Stay,
    Next,
    Previous,
    Down,
}

/// The cell `step` leads to from `(row, column)` in a grid of `rows` rows,
/// through `editable` columns only: Next and Previous wrap to the neighbouring
/// row and Down keeps the column. `None` past either end.
pub(super) fn step_cell(
    (row, column): (usize, usize),
    step: Step,
    rows: usize,
    editable: &[bool],
) -> Option<(usize, usize)> {
    let first = || editable.iter().position(|editable| *editable);
    let last = || editable.iter().rposition(|editable| *editable);
    let after = editable
        .iter()
        .enumerate()
        .skip(column + 1)
        .find_map(|(index, editable)| editable.then_some(index));
    let before = editable[..column.min(editable.len())]
        .iter()
        .rposition(|editable| *editable);
    match step {
        Step::Stay => Some((row, column)),
        Step::Down => Some((row + 1, column)),
        Step::Next => after
            .map(|column| (row, column))
            .or_else(|| Some((row + 1, first()?))),
        Step::Previous => before
            .map(|column| (row, column))
            .or_else(|| Some((row.checked_sub(1)?, last()?))),
    }
    .filter(|(row, _)| *row < rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_respect_minimums_and_give_spare_width_to_flex_columns() {
        let columns = [
            Column::new("name", "Name")
                .width(200.)
                .min_width(120.)
                .flex(),
            Column::new("size", "Size").width(80.),
            Column::new("note", "Note")
                .width(100.)
                .min_width(60.)
                .flex(),
        ];
        for (resized, viewport, expected) in [
            ([None, None, None], 0., [200., 80., 100.]),
            ([None, None, None], 380., [200., 80., 100.]),
            ([None, None, None], 300., [200., 80., 100.]),
            ([None, None, None], 480., [250., 80., 150.]),
            ([None, Some(120.), None], 480., [230., 120., 130.]),
            ([None, Some(10.), None], 380., [216., 48., 116.]),
            ([Some(150.), None, None], 480., [150., 80., 250.]),
            ([Some(90.), None, Some(20.)], 480., [120., 80., 60.]),
        ] {
            assert_eq!(
                column_widths(&columns, &resized, viewport),
                expected,
                "{resized:?} in {viewport}"
            );
        }
        assert_eq!(column_widths(&columns[1..2], &[], 500.), [80.]);
    }

    #[test]
    fn a_divider_drag_stops_at_the_minimum_width() {
        for (start, delta, expected) in [
            (120., 30., 150.),
            (120., -30., 90.),
            (120., -100., 48.),
            (48., -1., 48.),
        ] {
            assert_eq!(
                resized_width(start, delta, crate::theme::metrics().column_min),
                expected
            );
        }
    }

    #[test]
    fn steps_move_through_editable_cells_and_wrap_to_the_next_row() {
        let editable = [false, true, false, true, true];
        for (from, step, expected) in [
            ((0, 1), Step::Stay, Some((0, 1))),
            ((0, 1), Step::Next, Some((0, 3))),
            ((0, 3), Step::Next, Some((0, 4))),
            ((0, 4), Step::Next, Some((1, 1))),
            ((2, 4), Step::Next, None),
            ((1, 3), Step::Previous, Some((1, 1))),
            ((1, 1), Step::Previous, Some((0, 4))),
            ((0, 1), Step::Previous, None),
            ((0, 0), Step::Next, Some((0, 1))),
            ((1, 3), Step::Down, Some((2, 3))),
            ((2, 3), Step::Down, None),
        ] {
            assert_eq!(
                step_cell(from, step, 3, &editable),
                expected,
                "{from:?} {step:?}"
            );
        }
        assert_eq!(step_cell((0, 0), Step::Next, 3, &[false, false]), None);
    }

    #[test]
    fn typed_values_parse_by_editor_and_pass_the_validator() {
        let weight = Column::new("weight", "Lineweight")
            .number()
            .validate(|text| match text.trim().parse::<f64>() {
                Ok(weight) if (0. ..=2.11).contains(&weight) => Ok(()),
                _ => Err("Between 0.00 and 2.11 mm".into()),
            });
        let name = Column::new("name", "Layer").text().validate(|text| {
            if text.trim().is_empty() {
                Err("A layer needs a name".into())
            } else {
                Ok(())
            }
        });
        for (column, text, expected) in [
            (&weight, " 0.35 ", Ok(CellValue::Number(0.35))),
            (&weight, "0.O9", Err("Enter a number")),
            (&weight, "inf", Err("Enter a number")),
            (&weight, "2.5", Err("Between 0.00 and 2.11 mm")),
            (&name, "A-WALL", Ok(CellValue::Text("A-WALL".into()))),
            (&name, "  ", Err("A layer needs a name")),
        ] {
            assert_eq!(
                column.parse(text),
                expected.map_err(SharedString::from),
                "{text:?}"
            );
        }
    }
}
