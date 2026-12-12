//! A virtualised tree in the row language of lists and tables: collapsing
//! branches, selection, tri-state checks, lazy children, a filter, inline
//! rename, drag to reorder, and columns that make it a tree table.
mod model;
mod row;
mod state;

pub use model::{DropPosition, TreeItem};
pub use row::TreeRow;
pub use state::{TreeEvent, TreeState};

use crate::menu::Menu;
use crate::scroll::{ScrollbarExt, ScrollbarStyle};
use crate::strings::Text;
use crate::table::{Column, CopyRows, Header, Shell};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ElementId, Entity, InteractiveElement, IntoElement, RenderOnce, Role,
    SharedString, Styled, Window, uniform_list,
};
use row::{RenderRow, RowMenu, Rows};
use state::{Options, TreeDrag};
use std::rc::Rc;

/// A tree over the nodes held by a [`TreeState`]. Its options cover a plain
/// outline, a checkbox tree, an explorer with rename and drag, and, with
/// [`Tree::columns`], a tree table.
#[derive(IntoElement)]
pub struct Tree<K: Ord + Clone + 'static> {
    id: ElementId,
    state: Entity<TreeState<K>>,
    columns: Option<Rc<[Column]>>,
    label: Column,
    render: Option<RenderRow<K>>,
    menu: Option<RowMenu<K>>,
    multi: bool,
    checkable: bool,
    guides: bool,
    indent: f32,
    movable: bool,
    header: bool,
    grid: bool,
    separators: Option<bool>,
    empty: Option<AnyElement>,
    scrollbar: ScrollbarStyle,
}

impl<K: Ord + Clone + 'static> ScrollbarExt for Tree<K> {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl<K: Ord + Clone + 'static> Tree<K> {
    pub fn new(id: impl Into<ElementId>, state: &Entity<TreeState<K>>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            columns: None,
            label: Column::new("label", "").flex(),
            render: None,
            menu: None,
            multi: false,
            checkable: false,
            guides: true,
            indent: crate::theme::metrics().indent,
            movable: false,
            header: true,
            grid: false,
            separators: None,
            empty: None,
            scrollbar: ScrollbarStyle::default(),
        }
    }

    /// A property inspector: caption nodes are its categories, the tree
    /// column names each property and the value column edits it as text, or
    /// as the editor [`Cell::edit_as`](crate::Cell::edit_as) gives a cell.
    pub fn inspector(id: impl Into<ElementId>, state: &Entity<TreeState<K>>) -> Self {
        Self::new(id, state)
            .columns([
                Column::new("name", Text::Property.get())
                    .width(crate::theme::metrics().name_column),
                Column::new("value", Text::Value.get()).flex().text(),
            ])
            .header(false)
            .guides(false)
            .grid()
    }

    /// Ctrl and Shift select several rows, as in a list.
    pub fn multi_select(mut self) -> Self {
        self.multi = true;
        self
    }
    /// Leads every row with a checkbox; a branch reflects and sets its leaves.
    pub fn checkable(mut self) -> Self {
        self.checkable = true;
        self
    }
    /// Hairlines that carry each open branch down its children; on by default.
    pub fn guides(mut self, guides: bool) -> Self {
        self.guides = guides;
        self
    }
    /// The indent of one level, 16px by default.
    pub fn indent(mut self, indent: f32) -> Self {
        self.indent = indent;
        self
    }
    /// Rows drag onto each other; the tree reports [`TreeEvent::Moved`].
    pub fn movable(mut self) -> Self {
        self.movable = true;
        self
    }
    /// F2 or a slow second click edits a label in place and reports
    /// [`TreeEvent::Renamed`].
    pub fn renamable(mut self) -> Self {
        self.label = self.label.text();
        self
    }
    /// Renamable, rejecting a name with the reason shown on the row.
    pub fn validate_name(mut self, f: impl Fn(&str) -> Result<(), SharedString> + 'static) -> Self {
        self.label = self.label.text().validate(f);
        self
    }
    /// A tree table: the first column holds the hierarchy and each further
    /// one a [`TreeRow::cell`], shown and edited as in a table.
    pub fn columns(mut self, columns: impl IntoIterator<Item = Column>) -> Self {
        self.columns = Some(columns.into_iter().collect());
        self
    }
    /// Hide the header row of a tree table.
    pub fn header(mut self, header: bool) -> Self {
        self.header = header;
        self
    }
    /// Vertical lines between the columns of a tree table.
    pub fn grid(mut self) -> Self {
        self.grid = true;
        self
    }
    /// Hairlines under rows: off for a tree, on for a tree table by default.
    pub fn separators(mut self, separators: bool) -> Self {
        self.separators = Some(separators);
        self
    }
    /// What a row adds when it comes on screen: a leading element, trailing
    /// toggles and actions, and the cells of a tree table.
    pub fn rows(mut self, render: impl Fn(&K, &mut Window, &mut App) -> TreeRow + 'static) -> Self {
        self.render = Some(Rc::new(render));
        self
    }
    /// Builds the menu a right-click on a row opens.
    pub fn context_menu(
        mut self,
        build: impl Fn(&K, &mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.menu = Some(Rc::new(build));
        self
    }
    /// Shown while there are no rows, as when a filter matches nothing.
    pub fn empty(mut self, empty: impl IntoElement) -> Self {
        self.empty = Some(empty.into_any_element());
        self
    }
}

