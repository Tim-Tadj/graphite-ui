//! Focus regions: the parts of a window that F6 and Shift+F6 move between.
use gpui_kit::{App, FocusHandle, SharedString, Window};
use std::rc::Rc;

type Focus = Rc<dyn Fn(&Window, &App) -> Option<FocusHandle>>;

/// Order of the regions the shell adds itself; give an application region a
/// smaller one to come before them (a ribbon) or a larger one to follow them
/// (a status bar). The title bar comes first, at [`Region::TITLE_BAR`].
pub const LEFT: i32 = 20;
pub const DOCUMENTS: i32 = 30;
pub const RIGHT: i32 = 40;
pub const BOTTOM: i32 = 50;

/// A part of the window F6 can reach. `focus` returns what to focus, or
/// `None` while the region is not shown (a closed panel).
#[derive(Clone)]
pub struct Region {
    pub(super) id: SharedString,
    pub(super) label: SharedString,
    pub(super) order: i32,
    pub(super) focus: Focus,
}

impl Region {
    /// The order of the title bar, which F6 visits first.
    pub const TITLE_BAR: i32 = 0;

    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        focus: impl Fn(&Window, &App) -> Option<FocusHandle> + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            order: DOCUMENTS + 100,
            focus: Rc::new(focus),
        }
    }

    /// Where this region comes in the cycle, against [`LEFT`] and the rest.
    pub fn at(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    pub fn id(&self) -> &SharedString {
        &self.id
    }

    pub fn label(&self) -> &SharedString {
        &self.label
    }
}

/// The region after (or before) the current one, among those that can take
/// focus. With focus in none of them it is the first (or last).
pub(super) fn step(current: Option<usize>, count: usize, forward: bool) -> Option<usize> {
    match (count, current, forward) {
        (0, ..) => None,
        (_, None, true) => Some(0),
        (_, None, false) => Some(count - 1),
        (_, Some(at), true) => Some((at + 1) % count),
        (_, Some(at), false) => Some((at + count - 1) % count),
    }
}

/// Moves focus to the next region that is shown; `false` when there is none.
pub(super) fn cycle(regions: &[Region], forward: bool, window: &mut Window, cx: &mut App) -> bool {
    let shown: Vec<FocusHandle> = regions
        .iter()
        .filter_map(|r| (r.focus)(window, cx))
        .collect();
    let current = shown.iter().position(|h| h.contains_focused(window, cx));
    match step(current, shown.len(), forward) {
        Some(at) => {
            window.focus(&shown[at], cx);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f6_steps_and_wraps() {
        // (current, count, forward, expected)
        let cases = [
            (None, 4, true, Some(0)),
            (None, 4, false, Some(3)),
            (Some(1), 4, true, Some(2)),
            (Some(3), 4, true, Some(0)),
            (Some(0), 4, false, Some(3)),
            (Some(2), 4, false, Some(1)),
            (Some(0), 1, true, Some(0)),
            (None, 0, true, None),
        ];
        for (current, count, forward, want) in cases {
            assert_eq!(
                step(current, count, forward),
                want,
                "{current:?} of {count}"
            );
        }
    }
}
