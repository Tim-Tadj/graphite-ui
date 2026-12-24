//! Rows dragged on a window, things dropped on them, and menus. Points are given in
//! lines from the top of the first row.
use super::*;
use crate::MenuItem;
use crate::tile_grid::{LONGEST_STEP, TileSide};
use TileSide::{Next, Previous};
use gpui_kit::{
    AppContext, Context, ExternalPaths, FileDropEvent, Focusable, Modifiers, MouseButton, Pixels,
    PlatformInput, Point, Render, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point,
};
use std::cell::RefCell;
use std::time::Instant;

struct Stock;
impl Render for Stock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

type Moves = Rc<RefCell<Vec<(Vec<usize>, RowDrop)>>>;
/// The row clicked and those selected, or none for the header's menu.
type Menus = Rc<RefCell<Vec<Option<(usize, Vec<usize>)>>>>;
type Dropped = Rc<RefCell<Vec<(&'static str, RowTarget<usize>)>>>;

struct Host {
    table: Entity<TableState<usize>>,
    keys: Rc<[usize]>,
    /// The lengths of the groups, if any.
    lens: Vec<usize>,
    levels: Vec<u8>,
    /// The block of each key, if any.
    blocks: Rc<[usize]>,
    /// Files land only before each row of this many.
    block: usize,
    draggable: bool,
    moves: Moves,
    binned: Rc<RefCell<Vec<usize>>>,
    dropped: Dropped,
    menus: Menus,
}

const STRIP: f32 = 40.;

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (moves, binned) = (self.moves.clone(), self.binned.clone());
        let (stock, files) = (self.dropped.clone(), self.dropped.clone());
        let (keys, block) = (self.keys.clone(), self.block);
        let (row_menus, header_menus) = (self.menus.clone(), self.menus.clone());
        let table = Table::new("pages", &self.table)
            .columns([Column::new("name", "Page").text().flex()])
            .rows(self.keys.clone(), move |range, _, _| {
                range
                    .map(|row| {
                        TableRow::new()
                            .cell(format!("Page {}", keys[row]))
                            .disabled(keys[row] == 99)
                            .strong_line(row == 1)
                    })
                    .collect()
            })
            // Stock goes on odd rows and in any gap but the first.
            .drop_target::<Stock>(
                |_, target, _| {
                    let free = match target {
                        RowTarget::On(row) => row % 2 == 1,
                        RowTarget::Between(at) => at.place > 0,
                    };
                    free.then(|| target.clone())
                },
                move |_, target, _, _| stock.borrow_mut().push(("stock", target.clone())),
            )
            .drop_target::<ExternalPaths>(
                move |_, target, _| match target {
                    RowTarget::Between(at) => Some(RowTarget::Between(RowDrop {
                        place: (at.place + block / 2) / block * block,
                        ..*at
                    })),
                    RowTarget::On(_) => None,
                },
                move |_, target, _, _| files.borrow_mut().push(("files", target.clone())),
            )
            .on_context_menu(move |row, rows, _, _| {
                row_menus.borrow_mut().push(Some((*row, rows.to_vec())));
                Menu::new().item(MenuItem::new("Remove"))
            })
            .header_menu(move |_, _| {
                header_menus.borrow_mut().push(None);
                Menu::new().item(MenuItem::new("Page"))
            });
        let table = match self.lens.is_empty() {
            true => table,
            false => table.group_by(
                self.lens
                    .iter()
                    .enumerate()
                    .map(|(at, len)| Group::new(format!("g{at}"), format!("Group {at}"), *len)),
            ),
        };
        let table = match self.levels.is_empty() {
            true => table,
            false => table.levels(self.levels.clone()),
        };
        let blocks = self.blocks.clone();
        let table = match blocks.is_empty() {
            true => table,
            false => table.runs(move |key| blocks[*key]),
        };
        let table = match self.draggable {
            true => table.on_drop(move |keys, at, _, _| {
                moves.borrow_mut().push((keys.to_vec(), at));
            }),
            false => table,
        };
        div().size_full().flex().flex_col().child(table).child(
            div()
                .h(px(STRIP))
                .flex()
                .child(
                    div()
                        .id("stock")
                        .size(px(STRIP))
                        .on_drag(Stock, |_, _, _, cx| cx.new(|_| Stock)),
                )
                .child(div().id("bin").flex_1().h_full().on_drop::<RowDrag<usize>>(
                    move |rows, _, _| binned.borrow_mut().extend(rows.keys()),
                )),
        )
    }
}

