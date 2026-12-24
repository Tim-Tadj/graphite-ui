//! Rows dragged on a window. Points are given in lines from the top of the first
//! row.
use super::*;
use crate::tile_grid::TileSide;
use TileSide::{Next, Previous};
use gpui_kit::{
    AppContext, Context, Focusable, Modifiers, MouseButton, Pixels, Point, Render, TestAppContext,
    VisualTestContext, point,
};
use std::cell::RefCell;

type Moves = Rc<RefCell<Vec<(Vec<usize>, RowDrop)>>>;

struct Host {
    table: Entity<TableState<usize>>,
    keys: Rc<[usize]>,
    /// The lengths of the groups, if any.
    lens: Vec<usize>,
    levels: Vec<u8>,
    /// The block of each key, if any.
    blocks: Rc<[usize]>,
    draggable: bool,
    moves: Moves,
    binned: Rc<RefCell<Vec<usize>>>,
}

const STRIP: f32 = 40.;

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (moves, binned) = (self.moves.clone(), self.binned.clone());
        let keys = self.keys.clone();
        let table = Table::new("pages", &self.table)
            .columns([Column::new("name", "Page").text().flex()])
            .rows(self.keys.clone(), move |range, _, _| {
                range
                    .map(|row| {
                        TableRow::new()
                            .cell(format!("Page {}", keys[row]))
                            .disabled(keys[row] == 99)
                    })
                    .collect()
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
                .child(div().size(px(STRIP)))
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
        draggable: true,
        moves: Rc::default(),
        binned: Rc::default(),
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
            assert_eq!(target, expected, "{row}");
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
