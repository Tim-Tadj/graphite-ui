//! One tree row: indent guides, the chevron or spinner, the optional check,
//! icon and label, the trailing edge, and the cells of a tree table.
use super::model::{DropPosition, Load, Row};
use super::state::{Frame, Toggle, TreeDrag, TreeState};
use crate::button::{Join, Variant, control};
use crate::icons::icon_at;
use crate::list::DragPreview;
use crate::menu::{Menu, context_menu};
use crate::row::{Check, RowFrame, RowState, chevron, trailing};
use crate::status::{count_badge, spinner, tag};
use crate::table::{Cell, Column, RowCells, Slot, TableState, Target};
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use crate::{Glyph, icon};
use gpui_kit::component::IconNamed;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Div, Entity, InteractiveElement, IntoElement, Modifiers,
    MouseButton, ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Toggled, Window, div, px,
};
use std::ops::Range;
use std::rc::Rc;

/// A trailing icon that flips between two glyphs, as an eye does.
struct IconToggle {
    label: SharedString,
    on: SharedString,
    off: SharedString,
    checked: bool,
    click: Toggle,
}

/// What the application adds to one row when it comes on screen.
#[derive(Default)]
pub struct TreeRow {
    leading: Option<AnyElement>,
    toggles: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    cells: Vec<Cell>,
    gutter: Option<SharedString>,
    marks: Vec<Range<usize>>,
    badge: Option<SharedString>,
    icons: Vec<IconToggle>,
}

impl TreeRow {
    pub fn new() -> Self {
        Self::default()
    }
    /// An element in place of the icon, such as a colour swatch.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }
    /// A trailing control that is always visible, such as a lock toggle.
    pub fn toggle(mut self, element: impl IntoElement) -> Self {
        self.toggles.push(element.into_any_element());
        self
    }
    /// A trailing action shown while the row is hovered or selected.
    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
        self
    }
    /// Right-aligned text in a fixed gutter before the row's indent, such as
    /// the page a search hit is on. Give it to every row that should line up.
    pub fn gutter(mut self, text: impl Into<SharedString>) -> Self {
        self.gutter = Some(text.into());
        self
    }
    /// Tints these byte ranges of the label, as the matches of a search are.
    /// They replace the tint a tree's own filter would give.
    pub fn highlight(mut self, ranges: impl IntoIterator<Item = Range<usize>>) -> Self {
        self.marks = ranges.into_iter().collect();
        self
    }
    /// A count pill at the trailing edge, before the toggles.
    pub fn badge(mut self, text: impl Into<SharedString>) -> Self {
        self.badge = Some(text.into());
        self
    }
    /// A trailing toggle that shows `on` while `checked` and `off` otherwise.
    /// `label` names what it controls. The click carries its modifiers, so
    /// that Alt can isolate; Space with or without a modifier presses the
    /// first toggle of the cursor row from the keyboard.
    pub fn icon_toggle(
        mut self,
        label: impl Into<SharedString>,
        on: impl IconNamed,
        off: impl IconNamed,
        checked: bool,
        on_click: impl Fn(Modifiers, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.icons.push(IconToggle {
            label: label.into(),
            on: on.path(),
            off: off.path(),
            checked,
            click: Rc::new(on_click),
        });
        self
    }
    /// The cell of the next column after the tree column.
    pub fn cell(mut self, cell: impl Into<Cell>) -> Self {
        self.cells.push(cell.into());
        self
    }
    pub(super) fn copy_cells(&self) -> impl Iterator<Item = String> + '_ {
        self.cells.iter().map(Cell::copy_text)
    }
}

pub(super) type RenderRow<K> = Rc<dyn Fn(&K, &mut Window, &mut App) -> TreeRow>;
pub(super) type RowMenu<K> = Rc<dyn Fn(&K, &mut Window, &mut App) -> Menu>;
/// Makes a row accept a kind of drag that did not start in the tree.
pub(super) type RowDrop<K> = Rc<dyn Fn(Stateful<Div>, &K) -> Stateful<Div>>;

