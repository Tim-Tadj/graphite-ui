//! The steps of an [`UndoStack`] as a list that jumps to the one clicked.
use crate::list::{List, ListRow};
use crate::strings::Text;
use crate::undo::UndoStack;
use gpui_kit::{
    App, ElementId, Entity, IntoElement, ParentElement, RenderOnce, SharedString, Window,
};

/// Every step, oldest first under a "Start" row; the current position is
/// selected and the steps after it, which redo would apply, are marked.
/// Clicking a row undoes or redoes up to it.
#[derive(IntoElement)]
pub struct HistoryList {
    id: ElementId,
    stack: Entity<UndoStack>,
}

impl HistoryList {
    pub fn new(id: impl Into<ElementId>, stack: &Entity<UndoStack>) -> Self {
        Self {
            id: id.into(),
            stack: stack.clone(),
        }
    }
}

impl RenderOnce for HistoryList {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (position, labels) = {
            let stack = self.stack.read(cx);
            let labels: Vec<SharedString> = stack.labels().cloned().collect();
            (stack.position(), labels)
        };
        let rows = std::iter::once(Text::HistoryStart.get()).chain(labels);
        let rows = rows.enumerate().map(|(at, label)| {
            let stack = self.stack.clone();
            let row = ListRow::new((self.id.clone(), at.to_string()), label)
                .selected(at == position)
                .focused(true)
                .on_click(move |_, window, cx| {
                    UndoStack::jump(&stack, at, window, cx);
                });
            match at > position {
                true => row.meta(Text::Redo.get()),
                false => row,
            }
        });
        List::new(self.id.clone()).children(rows)
    }
}
