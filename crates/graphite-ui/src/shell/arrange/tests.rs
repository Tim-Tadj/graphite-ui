use super::*;
use crate::Glyph;
use crate::shell::{AppState, RailPanel};
use crate::testing::{self, By, TestWindow};
use gpui_kit::base::dock::{PaneNode, PaneRef};
use gpui_kit::{
    AppContext, Context, IntoElement, ParentElement, Render, Role, Styled, TestAppContext, div,
};
use std::cell::RefCell;
use std::rc::Rc;

struct Blank;
impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

struct Host {
    shell: Entity<Shell>,
    moved: Rc<RefCell<Vec<(String, DockPlacement)>>>,
    _moves: gpui_kit::Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.shell.clone())
    }
}

/// `a b` left, `c` right, `d e` bottom, all on rails.
fn host(window: &mut Window, cx: &mut Context<Host>) -> Host {
    let shell = cx.new(|cx| Shell::new("rail-shell", window, cx));
    let panel = |key: &'static str, title: &'static str, cx: &mut App| {
        ShellPanel::pinned(key, title, cx.new(|_| Blank), cx)
            .icon(Glyph::File, cx)
            .shortcut_of(format!("test.show_{key}"), cx)
    };
    shell.update(cx, |shell, cx| {
        let [a, b, c, d, e] = [("a", "A"), ("b", "B"), ("c", "C"), ("d", "D"), ("e", "E")]
            .map(|(key, title)| panel(key, title, cx));
        let doc = ShellPanel::new("doc", "Doc", cx.new(|_| Blank), cx);
        shell.set_documents([doc], window, cx);
        shell.set_dock(DockPlacement::Left, [a, b], px(200.), window, cx);
        shell.set_dock(DockPlacement::Right, [c], px(200.), window, cx);
        shell.set_dock(DockPlacement::Bottom, [d, e], px(120.), window, cx);
        for placement in [
            DockPlacement::Left,
            DockPlacement::Right,
            DockPlacement::Bottom,
        ] {
            shell.set_dock_tabs(placement, DockTabs::Rail, window, cx);
        }
    });
    let moved = Rc::new(RefCell::new(Vec::new()));
    let log = moved.clone();
    let moves = cx.subscribe(&shell, move |_, _, event: &ShellEvent, cx| {
        if let ShellEvent::PanelMoved { panel, to } = event {
            log.borrow_mut()
                .push((panel.read(cx).key().to_string(), *to));
        }
    });
    Host {
        shell,
        moved,
        _moves: moves,
    }
}

/// Each dock as `L+ a* ~b`: open (`+`) or collapsed (`-`), its panels in
/// order, the shown one starred and a hidden one tilded.
fn layout(shell: &Entity<Shell>, cx: &App) -> String {
    let shell = shell.read(cx);
    let area = shell.area.read(cx);
    [
        ('L', DockPlacement::Left),
        ('R', DockPlacement::Right),
        ('B', DockPlacement::Bottom),
    ]
    .map(|(letter, placement)| {
        let group = area.layout(placement).and_then(first_group);
        let panels = group.iter().flat_map(|group| {
            group.panels.iter().enumerate().map(|(at, id)| {
                let panel = shell.panel_entity(*id, cx).expect("a panel");
                let panel = panel.read(cx);
                let hidden = if panel.is_hidden() { "~" } else { "" };
                let shown = if at == group.active { "*" } else { "" };
                format!("{hidden}{}{shown}", panel.key())
            })
        });
        let open = if area.is_dock_open(placement) {
            '+'
        } else {
            '-'
        };
        format!("{letter}{open} {}", panels.collect::<Vec<_>>().join(" "))
            .trim_end()
            .to_string()
    })
    .join(" | ")
}

