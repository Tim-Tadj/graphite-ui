//! Grouped tables on a window: keys, the group checkbox, and that collapsing
//! leaves offscreen rows unbuilt. The numbers behind T are in `scroll_frames`.
use super::*;
use crate::theme::Tone;
use gpui_kit::base::CheckboxState::{Checked, Indeterminate, Unchecked};
use gpui_kit::{
    AppContext, Context, Focusable, Render, TestAppContext, UniformListScrollHandle,
    VisualTestContext,
};
use std::cell::Cell as Counter;
use std::time::{Duration, Instant};

struct Markups {
    table: Entity<TableState<usize>>,
    lens: Vec<usize>,
    /// The row keys, kept across renders; else made afresh each render.
    keys: Option<Rc<[usize]>>,
    levels: Option<Rc<[u8]>>,
    /// No groups, for the benchmark's baseline.
    plain: bool,
    check: bool,
    built: Rc<Counter<usize>>,
}

impl Markups {
    fn rows(&self) -> usize {
        self.lens.iter().sum()
    }
}

impl Render for Markups {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let built = self.built.clone();
        let groups = self.lens.iter().enumerate().map(|(at, len)| {
            Group::new(format!("p{at}"), format!("Page {at}"), *len)
                .summary("1 m")
                .check(self.check)
        });
        let table = Table::new("markups", &self.table)
            .columns([Column::new("subject", "Subject").flex()])
            .markers(|_| vec![0.5], Tone::Warning)
            .rows(
                self.keys
                    .clone()
                    .unwrap_or_else(|| (0..self.rows()).collect()),
                move |range, _, _| {
                    built.set(built.get() + range.len());
                    range
                        .map(|row| TableRow::new().cell(format!("Markup {row}")))
                        .collect()
                },
            );
        let table = if self.plain {
            table
        } else {
            table.group_by(groups)
        };
        let table = match self.levels.clone() {
            Some(levels) => table.levels(levels),
            None => table,
        };
        div().size_full().flex().flex_col().child(table)
    }
}

