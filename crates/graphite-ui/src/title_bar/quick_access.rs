//! The quick-access toolbar of a title bar: a short row of command buttons the
//! user picks, with a customise menu, and the shared state the ribbon's
//! "Add to quick access" writes to. The application stores the ids it is told
//! about and sets them again on start; unknown ids are skipped when drawn.
use super::Fold;
use crate::command_button::{ButtonSize, CommandButton};
use crate::commands::Commands;
use crate::icons::Glyph;
use crate::menu::{Menu, MenuButton, MenuItem, Path, context_menu};
use crate::strings::Text;
use crate::text;
use crate::theme;
use gpui_kit::{
    App, Context, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, px,
};
use std::rc::Rc;

type Changed = Rc<dyn Fn(&[SharedString], &mut App)>;

/// The command ids in the bar, in order. Put the entity in a
/// [`TitleBar`](crate::TitleBar) slot, give the ribbon the same entity with
/// [`Ribbon::quick_access`](crate::Ribbon::quick_access), and persist what
/// [`QuickAccess::on_change`] reports.
pub struct QuickAccess {
    ids: Vec<SharedString>,
    defaults: Vec<SharedString>,
    folded: Option<bool>,
    on_change: Option<Changed>,
    pub(super) key_tips: super::TipMap,
}

impl QuickAccess {
    /// The element id of the customise button, for key tips and tests.
    pub const MENU_ID: &'static str = "quick-access-menu";

    /// The element id of the button for `command`.
    pub fn button_id(command: &str) -> ElementId {
        ElementId::Name(format!("quick-access-{command}").into())
    }

    /// Starts with `defaults`, which Reset brings back.
    pub fn new<S: Into<SharedString>>(defaults: impl IntoIterator<Item = S>) -> Self {
        let defaults = unique(defaults.into_iter().map(Into::into));
        Self {
            ids: defaults.clone(),
            defaults,
            folded: None,
            on_change: None,
            key_tips: Vec::new(),
        }
    }

    /// Called with the new ids after the user adds, removes, moves or resets;
    /// not after [`QuickAccess::set`].
    pub fn on_change(mut self, f: impl Fn(&[SharedString], &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Forces the folded (true) or open (false) look; by default the window's
    /// width decides, see [`Fold`].
    pub fn folded(mut self, folded: bool) -> Self {
        self.folded = Some(folded);
        self
    }

    pub fn ids(&self) -> &[SharedString] {
        &self.ids
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|known| known == id)
    }

    /// Replaces the ids, such as with the stored ones at start or after a hand
    /// edit of the settings; repeats are dropped and nothing is reported back.
    pub fn set<S: Into<SharedString>>(
        &mut self,
        ids: impl IntoIterator<Item = S>,
        cx: &mut Context<Self>,
    ) {
        self.ids = unique(ids.into_iter().map(Into::into));
        cx.notify();
    }

    pub fn add(&mut self, id: impl Into<SharedString>, cx: &mut Context<Self>) {
        let id = id.into();
        if !self.contains(&id) {
            self.ids.push(id);
            self.changed(cx);
        }
    }

    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.contains(id) {
            self.ids.retain(|known| known != id);
            self.changed(cx);
        }
    }

    /// Puts `id` at position `to` (clamped), shifting the others.
    pub fn move_to(&mut self, id: &str, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.ids.iter().position(|known| known == id) else {
            return;
        };
        let to = to.min(self.ids.len() - 1);
        if from != to {
            let moved = self.ids.remove(from);
            self.ids.insert(to, moved);
            self.changed(cx);
        }
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        if self.ids != self.defaults {
            self.ids = self.defaults.clone();
            self.changed(cx);
        }
    }

    fn toggle(&mut self, id: &SharedString, cx: &mut Context<Self>) {
        if self.contains(id) {
            self.remove(id, cx);
        } else {
            self.add(id.clone(), cx);
        }
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(f) = self.on_change.clone() {
            f(&self.ids, cx);
        }
    }

    /// The ids that name a registered command, which are the ones drawn.
    fn shown(&self, window: &Window, cx: &App) -> Vec<SharedString> {
        let known = |id: &&SharedString| Commands::get(id, window, cx).is_some();
        self.ids.iter().filter(known).cloned().collect()
    }

    /// The ids that key tips number: the buttons drawn, none while folded.
    pub(super) fn tip_ids(&self, window: &Window, cx: &App) -> Vec<SharedString> {
        if self.folded.unwrap_or_else(|| Fold::of(window).quick_access) {
            return Vec::new();
        }
        self.shown(window, cx)
    }

