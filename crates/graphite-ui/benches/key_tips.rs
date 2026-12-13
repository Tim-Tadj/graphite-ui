//! Frame cost of a title bar and ribbon with key tips hidden, shown at the bar
//! and shown on a tab, against the same window without a key-tip layer:
//! `cargo bench -p graphite-ui --bench key_tips --features test-support`.
//! Each frame rebuilds the whole window; prints p50, p99 and max CPU time per
//! frame beside the budget T of one frame's work.
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Subscription, TestAppContext, Window, div, px,
};
use graphite_ui::testing::open_view;
use graphite_ui::{
    AppMenuButton, Command, CommandBox, CommandPalette, Commands, Glyph, KeyTips, Menu,
    QuickAccess, Ribbon, RibbonGroup, RibbonTab, TitleBar, command_scope,
};
use std::time::{Duration, Instant};

const BUDGET_MS: f64 = 4.2;
const ROUNDS: usize = 5;
const FRAMES: usize = 200;

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Without,
    Hidden,
    Bar,
    Tab,
}

struct Host {
    tips: Option<Entity<KeyTips>>,
    menu: Entity<AppMenuButton>,
    quick: Entity<QuickAccess>,
    ribbon: Entity<Ribbon>,
    _commands: Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let palette = |_: &Window, _: &gpui_kit::App| CommandPalette::new("Run a command");
        let mut bar = TitleBar::new()
            .embedded()
            .app_menu(self.menu.clone())
            .leading(self.quick.clone())
            .leading(Ribbon::tab_strip(&self.ribbon));
        let mut command = CommandBox::new(palette);
        if let Some(tips) = &self.tips {
            bar = bar.key_tips(tips);
            command = command.key_tips(tips);
        }
        command_scope(div().id("root"))
            .w(px(1600.))
            .child(bar.trailing(command))
            .child(self.ribbon.clone())
    }
}

fn host(case: Case, window: &mut Window, cx: &mut Context<Host>) -> Host {
    let ids: Vec<String> = (0..48).map(|i| format!("bench.{i}")).collect();
    let commands = Commands::register_in(
        window,
        ids.iter()
            .map(|id| Command::new(id.clone(), format!("Command {id}")).icon(Glyph::Edit)),
        cx,
    );
    let menu = cx.new(|cx| AppMenuButton::new(Glyph::Layers, window, cx).menu(|_, _| Menu::new()));
    let quick = cx.new(|_| QuickAccess::new(ids[..5].to_vec()));
    let ribbon = cx.new(|cx| {
        let tab = |name: &str, from: usize| {
            (0..4).fold(
                RibbonTab::new(name.to_lowercase(), name.to_string()),
                |tab, g| {
                    let id = |i: usize| ids[from + g * 6 + i].clone();
                    let group = (1..6).fold(
                        RibbonGroup::new(format!("Group {g}")).large(id(0)),
                        |group, i| group.small(id(i)),
                    );
                    tab.group(group)
                },
            )
        };
        Ribbon::new(window, cx)
            .without_tab_row()
            .tab(tab("Home", 0))
            .tab(tab("Insert", 24))
    });
    let tips = (case != Case::Without).then(|| {
        cx.new(|cx| {
            KeyTips::new(window, cx)
                .app_menu(&menu)
                .quick_access(&quick)
                .ribbon(&ribbon)
        })
    });
    Host {
        tips,
        menu,
        quick,
        ribbon,
        _commands: commands,
    }
}

fn run(case: Case) -> Vec<Duration> {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, move |window, cx| host(case, window, cx));
    win.draw();
    let tips = win.update_view(|host, _, _| host.tips.clone());
    if let Some(tips) = tips.filter(|_| matches!(case, Case::Bar | Case::Tab)) {
        win.update(|window, cx| {
            tips.update(cx, |tips, cx| tips.show(window, cx));
        });
        if case == Case::Tab {
            win.press("h");
        }
        win.update(|window, cx| assert!(tips.read(cx).shown(window, cx).len() > 3));
    }
    let mut times = Vec::with_capacity(FRAMES);
    for frame in 0..FRAMES * 2 {
        let start = Instant::now();
        win.update_view(|_, _, cx| cx.notify());
        win.draw();
        // The first half warms glyphs and text layouts.
        if frame >= FRAMES {
            times.push(start.elapsed());
        }
    }
    times.sort();
    times
}

fn at(times: &[Duration], p: f64) -> f64 {
    times[((times.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1e3
}

fn main() {
    for (name, case) in [
        ("no key-tip layer (reference)", Case::Without),
        ("key tips hidden", Case::Hidden),
        ("key tips on the bar", Case::Bar),
        ("key tips on a tab", Case::Tab),
    ] {
        let times = (0..ROUNDS)
            .map(|_| run(case))
            .min_by(|a, b| at(a, 0.5).total_cmp(&at(b, 0.5)))
            .expect("at least one round");
        println!(
            "{name}: {FRAMES} full frames, quietest of {ROUNDS}: p50 {:.2} / p99 {:.2} / max {:.2} ms (T = {BUDGET_MS} ms)",
            at(&times, 0.5),
            at(&times, 0.99),
            at(&times, 1.),
        );
    }
}