impl<K: Ord + Clone + 'static> RenderOnce for Tree<K> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let host = window.current_view();
        let plain = self.columns.is_none();
        let columns = self.columns.unwrap_or_else(|| Rc::new([self.label]));
        let options = Options {
            multi: self.multi,
            checkable: self.checkable,
            renamable: columns.first().is_some_and(Column::editable),
        };
        let frame = self.state.update(cx, |state, cx| {
            state.sync(options, columns.clone(), host, cx)
        });
        let grid = self.state.read(cx).grid.clone();
        let table = grid.read(cx);
        let scroll = table.scroll.clone();
        let header = (!plain && self.header).then(|| {
            Header {
                table: &grid,
                columns: &columns,
                widths: &frame.widths,
                sort: table.sort(),
                grid: self.grid,
            }
            .render()
        });
        let copy: CopyRows = {
            let shown = columns.len() - 1;
            let (flat, tree, render) =
                (frame.flat.clone(), self.state.clone(), self.render.clone());
            Rc::new(move |rows, window, cx| {
                let row = |at: &usize, window: &mut Window, cx: &mut App| {
                    let label = tree.read(cx).model.label(flat.rows[*at].node);
                    let built = render.as_ref().map(|f| f(&flat.keys[*at], window, cx));
                    let cells = built.iter().flat_map(TreeRow::copy_cells).take(shown);
                    std::iter::once(label).chain(cells).collect()
                };
                rows.iter().map(|at| row(at, window, cx)).collect()
            })
        };
        grid.update(cx, |grid, _| grid.copy = Some(copy));
        let count = frame.flat.rows.len();
        let width = if plain { 0. } else { frame.widths.iter().sum() };
        let rows = Rows {
            tree: self.state.clone(),
            grid: grid.clone(),
            frame,
            columns,
            plain,
            render: self.render,
            menu: self.menu,
            guides: self.guides,
            indent: self.indent,
            movable: self.movable,
            grid_lines: self.grid,
            separators: self.separators.unwrap_or(!plain),
        };
        let body = uniform_list("rows", count, move |range, window, cx| {
            range
                .map(|index| rows.row(index, window, cx))
                .collect::<Vec<_>>()
        })
        .track_scroll(&scroll)
        .flex_1()
        .min_h_0()
        .when(self.movable, |list| {
            let (over, dropped) = (self.state.clone(), self.state.clone());
            list.on_drag_move::<TreeDrag<K>>(move |event, _, cx| {
                let drag = event.drag(cx);
                if drag.tree != over.entity_id() {
                    return;
                }
                let key = drag.key.clone();
                let pointer = event.event.position;
                let scrolled = scroll.0.borrow().base_handle.offset().y;
                let y = event
                    .bounds
                    .contains(&pointer)
                    .then(|| f32::from(pointer.y - event.bounds.top() - scrolled));
                over.update(cx, |tree, cx| tree.drag_over(&key, y, cx));
            })
            .on_drop::<TreeDrag<K>>(move |drag, _, cx| {
                if drag.tree == dropped.entity_id() {
                    dropped.update(cx, |tree, cx| tree.drop_on(&drag.key, cx));
                }
            })
        });
        let keyed = self.state;
        Shell {
            id: self.id,
            state: grid,
            role: if plain { Role::Tree } else { Role::TreeGrid },
            header,
            body: body.into_any_element(),
            width,
            empty: self.empty.filter(|_| count == 0),
            on_key: Box::new(move |event, _, cx| {
                keyed.update(cx, |tree, cx| tree.key_down(event, cx))
            }),
            markers: None,
            scrollbar: self.scrollbar,
        }
        .render(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::MenuItem;
    use crate::selection::Selection;
    use crate::theme;
    use gpui_kit::base::CheckboxState;
    use gpui_kit::{
        AppContext, Context, Focusable, Modifiers, MouseButton, MouseDownEvent, ParentElement,
        Render, TestAppContext, VisualTestContext, div, point, px,
    };
    use std::cell::{Cell as Counter, RefCell};

    type Events = Rc<RefCell<Vec<TreeEvent<usize>>>>;

    struct Explorer {
        tree: Entity<TreeState<usize>>,
        built: Rc<Counter<usize>>,
        events: Events,
    }

    impl Render for Explorer {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let built = self.built.clone();
            div().size_full().flex().flex_col().child(
                Tree::new("explorer", &self.tree)
                    .multi_select()
                    .checkable()
                    .renamable()
                    .rows(move |_, _, _| {
                        built.set(built.get() + 1);
                        TreeRow::new()
                    })
                    .context_menu(|_, _, _| Menu::new().item(MenuItem::new("Rename"))),
            )
        }
    }

    fn explorer(
        items: Vec<TreeItem<usize>>,
        cx: &mut TestAppContext,
    ) -> (Entity<Explorer>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let tree = cx.new(|cx| TreeState::new(window, cx));
            tree.update(cx, |tree, cx| tree.set_items(items, cx));
            let events = Events::default();
            let seen = events.clone();
            cx.subscribe(&tree, move |_, _, event: &TreeEvent<usize>, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach();
            tree.focus_handle(cx).focus(window, cx);
            Explorer {
                tree,
                built: Rc::default(),
                events,
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        (view, cx)
    }

    fn project() -> Vec<TreeItem<usize>> {
        let leaf = TreeItem::new;
        vec![
            leaf(0, "Project")
                .child(
                    leaf(1, "Sheets")
                        .children([leaf(2, "A-101 Plan"), leaf(3, "A-201 Elevations")]),
                )
                .child(leaf(4, "Xrefs").lazy())
                .child(leaf(5, "Standards").child(leaf(6, "Layers.dws"))),
            leaf(7, "Archive"),
        ]
    }

    #[gpui_kit::test]
    fn a_fifty_thousand_node_tree_builds_only_visible_rows(cx: &mut TestAppContext) {
        let groups = (0..50).map(|group| {
            let first = group * 1_001;
            TreeItem::new(first, format!("Group {group}")).children(
                (1..=1_000).map(|sheet| TreeItem::new(first + sheet, format!("Sheet {sheet}"))),
            )
        });
        let (view, cx) = explorer(groups.collect(), cx);
        let (tree, built) = view.read_with(cx, |view, _| (view.tree.clone(), view.built.clone()));
        tree.update(cx, |tree, cx| tree.expand_all(cx));
        built.set(0);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(tree.update(cx, |tree, _| tree.visible().len()), 50_050);
        let built = built.get();
        assert!(built > 0 && built < 200, "{built} of 50,050 rows built");
    }

    #[gpui_kit::test]
    fn a_right_click_selects_and_focuses_its_row_before_the_menu_opens(cx: &mut TestAppContext) {
        let (view, cx) = explorer(project(), cx);
        cx.update(|window, cx| {
            crate::menu::init(cx);
            window.activate_window();
            window.blur(cx);
        });
        let tree = view.read_with(cx, |view, _| view.tree.clone());
        let archive = point(px(300.), px(theme::metrics().row * 1.5));
        let (button, modifiers) = (MouseButton::Right, Modifiers::default());
        cx.simulate_event(MouseDownEvent {
            button,
            position: archive,
            modifiers,
            click_count: 1,
            first_mouse: false,
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let rows: Vec<usize> = tree.read_with(cx, |tree, cx| {
            tree.selection(cx).rows().iter().copied().collect()
        });
        assert_eq!(rows, [7], "the row under the press is selected");
        cx.simulate_keystrokes("escape");
        let focus = tree.read_with(cx, |tree, cx| tree.focus_handle(cx));
        let focused = cx.update(|window, cx| focus.contains_focused(window, cx));
        assert!(
            focused,
            "the tree took focus, and has it back from the menu"
        );
    }

    #[gpui_kit::test]
    fn keys_and_clicks_open_load_filter_check_and_rename(cx: &mut TestAppContext) {
        let (view, cx) = explorer(project(), cx);
        let (tree, events) = view.read_with(cx, |view, _| (view.tree.clone(), view.events.clone()));
        let visible =
            |cx: &mut VisualTestContext| tree.update(cx, |tree, _| tree.visible().to_vec());
        let cursor = |cx: &mut VisualTestContext| {
            tree.read_with(cx, |tree, cx| tree.selection(cx).cursor().copied())
        };
        let reported = || std::mem::take(&mut *events.borrow_mut());
        let expanded = |key, load| TreeEvent::Expanded { key, load };
        use TreeEvent::{Activated, CheckChanged, Collapsed, SelectionChanged};

        for (keys, at, rows, events) in [
            ("home", 0, &[0, 7][..], vec![SelectionChanged]),
            ("right", 0, &[0, 1, 4, 5, 7], vec![expanded(0, false)]),
            ("right", 1, &[0, 1, 4, 5, 7], vec![SelectionChanged]),
            ("right", 1, &[0, 1, 2, 3, 4, 5, 7], vec![expanded(1, false)]),
            ("right", 2, &[0, 1, 2, 3, 4, 5, 7], vec![SelectionChanged]),
            ("right", 2, &[0, 1, 2, 3, 4, 5, 7], vec![]),
            ("left", 1, &[0, 1, 2, 3, 4, 5, 7], vec![SelectionChanged]),
            ("left", 1, &[0, 1, 4, 5, 7], vec![Collapsed(1)]),
            (
                "*",
                1,
                &[0, 1, 2, 3, 4, 5, 6, 7],
                vec![expanded(1, false), expanded(4, true), expanded(5, false)],
            ),
        ] {
            cx.simulate_keystrokes(keys);
            assert_eq!(
                (cursor(cx), visible(cx)),
                (Some(at), rows.to_vec()),
                "{keys}"
            );
            assert_eq!(reported(), events, "{keys}");
        }

        assert!(tree.read_with(cx, |tree, _| tree.is_loading(&4)));
        tree.update(cx, |tree, cx| {
            tree.set_children(&4, [TreeItem::new(8, "Site.dwg")], cx)
        });
        assert!(!tree.read_with(cx, |tree, _| tree.is_loading(&4)));
        let all = [0, 1, 2, 3, 4, 8, 5, 6, 7];
        assert_eq!(visible(cx), all);

        cx.simulate_keystrokes("s");
        assert_eq!(cursor(cx), Some(8), "the next label starting with s");
        cx.simulate_keystrokes("t");
        assert_eq!(cursor(cx), Some(5), "st refines to Standards");
        reported();

        tree.update(cx, |tree, cx| tree.set_filter("a-", cx));
        assert_eq!(visible(cx), [0, 1, 2, 3]);
        tree.update(cx, |tree, cx| tree.collapse(&1, cx));
        assert_eq!(visible(cx), [0, 1]);
        tree.update(cx, |tree, cx| tree.set_filter("", cx));
        assert_eq!(visible(cx), all, "clearing restores the expansion");
        reported();

        cx.simulate_keystrokes("space");
        assert_eq!(reported(), [CheckChanged]);
        let checks = tree.update(cx, |tree, _| {
            (
                tree.checked().clone(),
                tree.check_state(&5),
                tree.check_state(&0),
            )
        });
        let (checked, partial) = (CheckboxState::Checked, CheckboxState::Indeterminate);
        assert_eq!(checks, ([6].into(), checked, partial));

        cx.simulate_keystrokes("end enter");
        assert_eq!(reported(), [SelectionChanged, Activated(7)]);

        let at = |x: f32, row: usize| point(px(x), px(theme::metrics().row * (row as f32 + 0.5)));
        cx.simulate_click(at(theme::metrics().s4 + 10., 0), Modifiers::default());
        assert_eq!((cursor(cx), visible(cx)), (Some(7), vec![0, 7]));
        assert_eq!(reported(), [Collapsed(0)], "a chevron leaves the selection");
        cx.simulate_click(at(300., 0), Modifiers::default());
        assert_eq!((cursor(cx), reported()), (Some(0), vec![SelectionChanged]));
        let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
        cx.simulate_click(at(300., 1), ctrl);
        let selected = |selection: &Selection<usize>| selection.rows().iter().copied().collect();
        let rows: Vec<usize> = tree.read_with(cx, |tree, cx| selected(tree.selection(cx)));
        assert_eq!(rows, [0, 7], "Ctrl adds a row");
        reported();

        cx.simulate_keystrokes("home f2");
        assert!(tree.read_with(cx, |tree, cx| tree.is_editing(cx)));
        cx.simulate_input("Riverside");
        cx.simulate_keystrokes("enter");
        let renamed = TreeEvent::Renamed {
            key: 0,
            label: "Riverside".into(),
        };
        assert_eq!(reported(), [SelectionChanged, renamed]);
        assert!(!tree.read_with(cx, |tree, cx| tree.is_editing(cx)));
    }
}
