//! A grouped table of 10,000 rows with selection markers on its scrollbar
//! (#121): `cargo bench -p graphite-ui --bench table --features test-support`.
//! Prints the p50, p99 and max of the CPU time of a frame (no GPU) that
//! re-renders the host: unchanged, after one row's cells change, after 1,000
//! rows are selected, and unchanged with them selected. Judged against T.
//! Then 15,000 draggable rows with menus: a frame that scrolls, the pick-up of
//! a drag and each move of the pointer with it.
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, point, px,
};
use graphite_ui::testing::open_view;
use graphite_ui::{Column, Group, Menu, Table, TableRow, TableState, Tone};
use std::rc::Rc;
use std::time::{Duration, Instant};

const ROWS: u64 = 10_000;
const FRAMES: usize = 200;
const WARM_UP: usize = 20;

struct Host {
    table: Entity<TableState<u64>>,
    keys: Rc<[u64]>,
    subjects: Rc<Vec<String>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let subjects = self.subjects.clone();
        let marked = self.table.clone();
        let table = Table::new("markups", &self.table)
            .columns([
                Column::new("subject", "Subject").flex(),
                Column::new("page", "Page"),
            ])
            .group_by([Group::new("all", "All markups", ROWS as usize).summary("1 m")])
            .markers(
                move |cx| {
                    let table = marked.read(cx);
                    table.marks(table.selection().rows())
                },
                Tone::Info,
            )
            .rows(self.keys.clone(), move |range, _, _| {
                range
                    .map(|row| {
                        TableRow::new()
                            .cell(subjects[row].clone())
                            .cell(format!("{}", row / 40 + 1))
                    })
                    .collect()
            });
        div().size_full().flex().flex_col().child(table)
    }
}

struct Pages {
    table: Entity<TableState<u64>>,
    keys: Rc<[u64]>,
}

impl Render for Pages {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let table = Table::new("pages", &self.table)
            .columns([Column::new("title", "Title").flex()])
            .rows(self.keys.clone(), |range, _, _| {
                range
                    .map(|row| TableRow::new().cell(format!("Page {row}")))
                    .collect()
            })
            .drop_caption(|_, at, _| format!("{at:?}").into())
            .on_drop(|_, _, _, _| {})
            .on_context_menu(|_, _, _, _| Menu::new())
            .header_menu(|_, _| Menu::new());
        div().size_full().flex().flex_col().child(table)
    }
}

fn drag(rows: u64, moved: u64) {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, move |window, cx| Pages {
        table: cx.new(|cx| TableState::new(window, cx)),
        keys: (0..rows).collect(),
    });
    let host = win.view().clone();
    let table = win.update(|_, cx| host.read(cx).table.clone());
    win.update(|_, cx| {
        table.update(cx, |table, cx| {
            table.select(|s| s.set((0..moved).collect()), cx)
        });
    });
    win.draw();
    let scrolls = (0..WARM_UP + FRAMES).map(|frame| {
        let start = Instant::now();
        let row = (frame * 61) % rows as usize;
        win.update(|_, cx| table.update(cx, |table, cx| table.scroll_to(row as u64, cx)));
        win.draw();
        start.elapsed()
    });
    let scrolls = scrolls.skip(WARM_UP).collect();
    win.update(|_, cx| table.update(cx, |table, cx| table.scroll_to(0, cx)));
    win.draw();

    win.pointer_down(point(px(50.), px(40.)));
    let start = Instant::now();
    win.pointer_move_held(point(px(60.), px(40.)));
    let picked_up = start.elapsed();
    assert!(win.dragging(), "the drag started");
    let moves = (0..WARM_UP + FRAMES).map(|frame| {
        let start = Instant::now();
        win.pointer_move_held(point(px(60.), px(200. + 28. * (frame % 8) as f32)));
        start.elapsed()
    });
    let moves = moves.skip(WARM_UP).collect();
    println!("{rows} rows, {moved} dragged: picked up in {picked_up:.2?}");
    report("scroll and its frame", scrolls);
    report("move the pointer with the rows", moves);
}

fn report(name: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e3;
    println!(
        "{name}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms over {}",
        at(0.5),
        at(0.99),
        at(1.),
        times.len()
    );
}

fn main() {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, |window, cx| Host {
        table: cx.new(|cx| TableState::new(window, cx)),
        keys: (0..ROWS).collect(),
        subjects: Rc::new((0..ROWS).map(|i| format!("Markup {i}")).collect()),
    });
    let host = win.view().clone();
    let table = win.update(|_, cx| host.read(cx).table.clone());
    let frame = |win: &mut graphite_ui::testing::TestWindow<Host>| {
        let start = Instant::now();
        win.draw();
        start.elapsed()
    };
    for _ in 0..WARM_UP {
        frame(&mut win);
    }
    let quiet: Vec<Duration> = (0..FRAMES).map(|_| frame(&mut win)).collect();

    let mut edited = Vec::with_capacity(FRAMES);
    for round in 0..FRAMES {
        win.update(|_, cx| {
            host.update(cx, |host, cx| {
                let subjects = Rc::make_mut(&mut host.subjects);
                subjects[round % 20] = format!("Markup {round} edited");
                cx.notify();
            })
        });
        edited.push(frame(&mut win));
    }

    let mut selected = Vec::with_capacity(FRAMES);
    for round in 0..FRAMES {
        let start = Instant::now();
        win.update(|_, cx| {
            table.update(cx, |table, cx| {
                table.select(
                    |s| {
                        s.set(
                            (0..1000)
                                .map(|i| (i * 10 + round as u64 % 10) % ROWS)
                                .collect(),
                        )
                    },
                    cx,
                )
            })
        });
        selected.push(start.elapsed() + frame(&mut win));
    }
    let held: Vec<Duration> = (0..FRAMES).map(|_| frame(&mut win)).collect();

    println!("{ROWS} rows in one group, selection markers on");
    report("frame, nothing changed", quiet);
    report("frame after one row's cells change", edited);
    report("select 1,000 rows and its frame", selected);
    report("frame, 1,000 selected, nothing changed", held);
    for (rows, moved) in [(300, 1), (15_000, 1), (15_000, 15_000)] {
        drag(rows, moved);
    }
}