fn open<'a>(
    keys: impl IntoIterator<Item = usize>,
    lens: &[usize],
    cx: &'a mut TestAppContext,
) -> (
    Entity<Host>,
    Entity<TableState<usize>>,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::menu::init(cx);
    });
    let (keys, lens) = (keys.into_iter().collect(), lens.to_vec());
    let (host, cx) = cx.add_window_view(|window, cx| Host {
        table: cx.new(|cx| TableState::new(window, cx)),
        keys,
        lens,
        levels: vec![],
        blocks: [].into(),
        block: 1,
        draggable: true,
        moves: Rc::default(),
        binned: Rc::default(),
        dropped: Rc::default(),
        menus: Rc::default(),
    });
    let table = host.read_with(cx, |host, _| host.table.clone());
    cx.update(|window, cx| table.focus_handle(cx).focus(window, cx));
    draw(cx);
    (host, table, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

fn line(at: f32) -> Point<Pixels> {
    point(px(100.), px(row_height() * (1. + at)))
}

fn row_height() -> f32 {
    crate::theme::components().table.row
}

fn strip(x: f32, cx: &mut VisualTestContext) -> Point<Pixels> {
    let bottom = cx.update(|window, _| window.viewport_size().height);
    point(px(x), bottom - px(STRIP / 2.))
}

/// Drags from one point to another and keeps the button down.
fn hold(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>, keys: Modifiers) {
    cx.simulate_mouse_move(from, None, keys);
    cx.simulate_mouse_down(from, MouseButton::Left, keys);
    for at in [from + point(px(5.), px(0.)), to] {
        cx.simulate_mouse_move(at, Some(MouseButton::Left), keys);
        draw(cx);
    }
}

fn release(cx: &mut VisualTestContext, at: Point<Pixels>, keys: Modifiers) {
    cx.simulate_mouse_up(at, MouseButton::Left, keys);
    draw(cx);
}

fn files(cx: &mut VisualTestContext, event: FileDropEvent) {
    cx.update(|window, cx| window.dispatch_event(PlatformInput::FileDrop(event), cx));
    draw(cx);
}

fn hold_files(cx: &mut VisualTestContext, position: Point<Pixels>) {
    let paths = ExternalPaths(Default::default());
    files(cx, FileDropEvent::Entered { position, paths });
    files(cx, FileDropEvent::Pending { position });
}

fn picked(table: &Entity<TableState<usize>>, cx: &mut VisualTestContext) -> Vec<usize> {
    table.read_with(cx, |table, _| {
        table.selection().rows().iter().copied().collect()
    })
}

#[gpui_kit::test]
fn a_drop_names_its_rows_place_group_and_side(cx: &mut TestAppContext) {
    let ctrl = cx.update(|cx| Modifiers::secondary_key(cx));
    let off = Modifiers::default();
    let to = |group, place, side, copy| {
        Some(RowDrop {
            group,
            place,
            side,
            copy,
        })
    };
    let flat = |place, side, copy| to(None, place, side, copy);
    let within = |group, place, side| to(Some(group), place, side, false);
    // Selected before, dragged from and to, Ctrl at the press and the release.
    let ungrouped = vec![
        (vec![0], 0.5, 3.2, off, off, flat(3, Next, false)),
        (vec![0], 0.5, 2.8, off, off, flat(3, Previous, false)),
        (vec![1], 0.5, 3.2, off, off, flat(3, Next, false)),
        (vec![0, 1], 1.5, 3.8, off, off, flat(4, Previous, false)),
        (vec![0, 2], 2.5, 1.2, off, off, flat(1, Next, false)),
        (vec![0], 0.5, 9.0, off, off, flat(4, Previous, false)),
        (vec![0], 0.5, 0.9, off, off, None),
        (vec![0], 0.5, 1.2, off, off, None),
        (vec![0], 0.5, 1.2, off, ctrl, flat(1, Next, true)),
        (vec![0], 0.5, 3.2, ctrl, off, flat(3, Next, false)),
    ];
    // Lines 0, 3 and 4 are the headers.
    let grouped = vec![
        (vec![2], 5.5, 1.2, off, off, within(0, 0, Next)),
        (vec![2], 5.5, 2.8, off, off, within(0, 2, Previous)),
        (vec![2], 5.5, 3.2, off, off, within(0, 2, Previous)),
        (vec![2], 5.5, 3.8, off, off, within(1, 2, Next)),
        (vec![2], 5.5, 4.2, off, off, within(1, 2, Previous)),
        (vec![1], 2.5, 4.8, off, off, within(2, 2, Next)),
        (vec![1], 2.5, 2.8, off, off, None),
        (vec![2], 5.5, 4.8, off, off, None),
    ];
    // The seam is above line 2.
    let in_blocks = vec![
        (vec![1], 1.5, 2.2, off, off, flat(2, Next, false)),
        (vec![1], 1.5, 1.8, off, off, None),
        (vec![2], 2.5, 1.8, off, off, flat(2, Previous, false)),
        (vec![2], 2.5, 2.2, off, off, None),
        (vec![1, 2], 1.5, 2.2, off, off, flat(2, Next, false)),
    ];
    // Line 3 is the header of a closed group.
    let closed_last = vec![
        (vec![0], 1.5, 3.8, off, off, within(1, 2, Next)),
        (vec![0], 1.5, 9.0, off, off, within(1, 4, Previous)),
    ];
    // Row 1 is hidden under row 0.
    let nested = vec![
        (vec![3], 2.5, 0.8, off, off, flat(2, Previous, false)),
        (vec![0], 0.5, 2.8, off, off, flat(4, Previous, false)),
    ];
    for (lens, levels, blocks, rows) in [
        (vec![], vec![], vec![], ungrouped),
        (vec![2, 0, 2], vec![], vec![], grouped),
        (vec![], vec![], vec![0, 0, 1, 1], in_blocks),
        (vec![2, 2], vec![], vec![], closed_last),
        (vec![], vec![0, 1, 0, 0], vec![], nested),
    ] {
        let (host, table, cx) = open(0..4, &lens, cx);
        host.update(cx, |host, cx| {
            (host.levels, host.blocks) = (levels, blocks.into());
            cx.notify();
        });
        if lens == [2, 2] {
            table.update(cx, |table, cx| table.set_group_collapsed("g1", true, cx));
        }
        draw(cx);
        for (select, from, over, held, then, expected) in rows {
            let row = format!("{select:?} from {from} to {over} in {lens:?}");
            table.update(cx, |table, cx| {
                table.select(|to| to.set(select.iter().copied().collect()), cx);
            });
            draw(cx);
            hold(cx, line(from), line(over), held);
            cx.simulate_modifiers_change(then);
            draw(cx);
            let target = table.read_with(cx, |table, _| table.drop_target());
            assert_eq!(target, expected.map(RowTarget::Between), "{row}");
            release(cx, line(over), then);
            assert!(
                !table.read_with(cx, |table, _| table.is_dragging()),
                "{row}"
            );
            // An unselected row is dragged alone.
            let grabbed = if select == [1] && from < 1. {
                vec![0]
            } else {
                select
            };
            let moves = host.read_with(cx, |host, _| host.moves.take());
            let expected: Vec<_> = expected
                .map(|at| (grabbed.clone(), at))
                .into_iter()
                .collect();
            assert_eq!(moves, expected, "{row}");
            assert_eq!(
                picked(&table, cx),
                grabbed,
                "{row}: the release is no click"
            );
        }
    }
}

#[gpui_kit::test]
fn only_free_rows_of_a_table_with_on_drop_are_dragged(cx: &mut TestAppContext) {
    for (draggable, from, drags) in [(true, 0.5, true), (true, 2.5, false), (false, 0.5, false)] {
        let (host, table, cx) = open([0, 1, 99, 3], &[], cx);
        host.update(cx, |host, cx| {
            host.draggable = draggable;
            cx.notify();
        });
        draw(cx);
        hold(cx, line(from), line(3.8), Modifiers::default());
        let dragging = table.read_with(cx, |table, _| table.is_dragging());
        assert_eq!(dragging, drags, "{draggable}, line {from}");
        release(cx, line(3.8), Modifiers::default());
        let moves = host.read_with(cx, |host, _| host.moves.borrow().len());
        assert_eq!(moves, usize::from(drags), "{draggable}, line {from}");
        cx.simulate_click(line(1.5), Modifiers::default());
        assert_eq!(picked(&table, cx), [1], "a plain click still selects");
    }
}

#[gpui_kit::test]
fn a_drag_ends_without_a_move(cx: &mut TestAppContext) {
    let off = Modifiers::default();
    for way in ["escape", "new rows", "lost button", "outside", "bin"] {
        let (host, table, cx) = open(0..4, &[], cx);
        hold(cx, line(0.5), line(2.8), off);
        let bin = strip(200., cx);
        let at = match way {
            "escape" => {
                cx.simulate_keystrokes("escape");
                line(2.8)
            }
            "new rows" => {
                host.update(cx, |host, cx| {
                    host.keys = [3, 2, 1, 0].into();
                    cx.notify();
                });
                line(2.8)
            }
            "lost button" => {
                cx.simulate_mouse_move(line(2.8), None, off);
                line(2.8)
            }
            "outside" => strip(10., cx),
            _ => bin,
        };
        draw(cx);
        if at.y < bin.y {
            let dragging = table.read_with(cx, |table, _| table.is_dragging());
            assert!(!dragging, "{way}");
            assert!(!cx.update(|_, cx| cx.has_active_drag()), "{way}");
        }
        cx.simulate_mouse_move(at, Some(MouseButton::Left), off);
        release(cx, at, off);
        let (moves, binned) = host.read_with(cx, |host, _| (host.moves.take(), host.binned.take()));
        assert_eq!(moves, [], "{way}");
        assert_eq!(binned, if way == "bin" { vec![0] } else { vec![] }, "{way}");
        let state = table.read_with(cx, |table, _| (table.is_dragging(), table.drop_target()));
        assert_eq!(state, (false, None), "{way}");
        if way == "escape" {
            assert_eq!(picked(&table, cx), [0], "the release is no click");
        }
    }
}

#[gpui_kit::test]
fn other_values_land_on_and_between_rows(cx: &mut TestAppContext) {
    let ctrl = cx.update(|cx| Modifiers::secondary_key(cx));
    let off = Modifiers::default();
    let gap = |place, side, copy| {
        RowTarget::Between(RowDrop {
            group: None,
            place,
            side,
            copy,
        })
    };
    // Where the target is while held, then Ctrl at the release and the drop.
    let rows = [
        ("stock", 1.5, Some(RowTarget::On(1)), off, false),
        ("stock", 1.1, Some(gap(1, Next, false)), off, false),
        ("stock", 1.1, Some(gap(1, Next, false)), ctrl, true),
        ("stock", 2.6, Some(gap(3, Previous, false)), off, false),
        ("stock", 9.0, Some(gap(4, Previous, false)), off, false),
        ("stock", -0.5, None, off, false),
        ("stock", 0.1, None, off, false),
        ("files", 1.4, Some(gap(1, Next, false)), off, false),
        ("files", 1.9, Some(gap(2, Previous, false)), off, false),
        ("files", -0.5, None, off, false),
    ];
    for (kind, over, expected, then, copy) in rows {
        let (host, table, cx) = open(0..4, &[], cx);
        let row = format!("{kind} at {over}, copy: {copy}");
        let position = line(over);
        if kind == "stock" {
            let stock = strip(10., cx);
            hold(cx, stock, position, off);
        } else {
            hold_files(cx, position);
        }
        let target = table.read_with(cx, |table, _| table.drop_target());
        assert_eq!(target, expected, "{row}");
        if kind == "stock" {
            cx.simulate_modifiers_change(then);
            release(cx, position, then);
        } else {
            files(cx, FileDropEvent::Submit { position });
        }
        let dropped = host.read_with(cx, |host, _| host.dropped.take());
        let expected = expected.map(|at| match at {
            RowTarget::Between(at) => RowTarget::Between(RowDrop { copy, ..at }),
            on => on,
        });
        let expected: Vec<_> = expected.map(|at| (kind, at)).into_iter().collect();
        assert_eq!(dropped, expected, "{row}");
        let target = table.read_with(cx, |table, _| table.drop_target());
        assert_eq!(target, None, "{row}");
    }
}

#[gpui_kit::test]
fn a_scroll_under_a_refused_value_finds_a_target(cx: &mut TestAppContext) {
    let (host, table, cx) = open(0..15_000, &[], cx);
    let (stock, at) = (strip(10., cx), line(0.1));
    hold(cx, stock, at, Modifiers::default());
    assert_eq!(table.read_with(cx, |table, _| table.drop_target()), None);
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), px(-100. * row_height()))),
        ..Default::default()
    });
    draw(cx);
    draw(cx);
    let target = table.read_with(cx, |table, _| table.drop_target());
    assert!(target.is_some());
    release(cx, at, Modifiers::default());
    let dropped = host.read_with(cx, |host, _| host.dropped.take());
    assert_eq!(dropped, [("stock", target.unwrap())]);
}

