//! Frames of a shell whose chrome did not change (graphite-ui#128):
//! `cargo bench -p graphite-ui --bench shell --features test-support`. A left
//! and a bottom rail, a right dock of tabs and six documents. Prints the p50,
//! p99 and max CPU time of a frame after a document redraws, after a side
//! panel redraws and after the parent redraws, beside the budget T.
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};
use graphite_ui::testing::open_view;
use graphite_ui::{DockPlacement, DockTabs, Shell, ShellPanel};
use std::time::{Duration, Instant};

const BUDGET_MS: f64 = 4.2;
const ROUNDS: usize = 5;
const FRAMES: usize = 200;

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

struct Host {
    /// Drawn without the shell, for the cost of the window alone.
    bare: bool,
    shell: Entity<Shell>,
    document: Entity<Blank>,
    side: Entity<Blank>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = div().w(px(1280.)).h(px(800.));
        match self.bare {
            true => frame,
            false => frame.child(self.shell.clone()),
        }
    }
}

fn host(window: &mut Window, cx: &mut Context<Host>) -> Host {
    let shell = cx.new(|cx| Shell::new("bench-shell", window, cx));
    let blanks: Vec<Entity<Blank>> = (0..16).map(|_| cx.new(|_| Blank)).collect();
    let pinned = |range: std::ops::Range<usize>, cx: &mut Context<Host>| -> Vec<_> {
        range
            .map(|i| {
                ShellPanel::pinned(format!("p{i}"), format!("Panel {i}"), blanks[i].clone(), cx)
            })
            .collect()
    };
    let (left, right, bottom) = (pinned(0..4, cx), pinned(4..7, cx), pinned(7..10, cx));
    let documents: Vec<_> = (10..16)
        .map(|i| {
            ShellPanel::new(
                format!("d{i}"),
                format!("Drawing {i}"),
                blanks[i].clone(),
                cx,
            )
        })
        .collect();
    shell.update(cx, |shell, cx| {
        shell.set_dock_tabs(DockPlacement::Left, DockTabs::Rail, window, cx);
        shell.set_dock_tabs(DockPlacement::Bottom, DockTabs::Rail, window, cx);
        shell.set_dock(DockPlacement::Left, left, px(240.), window, cx);
        shell.set_dock(DockPlacement::Right, right, px(260.), window, cx);
        shell.set_dock(DockPlacement::Bottom, bottom, px(180.), window, cx);
        shell.set_documents(documents, window, cx);
    });
    Host {
        bare: false,
        shell,
        document: blanks[10].clone(),
        side: blanks[0].clone(),
    }
}

type Change = fn(&mut Host, &mut Context<Host>);

fn run(change: Change) -> Vec<Duration> {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, host);
    // A frame as the platform asks for one: what changed, not a refresh.
    let draw = |win: &mut graphite_ui::testing::TestWindow<Host>| {
        win.update(|window, cx| window.draw(cx).clear(cx))
    };
    for _ in 0..3 {
        draw(&mut win);
        win.app().run_until_parked();
    }
    let mut times = Vec::with_capacity(FRAMES);
    for _ in 0..FRAMES {
        let start = Instant::now();
        win.update_view(|host, _, cx| change(host, cx));
        draw(&mut win);
        times.push(start.elapsed());
        win.app().run_until_parked();
    }
    times.sort();
    times
}

fn at(times: &[Duration], p: f64) -> f64 {
    times[((times.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1e3
}

fn main() {
    let changes: [(&str, Change); 4] = [
        ("a document redraws", |host, cx| {
            host.document.update(cx, |_, cx| cx.notify())
        }),
        ("a side panel redraws", |host, cx| {
            host.side.update(cx, |_, cx| cx.notify())
        }),
        ("the parent redraws", |_, cx| cx.notify()),
        (
            "reference: the window without the shell redraws",
            |host, cx| {
                host.bare = true;
                cx.notify()
            },
        ),
    ];
    for (name, change) in changes {
        let times = (0..ROUNDS)
            .map(|_| run(change))
            .min_by(|a, b| at(a, 0.5).total_cmp(&at(b, 0.5)))
            .expect("at least one round");
        println!(
            "{name}, quietest of {ROUNDS}: frame p50 {:.2} / p99 {:.2} / max {:.2} ms (T = {BUDGET_MS} ms)",
            at(&times, 0.5),
            at(&times, 0.99),
            at(&times, 1.),
        );
    }
}
