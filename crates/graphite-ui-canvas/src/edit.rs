//! What gestures and commands ask of the scene, and the selection overlay.
use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::item::{Handle, HandleKind, Part, Proposal, drag_box};
use crate::paint::{Length, Paint, ShapeStyle, Stroke, Token};
use crate::state::ItemKey;
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::SharedString;
use graphite_ui_view::Modifiers;

/// What a gesture or command does to items.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum EditKind {
    /// Every item moved by a world offset.
    Move(DVec2),
    /// The one item's handle `part` dragged to a world point.
    Handle {
        part: Part,
        to: DVec2,
        modifiers: Modifiers,
        speed: Option<f64>,
    },
    /// The items scaled about a world point, as a selection box resizes.
    Scale {
        about: DVec2,
        factor: DVec2,
    },
    /// Copies of the items wanted, moved by a world offset.
    Duplicate(DVec2),
    Delete,
}

/// An edit of the selection. Moves, handle drags and scales are applied by
/// the canvas to layers that take transactions, unless
/// `CanvasOptions::apply_edits` is off; duplicates and deletes are always
/// left to the application.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct EditRequest {
    pub items: Vec<ItemKey>,
    pub kind: EditKind,
    pub label: SharedString,
    /// Consecutive edits with the same key are one history step, as nudges are.
    pub merge: Option<SharedString>,
}

impl EditRequest {
    pub fn new(items: Vec<ItemKey>, kind: EditKind, label: impl Into<SharedString>) -> Self {
        Self {
            items,
            kind,
            label: label.into(),
            merge: None,
        }
    }
    pub fn merge(mut self, key: impl Into<SharedString>) -> Self {
        self.merge = Some(key.into());
        self
    }
    /// The world transform a move or scale applies to each placement.
    pub fn transform(&self) -> Option<DAffine2> {
        match self.kind {
            EditKind::Move(by) | EditKind::Duplicate(by) => Some(DAffine2::from_translation(by)),
            EditKind::Scale { about, factor } => Some(
                DAffine2::from_translation(about)
                    * DAffine2::from_scale(factor)
                    * DAffine2::from_translation(-about),
            ),
            _ => None,
        }
    }
}

/// The scale about the fixed side of `rect` that drags box handle `part` to `to`.
pub(crate) fn box_scale(rect: &WorldRect, part: Part, to: DVec2) -> Option<(DVec2, DVec2)> {
    drag_box(rect, part, to, Modifiers::NONE)?;
    let (min, max) = (rect.min, rect.max);
    let size = rect.size();
    let mut about = rect.center();
    let mut factor = DVec2::ONE;
    let moves = |axis: usize| -> Option<bool> {
        // `Some(true)` when the handle moves the axis's minimum side.
        match (part.0, axis) {
            (1, _) | (2, 1) | (4, 0) | (5, 1) | (8, 0) => Some(true),
            (3, _) | (2, 0) | (4, 1) | (6, 0) | (7, 1) => Some(false),
            _ => None,
        }
    };
    for axis in 0..2 {
        let Some(moves_min) = moves(axis) else {
            continue;
        };
        if size[axis] <= 0. {
            continue;
        }
        if moves_min {
            about[axis] = max[axis];
            factor[axis] = (max[axis] - to[axis]) / size[axis];
        } else {
            about[axis] = min[axis];
            factor[axis] = (to[axis] - min[axis]) / size[axis];
        }
    }
    Some((about, factor))
}

/// A handle as the overlay shows it: in world coordinates, with the item it
/// belongs to, or `None` for the box around a selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandleSpot {
    pub item: Option<ItemKey>,
    pub handle: Handle,
}

/// What the selection overlay draws.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct DecorationCx {
    /// Selected items that do not paint their own state, with world bounds.
    pub selected: Vec<(ItemKey, WorldRect)>,
    pub hovered: Option<(ItemKey, WorldRect)>,
    /// The box around a selection that shows one.
    pub selection_box: Option<WorldRect>,
    pub handles: Vec<HandleSpot>,
}

/// `bounds` grown by one pixel, so a 1 px stroke on the result sits
/// just outside `bounds` at any zoom; `bounds` already includes the
/// drawn stroke, so the item's own stroke stays fully visible and clear.
pub(crate) fn frame_rect(bounds: WorldRect, units_per_pixel: f64) -> WorldRect {
    bounds.inflate(units_per_pixel.max(0.))
}