#[gpui_kit::test]
fn a_held_drag_scrolls_at_the_edge_and_keeps_its_target_under_the_pointer(cx: &mut TestAppContext) {
    for kind in ["rows", "stock", "files"] {
        let (host, table, cx) = open(0..15_000, &[], cx);
        host.update(cx, |host, cx| {
            host.block = 1_000;
            cx.notify();
        });
        draw(cx);
        let edge = strip(100., cx) - point(px(0.), px(STRIP / 2. + 2.));
        let stock = strip(10., cx);
        match kind {
            "rows" => hold(cx, line(1.5), edge, Modifiers::default()),
            "stock" => hold(cx, stock, edge, Modifiers::default()),
            _ => hold_files(cx, edge),
        }
        let place = |cx: &mut VisualTestContext| {
            table.read_with(cx, |table, _| {
                let under = table.place_at(edge).place;
                match table.drop_target() {
                    Some(RowTarget::Between(at)) if kind == "files" => {
                        assert_eq!(at.place, (under + 500) / 1_000 * 1_000);
                    }
                    Some(RowTarget::Between(at)) => assert_eq!(at.place, under, "{kind}"),
                    Some(RowTarget::On(row)) => assert!([row, row + 1].contains(&under)),
                    None => panic!("no target for {kind}"),
                }
                under
            })
        };
        let before = place(cx);
        let now = Instant::now();
        table.update(cx, |table, cx| {
            table.step(now, cx);
            table.step(now + LONGEST_STEP, cx);
        });
        draw(cx);
        draw(cx);
        assert!(place(cx) > before, "{kind}");

        let before = place(cx);
        cx.simulate_event(ScrollEvent {
            position: edge,
            delta: ScrollDelta::Pixels(point(px(0.), px(-100. * row_height()))),
            ..Default::default()
        });
        draw(cx);
        draw(cx);
        assert!(place(cx) >= before + 100, "{kind}");
        let speed = table.read_with(cx, |table, _| table.edge_speed());
        assert!(speed > 0., "{kind}");

        cx.simulate_event(ScrollEvent {
            position: edge,
            delta: ScrollDelta::Pixels(point(px(0.), px(-1.0e7))),
            ..Default::default()
        });
        draw(cx);
        draw(cx);
        assert_eq!(place(cx), 15_000, "{kind}");
        let speed = table.read_with(cx, |table, _| table.edge_speed());
        assert_eq!(speed, 0., "{kind}: no more frames at the end");
        match kind {
            "files" => files(cx, FileDropEvent::Submit { position: edge }),
            _ => release(cx, edge, Modifiers::default()),
        }
    }
}

