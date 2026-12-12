//! Windows-style row selection keyed by row identity, so it survives sorting
//! and filtering: click selects one row, Ctrl toggles, Shift extends from the
//! anchor, Escape deselects, and the keyboard moves a cursor.
use gpui_kit::{App, ClickEvent, KeyDownEvent};
use std::borrow::Borrow;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection<K> {
    rows: BTreeSet<K>,
    anchor: Option<K>,
    cursor: Option<K>,
}

/// A selection over row indexes.
pub type RowSelection = Selection<usize>;

impl<K> Default for Selection<K> {
    fn default() -> Self {
        Self {
            rows: BTreeSet::new(),
            anchor: None,
            cursor: None,
        }
    }
}

fn position<K: PartialEq>(visible: &[K], key: Option<&K>) -> Option<usize> {
    key.and_then(|key| visible.iter().position(|row| row == key))
}

/// The rows from `a` to `b` in display order; empty when either is hidden.
fn span<'a, K: PartialEq>(visible: &'a [K], a: &K, b: &K) -> &'a [K] {
    match (position(visible, Some(a)), position(visible, Some(b))) {
        (Some(a), Some(b)) => &visible[a.min(b)..=a.max(b)],
        _ => &[],
    }
}

impl<K: Ord + Clone> Selection<K> {
    /// Applies a row click with its Ctrl and Shift modifiers; `visible` is the
    /// rows on display, in order.
    pub fn click(&mut self, key: K, event: &ClickEvent, visible: &[K], cx: &App) {
        let modifiers = event.modifiers();
        self.select(key, modifiers.shift, modifiers.secondary(cx), visible);
    }

    pub fn select(&mut self, key: K, extend: bool, additive: bool, visible: &[K]) {
        if extend {
            let anchor = self
                .anchor
                .take()
                .filter(|anchor| visible.contains(anchor))
                .unwrap_or_else(|| key.clone());
            if !additive {
                self.rows.clear();
            }
            self.rows
                .extend(span(visible, &anchor, &key).iter().cloned());
            self.rows.insert(key.clone());
            self.anchor = Some(anchor);
        } else if additive {
            self.toggle(key.clone());
        } else {
            self.select_only(key.clone());
        }
        self.cursor = Some(key);
    }

    fn toggle(&mut self, key: K) {
        if !self.rows.insert(key.clone()) {
            self.rows.remove(&key);
        }
        self.anchor = Some(key.clone());
        self.cursor = Some(key);
    }

    pub fn select_only(&mut self, key: K) {
        self.set(BTreeSet::from([key]));
    }

    /// Selects every visible row, keeping the cursor where it is.
    fn select_all(&mut self, visible: &[K]) {
        self.rows = visible.iter().cloned().collect();
        let first = || visible.first().cloned();
        self.anchor = self.anchor.take().or_else(first);
        self.cursor = self.cursor.take().or_else(first);
    }

    /// Replaces the selection, e.g. with the rows a moved block now occupies.
    pub fn set(&mut self, rows: BTreeSet<K>) {
        self.anchor = rows.first().cloned();
        self.cursor = self.anchor.clone();
        self.rows = rows;
    }

    /// Adds rows, keeping the anchor and the cursor where they are.
    pub fn add(&mut self, rows: impl IntoIterator<Item = K>) {
        self.rows.extend(rows);
    }