/// Draws selection, hover and handles above every layer, natively each
/// frame. Replace it with `CanvasView::set_decorations`.
pub trait Decorations {
    fn paint(&self, cx: &DecorationCx, painter: &mut Painter);
    /// Logical pixels of a handle's side; handles hit within it.
    fn handle_size(&self) -> f64 {
        8.
    }
}

/// The default overlay: outlines in theme tokens and square handles.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outlines;

impl Decorations for Outlines {
    fn paint(&self, cx: &DecorationCx, painter: &mut Painter) {
        let outline = |painter: &mut Painter, rect: &WorldRect, paint: Paint, width: f64| {
            let style = ShapeStyle::stroked(Stroke::new(paint, Length::Pixels(width)));
            // A rectangle, so that an unturned view paints each as one quad.
            painter.rect(*rect, &style);
        };
        for (_, rect) in &cx.selected {
            outline(painter, rect, Paint::Token(Token::Accent), 1.);
        }
        if let Some((_, rect)) = &cx.hovered {
            outline(painter, rect, Paint::Token(Token::BorderStrong), 1.);
        }
        if let Some(rect) = &cx.selection_box {
            outline(painter, rect, Paint::Token(Token::Accent), 1.);
        }
        let half = self.handle_size() / 2.;
        let style = ShapeStyle::filled(Token::Surface)
            .stroke(Stroke::new(Token::Accent, Length::Pixels(1.5)));
        for spot in &cx.handles {
            painter.push_pixels(spot.handle.at);
            let square = WorldRect::new(DVec2::splat(-half), DVec2::splat(half));
            match spot.handle.kind {
                HandleKind::Round => painter.ellipse(DVec2::ZERO, DVec2::splat(half), &style),
                _ => painter.rect(square, &style),
            }
            painter.pop_transform();
        }
    }
}

/// Keeps a proposal of an item placed by `placement` in world terms.
pub(crate) fn constrain_world(
    item: &dyn crate::item::Item,
    placement: &DAffine2,
    proposal: Proposal,
) -> Proposal {
    let to_item = placement.inverse();
    let local = match proposal {
        Proposal::Move {
            by,
            modifiers,
            speed,
        } => Proposal::Move {
            by: to_item.transform_vector2(by),
            modifiers,
            speed,
        },
        Proposal::Handle {
            part,
            to,
            modifiers,
            speed,
        } => Proposal::Handle {
            part,
            to: to_item.transform_point2(to),
            modifiers,
            speed,
        },
    };
    match item.constrain(local) {
        Proposal::Move {
            by,
            modifiers,
            speed,
        } => Proposal::Move {
            by: placement.transform_vector2(by),
            modifiers,
            speed,
        },
        Proposal::Handle {
            part,
            to,
            modifiers,
            speed,
        } => Proposal::Handle {
            part,
            to: placement.transform_point2(to),
            modifiers,
            speed,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawing::{Op, Painter};
    use crate::item::ItemId;
    use crate::layer::LayerId;

    #[test]
    fn frame_sits_one_pixel_outside_the_bounds_at_every_zoom() {
        let bounds = WorldRect::new(DVec2::new(10., 20.), DVec2::new(110., 220.));
        for upp in [100., 4., 1., 0.25, 0.01] {
            let frame = frame_rect(bounds, upp);
            for gap in [
                (bounds.min - frame.min).x / upp,
                (frame.max - bounds.max).x / upp,
            ] {
                assert!((gap - 1.).abs() < 1e-9, "{upp} units per pixel: {gap}");
            }
            let grown = frame.size() - bounds.size() - DVec2::splat(2. * upp);
            assert!(grown.length() < 1e-9, "{upp}: grown by {grown}");
        }
        assert_eq!(frame_rect(bounds, 0.), bounds, "no zoom, no growth");
        assert_eq!(frame_rect(WorldRect::EMPTY, 1.), WorldRect::EMPTY);
    }

    #[test]
    fn outlines_draw_the_selected_frame_at_one_pixel() {
        let rect = WorldRect::new(DVec2::new(10., 20.), DVec2::new(110., 220.));
        let cx = DecorationCx {
            selected: vec![((LayerId(0), ItemId(0)), rect)],
            ..DecorationCx::default()
        };
        let mut painter = Painter::new();
        Outlines.paint(&cx, &mut painter);
        let widths: Vec<Length> = painter
            .finish()
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Shape { style, .. } => style.stroke.as_ref().map(|s| s.width),
                _ => None,
            })
            .collect();
        assert_eq!(widths, [Length::Pixels(1.)]);
    }
}