    /// The ribbon's context menu entry for `command`: add it, or take it out.
    pub(crate) fn offer(quick: &Entity<Self>, command: &SharedString, cx: &App) -> Menu {
        let (quick, command) = (quick.clone(), command.clone());
        let (text, listed) = if quick.read(cx).contains(&command) {
            (Text::RemoveFromQuickAccess, true)
        } else {
            (Text::AddToQuickAccess, false)
        };
        Menu::new().item(
            MenuItem::new(text.get())
                .icon(Glyph::Star)
                .on_click(move |_, _, cx| {
                    quick.update(cx, |quick, cx| {
                        if listed {
                            quick.remove(&command, cx)
                        } else {
                            quick.add(command.clone(), cx)
                        }
                    })
                }),
        )
    }

    /// Every command with an icon, ticked when it is in the bar, and Reset.
    fn customise(quick: &Entity<Self>, window: &Window, cx: &App) -> Menu {
        let listed = quick.read(cx);
        let rows = Commands::all(window, cx).into_iter().filter_map(|command| {
            let glyph = command.glyph()?;
            let id = command.id().clone();
            let quick = quick.clone();
            let item = MenuItem::new(command.label().clone())
                .icon(Path(glyph))
                .checked(listed.contains(&id))
                .on_click(move |_, _, cx| quick.update(cx, |quick, cx| quick.toggle(&id, cx)));
            Some(item)
        });
        let reset = quick.clone();
        rows.fold(Menu::new().max_height(360.), Menu::item)
            .separator()
            .item(
                MenuItem::new(Text::ResetQuickAccess.get())
                    .on_click(move |_, _, cx| reset.update(cx, |quick, cx| quick.reset(cx))),
            )
    }

    /// What a right-click on the button at `at` of `shown` offers.
    fn slot_menu(quick: &Entity<Self>, shown: &[SharedString], at: usize, cx: &App) -> Menu {
        let id = shown[at].clone();
        let ids = &quick.read(cx).ids;
        let place = |shown_at: Option<usize>| {
            shown_at
                .and_then(|at| shown.get(at))
                .and_then(|other| ids.iter().position(|known| known == other))
        };
        let (earlier, later) = (place(at.checked_sub(1)), place(Some(at + 1)));
        let item = |text: Text, to: Option<usize>| {
            let (quick, id) = (quick.clone(), id.clone());
            let item = MenuItem::new(text.get()).disabled(to.is_none());
            item.on_click(move |_, _, cx| {
                if let Some(to) = to {
                    quick.update(cx, |quick, cx| quick.move_to(&id, to, cx));
                }
            })
        };
        let remove = {
            let (quick, id) = (quick.clone(), id.clone());
            MenuItem::new(Text::RemoveFromQuickAccess.get())
                .on_click(move |_, _, cx| quick.update(cx, |quick, cx| quick.remove(&id, cx)))
        };
        Menu::new()
            .item(remove)
            .separator()
            .item(item(Text::MoveEarlier, earlier))
            .item(item(Text::MoveLater, later))
    }
}

fn unique(ids: impl Iterator<Item = SharedString>) -> Vec<SharedString> {
    ids.fold(Vec::new(), |mut all, id| {
        if !all.contains(&id) {
            all.push(id);
        }
        all
    })
}

impl Render for QuickAccess {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let quick = cx.entity();
        let shown = self.shown(window, cx);
        let folded = self.folded.unwrap_or_else(|| Fold::of(window).quick_access);
        let more = MenuButton::icon_only(
            Self::MENU_ID,
            Glyph::ChevronDown,
            Text::CustomiseQuickAccess.get(),
        )
        .small();
        let row = text::row().gap(px(theme::metrics().s2)).h_full();
        if folded {
            let list = shown.clone();
            let menu = more.menu(move |window, cx| {
                let commands = list
                    .iter()
                    .fold(Menu::new(), |menu, id| menu.command(id, window, cx));
                let head = MenuItem::new(Text::CustomiseQuickAccess.get());
                let submenu = Self::customise(&quick, window, cx);
                commands.separator().submenu(head, submenu)
            });
            return div().occlude().child(row.child(menu));
        }
        let buttons = shown.iter().enumerate().map(|(at, id)| {
            let button =
                CommandButton::command(Self::button_id(id), id, ButtonSize::Bar, None, window, cx);
            let (nudge, list, menu) = (quick.clone(), shown.clone(), quick.clone());
            let key = id.clone();
            let tip = super::tip_for(&self.key_tips, id);
            let slot = div()
                .id(ElementId::Name(format!("quick-access-slot-{id}").into()))
                .relative()
                .child(button)
                .children(tip.map(|tip| super::badge(tip, super::Place::Below, cx)))
                .on_key_down(move |event, _, cx| {
                    let stroke = &event.keystroke;
                    let to = match (stroke.modifiers.alt, stroke.key.as_str()) {
                        (true, "left") => at.checked_sub(1),
                        (true, "right") => Some(at + 1),
                        _ => None,
                    };
                    let target = to
                        .and_then(|to| list.get(to))
                        .and_then(|other| nudge.read(cx).ids.iter().position(|id| id == other));
                    if let Some(target) = target {
                        nudge.update(cx, |quick, cx| quick.move_to(&key, target, cx));
                        cx.stop_propagation();
                    } else if stroke.key == "delete" {
                        nudge.update(cx, |quick, cx| quick.remove(&key, cx));
                        cx.stop_propagation();
                    }
                });
            let list = shown.clone();
            context_menu(slot, move |_, cx| Self::slot_menu(&menu, &list, at, cx))
        });
        let quick = cx.entity();
        let more = more.menu(move |window, cx| Self::customise(&quick, window, cx));
        div().occlude().child(row.children(buttons).child(more))
    }
}