fn open<'a>(
    lens: &[usize],
    levels: Option<Vec<u8>>,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Markups>,
    Entity<TableState<usize>>,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::menu::init(cx);
    });
    let lens = lens.to_vec();
    let (view, cx) = cx.add_window_view(|window, cx| Markups {
        table: cx.new(|cx| TableState::new(window, cx)),
        lens,
        keys: None,
        levels: levels.map(Rc::from),
        plain: false,
        check: true,
        built: Rc::default(),
    });
    let table = view.read_with(cx, |view, _| view.table.clone());
    cx.update(|window, cx| {
        table.focus_handle(cx).focus(window, cx);
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    (view, table, cx)
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

/// Where the keyboard is: a header's group, or the cursor row.
fn at(
    table: &Entity<TableState<usize>>,
    cx: &mut VisualTestContext,
) -> (Option<usize>, Option<usize>) {
    table.read_with(cx, |table, _| {
        let row = table.selection.cursor().copied();
        (
            table.header_cursor,
            row.filter(|_| table.header_cursor.is_none()),
        )
    })
}

#[gpui_kit::test]
fn arrows_walk_headers_and_rows_and_left_right_fold_a_group(cx: &mut TestAppContext) {
    let (_, table, cx) = open(&[2, 2], None, cx);
    // Lines: H0 0 1 H1 2 3.
    for (keys, expected, lines) in [
        ("down", (Some(0), None), 6),
        ("down", (None, Some(0)), 6),
        ("down down", (Some(1), None), 6),
        ("up", (None, Some(1)), 6),
        ("up up", (Some(0), None), 6),
        ("left", (Some(0), None), 4),
        ("right", (Some(0), None), 6),
        ("right", (None, Some(0)), 6),
    ] {
        cx.simulate_keystrokes(keys);
        assert_eq!(at(&table, cx), expected, "after {keys}");
        assert_eq!(
            table.read_with(cx, |t, _| t.layout.len()),
            lines,
            "after {keys}"
        );
    }
    cx.simulate_keystrokes("left");
    assert_eq!(
        at(&table, cx),
        (Some(0), None),
        "Left on a row climbs to its header"
    );
}

#[gpui_kit::test]
fn space_on_a_header_fills_the_group_then_empties_it(cx: &mut TestAppContext) {
    let (_, table, cx) = open(&[3, 2], None, cx);
    let state = |cx: &mut VisualTestContext| {
        table.read_with(cx, |table, _| {
            (
                table.group_state(0),
                table.group_state(1),
                table.selection.len(),
            )
        })
    };
    cx.simulate_keystrokes("down");
    for (expected, label) in [
        ((Checked, Unchecked, 3), "fills"),
        ((Unchecked, Unchecked, 0), "empties"),
    ] {
        cx.simulate_keystrokes("space");
        assert_eq!(state(cx), expected, "Space {label}");
    }
    table.update(cx, |table, cx| {
        table.select(|selection| selection.add([0, 3]), cx);
    });
    redraw(cx);
    assert_eq!(state(cx), (Indeterminate, Indeterminate, 2));
    cx.simulate_keystrokes("space");
    assert_eq!(state(cx), (Checked, Indeterminate, 4), "mixed fills");
}

#[gpui_kit::test]
fn nested_rows_open_with_right_and_close_with_left(cx: &mut TestAppContext) {
    let levels = vec![0, 1, 1, 0];
    let (_, table, cx) = open(&[4], Some(levels), cx);
    let lines = |cx: &mut VisualTestContext| table.read_with(cx, |t, _| t.layout.len());
    assert_eq!(lines(cx), 3, "the header and the two top-level rows");
    cx.simulate_keystrokes("down down");
    assert_eq!(at(&table, cx), (None, Some(0)));
    for (keys, expected, cursor) in [
        ("right", 5, 0),
        ("down", 5, 1),
        ("left", 5, 0),
        ("left", 3, 0),
    ] {
        cx.simulate_keystrokes(keys);
        assert_eq!(lines(cx), expected, "after {keys}");
        assert_eq!(at(&table, cx).1, Some(cursor), "after {keys}");
    }
}

#[gpui_kit::test]
fn collapsing_and_expanding_two_thousand_rows_builds_no_offscreen_row(cx: &mut TestAppContext) {
    let (view, table, cx) = open(&[100; 20], None, cx);
    let built = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.built.replace(0));
    assert!(built(cx) < 200, "the first frame builds only what shows");
    for (collapsed, label) in [(true, "collapse"), (false, "expand"), (true, "again")] {
        table.update(cx, |table, cx| {
            table.set_group_collapsed("p0", collapsed, cx)
        });
        redraw(cx);
        assert!(built(cx) < 200, "{label} built {} rows", built(cx));
    }
    let lines = table.read_with(cx, |table, _| table.layout.len());
    assert_eq!(
        lines,
        20 + 19 * 100,
        "the first group is folded to its header"
    );
}

#[gpui_kit::test]
fn a_revealed_row_opens_its_collapsed_group(cx: &mut TestAppContext) {
    let (_, table, cx) = open(&[3, 3], None, cx);
    table.update(cx, |table, cx| {
        table.set_group_collapsed("p1", true, cx);
        table.scroll_to(4, cx);
    });
    redraw(cx);
    assert!(!table.read_with(cx, |table, _| table.is_group_collapsed("p1")));
}

/// Scroll frames of 10,000 rows in 20 groups and the cost of folding one:
/// `cargo nextest run -p graphite-ui --release --run-ignored only scroll_frames
/// --no-capture`. Frames are measured to T = 4.2 ms.
#[gpui_kit::test]
#[ignore = "a benchmark: run it in release mode"]
fn scroll_frames(cx: &mut TestAppContext) {
    let (view, table, cx) = open(&[500; 20], None, cx);
    table.update(cx, |table, cx| {
        table.select(|selection| selection.add((0..10_000).step_by(3)), cx)
    });
    let scroll: UniformListScrollHandle = table.read_with(cx, |table, _| table.scroll.clone());
    let frame = |cx: &mut VisualTestContext| {
        let start = Instant::now();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        start.elapsed()
    };
    for (plain, label) in [(false, "grouped"), (true, "plain baseline")] {
        view.update(cx, |view, cx| {
            view.plain = plain;
            cx.notify();
        });
        let mut frames: Vec<Duration> = (0..120)
            .map(|step| {
                let y = -(step as f32 * 61.3) % 280_000.;
                let offset = gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(y));
                scroll.0.borrow().base_handle.set_offset(offset);
                table.update(cx, |_, cx| cx.notify());
                frame(cx)
            })
            .collect();
        frames.sort();
        let at = |p: f32| frames[((frames.len() - 1) as f32 * p) as usize];
        println!(
            "{label}: scroll frame p50 {:?} p99 {:?} max {:?}",
            at(0.5),
            at(0.99),
            frames[frames.len() - 1]
        );
    }
    view.update(cx, |view, _| view.plain = false);
    for (collapsed, label) in [(true, "collapse"), (false, "expand")] {
        let start = Instant::now();
        table.update(cx, |table, cx| {
            table.set_group_collapsed("p3", collapsed, cx)
        });
        let first = frame(cx);
        println!(
            "{label} the group: {:?} to the first frame",
            start.elapsed().max(first)
        );
    }
}