#[gpui_kit::test]
fn menus_open_for_the_rows_selected_and_for_the_header(cx: &mut TestAppContext) {
    use MouseButton::{Left, Right};
    // Selected before, the press, the menu built and the rows selected after.
    for (select, button, at, menu, after) in [
        (
            vec![0, 1],
            Right,
            1.5,
            Some(Some((1, vec![0, 1]))),
            vec![0, 1],
        ),
        (vec![0, 1], Right, 3.5, Some(Some((3, vec![3]))), vec![3]),
        (vec![0, 1], Right, 2.5, None, vec![0, 1]),
        (vec![0, 1], Right, -0.5, Some(None), vec![0, 1]),
        (vec![0, 1], Left, -0.5, Some(None), vec![0, 1]),
    ] {
        let row = format!("{button:?} on line {at}");
        let (host, table, cx) = open([0, 1, 99, 3], &[], cx);
        table.update(cx, |table, cx| {
            table.select(|to| to.set(select.iter().copied().collect()), cx);
        });
        draw(cx);
        let mut press = line(at);
        if button == Left {
            press.x = cx.update(|window, _| window.viewport_size().width) - px(row_height() / 2.);
        }
        cx.simulate_mouse_move(press, None, Modifiers::default());
        cx.simulate_mouse_down(press, button, Modifiers::default());
        cx.simulate_mouse_up(press, button, Modifiers::default());
        draw(cx);
        let mut menus = host.read_with(cx, |host, _| host.menus.take());
        menus.dedup();
        assert_eq!(menus, Vec::from_iter(menu), "{row}");
        assert_eq!(picked(&table, cx), after, "{row}");
    }
}