#[cfg(test)]
mod tests {
    use super::super::host::{self, Item};
    use super::*;
    use crate::testing::By;
    use crate::{Ribbon, RibbonGroup, RibbonTab};
    use gpui_kit::{AppContext, TestAppContext};
    use std::cell::RefCell;

    type Seen = Rc<RefCell<Vec<Vec<String>>>>;

    fn names(ids: &[SharedString]) -> Vec<String> {
        ids.iter().map(ToString::to_string).collect()
    }

    /// Each edit leaves the expected ids and reports them; a no-op reports
    /// nothing, and `set` applies without reporting.
    #[gpui_kit::test]
    fn edits_reorder_dedupe_and_report(cx: &mut TestAppContext) {
        type Edit = fn(&mut QuickAccess, &mut Context<QuickAccess>);
        let table: [(&str, Edit, &[&str], usize); 10] = [
            ("add", |q, cx| q.add("c", cx), &["a", "b", "c"], 1),
            ("add twice", |q, cx| q.add("a", cx), &["a", "b"], 0),
            ("remove", |q, cx| q.remove("a", cx), &["b"], 1),
            ("remove unknown", |q, cx| q.remove("z", cx), &["a", "b"], 0),
            ("move last", |q, cx| q.move_to("a", 9, cx), &["b", "a"], 1),
            ("move first", |q, cx| q.move_to("b", 0, cx), &["b", "a"], 1),
            (
                "move in place",
                |q, cx| q.move_to("a", 0, cx),
                &["a", "b"],
                0,
            ),
            (
                "reset",
                |q, cx| {
                    q.add("c", cx);
                    q.reset(cx)
                },
                &["a", "b"],
                2,
            ),
            ("set", |q, cx| q.set(["x", "y", "x"], cx), &["x", "y"], 0),
            ("reset at default", |q, cx| q.reset(cx), &["a", "b"], 0),
        ];
        for (name, edit, ids, reports) in table {
            let seen = Seen::default();
            let log = seen.clone();
            let quick = cx.new(|_| {
                QuickAccess::new(["a", "b"])
                    .on_change(move |ids, _| log.borrow_mut().push(names(ids)))
            });
            quick.update(cx, edit);
            assert_eq!(
                names(quick.read_with(cx, |q, _| q.ids().to_vec()).as_slice()),
                ids,
                "{name}"
            );
            assert_eq!(seen.borrow().len(), reports, "{name}");
            if let Some(last) = seen.borrow().last() {
                assert_eq!(last, ids, "{name}: reported");
            }
        }
    }