#[gpui_kit::test]
fn marks_follow_the_lines_on_show(cx: &mut TestAppContext) {
    let (_, table, cx) = open(&[2, 2], None, cx);
    let hits = std::collections::BTreeSet::from([1, 2]);
    // Lines: H0 0 1 H1 2 3, then H0 1 H1 2 3 once the first group folds.
    for (folded, expected) in [(false, vec![2. / 6., 4. / 6.]), (true, vec![2. / 4.])] {
        table.update(cx, |table, cx| table.set_group_collapsed("p0", folded, cx));
        redraw(cx);
        assert_eq!(table.read_with(cx, |table, _| table.marks(&hits)), expected);
    }
}

#[gpui_kit::test]
fn the_marker_strip_sits_beside_the_content_not_over_it(cx: &mut TestAppContext) {
    let (_, _, cx) = open(&[3, 3], None, cx);
    let content = cx
        .debug_bounds("scroll-content")
        .expect("the framed content");
    let markers = cx.debug_bounds("scroll-markers").expect("the marker strip");
    assert!(
        markers.left() >= content.right(),
        "markers at {:?} over content ending at {:?}",
        markers.left(),
        content.right()
    );
}

#[gpui_kit::test]
fn a_group_draws_its_checkbox_unless_told_not_to(cx: &mut TestAppContext) {
    let (view, _, cx) = open(&[2], None, cx);
    let boxes = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            gpui_base::test_support::snapshots(window)
                .iter()
                .filter(|e| e.label() == Some("Select Page 0"))
                .count()
        })
    };
    assert!(boxes(cx) > 0);
    view.update(cx, |view, cx| {
        view.check = false;
        cx.notify();
    });
    redraw(cx);
    assert_eq!(boxes(cx), 0);
}

