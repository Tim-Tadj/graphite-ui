//! Scrollbars: the overlaid default beside the classic reserved gutter, with
//! and without step arrows, the visibilities, both axes with their corner, a
//! stable gutter, hidden bars, a bar drawn by the application, extent bars
//! over a drafted plan, and a menu and a select whose popups scroll under
//! classic bars.
use super::{FIELD_WIDTH, GalleryPage, sample};
use crate::menu::MenuPopup;
use crate::theme::{self, Tone, palette};
use crate::{
    self as ui, Column, ExtentHandle, List, ListRow, Menu, MenuItem, ScrollFrame, ScrollbarExt,
    ScrollbarGutter, ScrollbarParts, ScrollbarPlacement, ScrollbarStyle, ScrollbarVisibility,
    SelectModel, Table, TableRow, TableState, TextExt, text,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, IntoElement, ParentElement, Pixels, Point,
    Size, Styled, Window, div, point, px, relative,
};
use std::cell::Cell;
use std::rc::Rc;

const HEIGHT: f32 = 168.;
/// Narrower than the columns, so the table scrolls both ways.
const TABLE_WIDTH: f32 = 440.;
const EXTENT_W: f32 = 1200.;
const EXTENT_H: f32 = 900.;
const EXTENT_VIEW_H: f32 = 140.;
const CELL: f32 = 150.;

pub(super) struct Scrollbars {
    table: Entity<TableState<usize>>,
    menu: Entity<MenuPopup>,
    select: Entity<SelectModel>,
    extent_origin: Rc<Cell<Point<Pixels>>>,
}

impl Scrollbars {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let sheets: Vec<String> = (0..40).map(sheet).collect();
        Self {
            table: cx.new(|cx| TableState::new(window, cx)),
            menu: MenuPopup::build(sheet_menu(), None, window, cx),
            select: ui::select_state(&sheets, 0, window, cx),
            extent_origin: Rc::new(Cell::new(point(px(300.), px(220.)))),
        }
    }
}

/// A drafted plan the extent bars pan over: a grid of rooms at `origin`.
fn drafting(origin: Point<Pixels>) -> Div {
    let room = |col: usize, row: usize| {
        div()
            .absolute()
            .left(px(col as f32 * CELL + 4.))
            .top(px(row as f32 * CELL + 4.))
            .w(px(CELL - 8.))
            .h(px(CELL - 8.))
            .border_1()
            .border_color(palette().border_strong)
            .pl(px(theme::metrics().s4))
            .pt(px(theme::metrics().s2))
            .child(text::small(format!("{}-{}", col + 1, row + 1)).muted())
    };
    let rooms = (0..6).flat_map(|row| (0..8).map(move |col| room(col, row)));
    div().relative().size_full().overflow_hidden().child(
        div()
            .absolute()
            .left(-origin.x)
            .top(-origin.y)
            .w(px(EXTENT_W))
            .h(px(EXTENT_H))
            .children(rooms),
    )
}

fn sheet(at: usize) -> String {
    format!("A-{:03} Floor plan.dwg", 101 + at)
}

/// Taller than its cap, so it scrolls.
fn sheet_menu() -> Menu {
    (0..40)
        .fold(Menu::new().label("Open sheet"), |menu, at| {
            menu.item(MenuItem::new(sheet(at)))
        })
        .max_height(HEIGHT)
        .classic_scrollbar()
}

fn sheets(id: &'static str, count: usize, style: ScrollbarStyle) -> impl IntoElement {
    let rows = (0..count).map(|at| ListRow::new((id, at), sheet(at)));
    div()
        .h(px(HEIGHT))
        .flex()
        .flex_col()
        .child(List::new(id).scrollbar(style).children(rows))
}

fn labelled(label: &'static str, content: impl IntoElement) -> impl IntoElement {
    text::column()
        .flex_1()
        .min_w_0()
        .gap(px(theme::metrics().s4))
        .child(text::small(label).muted())
        .child(content)
}

fn row(children: impl IntoIterator<Item = AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .gap(px(theme::metrics().s12))
        .children(children)
}

/// A thin accent line where the thumb would be: drawn, not dragged.
fn slim(parts: ScrollbarParts, _: &mut Window, _: &mut App) -> AnyElement {
    let (viewport, content) = (parts.viewport.height, parts.content.height);
    if content <= viewport {
        return div().into_any_element();
    }
    let at = -parts.handle.offset().y / content;
    div()
        .size_full()
        .child(
            div()
                .absolute()
                .right(px(theme::metrics().s2))
                .w(px(theme::metrics().s2))
                .top(relative(at))
                .h(relative(viewport / content))
                .bg(palette().accent),
        )
        .into_any_element()
}

