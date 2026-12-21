//! A search keystroke over 300 settings rows: `cargo bench -p graphite-ui --bench
//! settings --features test-support`. Prints the p50, p99 and max of the CPU time
//! to build the rows, filter them and lay out, prepaint and paint the frame (no
//! GPU) after each keystroke, against the 4.2 ms budget of UI-SH-008, and the
//! frame with no query as a reference. The same frames run over 400 and 1000 rows,
//! and an idle frame scrolled to the middle is added: only the rows in view are
//! laid out, so those frames should cost the same whatever the row count. Rounds are
//! interleaved and the quietest reported, as the wall clock is shared with other builds.
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};
use graphite_ui::testing::open_view;
use graphite_ui::{Glyph, SettingRow, SettingsSection, SettingsState, SettingsView, text};
use std::time::{Duration, Instant};

const SECTIONS: usize = 10;
/// Total rows; off-screen rows must not change the frame cost.
const SIZES: [usize; 3] = [300, 400, 1000];
const BUDGET_MS: f64 = 4.2;
const ROUNDS: usize = 5;
/// Typed one letter at a time, so each step narrows the last.
const QUERIES: [&str; 3] = ["recovery journal", "scale", "colour accent"];
const WORDS: [&str; 10] = [
    "recovery", "journal", "scale", "colour", "accent", "density", "snap", "units", "caption",
    "palette",
];

struct Host(Entity<SettingsState>, usize);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let per = self.1 / SECTIONS;
        let view = (0..SECTIONS).fold(SettingsView::new("settings", &self.0), |view, s| {
            let rows = (0..per).map(move |r| {
                let n = s * per + r;
                let (a, b) = (WORDS[n % WORDS.len()], WORDS[(n / 3) % WORDS.len()]);
                SettingRow::new(format!("key.{n}"), format!("{a} {b} {n}"))
                    .description(format!("Controls the {b} of the {a} for item {n}"))
                    .control(text::small("value"))
                    .modified(n.is_multiple_of(7))
            });
            view.section(
                SettingsSection::new(format!("s{s}"), format!("Section {s}"), Glyph::Settings)
                    .rows(rows),
            )
        });
        div().size_full().child(view).h(px(720.)).w(px(1100.))
    }
}

fn run(rows: usize) -> [Vec<Duration>; 5] {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, move |window, cx| {
        Host(cx.new(|cx| SettingsState::new(window, cx)), rows)
    });
    let view = win.view().clone();
    let state = win.update(|_, cx| view.read(cx).0.clone());
    for _ in 0..4 {
        win.draw();
    }
    let (mut typed, mut idle, mut none, mut few, mut mid) =
        (vec![], vec![], vec![], vec![], vec![]);
    for round in 0..8 {
        for query in QUERIES {
            for end in (1..=query.len()).filter(|&e| query.is_char_boundary(e)) {
                win.update(|window, cx| {
                    state.update(cx, |state, cx| state.set_query(&query[..end], window, cx))
                });
                let start = Instant::now();
                win.draw();
                if round > 0 {
                    typed.push(start.elapsed());
                }
            }
        }
        win.update(|window, cx| state.update(cx, |s, cx| s.set_query("", window, cx)));
        let start = Instant::now();
        win.draw();
        if round > 0 {
            idle.push(start.elapsed());
        }
    }
    for (query, into) in [("zzz", &mut none), ("recovery journal 299", &mut few)] {
        for _ in 0..40 {
            win.update(|window, cx| state.update(cx, |s, cx| s.set_query(query, window, cx)));
            let start = Instant::now();
            win.draw();
            into.push(start.elapsed());
        }
    }
    win.update(|window, cx| state.update(cx, |s, cx| s.set_query("", window, cx)));
    let middle = format!("key.{}", rows / 2);
    win.update(|window, cx| state.update(cx, |s, cx| s.reveal(middle, window, cx)));
    for _ in 0..8 {
        win.draw();
    }
    for _ in 0..40 {
        let start = Instant::now();
        win.draw();
        mid.push(start.elapsed());
    }
    let mut all = [typed, idle, none, few, mid];
    all.iter_mut().for_each(|times| times.sort());
    all
}

fn at(times: &[Duration], p: f64) -> f64 {
    times[((times.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1e3
}

fn main() {
    let names = [
        "keystroke frame",
        "no query",
        "no row matches",
        "one row matches",
        "idle, scrolled to the middle",
    ];
    for rows in SIZES {
        let mut best: Option<[Vec<Duration>; 5]> = None;
        for _ in 0..ROUNDS {
            let round = run(rows);
            if best
                .as_ref()
                .is_none_or(|known| at(&round[0], 0.5) < at(&known[0], 0.5))
            {
                best = Some(round);
            }
        }
        let best = best.expect("at least one round");
        println!(
            "{rows} rows in {SECTIONS} sections, quietest of {ROUNDS} rounds, budget {BUDGET_MS} ms"
        );
        for (name, times) in names.iter().zip(&best) {
            println!(
                "{name}: p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms ({} frames)",
                at(times, 0.5),
                at(times, 0.99),
                at(times, 1.),
                times.len()
            );
        }
    }
}
