//! Where the in-place text editor sits: over the label it edits, at the
//! label's on-screen size, upright even when the label is not.
use crate::drawing::Painter;
use crate::item::EditableText;
use crate::plan::{line_height, line_origin};
use glam::{DAffine2, DVec2};

/// The editor's line in logical pixels of the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EditorBox {
    /// The top left of its line, where the label's line starts.
    pub origin: DVec2,
    pub size: f64,
    pub line_height: f64,
}

/// The editor over `edit` placed by `placement`, its text `width` pixels wide.
pub(crate) fn editor_box(
    edit: &EditableText,
    placement: &DAffine2,
    to_screen: &DAffine2,
    turn: f64,
    width: f64,
) -> EditorBox {
    let mut painter = Painter::new();
    painter.push_transform(*placement);
    // Text not yet typed still has a place and a size: empty text records nothing.
    let text = if edit.text.is_empty() {
        " ".into()
    } else {
        edit.text.clone()
    };
    painter.text(text, edit.at, &edit.style);
    let drawing = painter.finish();
    let (anchor, size) = drawing
        .texts()
        .next()
        .map(|(_, at, style, index)| {
            let full = drawing.to_output(index, to_screen, 1.);
            let (_, size) = drawing.text_on_screen(style, index, &full, turn, 1.);
            (full.transform_point2(at), size)
        })
        .unwrap_or_default();
    EditorBox {
        origin: line_origin(anchor, edit.style.align, edit.style.baseline, size, width),
        size,
        line_height: line_height(size),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::Part;
    use crate::paint::{Align, Baseline, Length, TextStyle};
    use crate::plan::{level_texts, place_labels};
    use graphite_ui_view::View2d;

    /// The editor's line starts within a pixel of where the label's line is
    /// painted, for each alignment, baseline, size unit, zoom and placement;
    /// a turned label is edited upright at its on-screen size.
    #[test]
    fn editor_and_label_lines_start_together() {
        let width = 57.;
        let world = TextStyle::default().size(Length::World(2.));
        let moved = DAffine2::from_translation(DVec2::new(30., -12.));
        // (name, style, placement, view scale, view rotation)
        let cases = [
            (
                "start middle",
                TextStyle::default(),
                DAffine2::IDENTITY,
                1.,
                0.,
            ),
            (
                "centre top",
                TextStyle::default()
                    .align(Align::Center)
                    .baseline(Baseline::Top),
                moved,
                2.5,
                0.,
            ),
            (
                "end alphabetic",
                TextStyle::default()
                    .align(Align::End)
                    .baseline(Baseline::Alphabetic),
                moved,
                0.4,
                0.,
            ),
            (
                "world bottom",
                world.clone().baseline(Baseline::Bottom),
                DAffine2::IDENTITY,
                7.,
                0.,
            ),
            ("level in a turned view", world.clone(), moved, 3., 0.6),
            ("turned label", world.clone().angle(0.5), moved, 3., 0.),
        ];
        let empty = EditableText::new(Part::BODY, "", DVec2::new(4., 9.), world);
        let typed = EditableText::new(Part::BODY, "Pump", empty.at, empty.style.clone());
        let at = |edit: &EditableText| {
            editor_box(
                edit,
                &moved,
                &DAffine2::from_scale(DVec2::splat(3.)),
                0.,
                0.,
            )
        };
        assert_eq!(at(&empty), at(&typed), "text not yet typed has its place");
        assert_eq!(at(&empty).size, 6.);
        let size = DVec2::new(800., 600.);
        for (name, style, placement, scale, rotation) in cases {
            let view = View2d {
                center: DVec2::new(20., 5.),
                scale,
                rotation,
                ..View2d::default()
            };
            let to_screen = crate::view::view_transform(&view, size);
            let turn = view.screen_turn();
            let edit = EditableText::new(Part::BODY, "Pump P-101", DVec2::new(4., 9.), style);
            let editor = editor_box(&edit, &placement, &to_screen, turn, width);
            let mut painter = Painter::new();
            painter.push_transform(placement);
            painter.text(edit.text.clone(), edit.at, &edit.style);
            let drawing = painter.finish();
            let mut labels = Vec::new();
            level_texts(&drawing, &to_screen, turn, 1., (0, false), &mut labels);
            let (placed, _) = place_labels(labels, usize::MAX, DVec2::splat(f64::INFINITY));
            match placed.first() {
                Some(label) => {
                    let gap = label.start(width).distance(editor.origin);
                    assert!(gap < 1., "{name}: lines start {gap} px apart");
                    assert_eq!(editor.size, label.size, "{name}");
                }
                None => {
                    let (_, at, style, index) = drawing.texts().next().unwrap();
                    let full = drawing.to_output(index, &to_screen, 1.);
                    let (angle, on_screen) = drawing.text_on_screen(style, index, &full, turn, 1.);
                    assert!(
                        angle.abs() > 0.1,
                        "{name}: only a turned label is not level"
                    );
                    assert_eq!(editor.size, on_screen, "{name}: at its on-screen size");
                    let anchor = full.transform_point2(at);
                    let middle = editor.origin.y + editor.line_height / 2.;
                    assert!(
                        (editor.origin.x - anchor.x).abs() < 1e-9
                            && (middle - anchor.y).abs() < 1e-9,
                        "{name}: upright from its anchor"
                    );
                }
            }
        }
    }
}