    /// Removes rows, keeping the anchor and the cursor where they are.
    pub fn remove<'a>(&mut self, rows: impl IntoIterator<Item = &'a K>)
    where
        K: 'a,
    {
        for row in rows {
            self.rows.remove(row);
        }
    }

    /// Moves the cursor without changing what is selected.
    pub fn move_cursor(&mut self, key: K) {
        self.cursor = Some(key);
    }

    pub fn clear(&mut self) {
        self.set(BTreeSet::new());
    }

    /// Keeps only rows `keep` accepts, such as rows that still exist or are visible.
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        self.rows.retain(&keep);
        self.anchor = self.anchor.take().filter(&keep);
        self.cursor = self.cursor.take().filter(&keep);
    }

    pub fn rows(&self) -> &BTreeSet<K> {
        &self.rows
    }

    pub fn contains(&self, key: impl Borrow<K>) -> bool {
        self.rows.contains(key.borrow())
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The row when exactly one is selected.
    pub fn single(&self) -> Option<K> {
        (self.rows.len() == 1)
            .then(|| self.rows.first().cloned())
            .flatten()
    }

    /// The row the keyboard acts on.
    pub fn cursor(&self) -> Option<&K> {
        self.cursor.as_ref()
    }

    pub fn is_cursor(&self, key: impl Borrow<K>) -> bool {
        self.cursor.as_ref() == Some(key.borrow())
    }

    /// Where Up, Down, Home or End take a single-select list from `current`:
    /// a position in `visible`, or `None` for any other key.
    pub fn step(current: Option<&K>, key: &str, visible: &[K]) -> Option<usize> {
        let mut selection = Self {
            cursor: current.cloned(),
            ..Self::default()
        };
        matches!(key, "up" | "down" | "home" | "end")
            .then(|| selection.key(key, false, false, visible))
            .flatten()
            .flatten()
    }

    /// Ctrl+A, Escape, Up/Down, Home/End and Space over the `visible` rows, in
    /// order; Shift extends from the anchor and Ctrl moves the cursor alone.
    /// Returns `None` for a key that is not handled, else the cursor's
    /// position in `visible` to scroll to, when the cursor is on show.
    pub fn key_down(
        &mut self,
        event: &KeyDownEvent,
        visible: &[K],
        cx: &App,
    ) -> Option<Option<usize>> {
        let modifiers = &event.keystroke.modifiers;
        self.key(
            &event.keystroke.key,
            modifiers.shift,
            modifiers.secondary(cx),
            visible,
        )
    }

    pub fn key(
        &mut self,
        key: &str,
        shift: bool,
        secondary: bool,
        visible: &[K],
    ) -> Option<Option<usize>> {
        if key == "escape" && !shift && !secondary && !self.rows.is_empty() {
            self.rows.clear();
            return Some(position(visible, self.cursor.as_ref()));
        }
        let last = visible.len().checked_sub(1)?;
        let current = position(visible, self.cursor.as_ref())
            .or_else(|| position(visible, self.rows.first()))
            .unwrap_or(0);
        let destination = match key {
            "a" if secondary && !shift => {
                self.select_all(visible);
                return Some(position(visible, self.cursor.as_ref()));
            }
            "space" => current,
            "up" => current.saturating_sub(1),
            "down" => (current + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return None,
        };
        let row = visible[destination].clone();
        if shift {
            let anchor = position(visible, self.anchor.as_ref()).unwrap_or(current);
            if !secondary {
                self.rows.clear();
            }
            self.rows.extend(
                visible[anchor.min(destination)..=anchor.max(destination)]
                    .iter()
                    .cloned(),
            );
            self.anchor = Some(visible[anchor].clone());
        } else if key == "space" {
            self.toggle(row.clone());
        } else if !secondary {
            self.select_only(row.clone());
        }
        self.cursor = Some(row);
        Some(Some(destination))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: [usize; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

    fn rows<K: Ord + Clone>(selection: &Selection<K>) -> Vec<K> {
        selection.rows().iter().cloned().collect()
    }

    #[test]
    fn clicks_follow_plain_ctrl_and_shift_semantics() {
        let mut selection = RowSelection::default();
        for (row, extend, additive, expected, single) in [
            (2, false, false, &[2][..], Some(2)),
            (4, false, true, &[2, 4], None),
            (2, false, true, &[4], Some(4)),
            (1, true, false, &[1, 2], None),
            (6, true, true, &[1, 2, 3, 4, 5, 6], None),
            (5, false, false, &[5], Some(5)),
            (3, true, false, &[3, 4, 5], None),
        ] {
            selection.select(row, extend, additive, &ROWS);
            assert_eq!(rows(&selection), expected);
            assert_eq!(selection.single(), single);
            assert_eq!(selection.len(), expected.len());
        }
        selection.retain(|row| *row < 4);
        assert_eq!(selection.rows(), &BTreeSet::from([3]));
        selection.select(1, true, false, &ROWS);
        assert_eq!(
            selection.rows(),
            &BTreeSet::from([1]),
            "the anchor left with its row"
        );
        selection.set(BTreeSet::from([2, 3]));
        selection.select(4, true, false, &ROWS);
        assert_eq!(selection.rows(), &BTreeSet::from([2, 3, 4]));
    }

    #[test]
    fn ranges_follow_the_visible_order_of_keyed_rows() {
        let by_name = ["door", "glazing", "roof", "wall"];
        let by_size = ["roof", "door", "wall", "glazing"];
        let mut selection = Selection::default();
        selection.select("door", false, false, &by_name);
        selection.select("roof", true, false, &by_name);
        assert_eq!(rows(&selection), ["door", "glazing", "roof"]);
        selection.select("wall", true, false, &by_size);
        assert_eq!(rows(&selection), ["door", "wall"], "re-sorted");
        selection.select("glazing", true, false, &["glazing", "wall"]);
        assert_eq!(rows(&selection), ["glazing"], "the anchor is filtered out");
        assert!(selection.is_cursor("glazing"));
    }

    #[test]
    fn keys_move_the_cursor_over_visible_rows() {
        let visible = [1, 3, 5, 7, 9];
        let mut selection = RowSelection::default();
        for (key, shift, secondary, expected, cursor) in [
            ("home", false, false, &[1][..], Some(1)),
            ("down", false, false, &[3], Some(3)),
            ("down", true, false, &[3, 5], Some(5)),
            ("end", true, false, &[3, 5, 7, 9], Some(9)),
            ("home", false, false, &[1], Some(1)),
            ("up", false, false, &[1], Some(1)),
            ("down", false, true, &[1], Some(3)),
            ("space", false, true, &[1, 3], Some(3)),
            ("space", false, false, &[1], Some(3)),
            ("a", false, true, &[1, 3, 5, 7, 9], Some(3)),
            ("x", false, false, &[1, 3, 5, 7, 9], Some(3)),
            ("end", false, true, &[1, 3, 5, 7, 9], Some(9)),
            ("up", false, true, &[1, 3, 5, 7, 9], Some(7)),
            ("space", false, false, &[1, 3, 5, 9], Some(7)),
            ("home", false, true, &[1, 3, 5, 9], Some(1)),
            ("space", true, false, &[1, 3, 5, 7], Some(1)),
            ("down", false, true, &[1, 3, 5, 7], Some(3)),
            ("space", false, true, &[1, 5, 7], Some(3)),
            ("end", true, true, &[1, 3, 5, 7, 9], Some(9)),
            ("escape", false, false, &[], Some(9)),
        ] {
            selection.key(key, shift, secondary, &visible);
            assert_eq!(rows(&selection), expected, "{key}");
            assert_eq!(selection.cursor(), cursor.as_ref(), "{key}");
        }
        for (key, secondary, visible, handled) in [
            ("escape", false, &visible[..], None),
            ("down", false, &[], None),
            ("up", false, &visible, Some(Some(3))),
            ("a", true, &[1, 3], Some(None)),
        ] {
            let outcome = selection.key(key, false, secondary, visible);
            assert_eq!(outcome, handled, "{key}");
        }
    }

    #[test]
    fn a_single_select_list_steps_from_the_current_row_and_stops_at_the_ends() {
        let visible = [1, 3, 5];
        for (current, key, expected) in [
            (Some(1), "down", Some(1)),
            (Some(5), "down", Some(2)),
            (Some(1), "up", Some(0)),
            (Some(3), "end", Some(2)),
            (Some(5), "home", Some(0)),
            (None, "down", Some(1)),
            (Some(7), "up", Some(0)),
            (Some(3), "space", None),
            (Some(3), "a", None),
        ] {
            let step = RowSelection::step(current.as_ref(), key, &visible);
            assert_eq!(step, expected, "{key} from {current:?}");
        }
        assert_eq!(RowSelection::step(None, "down", &[]), None);
    }
}

/// The mouse and keyboard walk every multi-select view is put through.
#[cfg(test)]
pub(crate) mod walk {
    use gpui_kit::{Modifiers, Pixels, Point, VisualTestContext};

    pub(crate) const ROWS: usize = 6;

    enum Step {
        /// A click on a row, with Ctrl and with Shift.
        Click(usize, bool, bool),
        ClickBelowRows,
        Keys(&'static str),
    }

    /// `at` places a row, or the empty area below the rows; `selected` reads
    /// the selection back.
    pub(crate) fn run(
        cx: &mut VisualTestContext,
        at: impl Fn(Option<usize>) -> Point<Pixels>,
        selected: impl Fn(&mut VisualTestContext) -> Vec<usize>,
    ) {
        use Step::*;
        let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let steps = [
            (Click(0, false, false), &[0][..]),
            (Click(2, true, false), &[0, 2]),
            (Click(4, true, true), &[0, 2, 3, 4]),
            (Click(3, false, true), &[2, 3]),
            (Click(2, true, false), &[3]),
            (Keys("secondary-a"), &[0, 1, 2, 3, 4, 5]),
            (Keys("escape"), &[]),
            (Click(1, false, false), &[1]),
            (Keys("shift-down"), &[1, 2]),
            (Keys("space"), &[1]),
            (ClickBelowRows, &[]),
        ];
        for (step, (action, expected)) in steps.into_iter().enumerate() {
            match action {
                Click(row, ctrl, shift) => {
                    let held = if ctrl {
                        secondary
                    } else {
                        Modifiers::default()
                    };
                    cx.simulate_click(at(Some(row)), Modifiers { shift, ..held });
                }
                ClickBelowRows => cx.simulate_click(at(None), Modifiers::default()),
                Keys(keys) => cx.simulate_keystrokes(keys),
            }
            assert_eq!(selected(cx), expected, "step {step}");
        }
    }
}