#[gpui_kit::test]
fn a_right_click_on_another_row_commits_the_open_editor(cx: &mut TestAppContext) {
    let (host, table, cx) = open(0..4, &[], cx);
    let commits = Rc::new(RefCell::new(Vec::new()));
    let seen = commits.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&table, move |_, event, _| {
            if let TableEvent::Commit { row, value, .. } = event {
                seen.borrow_mut().push((*row, value.clone()));
            }
        })
    });
    // Only the active window reports a loss of focus.
    cx.update(|window, _| window.activate_window());
    table.update(cx, |table, cx| table.edit(0, "name", cx));
    draw(cx);
    cx.simulate_input("Cover");
    let press = line(2.5);
    cx.simulate_mouse_move(press, None, Modifiers::default());
    cx.simulate_mouse_down(press, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(press, MouseButton::Right, Modifiers::default());
    draw(cx);
    assert!(!table.read_with(cx, |table, _| table.is_editing()));
    assert_eq!(commits.take(), [(0, CellValue::Text("Cover".into()))]);
    assert_eq!(picked(&table, cx), [2]);
    let mut menus = host.read_with(cx, |host, _| host.menus.take());
    menus.dedup();
    assert_eq!(menus, [Some((2, vec![2]))]);
}

#[gpui_kit::test]
fn the_last_column_resizes_beside_the_header_button(cx: &mut TestAppContext) {
    let (_, table, cx) = open(0..4, &[], cx);
    let view = cx.update(|window, _| window.viewport_size().width);
    let divider = point(view - px(1.), px(row_height() / 2.));
    // The column fits first, then is too wide and scrolled to its end.
    for by in [200., -100.] {
        cx.simulate_event(ScrollEvent {
            position: line(0.5),
            delta: ScrollDelta::Pixels(point(px(-1.0e4), px(0.))),
            ..Default::default()
        });
        draw(cx);
        let width = |cx: &mut VisualTestContext| table.read_with(cx, |table, _| table.widths[0]);
        let before = width(cx);
        let to = divider + point(px(by), px(0.));
        hold(cx, divider, to, Modifiers::default());
        release(cx, to, Modifiers::default());
        assert_eq!(width(cx), before + by, "by {by}");
    }
}
