//! Element ids derived from a parent's.
use gpui_kit::ElementId;
use std::fmt::Display;
use std::sync::Arc;

/// The id of the part `part` of the element `id`.
pub(crate) fn part_id(id: &ElementId, part: impl Display) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), part.to_string().into())
}
