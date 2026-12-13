//! Window resizes over a collapsing ribbon: `cargo bench -p graphite-ui --bench
//! ribbon --features test-support`. Each step changes the width and draws until
//! the ribbon settles (a level change draws once more); prints the p50, p99 and
//! max CPU time per resize, beside the budget T of one frame's work. At a fixed
//! width it then times the frames gpu-pdf sees on a selection change: one
//! command's enabled state flipping, a contextual tab shown and hidden, and a
//! parent redraw with nothing changed.
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription,
    TestAppContext, Window, div, px,
};
use graphite_ui::testing::open_view;
use graphite_ui::{Command, Commands, Focus, Glyph, Ribbon, RibbonGroup, RibbonTab};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const BUDGET_MS: f64 = 4.2;
const ROUNDS: usize = 5;
/// From wide to narrow and back, a few pixels a step as a drag gives.
const WIDE: f32 = 1600.;
const NARROW: f32 = 400.;
const STEP: f32 = 6.;

struct Host {
    ribbon: Entity<Ribbon>,
    width: f32,
    /// Whether the first command of group 3 is enabled.
    enabled: Rc<Cell<bool>>,
    _commands: Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(self.width)).child(self.ribbon.clone())
    }
}

fn host(collapse: bool, window: &mut Window, cx: &mut Context<Host>) -> Host {
    let ids: Vec<String> = (0..64).map(|i| format!("bench.{i}")).collect();
    let enabled = Rc::new(Cell::new(true));
    let read = enabled.clone();
    let commands = Commands::register_in(
        window,
        ids.iter().enumerate().map(|(i, id)| {
            let command = Command::new(id.clone(), format!("Command {id}")).icon(Glyph::Edit);
            match i {
                18 => {
                    let read = read.clone();
                    command.enabled_when(move |_, _| read.get())
                }
                _ => command,
            }
        }),
        cx,
    );
    let ribbon = cx.new(|cx| {
        let tab = (0..8).fold(RibbonTab::new("home", "Home"), |tab, g| {
            let id = |i: usize| ids[g * 6 + i].clone();
            let group = RibbonGroup::new(format!("Group {g}"))
                .large(id(0))
                .small(id(1))
                .small(id(2))
                .small(id(3))
                .small(id(4))
                .small(id(5));
            tab.group(if g == 0 || !collapse {
                group
            } else {
                group.collapse_order(g as u8)
            })
        });
        let format = (8..10).fold(RibbonTab::new("format", "Format").contextual(), |tab, g| {
            let id = |i: usize| ids[g * 6 + i].clone();
            tab.group(
                RibbonGroup::new(format!("Group {g}"))
                    .large(id(0))
                    .small(id(1)),
            )
        });
        Ribbon::new(window, cx).tab(tab).tab(format)
    });
    Host {
        ribbon,
        width: WIDE,
        enabled,
        _commands: commands,
    }
}

/// The first draw at each width, and that draw plus the one a level change asks for.
fn run(collapse: bool) -> (Vec<Duration>, Vec<Duration>) {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, move |window, cx| host(collapse, window, cx));
    win.draw();
    win.draw();
    let down = (0..)
        .map(|i| WIDE - STEP * i as f32)
        .take_while(|w| *w >= NARROW);
    let widths: Vec<f32> = down
        .clone()
        .chain(down.collect::<Vec<_>>().into_iter().rev())
        .collect();
    // One sweep first and not counted, while each stage's glyphs and text
    // layouts are cold.
    for width in widths.iter().copied() {
        win.update_view(|host, _, cx| {
            host.width = width;
            cx.notify();
        });
        win.draw();
        win.app().run_until_parked();
        win.draw();
    }
    let (mut first, mut both) = (Vec::new(), Vec::new());
    for width in widths {
        let start = Instant::now();
        win.update_view(|host, _, cx| {
            host.width = width;
            cx.notify();
        });
        win.draw();
        first.push(start.elapsed());
        win.app().run_until_parked();
        win.draw();
        both.push(start.elapsed());
    }
    first.sort();
    both.sort();
    (first, both)
}

/// Frames at a fixed width: each `change`, then a draw.
fn frames(change: fn(&mut Host, bool, &mut Context<Host>)) -> Vec<Duration> {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, |window, cx| host(false, window, cx));
    let mut times = Vec::new();
    for i in 0..400 {
        let start = Instant::now();
        win.update_view(|host, _, cx| change(host, i % 2 == 0, cx));
        // A frame as the platform asks for one: what changed, not a refresh.
        win.update(|window, cx| window.draw(cx).clear(cx));
        // The first rounds warm glyphs and layouts.
        if i >= 40 {
            times.push(start.elapsed());
        }
        win.app().run_until_parked();
    }
    times.sort();
    times
}

fn at(times: &[Duration], p: f64) -> f64 {
    times[((times.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1e3
}

fn main() {
    for (name, collapse) in [("collapsing", true), ("fixed (reference)", false)] {
        let (first, both) = (0..ROUNDS)
            .map(|_| run(collapse))
            .min_by(|a, b| at(&a.1, 0.5).total_cmp(&at(&b.1, 0.5)))
            .expect("at least one round");
        println!(
            "{name}, 8 groups, {WIDE}..{NARROW} px and back in {STEP} px steps ({} resizes), quietest of {ROUNDS}: first draw p50 {:.2} / p99 {:.2} / max {:.2} ms; with the settling draw p50 {:.2} / p99 {:.2} / max {:.2} ms (T = {BUDGET_MS} ms)",
            first.len(),
            at(&first, 0.5),
            at(&first, 0.99),
            at(&first, 1.),
            at(&both, 0.5),
            at(&both, 0.99),
            at(&both, 1.),
        );
    }
    type Change = fn(&mut Host, bool, &mut Context<Host>);
    let changes: [(&str, Change); 3] = [
        ("one command's enabled state flips", |host, odd, cx| {
            host.enabled.set(!odd);
            host.ribbon.update(cx, |_, cx| cx.notify());
        }),
        ("a contextual tab is shown or hidden", |host, odd, cx| {
            host.ribbon.update(cx, |ribbon, cx| {
                ribbon.show_contextual("format", odd, Focus::Keep, cx)
            });
        }),
        ("the parent redraws, nothing changed", |_, _, cx| {
            cx.notify()
        }),
    ];
    for (name, change) in changes {
        let times = frames(change);
        println!(
            "{name}: frame p50 {:.2} / p99 {:.2} / max {:.2} ms (T = {BUDGET_MS} ms)",
            at(&times, 0.5),
            at(&times, 0.99),
            at(&times, 1.),
        );
    }
}