/// What every row of one frame is drawn with.
pub(super) struct Rows<K> {
    pub tree: Entity<TreeState<K>>,
    pub grid: Entity<TableState<K>>,
    pub frame: Frame<K>,
    pub columns: Rc<[Column]>,
    /// No columns: the label fills the row.
    pub plain: bool,
    pub render: Option<RenderRow<K>>,
    pub menu: Option<RowMenu<K>>,
    pub target: Option<RowDrop<K>>,
    pub guides: bool,
    pub indent: f32,
    pub movable: bool,
    pub grid_lines: bool,
    pub separators: bool,
}

/// What a row copies out of its node before it builds elements.
struct Shown<K> {
    key: K,
    label: SharedString,
    icon: Option<SharedString>,
    meta: Option<SharedString>,
    tag: Option<SharedString>,
    caption: bool,
    disabled: bool,
    loading: bool,
    depth: usize,
    /// Per ancestor level, whether its guide belongs to the cursor's parent.
    guides: Vec<bool>,
    drop: Option<DropPosition>,
}

impl<K: Ord + Clone + 'static> Rows<K> {
    fn shown(&self, row: Row, cx: &App) -> Shown<K> {
        let tree = self.tree.read(cx);
        let node = &tree.model.nodes[row.node];
        let mut guides: Vec<bool> = tree
            .model
            .ancestors(row.node)
            .map(|above| Some(above) == self.frame.guide)
            .collect();
        guides.reverse();
        Shown {
            key: node.key.clone(),
            label: node.label.clone(),
            icon: node
                .open_icon
                .clone()
                .filter(|_| row.open)
                .or_else(|| node.icon.clone()),
            meta: node.meta.clone(),
            tag: node.tag.clone(),
            caption: node.caption,
            disabled: node.disabled,
            loading: node.load == Load::Loading,
            depth: node.depth,
            guides,
            drop: tree
                .drop
                .as_ref()
                .filter(|(target, _)| target == &node.key && cx.has_active_drag())
                .map(|(_, position)| *position),
        }
    }

    fn inset(&self, depth: usize, gutter: f32) -> f32 {
        gutter + theme::metrics().s4 + depth as f32 * self.indent
    }

    fn chevron(&self, index: usize, row: Row, shown: &Shown<K>) -> impl IntoElement + use<K> {
        let slot = div()
            .id(("chevron", index))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(crate::theme::metrics().chevron))
            .h_full();
        if shown.loading {
            return slot.child(spinner());
        }
        if !row.expandable {
            return slot;
        }
        let (tree, key) = (self.tree.clone(), shown.key.clone());
        slot.child(chevron(row.open).hover(|style| style.text_color(palette().text)))
            .on_click(move |event, _, cx| {
                cx.stop_propagation();
                tree.update(cx, |tree, cx| tree.click_chevron(&key, event, cx));
            })
    }

    fn label(
        &self,
        index: usize,
        shown: &Shown<K>,
        marks: Vec<Range<usize>>,
        cells: &RowCells<K>,
        cx: &App,
    ) -> AnyElement {
        let column = &self.columns[0];
        if cells.editing(0) && !shown.disabled {
            let slot = Slot {
                enter: None,
                ..cells.slot(0, column, 0.)
            };
            return div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(slot.editor())
                .into_any_element();
        }
        let p = palette();
        let text = self.grid.read(cx).shown(&shown.key, column, &shown.label);
        let rejected = column.editable() && column.parse(&text).is_err();
        let line = if shown.caption {
            text::section_label(text)
        } else {
            if marks.is_empty() {
                let mark = self.tree.read(cx).matched(&text);
                text::marked(text, mark)
            } else {
                text::marked_all(text, marks)
            }
        };
        let (tree, key) = (self.tree.clone(), shown.key.clone());
        div()
            .id(("label", index))
            .flex()
            .items_center()
            .min_w_0()
            .h_full()
            .gap(px(theme::metrics().s4))
            .child(line)
            .when(rejected, |this| {
                this.child(
                    icon(Glyph::Alert, theme::metrics().icon_sm)
                        .flex_none()
                        .text_color(p.danger.solid),
                )
            })
            .when(!shown.disabled, |this| {
                this.on_click(move |event, _, cx| {
                    cx.stop_propagation();
                    tree.update(cx, |tree, cx| tree.click_row(key.clone(), event, true, cx));
                })
            })
            .into_any_element()
    }

    fn drop_mark(&self, position: DropPosition, depth: usize, gutter: f32) -> Div {
        let p = palette();
        let line = || {
            div()
                .absolute()
                .left(px(
                    self.inset(depth, gutter) + crate::theme::metrics().chevron
                ))
                .right_0()
                .h(px(theme::metrics().drop_line))
                .bg(p.accent)
        };
        match position {
            DropPosition::Before => line().top_0(),
            DropPosition::After => line().bottom_0(),
            DropPosition::Inside => div()
                .absolute()
                .inset_0()
                .border_1()
                .border_color(p.accent)
                .bg(p.accent.opacity(p.alpha.drop)),
        }
    }

    pub fn row(&self, index: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        self.build(index, index, window, cx)
    }

    /// A branch header pinned over the rows, with ids apart from the row's own.
    pub fn pinned(&self, index: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        self.build(index, index + self.frame.flat.rows.len(), window, cx)
    }

    /// Row `at` of the frame; `id` keeps element ids unique where a row is
    /// drawn twice.
    fn build(&self, at: usize, id: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        let p = palette();
        let row = self.frame.flat.rows[at];
        let shown = self.shown(row, cx);
        let key = &shown.key;
        let cells = RowCells::new(&self.grid, key, window, cx);
        let mut content = match &self.render {
            Some(render) => render(key, window, cx),
            None => TreeRow::default(),
        };
        if cells.row_cursor() {
            let first = content.icons.first().map(|toggle| toggle.click.clone());
            let key = key.clone();
            self.tree
                .update(cx, |tree, _| tree.primary = first.map(|first| (key, first)));
        }
        let gutter = content.gutter.take();
        let inset = gutter.as_ref().map_or(0., |_| theme::metrics().gutter);
        let marks = std::mem::take(&mut content.marks);
        let badge = content.badge.take();
        let icons = std::mem::take(&mut content.icons);
        cells.resolve(
            |column| match column.checked_sub(1) {
                None => Cell::text(shown.label.clone()).target(&self.columns[0], shown.disabled),
                Some(cell) => match (content.cells.get(cell), self.columns.get(column)) {
                    (Some(cell), Some(spec)) => cell.target(spec, shown.disabled),
                    _ => Target::Locked,
                },
            },
            window,
            cx,
        );
        let selected = cells.selected;
        let check = self.frame.checks.as_ref().map(|checks| {
            let tree = self.tree.clone();
            let key = key.clone();
            Check::new(("check", id), checks[row.node], shown.label.clone())
                .tab_stop(false)
                .disabled(shown.disabled)
                .on_change(move |_, _, cx| {
                    tree.update(cx, |tree, cx| tree.toggle_check(&key, cx));
                })
        });
        let guides =
            shown
                .guides
                .iter()
                .enumerate()
                .filter(|_| self.guides)
                .map(|(level, strong)| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(
                            self.inset(level, inset) + crate::theme::metrics().chevron / 2.
                        ))
                        .w(px(1.))
                        .bg(if *strong { p.border_strong } else { p.border })
                });
        let leading = content.leading.or_else(|| {
            shown.icon.clone().map(|path| {
                icon_at(path, theme::metrics().icon)
                    .flex_none()
                    .muted()
                    .into_any_element()
            })
        });
        let toggles =
            badge
                .map(|text| count_badge(text).into_any_element())
                .into_iter()
                .chain(icons.iter().enumerate().map(|(n, toggle)| {
                    icon_toggle(id * ICON_TOGGLES + n, toggle).into_any_element()
                }))
                .chain(content.toggles)
                .collect();
        let edge = trailing(toggles, content.actions, selected).map(|edge| {
            edge.id(("trailing", id))
                .on_click(|_, _, cx| cx.stop_propagation())
        });
        let lead = div()
            .relative()
            .flex()
            .items_center()
            .h_full()
            .overflow_hidden()
            .pl(px(self.inset(shown.depth, inset)))
            .pr(px(theme::metrics().s8))
            .gap(px(theme::metrics().s4))
            .map(|this| match self.plain {
                true => this.flex_1().min_w_0(),
                false => this.flex_none().w(px(self.frame.widths[0])),
            })
            .when(self.grid_lines, |this| {
                this.border_r_1().border_color(p.border)
            })
            .children(gutter.map(|text| {
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(inset))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(text::small(text).tabular())
            }))
            .children(guides)
            .child(self.chevron(id, row, &shown))
            .children(check)
            .children(leading)
            .child(self.label(id, &shown, marks, &cells, cx))
            .children(shown.tag.clone().map(tag))
            .child(text::spacer())
            .children(shown.meta.clone().map(|meta| text::small(meta).flex_none()))
            .children(edge);
        let mut values = content.cells.into_iter();
        let values: Vec<AnyElement> = self
            .columns
            .iter()
            .enumerate()
            .skip(1)
            .map(|(column, spec)| {
                Slot {
                    grid: self.grid_lines,
                    locked: shown.disabled,
                    ..cells.slot(column, spec, self.frame.widths[column])
                }
                .render(values.next(), window, cx)
            })
            .collect();

        let (tree, clicked) = (self.tree.clone(), key.clone());
        let frame = RowFrame::new(("row", id), theme::metrics().row, Role::TreeItem)
            .state(RowState {
                selected,
                cursor: cells.row_cursor() && !cells.editing(0),
                active: cells.focused,
                disabled: shown.disabled,
                striped: false,
            })
            .separator(self.separators)
            .branch(row.expandable.then_some(row.open), shown.depth + 1)
            .label(shown.label.clone())
            .when(shown.caption && !self.plain && !selected, |this| {
                this.bg(p.sunken)
            })
            .on_click(Some(Box::new(move |event, _, cx| {
                tree.update(cx, |tree, cx| {
                    tree.click_row(clicked.clone(), event, false, cx)
                })
            })))
            .child(lead)
            .children(values)
            .children(
                shown
                    .drop
                    .map(|position| self.drop_mark(position, shown.depth, inset)),
            );
        self.wrap(id, frame, &shown)
    }

    /// Makes the row draggable and gives it the context menu.
    fn wrap(&self, index: usize, frame: RowFrame, shown: &Shown<K>) -> AnyElement {
        let node = div().id(("node", index)).w_full().child(frame);
        let node = match &self.target {
            Some(target) => target(node, &shown.key),
            None => node,
        };
        let node = if self.movable && !shown.disabled {
            let tree = self.tree.clone();
            let drag = TreeDrag {
                tree: self.tree.entity_id(),
                key: shown.key.clone(),
            };
            node.on_drag(drag, move |drag, _, _, cx| {
                let label = tree.update(cx, |tree, cx| tree.drag_label(&drag.key, cx));
                cx.new(|_| DragPreview(label))
            })
        } else {
            node
        };
        let Some(menu) = self.menu.clone() else {
            return node.into_any_element();
        };
        let (tree, key, built) = (self.tree.clone(), shown.key.clone(), shown.key.clone());
        let node = node.on_mouse_down(MouseButton::Right, move |_, _, cx| {
            tree.update(cx, |tree, cx| tree.context_row(key.clone(), cx));
        });
        context_menu(node, move |window, cx| menu(&built, window, cx)).into_any_element()
    }
}

/// Room for the toggles of one row among the element ids.
const ICON_TOGGLES: usize = 8;

fn icon_toggle(id: usize, toggle: &IconToggle) -> AnyElement {
    let p = palette();
    let click = toggle.click.clone();
    let path = if toggle.checked {
        &toggle.on
    } else {
        &toggle.off
    };
    let checked = if toggle.checked {
        Toggled::True
    } else {
        Toggled::False
    };
    let button = control(
        ("toggle", id).into(),
        Variant::Ghost,
        true,
        false,
        false,
        Join::None,
    )
    .size(px(theme::metrics().control_sm))
    .accessibility_label(toggle.label.clone())
    .aria_toggled(checked)
    .when(!toggle.checked, |this| this.text_color(p.muted))
    .child(icon_at(path.clone(), theme::metrics().icon_sm))
    .on_click(move |event, window, cx| {
        cx.stop_propagation();
        click(event.modifiers(), window, cx);
    });
    crate::button::tooltip(button, Some(toggle.label.clone())).into_any_element()
}