enum Do {
    Click(&'static str),
    Move(&'static str, DockPlacement),
    Hide(&'static str),
    Show(&'static str),
    Reset,
}

fn run(window: &mut TestWindow<Host>, step: &Do) {
    let shell = window.update_view(|host, _, _| host.shell.clone());
    match step {
        Do::Click(title) => window.click(By::role(Role::Tab, *title)),
        Do::Move(key, to) => window.update(|w, cx| {
            shell.update(cx, |shell, cx| shell.move_panel(key, *to, w, cx));
        }),
        Do::Hide(key) | Do::Show(key) => window.update(|w, cx| {
            let hidden = matches!(step, Do::Hide(_));
            shell.update(cx, |shell, cx| shell.set_panel_hidden(key, hidden, w, cx))
        }),
        Do::Reset => window.update(|w, cx| shell.update(cx, |s, cx| s.reset_layout(w, cx))),
    }
    window.settle();
}

const START: &str = "L+ a* b | R+ c* | B+ d* e";

#[gpui_kit::test]
fn rails_open_collapse_move_hide_and_reset(cx: &mut TestAppContext) {
    use DockPlacement::{Bottom, Left, Right};
    let mut window = testing::open_view(cx, host);
    let (shell, moved) = window.update_view(|host, _, _| (host.shell.clone(), host.moved.clone()));
    let seen = |window: &mut TestWindow<Host>| window.update(|_, cx| layout(&shell, cx));
    assert_eq!(seen(&mut window), START);
    // (step, layout afterwards)
    let steps = [
        // Another icon shows its panel; the open one's icon collapses the dock.
        (Do::Click("B"), "L+ a b* | R+ c* | B+ d* e"),
        (Do::Click("B"), "L- a b* | R+ c* | B+ d* e"),
        (Do::Click("A"), "L+ a* b | R+ c* | B+ d* e"),
        // The last panel of a dock leaves it collapsed; a move opens its target.
        (Do::Move("c", Left), "L+ a b c* | R- | B+ d* e"),
        (Do::Move("c", Right), "L+ a b* | R+ c* | B+ d* e"),
        (Do::Move("a", Bottom), "L+ b* | R+ c* | B+ d e a*"),
        // Hiding the shown panel shows a neighbour; hiding the last one collapses the dock.
        (Do::Hide("b"), "L- ~b* | R+ c* | B+ d e a*"),
        (Do::Hide("d"), "L- ~b* | R+ c* | B+ ~d e a*"),
        (Do::Hide("a"), "L- ~b* | R+ c* | B+ ~d e* ~a"),
        (Do::Show("b"), "L+ b* | R+ c* | B+ ~d e* ~a"),
        (Do::Reset, START),
    ];
    for (step, want) in steps {
        run(&mut window, &step);
        assert_eq!(seen(&mut window), want);
    }
    let log: Vec<_> = moved
        .borrow()
        .iter()
        .map(|(key, to)| (key.clone(), *to))
        .collect();
    assert_eq!(
        log,
        [
            ("c".into(), Left),
            ("c".into(), Right),
            ("a".into(), Bottom)
        ]
    );
}

fn seen(window: &mut TestWindow<Host>) -> String {
    let shell = window.update_view(|host, _, _| host.shell.clone());
    window.update(|_, cx| layout(&shell, cx))
}

#[gpui_kit::test]
fn a_moved_and_hidden_layout_survives_a_restart(cx: &mut TestAppContext) {
    let mut first = testing::open_view(cx, host);
    for step in [
        Do::Move("c", DockPlacement::Left),
        Do::Hide("b"),
        Do::Move("d", DockPlacement::Right),
    ] {
        run(&mut first, &step);
    }
    let saved = first.update_view(|host, window, cx| host.shell.read(cx).state(window, cx));
    let json = saved.to_json().unwrap();
    let mut second = testing::open_view(cx, host);
    assert_eq!(seen(&mut second), START);
    let restored = AppState::from_json(&json).unwrap();
    second.update_view(|host, window, cx| {
        let loaded = host.shell.update(cx, |shell, cx| {
            shell.restore(&restored, |_, _, _| None, window, cx)
        });
        assert!(loaded.is_ok());
    });
    second.settle();
    assert_eq!(seen(&mut second), seen(&mut first));
    assert_eq!(seen(&mut second), "L+ a ~b c* | R+ d* | B+ e*");
    // The restored panels are the application's own, with their icons.
    second.click(By::role(Role::Tab, "C"));
    assert_eq!(seen(&mut second), "L- a ~b c* | R+ d* | B+ e*");
}

#[gpui_kit::test]
fn rail_icons_are_reached_by_arrows_and_a_drag_ends_with_escape(cx: &mut TestAppContext) {
    use DockPlacement::{Left, Right};
    let mut window = testing::open_view(cx, host);
    let moved = window.update_view(|host, _, _| host.moved.clone());
    let tabs = window.find_all(By::role(Role::Tab, "A")).len();
    assert_eq!(tabs, 1, "a rail icon is a tab named after its panel");
    // The icon of the open panel collapses the dock and keeps focus; the
    // arrow reaches the next icon and Enter opens its panel.
    window.click(By::role(Role::Tab, "A"));
    assert_eq!(seen(&mut window), "L- a* b | R+ c* | B+ d* e");
    window.press("down");
    window.activate();
    assert_eq!(seen(&mut window), "L+ a b* | R+ c* | B+ d* e");
    // Escape drops the drag with nothing moved; releasing on a rail moves.
    for (cancel, want, to) in [
        (true, "L+ a b* | R+ c* | B+ d* e", 0),
        (false, "L+ a* | R+ b* c | B+ d* e", 1),
    ] {
        window.drag_start(By::role(Role::Tab, "B"), 30., 0.);
        assert!(window.dragging());
        match cancel {
            true => window.press("escape"),
            false => window.drop_on(By::role(Role::Tab, "C")),
        }
        assert!(!window.dragging());
        assert_eq!(seen(&mut window), want);
        assert_eq!(moved.borrow().len(), to);
    }
    assert_eq!(moved.borrow()[0], ("b".to_string(), Right));
    let _ = Left;
}

/// Three minimum-width tabs (120 px) plus 40 px: with a reserved close
/// slot each tab would be at least 142 px and the three would overrun it.
const DOCK: f32 = 400.;

#[gpui_kit::test]
fn pinned_tabs_reserve_no_close_slot(cx: &mut TestAppContext) {
    let mut window = testing::open_view(cx, |window, cx| {
        let shell = cx.new(|cx| Shell::new("fit-shell", window, cx));
        shell.update(cx, |shell, cx| {
            let panels = ["Thumbnails", "Bookmarks", "Search"]
                .map(|title| ShellPanel::pinned(title, title, cx.new(|_| Blank), cx));
            let doc = ShellPanel::new("doc", "Doc", cx.new(|_| Blank), cx);
            shell.set_documents([doc], window, cx);
            shell.set_dock(DockPlacement::Left, panels, px(DOCK), window, cx);
        });
        Host {
            moved: Rc::default(),
            _moves: cx.subscribe(&shell, |_, _, _: &ShellEvent, _| {}),
            shell,
        }
    });
    window.settle();
    let snapshots = window.snapshots();
    let tabs: Vec<_> = ["Thumbnails", "Bookmarks", "Search"]
        .map(|title| {
            let tab = snapshots.iter().find(|e| e.label() == Some(title));
            tab.expect(title)
        })
        .into();
    let (first, last) = (tabs[0].bounds(), tabs[2].bounds());
    assert!(
        last.right() - first.left() <= px(DOCK),
        "tabs overflow the dock"
    );
}

/// What the window shows: every painted rectangle and every observed element.
fn shown_now(window: &mut TestWindow<Host>) -> (Vec<String>, Vec<String>) {
    window.update(|w, _| {
        let quads = w.painted_quads().into_iter().map(|q| {
            let (b, m, c) = (q.bounds, q.content_mask.bounds, q.border_color);
            let shape = (q.background, q.corner_radii, q.border_widths);
            format!("{b:?} {m:?} {c:?} {shape:?}")
        });
        let seen = gpui_kit::base::test_support::snapshots(w).into_iter();
        let seen = seen.map(|s| format!("{s:?}"));
        let (mut quads, mut seen): (Vec<_>, Vec<_>) = (quads.collect(), seen.collect());
        quads.sort();
        seen.sort();
        (quads, seen)
    })
}

/// The rails and tab bars are cached views: after each change, frames drawn
/// as the platform asks for them show what a full refresh shows.
#[gpui_kit::test]
fn kept_rails_and_tab_bars_match_a_fresh_draw(cx: &mut TestAppContext) {
    let mut window = testing::open_view(cx, host);
    let shell = window.update_view(|host, _, _| host.shell.clone());
    let count = Rc::new(std::cell::Cell::new(None));
    let doc = window.update(|w, cx| {
        let badge = count.clone();
        let a = shell.read(cx).pinned("a", cx).expect("a");
        a.badge(move |_| badge.get(), cx);
        let doc = ShellPanel::new("doc2", "Second", cx.new(|_| Blank), cx);
        shell.update(cx, |shell, cx| shell.open_document(doc.clone(), w, cx));
        doc
    });
    type Act = Box<dyn Fn(&Entity<Shell>, &mut Window, &mut App)>;
    let on_doc = |edit: fn(&mut ShellPanel, &mut Context<ShellPanel>)| -> Act {
        let doc = doc.clone();
        Box::new(move |_, _, cx| doc.update(cx, edit))
    };
    let on_shell = |edit: fn(&mut Shell, &mut Window, &mut Context<Shell>)| -> Act {
        Box::new(move |shell, w, cx| shell.update(cx, |shell, cx| edit(shell, w, cx)))
    };
    let badge = count.clone();
    let acts: Vec<(&str, Act)> = vec![
        ("nothing", Box::new(|_, _, _| {})),
        (
            "a document is unsaved",
            on_doc(|d, cx| d.set_dirty(true, cx)),
        ),
        (
            "a document is renamed",
            on_doc(|d, cx| d.set_title("A longer title", cx)),
        ),
        (
            "a rail panel is renamed",
            Box::new(|shell, _, cx| {
                let a = shell.read(cx).pinned("a", cx).expect("a");
                a.update(cx, |a, cx| a.set_title("Renamed", cx));
            }),
        ),
        (
            "a badge appears",
            Box::new(move |shell, _, cx| {
                badge.set(Some(3));
                shell.update(cx, |_, cx| cx.notify());
            }),
        ),
        (
            "the left dock collapses",
            on_shell(|s, w, cx| s.toggle_panels(DockPlacement::Left, w, cx)),
        ),
        (
            "a panel moves to the bottom",
            on_shell(|s, w, cx| _ = s.move_panel("c", DockPlacement::Bottom, w, cx)),
        ),
        (
            "a panel is hidden",
            on_shell(|s, w, cx| s.set_panel_hidden("d", true, w, cx)),
        ),
        (
            "the locale changes",
            Box::new(|shell, _, cx| {
                crate::strings::set(Some("qq-ZZ"), crate::strings::Text::LeftPanel, "Links");
                crate::strings::set(Some("qq-ZZ"), crate::strings::Text::CloseTab, "Zu {title}");
                gpui_kit::component::set_locale("qq-ZZ");
                shell.update(cx, |_, cx| cx.notify());
            }),
        ),
        (
            "the theme turns dark",
            Box::new(|_, _, cx| crate::theme::set_appearance(crate::theme::Appearance::Dark, cx)),
        ),
    ];
    let frame = |window: &mut TestWindow<Host>| window.update(|w, cx| w.draw(cx).clear(cx));
    frame(&mut window);
    frame(&mut window);
    for (name, act) in acts {
        window.update(|w, cx| act(&shell, w, cx));
        frame(&mut window);
        frame(&mut window);
        let kept = shown_now(&mut window);
        window.draw();
        assert_eq!(kept, shown_now(&mut window), "{name}");
    }
    gpui_kit::component::set_locale("en");
    crate::strings::reset();
}

fn set_tabs(
    window: &mut TestWindow<Host>,
    shell: &Entity<Shell>,
    placement: DockPlacement,
    tabs: DockTabs,
) {
    window
        .update(|w, cx| shell.update(cx, |shell, cx| shell.set_dock_tabs(placement, tabs, w, cx)));
    window.settle();
}

#[gpui_kit::test]
fn a_closed_hidden_dock_restores_its_active_panel(cx: &mut TestAppContext) {
    let mut window = testing::open_view(cx, host);
    let shell = window.update_view(|host, _, _| host.shell.clone());
    run(&mut window, &Do::Click("B"));
    run(&mut window, &Do::Click("B"));
    assert_eq!(seen(&mut window), "L- a b* | R+ c* | B+ d* e");
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Hidden);
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Rail);
    assert_eq!(seen(&mut window), "L- a b* | R+ c* | B+ d* e");
}

fn tree_desc(shell: &Entity<Shell>, cx: &App) -> String {
    fn walk(shell: &Shell, node: &PaneNode, cx: &App) -> String {
        match node.kind() {
            PaneRef::Split {
                axis,
                children,
                sizes,
            } => {
                let kids: Vec<_> = children
                    .iter()
                    .zip(sizes.iter())
                    .map(|(child, size)| format!("{}@{size:?}", walk(shell, child, cx)))
                    .collect();
                format!("S{axis:?}[{}]", kids.join(" "))
            }
            PaneRef::Tabs { panels, active_ix } => {
                let keys: Vec<_> = panels
                    .iter()
                    .map(|id| {
                        shell
                            .panel_entity(*id, cx)
                            .expect("a panel")
                            .read(cx)
                            .key()
                            .to_string()
                    })
                    .collect();
                format!("T[{}]^{active_ix}", keys.join(" "))
            }
        }
    }
    let shell = shell.read(cx);
    let area = shell.area.read(cx);
    let Some(tree) = area.layout(DockPlacement::Left) else {
        return "none".into();
    };
    let open = area.is_dock_open(DockPlacement::Left);
    format!(
        "{} {}",
        if open { "+" } else { "-" },
        walk(shell, tree.root(), cx)
    )
}

#[gpui_kit::test]
fn a_split_hidden_dock_restores_its_groups(cx: &mut TestAppContext) {
    let mut window = testing::open_view(cx, |window, cx| {
        let shell = cx.new(|cx| Shell::new("split-shell", window, cx));
        shell.update(cx, |shell, cx| {
            let panels = ["w", "x", "y", "z"].map(|key| {
                ShellPanel::pinned(key, key.to_uppercase(), cx.new(|_| Blank), cx)
                    .icon(Glyph::File, cx)
            });
            let doc = ShellPanel::new("doc", "Doc", cx.new(|_| Blank), cx);
            shell.set_documents([doc], window, cx);
            let layout = DockLayout::h_split()
                .child(
                    DockLayout::tabs()
                        .panel(panels[0].clone())
                        .panel(panels[1].clone())
                        .active_index(1),
                    Some(px(120.)),
                )
                .child(
                    DockLayout::tabs()
                        .panel(panels[2].clone())
                        .panel(panels[3].clone())
                        .active_index(1),
                    None,
                );
            shell.area.update(cx, |area, cx| {
                area.set_dock(DockPlacement::Left, layout, window, cx);
                area.set_dock_size(DockPlacement::Left, px(200.), window, cx);
            });
            shell.set_dock_tabs(DockPlacement::Left, DockTabs::Rail, window, cx);
        });
        Host {
            moved: Rc::default(),
            _moves: cx.subscribe(&shell, |_, _, _: &ShellEvent, _| {}),
            shell,
        }
    });
    window.settle();
    let shell = window.update_view(|host, _, _| host.shell.clone());
    let before = window.update(|_, cx| tree_desc(&shell, cx));
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Hidden);
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Rail);
    assert_eq!(window.update(|_, cx| tree_desc(&shell, cx)), before);
}

#[gpui_kit::test]
fn a_dock_replaced_while_hidden_keeps_the_new_placement(cx: &mut TestAppContext) {
    let mut window = testing::open_view(cx, host);
    let shell = window.update_view(|host, _, _| host.shell.clone());
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Hidden);
    window.update(|w, cx| {
        shell.update(cx, |shell, cx| {
            let z = ShellPanel::pinned("z", "Z", cx.new(|_| Blank), cx).icon(Glyph::File, cx);
            shell.set_dock(DockPlacement::Left, [z], px(260.), w, cx);
        })
    });
    window.settle();
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Rail);
    assert_eq!(seen(&mut window), "L+ z* | R+ c* | B+ d* e");
    let size = window.update(|_, cx| shell.read(cx).area.read(cx).dock_size(DockPlacement::Left));
    assert_eq!(size, Some(px(260.)));

    let mut window = testing::open_view(cx, host);
    let shell = window.update_view(|host, _, _| host.shell.clone());
    run(&mut window, &Do::Move("a", DockPlacement::Bottom));
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Hidden);
    run(&mut window, &Do::Reset);
    set_tabs(&mut window, &shell, DockPlacement::Left, DockTabs::Rail);
    assert_eq!(seen(&mut window), START);
}