/// The kept layout, key lookups, scrollbar marks and group checkboxes
/// against ones worked out from scratch, over random edits: keys reordered
/// or kept, groups resized, rows nested, groups folded, rows opened, rows
/// revealed and the selection changed.
#[gpui_kit::test]
fn kept_layout_and_lookups_match_a_rebuild_over_random_edits(cx: &mut TestAppContext) {
    const ROWS: usize = 12;
    let (view, table, cx) = open(&[6, 6], None, cx);
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for step in 0..60 {
        let (pick, a, b) = (next(7), next(ROWS), next(ROWS));
        match pick {
            0 => view.update(cx, |view, cx| {
                let mut keys: Vec<usize> = (0..ROWS).collect();
                keys.swap(a, b);
                view.keys = (b % 4 != 0).then(|| keys.into());
                cx.notify();
            }),
            1 => view.update(cx, |view, cx| {
                let cut = a.max(1);
                view.lens = match b % 3 {
                    0 => vec![ROWS],
                    _ => vec![cut, ROWS - cut],
                };
                cx.notify();
            }),
            2 => view.update(cx, |view, cx| {
                let levels = (0..ROWS).map(|row| ((row * 7 + a) % 3) as u8);
                view.levels = (b % 4 != 0).then(|| levels.collect());
                cx.notify();
            }),
            3 => table.update(cx, |table, cx| {
                let group = format!("p{}", a % 2);
                let folded = table.is_group_collapsed(&group);
                table.set_group_collapsed(group, !folded, cx);
            }),
            4 => table.update(cx, |table, cx| {
                let open = table.is_row_expanded(&a);
                table.set_row_expanded(a, !open, cx);
            }),
            5 => table.update(cx, |table, cx| {
                let rows = (0..ROWS).filter(|row| (row * 5 + a) % (b + 2) == 0);
                table.select(|selection| selection.set(rows.collect()), cx)
            }),
            _ => table.update(cx, |table, cx| table.scroll_to(a, cx)),
        }
        redraw(cx);
        let (keys, groups) = view.read_with(cx, |view, _| {
            let keys: Rc<[usize]> = view.keys.clone().unwrap_or_else(|| (0..ROWS).collect());
            (keys, view.lens.len())
        });
        table.read_with(cx, |table, _| {
            let lines = |layout: &Layout| (0..layout.len()).map(|at| layout.at(at)).collect();
            let fresh: Vec<Item> = lines(&table.build_layout());
            assert_eq!(lines(&table.layout), fresh, "step {step}: the layout");
            let items = (0..ROWS)
                .map(Item::Row)
                .chain((0..groups).map(Item::Header));
            for item in items {
                let expected = fresh.iter().position(|at| *at == item);
                assert_eq!(
                    table.layout.position(item),
                    expected,
                    "step {step}: {item:?}"
                );
            }
            for key in 0..ROWS {
                let expected = keys.iter().position(|k| *k == key);
                assert_eq!(table.position(&key), expected, "step {step}: key {key}");
            }
            let hits = table.selection.rows();
            let marks: Vec<f32> = (0..fresh.len())
                .filter(|line| matches!(fresh[*line], Item::Row(row) if hits.contains(&keys[row])))
                .map(|line| line as f32 / fresh.len().max(1) as f32)
                .collect();
            assert_eq!(table.marks(hits), marks, "step {step}: the marks");
            for group in 0..groups {
                let rows = &keys[table.layout.group_rows(group)];
                let selected = rows.iter().filter(|key| hits.contains(*key)).count();
                let expected = group::check_state(selected, rows.len());
                assert_eq!(
                    table.group_state(group),
                    expected,
                    "step {step}: group {group}"
                );
            }
        });
    }
}

/// No groups and grouping by an empty list lay out differently, so a switch
/// between them with the same rows builds the layout again.
#[gpui_kit::test]
fn an_empty_group_list_is_not_the_same_as_none(cx: &mut TestAppContext) {
    let (view, table, cx) = open(&[], None, cx);
    for plain in [false, true, false] {
        view.update(cx, |view, cx| {
            view.keys = Some((0..4).collect());
            view.plain = plain;
            cx.notify();
        });
        redraw(cx);
        table.read_with(cx, |table, _| {
            let fresh = table.build_layout();
            let shape = |l: &Layout| (l.structured(), l.len());
            assert_eq!(shape(&table.layout), shape(&fresh), "plain {plain}");
        });
    }
}