    /// A bar of the quick-access toolbar, and with `ribbon` a ribbon that
    /// shares its state; `seen` collects what it reports.
    fn bar(
        cx: &mut TestAppContext,
        folded: bool,
        ribbon: bool,
    ) -> (
        crate::testing::TestWindow<host::Bar>,
        Rc<std::cell::Cell<usize>>,
        Entity<QuickAccess>,
        Seen,
    ) {
        let seen = Seen::default();
        let log = seen.clone();
        let slot: Rc<RefCell<Option<Entity<QuickAccess>>>> = Rc::default();
        let made = slot.clone();
        let toolbar: Item = Box::new(move |_, cx| {
            let quick = made
                .borrow_mut()
                .get_or_insert_with(|| {
                    let log = log.clone();
                    cx.new(|_| {
                        QuickAccess::new(["file.save", "nope", "edit.redo"])
                            .folded(folded)
                            .on_change(move |ids, _| log.borrow_mut().push(names(ids)))
                    })
                })
                .clone();
            quick.into_any_element()
        });
        let (quick, held) = (slot.clone(), Rc::new(RefCell::new(None)));
        let tabs: Item = Box::new(move |window, cx| {
            let quick = quick.borrow().clone().expect("the toolbar is built first");
            let tabs = held
                .borrow_mut()
                .get_or_insert_with(|| {
                    let group = RibbonGroup::new("File").large("file.new").small("app.exit");
                    let tab = RibbonTab::new("home", "Home").group(group);
                    cx.new(|cx| Ribbon::new(window, cx).quick_access(&quick).tab(tab))
                })
                .clone();
            tabs.into_any_element()
        });
        let items = if ribbon {
            vec![toolbar, tabs]
        } else {
            vec![toolbar]
        };
        let (mut window, underlay) = host::open(cx, items);
        window.draw();
        let quick = slot.borrow().clone().expect("built by the first frame");
        (window, underlay, quick, seen)
    }

    /// Unknown ids are skipped; a button takes its own clicks, as does the
    /// customise button, and bare bar goes to the window; folded, the buttons
    /// are in the menu.
    #[gpui_kit::test]
    fn the_bar_draws_known_commands_and_occludes_its_buttons(cx: &mut TestAppContext) {
        let (mut window, underlay, ..) = bar(cx, false, false);
        let id = |command| QuickAccess::button_id(command);
        assert!(window.find(By::id(id("file.save"))).is_some());
        assert!(window.find(By::id(id("edit.redo"))).is_some());
        assert!(
            window.find(By::id(id("nope"))).is_none(),
            "unknown ids are skipped"
        );
        for target in ["quick-access-file.save", QuickAccess::MENU_ID] {
            assert_eq!(
                host::leaks(&mut window, &underlay, target),
                [0, 1],
                "{target}"
            );
            window.press("escape");
        }
        let (mut folded, ..) = bar(cx, true, false);
        assert!(folded.find(By::id(id("file.save"))).is_none(), "folded");
        assert!(folded.find(By::id(QuickAccess::MENU_ID)).is_some());
    }

    /// The customise menu lists every registered command with an icon, then Reset.
    #[gpui_kit::test]
    fn the_customise_menu_lists_the_registry(cx: &mut TestAppContext) {
        let (mut window, _, quick, _) = bar(cx, false, false);
        let rows = window.update(|window, cx| QuickAccess::customise(&quick, window, cx).rows());
        let labels: Vec<_> = rows.iter().map(|(label, _)| label.to_string()).collect();
        let mut expected: Vec<_> = host::COMMANDS
            .iter()
            .map(|(_, label, _)| label.to_string())
            .collect();
        expected.push(Text::ResetQuickAccess.get().to_string());
        assert_eq!(labels, expected);
    }

    /// A right-click on a button removes or moves it; Delete and Alt+arrows
    /// do the same from the keyboard.
    #[gpui_kit::test]
    fn a_button_moves_and_goes_by_menu_and_key(cx: &mut TestAppContext) {
        let (mut window, _, quick, seen) = bar(cx, false, false);
        let ids = |window: &mut crate::testing::TestWindow<host::Bar>| {
            window.update(|_, cx| names(quick.read(cx).ids()))
        };
        window.right_click(By::id(QuickAccess::button_id("file.save")));
        window.press("down down enter");
        let moved = ["nope", "edit.redo", "file.save"];
        let back = ["nope", "file.save", "edit.redo"];
        assert_eq!(ids(&mut window), moved, "menu: move right");
        window.click(By::id(QuickAccess::button_id("file.save")));
        window.press("alt-left");
        assert_eq!(ids(&mut window), back, "alt-left");
        window.press("alt-right");
        assert_eq!(ids(&mut window), moved, "alt-right");
        window.press("delete");
        assert_eq!(ids(&mut window), ["nope", "edit.redo"], "delete");
        assert_eq!(seen.borrow().len(), 4);
    }

    /// The ribbon's context menu adds a command and then offers to remove it.
    #[gpui_kit::test]
    fn the_ribbon_adds_to_quick_access(cx: &mut TestAppContext) {
        let (mut window, _, quick, seen) = bar(cx, false, true);
        for (action, listed) in [("add", true), ("remove", false)] {
            window.right_click(By::id("ribbon-0-0-file.new"));
            window.press("down enter");
            window.settle();
            let found = window.update(|_, cx| quick.read(cx).contains("file.new"));
            assert_eq!(found, listed, "{action}");
        }
        assert_eq!(seen.borrow().len(), 2);
    }
}