impl GalleryPage {
    pub(super) fn scrollbars(&self) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let classic = ScrollbarStyle::classic();
        let visibility = |visibility| ScrollbarStyle {
            visibility: Some(visibility),
            ..ScrollbarStyle::default()
        };
        let placements = row([
            labelled(
                "Overlay, the default",
                sheets("overlay", 40, ScrollbarStyle::default()),
            )
            .into_any_element(),
            labelled("Classic", sheets("classic", 40, classic)).into_any_element(),
            labelled(
                "Classic with arrows",
                sheets(
                    "arrows",
                    40,
                    ScrollbarStyle {
                        arrows: Some(true),
                        ..classic
                    },
                ),
            )
            .into_any_element(),
        ]);
        let visibilities = row([
            labelled(
                "While scrolling",
                sheets(
                    "scrolling",
                    40,
                    visibility(ScrollbarVisibility::WhileScrolling),
                ),
            )
            .into_any_element(),
            labelled(
                "On hover",
                sheets("hover", 40, visibility(ScrollbarVisibility::OnHover)),
            )
            .into_any_element(),
            labelled(
                "Always",
                sheets("always", 40, visibility(ScrollbarVisibility::Always)),
            )
            .into_any_element(),
        ]);
        let stable = ScrollbarStyle {
            gutter: Some(ScrollbarGutter::Stable),
            ..classic
        };
        let gutters = row([
            labelled("Auto gutter, short", sheets("auto", 3, classic)).into_any_element(),
            labelled("Stable gutter, short", sheets("stable", 3, stable)).into_any_element(),
            labelled("Hidden", sheets("hidden", 40, ScrollbarStyle::hidden())).into_any_element(),
        ]);
        let both = div()
            .w(px(TABLE_WIDTH))
            .h(px(HEIGHT))
            .flex()
            .flex_col()
            .child(
                Table::new("scroll-table", &self.scrollbars.table)
                    .columns(
                        ["Sheet", "Title", "Revision", "Status", "Plotted"]
                            .into_iter()
                            .map(|name| Column::new(name, name).width(160.)),
                    )
                    .rows((0..40).collect::<Vec<_>>(), |range, _, _| {
                        range
                            .map(|at| {
                                TableRow::new()
                                    .cell(format!("A-{:03}", 101 + at))
                                    .cell("Floor plan")
                                    .cell("C")
                                    .cell("Issued")
                                    .cell("Today")
                            })
                            .collect()
                    })
                    .scrollbar(ScrollbarStyle {
                        arrows: Some(true),
                        ..classic
                    }),
            );
        let custom = ScrollbarStyle {
            placement: Some(ScrollbarPlacement::Reserved),
            thickness: Some(8.),
            ..ScrollbarStyle::custom(slim)
        };
        let popups = row([
            labelled("A menu capped in height", self.scrollbars.menu.clone()).into_any_element(),
            labelled(
                "A select",
                self.trigger(
                    "classic-select",
                    ui::select(&self.scrollbars.select, "Sheet", FIELD_WIDTH).classic_scrollbar(),
                ),
            )
            .into_any_element(),
        ]);
        let origin = self.scrollbars.extent_origin.clone();
        let origin_value = origin.get();
        let reported = origin.clone();
        let handle = ExtentHandle::new(
            Size::new(px(EXTENT_W), px(EXTENT_H)),
            Size::new(px(TABLE_WIDTH), px(EXTENT_VIEW_H)),
            origin_value,
            move |moved| reported.set(moved),
        );
        let extent = labelled(
            "A pan and zoom view, with markers",
            div()
                .w(px(TABLE_WIDTH))
                .h(px(EXTENT_VIEW_H))
                .flex()
                .flex_col()
                .child(
                    ScrollFrame::new("extent", drafting(origin_value))
                        .vertical_extent(&handle)
                        .horizontal_extent(&handle)
                        .markers(|_| vec![0.25, 0.55, 0.85], Tone::Info)
                        .scrollbar(ScrollbarStyle {
                            visibility: Some(ScrollbarVisibility::Always),
                            ..ScrollbarStyle::default()
                        }),
                ),
        );
        (
            vec![
                sample("Placement", placements),
                sample("Visibility", visibilities),
                sample("In popups", popups),
            ],
            vec![
                sample("Both axes, with arrows", both),
                sample("Gutters", gutters),
                sample("Drawn by the application", sheets("custom", 40, custom)),
                sample("Extent bars", extent),
            ],
        )
    }
}
