//! A classic ribbon: tabs of labelled groups of command buttons, read from the
//! command registry so checks and enabled states match every other opener.
//! Tabs are Kit's unstyled tabs; buttons are [`CommandButton`]s.
use super::command_button::{After, ButtonSize, CommandButton};
use super::commands::{DismissChrome, ToggleRibbon, on_window_action};
use super::display::key_label;
use super::menu::{Build, Menu, MenuButton, context_menu, dropdown, dropdown_at};
use super::text::{self, TextExt};
use crate::IconButton;
use crate::QuickAccess;
use crate::commands::CommandState;
use crate::icons::{Glyph, icon};
use crate::motion;
use crate::strings::Text;
use crate::swatch::{Paint, Swatch};
use crate::theme::{self, palette};
use crate::title_bar::{Place, TipMap, badge, tip_for, tip_room};
use gpui_kit::base::TestSupportExt;
use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::base::{Tab as BaseTab, Tabs as BaseTabs};
use gpui_kit::component::IconNamed;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnchoredPositionMode, AnimationExt, AnyElement, AnyView, App, AppContext, AvailableSpace,
    ClickEvent, Context, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, ParentElement, Pixels, Point, Render, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Subscription, WeakEntity, Window,
    anchored, canvas, deferred, div, point, px, size,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

/// Small items stack this many to a column.
const STACK: usize = 3;
const TABS: &str = "GraphiteRibbonTabs";

/// The height of a stack of small items.
fn body() -> f32 {
    let m = theme::metrics();
    m.control_sm * STACK as f32 + m.s2 * (STACK - 1) as f32
}

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", SelectLeft, Some(TABS)),
        KeyBinding::new("right", SelectRight, Some(TABS)),
    ]);
}

type Element = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Visible = Rc<dyn Fn(&Window, &App) -> bool>;
type ContentKey = Rc<dyn Fn(&Window, &App) -> u64>;
type Face = Rc<dyn Fn(&App) -> Swatch>;
type TabGlyph = Rc<dyn Fn(&App) -> Option<Glyph>>;
type Tint = Rc<dyn Fn(&App) -> bool>;

#[derive(Clone)]
enum Item {
    Large(SharedString, Option<Build>),
    Small(SharedString),
    Check(SharedString),
    SmallMenu(SharedString, Build),
    Split(SharedString, Build, Option<Face>),
    LargeSplit(SharedString, Build),
    Icons(Vec<SharedString>),
    Control(Element),
    Rows(Vec<Vec<Item>>),
}

impl Item {
    /// Large buttons and stacks of rows take a column of their own; the rest,
    /// and large buttons drawn as icons, stack three to a column.
    fn own_column(&self, compact: bool) -> bool {
        matches!(self, Item::Rows(..))
            || (!compact && matches!(self, Item::Large(..) | Item::LargeSplit(..)))
    }

    /// Whether `command` is this item's, or one of its rows'.
    fn mentions(&self, command: &SharedString) -> bool {
        match self {
            Item::Icons(commands) => commands.contains(command),
            Item::Rows(rows) => rows.iter().flatten().any(|item| item.mentions(command)),
            item => item.command() == Some(command),
        }
    }

    /// The first command, whose glyph a collapsed group shows by default.
    fn command(&self) -> Option<&SharedString> {
        match self {
            Item::Large(command, _)
            | Item::Small(command)
            | Item::Check(command)
            | Item::SmallMenu(command, _)
            | Item::Split(command, ..)
            | Item::LargeSplit(command, _) => Some(command),
            Item::Icons(commands) => commands.first(),
            Item::Rows(rows) => rows.iter().flatten().find_map(Item::command),
            Item::Control(_) => None,
        }
    }
}

/// How far a group has stepped down to fit the ribbon's width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Full,
    /// Every button an icon, stacked three high.
    Icons,
    /// One button that opens the whole group.
    Dropdown,
}

const STAGES: [Stage; 3] = [Stage::Full, Stage::Icons, Stage::Dropdown];

/// The small items a group, or a row of a group, takes.
macro_rules! small_items {
    () => {
        /// An icon and label; small items stack three high. A command with a
        /// checked state shows as a toggle.
        pub fn small(mut self, command: impl Into<SharedString>) -> Self {
            self.items.push(Item::Small(command.into()));
            self
        }
        /// A small button that opens a menu instead of running its command.
        pub fn small_menu(
            mut self,
            command: impl Into<SharedString>,
            build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
        ) -> Self {
            self.items
                .push(Item::SmallMenu(command.into(), Rc::new(build)));
            self
        }
        /// A small button that runs its command, joined to a chevron that
        /// opens the alternatives. The halves are separate tab stops.
        pub fn small_split(
            mut self,
            command: impl Into<SharedString>,
            build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
        ) -> Self {
            self.items
                .push(Item::Split(command.into(), Rc::new(build), None));
            self
        }
        /// A small split button with a bar of `swatch` under its icon: the
        /// last colour chosen, which one press applies again. The swatch is read
        /// each time the tab is built.
        pub fn split_swatch(
            mut self,
            command: impl Into<SharedString>,
            swatch: impl Fn(&App) -> Swatch + 'static,
            build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
        ) -> Self {
            let face: Face = Rc::new(swatch);
            self.items
                .push(Item::Split(command.into(), Rc::new(build), Some(face)));
            self
        }
        /// A row of icon-only toggles or actions in one small slot.
        pub fn icons<S: Into<SharedString>>(
            mut self,
            commands: impl IntoIterator<Item = S>,
        ) -> Self {
            let ids = commands.into_iter().map(Into::into);
            self.items.push(Item::Icons(ids.collect()));
            self
        }
        /// A small control, such as a `select` or `checkbox`, built each render.
        pub fn control(
            mut self,
            build: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
        ) -> Self {
            self.items.push(Item::Control(Rc::new(build)));
            self
        }
    };
}

/// Commands under a label, with an optional dialog launcher in the corner.
#[derive(Clone)]
pub struct RibbonGroup {
    label: SharedString,
    launcher: Option<Run>,
    visible: Option<Visible>,
    content: Option<ContentKey>,
    collapse_order: Option<u8>,
    collapsed_icon: Option<SharedString>,
    items: Vec<Item>,
}

impl RibbonGroup {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            launcher: None,
            visible: None,
            content: None,
            collapse_order: None,
            collapsed_icon: None,
            items: Vec::new(),
        }
    }
    /// When the ribbon is too narrow, groups step down in rising `order`: all
    /// to icons first, then one by one to a dropdown. Groups sharing an order
    /// step together; a group without one never collapses.
    pub fn collapse_order(mut self, order: u8) -> Self {
        self.collapse_order = Some(order);
        self
    }
    /// The glyph of the group's dropdown once collapsed; by default its first
    /// command's.
    pub fn collapsed_icon(mut self, glyph: impl IconNamed) -> Self {
        self.collapsed_icon = Some(glyph.path());
        self
    }
    /// The corner button that opens the group's full dialog.
    pub fn launcher(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.launcher = Some(Rc::new(f));
        self
    }
    /// Shows the group only while `f` holds, read each time the tab is built.
    pub fn visible_when(mut self, f: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        self.visible = Some(Rc::new(f));
        self
    }
    /// What the group draws, versioned; a change re-measures it, as no label captures a control group's width.
    pub fn content_key(mut self, f: impl Fn(&Window, &App) -> u64 + 'static) -> Self {
        self.content = Some(Rc::new(f));
        self
    }
    /// A large icon over the label, for the group's main command.
    pub fn large(mut self, command: impl Into<SharedString>) -> Self {
        self.items.push(Item::Large(command.into(), None));
        self
    }
    /// A large button that opens a menu instead of running its command.
    pub fn large_menu(
        mut self,
        command: impl Into<SharedString>,
        build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        let build: Build = Rc::new(build);
        self.items.push(Item::Large(command.into(), Some(build)));
        self
    }
    /// A large button that runs its command, with a menu arrow under it that
    /// opens the alternatives; the halves are separate tab stops. A group that
    /// steps down to icons shows it as [`small_split`](Self::small_split).
    pub fn large_split(
        mut self,
        command: impl Into<SharedString>,
        build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.items
            .push(Item::LargeSplit(command.into(), Rc::new(build)));
        self
    }
    /// Rows of small items side by side, in a column of their own, as Office's
    /// Font group stacks a combo, toggles and split buttons.
    pub fn rows(mut self, build: impl FnOnce(RibbonRows) -> RibbonRows) -> Self {
        let RibbonRows(rows) = build(RibbonRows(Vec::new()));
        self.items.push(Item::Rows(rows));
        self
    }
    small_items!();
}

/// The rows of one [`RibbonGroup::rows`] column.
pub struct RibbonRows(Vec<Vec<Item>>);

impl RibbonRows {
    pub fn row(mut self, build: impl FnOnce(RibbonRow) -> RibbonRow) -> Self {
        self.0.push(build(RibbonRow { items: Vec::new() }).items);
        self
    }
}

/// Small items laid left to right in one row of [`RibbonRows`].
pub struct RibbonRow {
    items: Vec<Item>,
}

impl RibbonRow {
    small_items!();
    /// A small item with a tick slot for its command's checked state, so
    /// every row's label lines up.
    pub fn check(mut self, command: impl Into<SharedString>) -> Self {
        self.items.push(Item::Check(command.into()));
        self
    }
}

/// One tab of groups. A contextual tab is hidden until the application shows
/// it with [`Ribbon::show_contextual`], and tinted unless [`RibbonTab::tinted`]
/// says otherwise.
#[derive(Clone)]
pub struct RibbonTab {
    id: SharedString,
    label: SharedString,
    contextual: bool,
    glyph: Option<TabGlyph>,
    tinted: Option<Tint>,
    key_tip: Option<SharedString>,
    groups: Vec<RibbonGroup>,
}

impl RibbonTab {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            contextual: false,
            glyph: None,
            tinted: None,
            key_tip: None,
            groups: Vec::new(),
        }
    }
    pub fn contextual(mut self) -> Self {
        self.contextual = true;
        self
    }
    /// A glyph before the label, read each time the tab is drawn; a change
    /// cross-fades.
    pub fn glyph(mut self, f: impl Fn(&App) -> Option<Glyph> + 'static) -> Self {
        self.glyph = Some(Rc::new(f));
        self
    }
    /// Whether a contextual tab is tinted `selected`, read each time it is
    /// drawn; a change cross-fades. Without it a contextual tab is always tinted.
    pub fn tinted(mut self, f: impl Fn(&App) -> bool + 'static) -> Self {
        self.tinted = Some(Rc::new(f));
        self
    }
    /// The letter that picks the tab once key tips show; see [`Ribbon::key_tips`].
    pub fn key_tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.key_tip = Some(tip.into());
        self
    }
    pub fn group(mut self, group: RibbonGroup) -> Self {
        self.groups.push(group);
        self
    }
}

/// Whether showing a contextual tab brings it to the front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// The tab appears beside the others; the tab on show stays.
    Keep,
    Select,
}

/// A press on a tab, seen before the click that ends it.
struct Press {
    tab: SharedString,
    was_open: bool,
    at: Point<Pixels>,
}

/// Tabs over the groups of the chosen one. Ctrl+F1 (with a
/// [`command_scope`](crate::command_scope) at the window root), a double-click
/// on a tab or the trailing chevron collapses it to the tab row; a tab clicked
/// while collapsed shows its groups over the page until a click outside them,
/// a command or Escape.
///
/// Each group is drawn again only when what its buttons show changes: a
/// label, glyph, shortcut, enabled or checked state, or swatch. A group with a
/// control is drawn every time. Embed the ribbon as a plain child: a cached
/// view drawn again draws every view inside it again.
pub struct Ribbon {
    tabs: Vec<RibbonTab>,
    pinned: Option<RibbonGroup>,
    active: SharedString,
    before_contextual: Option<SharedString>,
    collapsed: bool,
    peeking: bool,
    /// Counts peeks, so each one plays its entrance.
    peek_count: usize,
    peek_shown: bool,
    shown: Vec<SharedString>,
    /// What a screen reader is told of the contextual tab shown last.
    announced: Option<SharedString>,
    tabs_focus: FocusHandle,
    /// The tabs are drawn elsewhere, by [`Ribbon::tab_strip`].
    tabs_elsewhere: bool,
    pressed: Option<Press>,
    quick: Option<Entity<QuickAccess>>,
    /// The tab of the last click, so a double-click across two tabs is two clicks.
    last_click: Option<SharedString>,
    body: Entity<RibbonBody>,
    slot: Slot,
    trailing: Entity<Trailing>,
    /// The key tips on show: of the tabs, of the chosen tab's commands, and of
    /// the menu arrows of its split buttons.
    pub(crate) tips: (TipMap, TipMap, TipMap),
    /// The split button whose menu a key tip has just asked to open.
    menu_request: Option<SharedString>,
    _keys: [Subscription; 2],
}

type Slot = Rc<RefCell<Option<Element>>>;

/// What the body adds to its buttons: the quick-access offer and key tips.
#[derive(Clone, Default)]
struct Extras {
    quick: Option<Entity<QuickAccess>>,
    tips: TipMap,
    arrows: TipMap,
    /// The split button to open as it draws.
    open: Option<SharedString>,
}

/// The element at the right of the tab row, a view of its own so that it
/// repaints without the body.
struct Trailing {
    slot: Slot,
}

impl Render for Trailing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        counts::bump(counts::Part::Trailing);
        let build = self.slot.borrow().clone();
        div()
            .flex_none()
            .children(build.map(|build| build(window, cx)))
    }
}

/// The groups of the tab on show, a view of its own so that the ribbon can
/// keep it across renders.
struct RibbonBody {
    ribbon: WeakEntity<Ribbon>,
    fit: Rc<RefCell<Fit>>,
    /// A view for each group drawn, by its index in the tab.
    groups: Vec<GroupSlot>,
    /// Notifying the ribbon builds the body again.
    _follow: Subscription,
}

/// One group as a view of its own, drawn again only when what it shows
/// changes; a group with a control is drawn every time.
struct GroupView {
    ribbon: WeakEntity<Ribbon>,
    index: usize,
    group: RibbonGroup,
    stage: Stage,
    extras: Extras,
    /// Its width when last laid out, which a cached draw is given.
    width: Rc<Cell<f32>>,
}

impl Render for GroupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        counts::bump(counts::Part::Group);
        let width = self.width.clone();
        let group = render_group(
            self.index,
            &self.group,
            self.stage,
            &self.ribbon,
            &self.extras,
            window,
            cx,
        );
        div().relative().flex_none().h_full().child(group).child(
            canvas(
                move |bounds, _, _| width.set(f32::from(bounds.size.width)),
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
    }
}

struct GroupSlot {
    index: usize,
    /// What it was last drawn with; `None` draws it again.
    key: Option<GroupKey>,
    view: Entity<GroupView>,
}

/// A button as a group draws it.
#[derive(Clone, PartialEq)]
struct ButtonFace {
    label: SharedString,
    glyph: Option<SharedString>,
    shortcut: Option<SharedString>,
    state: Option<CommandState>,
    swatch: Option<(SharedString, Paint)>,
}

/// Everything a group's drawing depends on.
#[derive(Clone, PartialEq)]
struct GroupKey {
    tab: SharedString,
    stage: Stage,
    faces: Vec<ButtonFace>,
    tips: (TipMap, TipMap),
    open: bool,
    quick: bool,
    theme: (theme::Palette, theme::Metrics, theme::Typography),
}

#[derive(Default)]
struct Faces {
    buttons: Vec<ButtonFace>,
    /// The group has a control too, which only drawing can read.
    control: bool,
}

/// The faces of a group's buttons, in order.
fn faces(group: &RibbonGroup, window: &Window, cx: &App) -> Faces {
    fn walk(items: &[Item], out: &mut Faces, window: &Window, cx: &App) {
        let face = |id: &SharedString, swatch: Option<&Face>| {
            let command = crate::Commands::get(id, window, cx);
            ButtonFace {
                label: command
                    .as_ref()
                    .map_or_else(|| id.clone(), |c| c.label().clone()),
                glyph: command.as_ref().and_then(|c| c.glyph()),
                shortcut: (command.as_ref())
                    .and_then(|c| c.shortcut_keys())
                    .map(|k| SharedString::from(k.to_string())),
                state: command.and(crate::Commands::state(id, None, window, cx)),
                swatch: swatch.map(|f| {
                    let swatch = f(cx);
                    (swatch.label(), swatch.paint())
                }),
            }
        };
        for item in items {
            match item {
                Item::Large(id, _)
                | Item::Small(id)
                | Item::Check(id)
                | Item::SmallMenu(id, _)
                | Item::LargeSplit(id, _) => out.buttons.push(face(id, None)),
                Item::Split(id, _, swatch) => out.buttons.push(face(id, swatch.as_ref())),
                Item::Icons(ids) => out.buttons.extend(ids.iter().map(|id| face(id, None))),
                Item::Rows(rows) => rows.iter().for_each(|row| walk(row, out, window, cx)),
                Item::Control(_) => out.control = true,
            }
        }
    }
    let mut out = Faces::default();
    walk(&group.items, &mut out, window, cx);
    out
}

/// What the widths of a tab's groups were measured for.
#[derive(Clone, PartialEq)]
struct FitKey {
    look: FitLook,
    /// The groups on show.
    groups: Vec<FitGroup>,
}

/// What every group's width depends on.
#[derive(Clone, PartialEq)]
struct FitLook {
    tab: SharedString,
    metrics: theme::Metrics,
    typography: theme::Typography,
    components: theme::ComponentTokens<f32>,
    /// The interface and mono fonts in force; `typography` only lists the
    /// preferred ones.
    families: [SharedString; 2],
    /// Layout rounds to whole device pixels.
    scale: f32,
}

/// What one group's width depends on.
#[derive(Clone, PartialEq)]
struct FitGroup {
    index: usize,
    /// The labels it shows, so that a longer label measures again.
    labels: Vec<SharedString>,
    /// Its content key, so a control group that draws wider measures again.
    content: Option<u64>,
    /// It has a control and no content key: nothing says when its width changes.
    unkeyed: bool,
}

/// How the groups of the tab on show step down to the body's width. A group is
/// measured when it first shows and when what its width depends on changes; a
/// change of the body's width only walks the levels.
struct Fit {
    key: Option<FitKey>,
    /// Each group's width at each [`Stage`].
    widths: Vec<[f32; 3]>,
    /// Each group's place among the distinct collapse orders.
    ranks: Vec<Option<usize>>,
    /// How many distinct collapse orders there are.
    steps: usize,
    /// Padding and dividers.
    fixed: f32,
    /// How much wider than a level needs the body must be to step back up.
    slack: f32,
    /// The body's width when last drawn; unknown before the first draw.
    width: f32,
    /// Steps taken: up to `steps` to icons, then as many again to dropdowns.
    level: usize,
}

impl Default for Fit {
    fn default() -> Self {
        Self {
            key: None,
            widths: Vec::new(),
            ranks: Vec::new(),
            steps: 0,
            fixed: 0.,
            slack: 0.,
            width: f32::INFINITY,
            level: 0,
        }
    }
}

impl Fit {
    fn new(widths: Vec<[f32; 3]>, orders: &[Option<u8>], fixed: f32, slack: f32) -> Self {
        let mut distinct: Vec<u8> = orders.iter().flatten().copied().collect();
        distinct.sort_unstable();
        distinct.dedup();
        let ranks = orders
            .iter()
            .map(|order| order.and_then(|order| distinct.binary_search(&order).ok()))
            .collect();
        Self {
            widths,
            ranks,
            steps: distinct.len(),
            fixed,
            slack,
            ..Self::default()
        }
    }

    /// The widths `group` was last measured at, if they still hold.
    fn known(&self, look: &FitLook, group: &FitGroup) -> Option<[f32; 3]> {
        let old = self.key.as_ref().filter(|old| old.look == *look)?;
        let at = old.groups.iter().position(|was| was == group)?;
        (!group.unkeyed).then(|| self.widths[at])
    }

    /// A dropdown no narrower than the group's icons would save nothing, so
    /// such a group stays as icons.
    fn stage(&self, group: usize, level: usize) -> Stage {
        let saves = self.widths.get(group).is_none_or(|w| w[2] < w[1]);
        match self.ranks.get(group).copied().flatten() {
            Some(rank) if level > self.steps + rank && saves => Stage::Dropdown,
            Some(rank) if level > rank => Stage::Icons,
            _ => Stage::Full,
        }
    }

    fn need(&self, level: usize) -> f32 {
        let groups = self.widths.iter().enumerate();
        self.fixed
            + groups
                .map(|(group, widths)| widths[self.stage(group, level) as usize])
                .sum::<f32>()
    }

    /// The level for `width`, starting from `from`: down only as far as
    /// needed, back up only with `slack` to spare, so that a width near a
    /// boundary does not flicker.
    fn settle(&self, width: f32, from: usize) -> usize {
        let last = 2 * self.steps;
        let mut level = from.min(last);
        while level < last && self.need(level) > width {
            level += 1;
        }
        while level > 0 && self.need(level - 1) + self.slack <= width {
            level -= 1;
        }
        level
    }
}

#[cfg(test)]
mod counts {
    use std::cell::Cell;

    #[derive(Clone, Copy)]
    pub enum Part {
        Body,
        Trailing,
        Group,
        Measure,
    }

    thread_local!(static BUILDS: Cell<[usize; 4]> = const { Cell::new([0; 4]) });

    pub fn bump(part: Part) {
        BUILDS.with(|builds| {
            let mut now = builds.get();
            now[part as usize] += 1;
            builds.set(now);
        });
    }

    /// How often the body, the trailing element and any group have been built,
    /// and any group measured.
    pub fn builds() -> [usize; 4] {
        BUILDS.with(Cell::get)
    }
}

impl Ribbon {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (toggle, dismiss) = (cx.weak_entity(), cx.weak_entity());
        let keys = [
            on_window_action::<ToggleRibbon>(window, cx, move |_, cx| {
                toggle
                    .update(cx, |ribbon, cx| ribbon.set_collapsed(!ribbon.collapsed, cx))
                    .is_ok()
            }),
            on_window_action::<DismissChrome>(window, cx, move |_, cx| {
                dismiss
                    .update(cx, |ribbon, cx| ribbon.close_peek(cx))
                    .unwrap_or(false)
            }),
        ];
        let slot = Slot::default();
        let (ribbon, me) = (cx.weak_entity(), cx.entity());
        let body = cx.new(|cx| RibbonBody {
            ribbon,
            fit: Rc::default(),
            groups: Vec::new(),
            _follow: cx.observe(&me, |_, _, cx| cx.notify()),
        });
        let trailing = cx.new(|_| Trailing { slot: slot.clone() });
        Self {
            tabs: Vec::new(),
            pinned: None,
            active: SharedString::default(),
            before_contextual: None,
            collapsed: false,
            peeking: false,
            peek_count: 0,
            peek_shown: false,
            shown: Vec::new(),
            announced: None,
            tabs_focus: cx.focus_handle(),
            tabs_elsewhere: false,
            pressed: None,
            quick: None,
            last_click: None,
            body,
            slot,
            trailing,
            tips: Default::default(),
            menu_request: None,
            _keys: keys,
        }
    }
    /// An element at the right end of the tab row, built by `f` and kept when
    /// the ribbon is collapsed. [`Ribbon::repaint_trailing`] draws it again.
    pub fn trailing(self, f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        *self.slot.borrow_mut() = Some(Rc::new(f));
        self
    }
    /// Builds the trailing element again without building the tab on show.
    pub fn repaint_trailing(&mut self, cx: &mut Context<Self>) {
        self.trailing.update(cx, |_, cx| cx.notify());
    }
    /// Draws no tab row of its own: show [`Ribbon::tab_strip`] elsewhere, such
    /// as in a [`TitleBar`](crate::TitleBar). The trailing element and the
    /// collapse chevron move to the end of the body.
    pub fn without_tab_row(mut self) -> Self {
        self.tabs_elsewhere = true;
        self
    }
    /// The ribbon's tabs as an element of their own, for a title bar. They
    /// fold into one dropdown when the window is narrow. A cached view that
    /// holds them must observe the ribbon, or a tab picked shows late.
    pub fn tab_strip(ribbon: &Entity<Ribbon>) -> RibbonTabStrip {
        RibbonTabStrip {
            ribbon: ribbon.clone(),
            folded: None,
            inactive: None,
        }
    }
    /// Adds "Add to quick access" (or "Remove from quick access") to the
    /// right-click menu of every command button.
    pub fn quick_access(mut self, quick: &Entity<QuickAccess>) -> Self {
        self.quick = Some(quick.clone());
        self
    }
    /// A group shown left of every tab's groups, contextual tabs included,
    /// at full size at every width: it never collapses.
    pub fn pinned_group(mut self, group: RibbonGroup) -> Self {
        self.pinned = Some(group);
        self
    }
    pub fn tab(mut self, tab: RibbonTab) -> Self {
        if self.tabs.is_empty() {
            self.active = tab.id.clone();
        }
        self.tabs.push(tab);
        self
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }
    /// The tab whose groups show.
    pub fn active(&self) -> &SharedString {
        &self.active
    }
    pub fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.collapsed = collapsed;
        self.peeking = false;
        cx.notify();
    }
    /// Shows or hides contextual tab `id`, telling a screen reader when it
    /// appears. Showing with [`Focus::Select`] brings it to the front; hiding
    /// it while in front goes back to the tab chosen before it.
    pub fn show_contextual(&mut self, id: &str, shown: bool, focus: Focus, cx: &mut Context<Self>) {
        let was = self.shown.iter().any(|known| known == id);
        if shown && !was {
            let Some(tab) = self.tabs.iter().find(|tab| tab.contextual && tab.id == id) else {
                return;
            };
            let (id, label) = (tab.id.clone(), tab.label.clone());
            self.announced = Some(Text::TabShown.fill(&[("label", &label)]));
            self.shown.push(id.clone());
            if focus == Focus::Select {
                self.bring(id);
            }
        } else if !shown && was {
            self.shown.retain(|known| known != id);
            self.announced = None;
            if self.active == id {
                let before = self.before_contextual.take();
                let back = before.filter(|tab| self.visible().any(|t| &t.id == tab));
                let first = self.visible().next().map(|tab| tab.id.clone());
                self.active = back.or(first).unwrap_or_default();
            }
        }
        cx.notify();
    }
    /// Selects tab `id`; while collapsed, shows its groups over the page.
    /// An id that is not a shown tab is ignored.
    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.visible().find(|tab| tab.id == id) else {
            return;
        };
        self.bring(tab.id.clone());
        self.peeking = self.collapsed;
        cx.notify();
    }
    /// Leaves no tab active, as while a backstage page covers the ribbon.
    pub fn clear_active(&mut self, cx: &mut Context<Self>) {
        self.active = SharedString::default();
        self.peeking = false;
        cx.notify();
    }
    /// The key tip of each tab on show, in order, for a key-tip layer.
    pub fn key_tips(&self) -> Vec<(SharedString, SharedString)> {
        self.visible()
            .filter_map(|tab| Some((tab.id.clone(), tab.key_tip.clone()?)))
            .collect()
    }

    /// Each tab on show for key tips: id, label and the key it was given.
    pub(crate) fn tip_tabs(&self) -> Vec<(SharedString, SharedString, Option<SharedString>)> {
        let tabs = self.visible();
        tabs.map(|tab| (tab.id.clone(), tab.label.clone(), tab.key_tip.clone()))
            .collect()
    }

    /// Tab `id`'s groups with the pinned group first, for key tips.
    fn groups_of(&self, id: &str) -> Vec<&RibbonGroup> {
        let Some(tab) = self.visible().find(|tab| tab.id == id) else {
            return Vec::new();
        };
        self.pinned.iter().chain(&tab.groups).collect()
    }

    /// Asks the split button of `command` to open its menu as it next draws.
    pub(crate) fn open_menu(&mut self, command: SharedString, cx: &mut Context<Self>) {
        self.menu_request = Some(command);
        cx.notify();
    }

    /// The commands of tab `id` whose split buttons have a menu arrow.
    pub(crate) fn tip_arrows(&self, id: &str, window: &Window, cx: &App) -> Vec<SharedString> {
        fn walk(items: &[Item], out: &mut Vec<SharedString>) {
            for item in items {
                match item {
                    Item::Split(command, ..) | Item::LargeSplit(command, _) => {
                        out.push(command.clone())
                    }
                    Item::Rows(rows) => rows.iter().for_each(|row| walk(row, out)),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for group in self
            .groups_of(id)
            .into_iter()
            .filter(|g| g.visible.as_ref().is_none_or(|f| f(window, cx)))
        {
            walk(&group.items, &mut out);
        }
        out
    }

    /// The commands of tab `id` that a key runs, each once: buttons that run
    /// their command, not menus or controls.
    pub(crate) fn tip_commands(&self, id: &str, window: &Window, cx: &App) -> Vec<SharedString> {
        fn walk(items: &[Item], out: &mut Vec<SharedString>) {
            for item in items {
                match item {
                    Item::Large(command, None)
                    | Item::Small(command)
                    | Item::Check(command)
                    | Item::Split(command, ..)
                    | Item::LargeSplit(command, _) => out.push(command.clone()),
                    Item::Icons(commands) => out.extend(commands.iter().cloned()),
                    Item::Rows(rows) => rows.iter().for_each(|row| walk(row, out)),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for group in self
            .groups_of(id)
            .into_iter()
            .filter(|g| g.visible.as_ref().is_none_or(|f| f(window, cx)))
        {
            walk(&group.items, &mut out);
        }
        out.into_iter().fold(Vec::new(), |mut all, id| {
            if !all.contains(&id) {
                all.push(id);
            }
            all
        })
    }

    /// Makes `id` the tab on show, remembering the plain tab a contextual one
    /// replaces.
    fn bring(&mut self, id: SharedString) {
        let contextual = |id: &SharedString| self.tabs.iter().any(|t| t.contextual && &t.id == id);
        if contextual(&id) && !contextual(&self.active) {
            self.before_contextual = Some(self.active.clone());
        }
        self.active = id;
    }

    pub(crate) fn close_peek(&mut self, cx: &mut Context<Self>) -> bool {
        let was = std::mem::take(&mut self.peeking);
        if was {
            cx.notify();
        }
        was
    }

    fn visible(&self) -> impl Iterator<Item = &RibbonTab> {
        self.tabs
            .iter()
            .filter(|tab| !tab.contextual || self.shown.contains(&tab.id))
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let ids: Vec<SharedString> = self.visible().map(|tab| tab.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let Some(at) = ids.iter().position(|id| *id == self.active) else {
            let next = if forward { 0 } else { ids.len() - 1 };
            self.select(&ids[next].clone(), cx);
            return;
        };
        let next = if forward { at + 1 } else { at + ids.len() - 1 } % ids.len();
        self.select(&ids[next].clone(), cx);
    }

    fn clicked(&mut self, id: &SharedString, count: usize, cx: &mut Context<Self>) {
        let was_open = self
            .pressed
            .take()
            .is_some_and(|press| press.tab == *id && press.was_open);
        let again = self.last_click.replace(id.clone()).as_ref() == Some(id);
        if count >= 2 && again {
            self.active = id.clone();
            self.set_collapsed(!self.collapsed, cx);
        } else if self.collapsed && was_open {
            self.close_peek(cx);
        } else {
            self.select(id, cx);
        }
    }

    /// What the tabs show now, read before they are drawn.
    fn strip(&self, cx: &App) -> Strip {
        let faces = self
            .visible()
            .map(|tab| TabFace {
                id: tab.id.clone(),
                label: tab.label.clone(),
                look: Look {
                    glyph: tab.glyph.as_ref().and_then(|f| f(cx)),
                    tinted: tab.contextual && tab.tinted.as_ref().is_none_or(|f| f(cx)),
                },
            })
            .collect();
        Strip {
            faces,
            active: self.active.clone(),
            showing: !self.collapsed || self.peeking,
            focus: self.tabs_focus.clone(),
            tips: self.tips.0.clone(),
        }
    }
    fn collapse_button(&self, cx: &mut Context<Self>) -> IconButton {
        let (glyph, label) = if self.collapsed {
            (Glyph::ChevronDown, Text::PinRibbon.get())
        } else {
            (Glyph::ChevronUp, Text::CollapseRibbon.get())
        };
        IconButton::new(
            "ribbon-collapse",
            glyph,
            format!("{label} ({})", key_label("ctrl-f1")),
        )
        .small()
        .on_click(cx.listener(|ribbon, _, _, cx| ribbon.set_collapsed(!ribbon.collapsed, cx)))
    }

    /// The tab on show and its groups, the pinned group first.
    fn active_groups(&self) -> (SharedString, Vec<RibbonGroup>) {
        self.visible()
            .find(|tab| tab.id == self.active)
            .or_else(|| self.visible().next())
            .map(|tab| {
                let mut groups = Vec::with_capacity(tab.groups.len() + 1);
                if let Some(pinned) = &self.pinned {
                    // No collapse order: the fit counts its full width and
                    // never steps it down.
                    let mut pinned = pinned.clone();
                    pinned.collapse_order = None;
                    groups.push(pinned);
                }
                groups.extend(tab.groups.iter().cloned());
                (tab.id.clone(), groups)
            })
            .unwrap_or_default()
    }
}

/// A tab as it is drawn.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    glyph: Option<Glyph>,
    tinted: bool,
}

struct TabFace {
    id: SharedString,
    label: SharedString,
    look: Look,
}

/// The tabs on show and the state they draw, for the tab row and a title bar.
struct Strip {
    faces: Vec<TabFace>,
    active: SharedString,
    /// The groups of the active tab show, docked or peeking.
    showing: bool,
    focus: FocusHandle,
    tips: TipMap,
}

impl Strip {
    fn active(&self) -> Option<&TabFace> {
        self.faces.iter().find(|face| face.id == self.active)
    }
}

/// The look a tab had before its last change, and when it changed.
struct Fade {
    now: Look,
    before: Look,
    at: Option<Instant>,
    count: usize,
}

/// `layer` fading in, out or held, by whether it shows `before` and `now`.
fn fade_layer<E: Styled + IntoElement + 'static>(
    layer: E,
    (before, now): (bool, bool),
    id: (SharedString, usize),
    step: Option<motion::Step>,
) -> Option<AnyElement> {
    match (step, before, now) {
        (_, false, false) => None,
        (Some(step), true, false) | (Some(step), false, true) => Some(
            layer
                .with_animation(
                    ElementId::NamedInteger(id.0, id.1 as u64),
                    motion::animation(step),
                    move |this, t| this.opacity(if now { t } else { 1. - t }),
                )
                .into_any_element(),
        ),
        (_, _, true) => Some(layer.into_any_element()),
        (None, true, false) => None,
    }
}

fn tab_button(
    face: &TabFace,
    position: (usize, usize),
    strip: &Strip,
    ribbon: &Entity<Ribbon>,
    dim: bool,
    window: &mut Window,
    cx: &mut App,
) -> BaseTab {
    let (p, m) = (palette(), theme::metrics());
    let focused = strip.focus.is_focused(window);
    let active = face.id == strip.active;
    let showing = active && strip.showing;
    let look = face.look;
    let key = ElementId::Name(format!("ribbon-tab-look-{}", face.id).into());
    let fade = window.use_keyed_state(key, cx, |_, _| Fade {
        now: look,
        before: look,
        at: None,
        count: 0,
    });
    let step = motion::cross_fade(cx);
    let (before, count, fading) = fade.update(cx, |fade, _| {
        if fade.now != look {
            fade.before = fade.now;
            fade.now = look;
            fade.at = Some(Instant::now());
            fade.count += 1;
        }
        let fading = fade.at.is_some_and(|at| at.elapsed() < step.duration);
        (fade.before, fade.count, fading)
    });
    let step = fading.then_some(step);
    let before = if step.is_some() { before } else { look };
    let fade_id = |part: &str| {
        (
            SharedString::from(format!("ribbon-tab-{part}-{}", face.id)),
            count,
        )
    };
    let tint = fade_layer(
        div()
            .absolute()
            .inset_0()
            .rounded_t(px(m.radius))
            .bg(p.selected),
        (before.tinted, look.tinted),
        fade_id("tint"),
        step,
    );
    let changed = before.glyph != look.glyph;
    let layer = |glyph: Glyph| div().absolute().inset_0().child(icon(glyph, m.icon_sm));
    let old = before
        .glyph
        .filter(|_| changed)
        .and_then(|glyph| fade_layer(layer(glyph), (true, false), fade_id("out"), step));
    let new = look
        .glyph
        .and_then(|glyph| fade_layer(layer(glyph), (!changed, true), fade_id("in"), step));
    let glyph = (old.is_some() || new.is_some()).then(|| {
        div()
            .relative()
            .flex_none()
            .size(px(m.icon_sm))
            .children(old)
            .children(new)
    });
    let (pressed, clicked) = (face.id.clone(), face.id.clone());
    BaseTab::new(ElementId::Name(format!("ribbon-tab-{}", face.id).into()))
        .selected(active)
        .accessibility_label(face.label.clone())
        .set_position(position.0 + 1, position.1)
        .relative()
        .h_full()
        .flex()
        .items_center()
        .gap(px(m.s4))
        .px(px(m.s8))
        .rounded_t(px(m.radius))
        .text_color(match (dim, look.tinted) {
            (true, _) => p.faint,
            (_, true) => p.accent,
            _ => p.muted,
        })
        .children(tint)
        .children(tip_for(&strip.tips, &face.id).map(|tip| badge(tip, Place::Below, cx)))
        .when(focused && active, |this| this.bg(p.hover))
        .hover(|style| style.bg(p.hover).text_color(p.text))
        .children(glyph)
        .child(
            text::body(face.label.clone())
                .relative()
                .when(showing, |this| {
                    this.font_weight(text::MEDIUM)
                        .text_color(if dim { p.faint } else { p.text })
                }),
        )
        .when(showing, |this| {
            this.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(m.s8))
                    .right(px(m.s8))
                    .h(px(m.s2))
                    .bg(if dim { p.border_strong } else { p.accent }),
            )
        })
        // Seen in the capture phase, before the overlay's backdrop closes
        // it, so the click can tell a second press on the open tab.
        .capture_any_mouse_down(window.listener_for(
            ribbon,
            move |ribbon, event: &gpui_kit::MouseDownEvent, _, _| {
                ribbon.pressed = Some(Press {
                    was_open: ribbon.peeking && ribbon.active == pressed,
                    tab: pressed.clone(),
                    at: event.position,
                });
            },
        ))
        .on_click(
            window.listener_for(ribbon, move |ribbon, event: &ClickEvent, _, cx| {
                ribbon.clicked(&clicked, event.click_count(), cx)
            }),
        )
}

/// The tabs in a row, as the tab row and a title bar draw them.
fn tab_list(
    strip: &Strip,
    ribbon: &Entity<Ribbon>,
    dim: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let count = strip.faces.len();
    let tabs: Vec<BaseTab> = strip
        .faces
        .iter()
        .enumerate()
        .map(|(at, face)| tab_button(face, (at, count), strip, ribbon, dim, window, cx))
        .collect();
    BaseTabs::new("ribbon-tabs")
        .key_context(TABS)
        .track_focus(&strip.focus.clone().tab_stop(true))
        .flex()
        .items_center()
        .h_full()
        .gap(px(theme::metrics().s2))
        .on_action(
            window.listener_for(ribbon, |ribbon, _: &SelectLeft, _, cx| {
                ribbon.step(false, cx)
            }),
        )
        .on_action(
            window.listener_for(ribbon, |ribbon, _: &SelectRight, _, cx| {
                ribbon.step(true, cx)
            }),
        )
        .children(tabs)
}

impl Render for RibbonBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        counts::bump(counts::Part::Body);
        let p = palette();
        let ribbon = self.ribbon.upgrade();
        let extras = ribbon
            .as_ref()
            .map(|ribbon| {
                let open = ribbon.update(cx, |ribbon, _| ribbon.menu_request.take());
                let ribbon = ribbon.read(cx);
                Extras {
                    quick: ribbon.quick.clone(),
                    tips: ribbon.tips.1.clone(),
                    arrows: ribbon.tips.2.clone(),
                    open,
                }
            })
            .unwrap_or_default();
        let (tab, groups) = ribbon
            .map(|ribbon| ribbon.read(cx).active_groups())
            .unwrap_or_default();
        let groups: Vec<_> = groups
            .into_iter()
            .enumerate()
            .filter(|(_, group)| group.visible.as_ref().is_none_or(|f| f(window, cx)))
            .collect();
        let count = groups.len();
        let ribbon = self.ribbon.clone();
        let shown_faces: Vec<_> = (groups.iter())
            .map(|(_, group)| faces(group, window, cx))
            .collect();
        let collapses = groups.iter().any(|(_, g)| g.collapse_order.is_some());
        if collapses {
            let key = FitKey {
                look: FitLook {
                    tab: tab.clone(),
                    metrics: theme::metrics(),
                    typography: theme::typography(),
                    components: theme::components(),
                    families: [theme::ui_family(), theme::mono_family()],
                    scale: window.scale_factor(),
                },
                groups: (groups.iter().zip(&shown_faces))
                    .map(|((index, group), faces)| FitGroup {
                        index: *index,
                        labels: faces.buttons.iter().map(|f| f.label.clone()).collect(),
                        content: group.content.as_ref().map(|f| f(window, cx)),
                        unkeyed: faces.control && group.content.is_none(),
                    })
                    .collect(),
            };
            let mut fit = self.fit.borrow_mut();
            if fit.key.as_ref() != Some(&key) {
                let m = theme::metrics();
                let widths = (groups.iter().zip(&key.groups))
                    .map(|((index, group), now)| {
                        fit.known(&key.look, now)
                            .unwrap_or_else(|| measure(*index, group, &ribbon, window, cx))
                    })
                    .collect();
                let orders: Vec<_> = groups.iter().map(|(_, g)| g.collapse_order).collect();
                let fixed = 2. * m.s4 + count.saturating_sub(1) as f32;
                let width = fit.width;
                *fit = Fit::new(widths, &orders, fixed, m.s16);
                fit.width = width;
                fit.level = fit.settle(width, 0);
                fit.key = Some(key);
            }
        }
        let fit = self.fit.clone();
        let level = collapses.then(|| fit.borrow().level);
        // The body's width is known only once laid out: a change that needs
        // another level builds the body again, once.
        let watch = collapses.then(|| {
            let (fit, me) = (self.fit.clone(), cx.entity_id());
            canvas(
                move |bounds, _, cx| {
                    let mut fit = fit.borrow_mut();
                    let width = f32::from(bounds.size.width);
                    if width != fit.width {
                        fit.width = width;
                        let level = fit.settle(width, fit.level);
                        if level != fit.level {
                            fit.level = level;
                            cx.notify(me);
                        }
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        });
        let theme = (palette(), theme::metrics(), theme::typography());
        let mut slots = std::mem::take(&mut self.groups);
        let mut children = Vec::with_capacity(2 * count);
        for (shown, ((index, group), faces)) in groups.into_iter().zip(shown_faces).enumerate() {
            let stage = level.map_or(Stage::Full, |level| fit.borrow().stage(shown, level));
            let key = (!faces.control).then(|| GroupKey {
                tab: tab.clone(),
                stage,
                open: (extras.open.as_ref())
                    .is_some_and(|open| group.items.iter().any(|item| item.mentions(open))),
                faces: faces.buttons,
                tips: (extras.tips.clone(), extras.arrows.clone()),
                quick: extras.quick.is_some(),
                theme,
            });
            let at = slots.iter().position(|slot| slot.index == index);
            let mut slot = match at {
                Some(at) => slots.swap_remove(at),
                None => GroupSlot {
                    index,
                    key: None,
                    view: cx.new(|_| GroupView {
                        ribbon: ribbon.clone(),
                        index,
                        group: group.clone(),
                        stage,
                        extras: Extras::default(),
                        width: Rc::new(Cell::new(f32::NAN)),
                    }),
                },
            };
            let width = slot.view.read(cx).width.get();
            let view = AnyView::from(slot.view.clone());
            let element = if key.is_some() && slot.key == key && width.is_finite() {
                view.cached(StyleRefinement::default().w(px(width)).h_full().flex_none())
                    .into_any_element()
            } else {
                slot.view.update(cx, |view, _| {
                    (view.group, view.stage) = (group, stage);
                    view.extras = extras.clone();
                });
                slot.key = key;
                view.into_any_element()
            };
            children.push(element);
            // Full height between groups, not the icon-high default.
            if shown + 1 < count {
                children.push(
                    text::v_divider()
                        .h_auto()
                        .mx_0()
                        .my(px(theme::metrics().s2))
                        .into_any_element(),
                );
            }
            self.groups.push(slot);
        }
        text::row()
            .relative()
            .size_full()
            .overflow_hidden()
            .items_stretch()
            .gap_0()
            .px(px(theme::metrics().s4))
            .py(px(theme::metrics().s4))
            .bg(p.surface)
            .children(watch)
            .children(children)
    }
}

/// A group's width at each stage, laid out apart from the frame.
fn measure(
    index: usize,
    group: &RibbonGroup,
    ribbon: &WeakEntity<Ribbon>,
    window: &mut Window,
    cx: &mut App,
) -> [f32; 3] {
    #[cfg(test)]
    counts::bump(counts::Part::Measure);
    let space = size(AvailableSpace::MinContent, AvailableSpace::MinContent);
    window.with_id("ribbon-measure", |window| {
        STAGES.map(|stage| {
            let extras = Extras::default();
            let mut element = render_group(index, group, stage, ribbon, &extras, window, cx);
            f32::from(element.layout_as_root(space, window, cx).width)
        })
    })
}

/// The height of the body: padding, a stack of small items and a group label.
fn body_height() -> f32 {
    let m = theme::metrics();
    2. * m.s4 + body() + m.s2 + theme::typography().label_line
}

/// The tab strip takes focus, so a focus region (F6) can reach the ribbon.
impl gpui_kit::Focusable for Ribbon {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.tabs_focus.clone()
    }
}

impl Render for Ribbon {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        let tab_row = (!self.tabs_elsewhere).then(|| {
            let (ribbon, strip) = (cx.entity(), self.strip(cx));
            let dim = !window.is_window_active();
            text::row()
                .h(px(theme::metrics().control))
                .px(px(theme::metrics().s4))
                .child(tab_list(&strip, &ribbon, dim, window, cx))
                .child(text::spacer())
                .children(self.slot.borrow().is_some().then(|| self.trailing.clone()))
                .child(self.collapse_button(cx))
        });
        let showing = !self.collapsed || self.peeking;
        // Not cached itself: a cached view drawn again draws everything in it
        // again, and the groups inside are the cached views.
        let view = AnyView::from(self.body.clone()).into_any_element();
        // Beside the body, not in it, so repainting the trailing element
        // leaves the cached body alone.
        let body = showing.then(|| {
            if !self.tabs_elsewhere {
                return view;
            }
            text::row()
                .size_full()
                .items_start()
                .child(div().flex_1().min_w_0().h_full().child(view))
                .child(
                    text::row()
                        .flex_none()
                        .pr(px(theme::metrics().s4))
                        .py(px(theme::metrics().s4))
                        .children(self.slot.borrow().is_some().then(|| self.trailing.clone()))
                        .child(self.collapse_button(cx)),
                )
                .into_any_element()
        });
        let peeking = self.collapsed && self.peeking;
        if peeking && !self.peek_shown {
            self.peek_count += 1;
        }
        self.peek_shown = peeking;
        let peek_count = self.peek_count;
        let viewport = window.viewport_size();
        // Under the overlay and over everything else, without occluding: a
        // press anywhere but the overlay or a menu it opened closes it, and
        // still reaches what is under it.
        let backdrop = anchored()
            .position_mode(AnchoredPositionMode::Window)
            .position(point(px(0.), px(0.)))
            .child(
                div()
                    .id("ribbon-backdrop")
                    .w(viewport.width)
                    .h(viewport.height)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|ribbon, event: &gpui_kit::MouseDownEvent, _, cx| {
                            let on_tab = ribbon
                                .pressed
                                .as_ref()
                                .is_some_and(|press| press.at == event.position);
                            if !on_tab {
                                ribbon.close_peek(cx);
                            }
                        }),
                    ),
            );
        let announce = self.announced.clone().map(|said| {
            div()
                .id("ribbon-announce")
                .test_support()
                .role(Role::Status)
                .aria_label(said)
                .absolute()
                .size(px(1.))
        });
        text::column()
            .id("ribbon")
            .relative()
            .flex_none()
            .bg(p.surface)
            .children(announce)
            // Collapsed under a title bar, the ribbon takes no height at all.
            .when(!(self.tabs_elsewhere && self.collapsed), |this| {
                this.border_b_1().border_color(p.border)
            })
            .children(tab_row)
            .when_some(body, |this, body| {
                if !peeking {
                    return this
                        .when(!self.tabs_elsewhere, |this| this.child(text::divider()))
                        .child(div().w_full().h(px(body_height())).flex_none().child(body));
                }
                let peek = div()
                    .id("ribbon-peek")
                    .h(px(body_height() + 2.))
                    .bg(p.surface)
                    .child(body)
                    .absolute()
                    .top(px(if self.tabs_elsewhere {
                        0.
                    } else {
                        theme::metrics().control
                    }))
                    .left_0()
                    .right_0()
                    .occlude()
                    .border_1()
                    .border_color(p.border_strong)
                    .rounded_b(px(theme::metrics().panel_radius))
                    .shadow_md();
                this.child(deferred(backdrop))
                    .child(deferred(motion::present(
                        peek,
                        ("ribbon-peek-in", peek_count),
                        -theme::metrics().s4,
                        cx,
                    )))
            })
    }
}

/// The tabs of a [`Ribbon`], drawn where the application puts them; see
/// [`Ribbon::tab_strip`].
#[derive(IntoElement)]
pub struct RibbonTabStrip {
    ribbon: Entity<Ribbon>,
    folded: Option<bool>,
    inactive: Option<bool>,
}

impl RibbonTabStrip {
    /// Forces the inactive look (tabs `faint`); by default the window decides.
    pub fn inactive(mut self, inactive: bool) -> Self {
        self.inactive = Some(inactive);
        self
    }
    /// Forces the dropdown (true) or the row of tabs (false); by default the
    /// window's width decides, see [`Fold`](crate::Fold).
    pub fn folded(mut self, folded: bool) -> Self {
        self.folded = Some(folded);
        self
    }
}

impl RenderOnce for RibbonTabStrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let folded = self.folded.unwrap_or_else(|| crate::Fold::of(window).tabs);
        let ribbon = self.ribbon.clone();
        let state = self.ribbon.read(cx).strip(cx);
        let host = div().occlude().h_full().flex_none();
        if !folded {
            let dim = self.inactive.unwrap_or(!window.is_window_active());
            return host.child(tab_list(&state, &ribbon, dim, window, cx));
        }
        let (label, look) = state
            .active()
            .or_else(|| state.faces.first())
            .map(|face| (face.label.clone(), face.look))
            .unwrap_or((
                SharedString::default(),
                Look {
                    glyph: None,
                    tinted: false,
                },
            ));
        let p = palette();
        host.flex().items_center().child(
            div()
                .rounded(px(theme::metrics().radius))
                .when(look.tinted, |this| this.bg(p.selected))
                .child(
                    MenuButton::new("ribbon-tabs-menu", label)
                        .ghost()
                        .small()
                        .when_some(look.glyph, MenuButton::icon)
                        .menu(move |_, cx| {
                            let state = ribbon.read(cx);
                            let ids: Vec<SharedString> =
                                state.visible().map(|tab| tab.id.clone()).collect();
                            let labels = state.visible().map(|tab| tab.label.clone());
                            let at = ids.iter().position(|id| *id == state.active);
                            let ribbon = ribbon.clone();
                            Menu::new().choice(labels, at, move |index, _, cx| {
                                ribbon.update(cx, |ribbon, cx| ribbon.select(&ids[*index], cx))
                            })
                        }),
                ),
        )
    }
}

fn render_group(
    index: usize,
    group: &RibbonGroup,
    stage: Stage,
    ribbon: &WeakEntity<Ribbon>,
    extras: &Extras,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let weak = ribbon.clone();
    let after: After = Rc::new(move |cx| {
        weak.update(cx, |ribbon, cx| ribbon.close_peek(cx)).ok();
    });
    if stage == Stage::Dropdown {
        return collapsed_group(index, group, after, extras, window, cx);
    }
    group_columns(
        index,
        group,
        stage == Stage::Icons,
        after,
        extras,
        window,
        cx,
    )
}

/// The group's items in columns over its label; `compact` draws every button
/// as an icon.
fn group_columns(
    index: usize,
    group: &RibbonGroup,
    compact: bool,
    after: After,
    extras: &Extras,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let mut columns: Vec<AnyElement> = Vec::new();
    let mut stack: Vec<AnyElement> = Vec::new();
    let flush = |stack: &mut Vec<AnyElement>, columns: &mut Vec<AnyElement>| {
        if !stack.is_empty() {
            columns.push(
                text::column()
                    .items_start()
                    .gap(px(theme::metrics().s2))
                    .children(std::mem::take(stack))
                    .into_any_element(),
            );
        }
    };
    for (at, item) in group.items.iter().enumerate() {
        let id = |part: &str| ElementId::Name(format!("ribbon-{index}-{at}-{part}").into());
        let element = render_item(item, &id, &after, compact, extras, window, cx);
        if item.own_column(compact) {
            flush(&mut stack, &mut columns);
            columns.push(element);
        } else {
            stack.push(element);
            if stack.len() == STACK {
                flush(&mut stack, &mut columns);
            }
        }
    }
    flush(&mut stack, &mut columns);
    let launcher = group.launcher.clone().map(|run| {
        IconButton::new(
            ElementId::Name(format!("ribbon-{index}-launcher").into()),
            Glyph::External,
            format!("{} options", group.label),
        )
        .small()
        .on_click(move |_, window, cx| run(window, cx))
    });
    text::column()
        .flex_none()
        .px(px(theme::metrics().s4))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(tip_room()))
                .h(px(body()))
                .children(columns),
        )
        .child(
            text::row()
                .justify_center()
                .h(px(theme::typography().label_line))
                .mt(px(theme::metrics().s2))
                .child(text::small(group.label.clone()).faint())
                .children(launcher.map(|launcher| {
                    div()
                        .size(px(theme::typography().label_line))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(launcher)
                })),
        )
        .into_any_element()
}

/// One button that opens the whole group under it, named for the group.
fn collapsed_group(
    index: usize,
    group: &RibbonGroup,
    after: After,
    extras: &Extras,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let m = theme::metrics();
    let glyph = group
        .collapsed_icon
        .clone()
        .or_else(|| {
            let command = group.items.iter().find_map(Item::command)?;
            crate::Commands::get(command, window, cx)?.glyph()
        })
        .unwrap_or_else(|| Glyph::More.path());
    let face = CommandButton::new(
        ElementId::Name(format!("ribbon-{index}-collapsed").into()),
        ButtonSize::Large,
        glyph,
        group.label.clone(),
    )
    .menu();
    let (group, extras) = (group.clone(), extras.clone());
    let popover = crate::overlay::popover(
        ElementId::Name(format!("ribbon-{index}-dropdown").into()),
        face,
    )
    .content(move |_, window, cx| {
        let (popover, handle) = (cx.weak_entity(), window.window_handle());
        let after = after.clone();
        // A command run from the dropdown closes it, as from a menu.
        let close: After = Rc::new(move |cx| {
            after(cx);
            let popover = popover.clone();
            cx.defer(move |cx| {
                handle
                    .update(cx, |_, window, cx| {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx))
                    })
                    .ok();
            });
        });
        div()
            .id("ribbon-dropdown-group")
            .role(Role::Group)
            .aria_label(group.label.clone())
            .child(group_columns(
                index, &group, false, close, &extras, window, cx,
            ))
    });
    text::column()
        .flex_none()
        .px(px(m.s4))
        .h(px(body() + m.s2 + theme::typography().label_line))
        .child(popover)
        .into_any_element()
}

fn render_item(
    item: &Item,
    id: &dyn Fn(&str) -> ElementId,
    after: &After,
    compact: bool,
    extras: &Extras,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let button = |command: &SharedString, size, window: &mut Window, cx: &mut App| {
        let size = if compact { ButtonSize::Icon } else { size };
        CommandButton::command(id(command), command, size, Some(after.clone()), window, cx)
    };
    let offer_at = |element: AnyElement,
                    key: ElementId,
                    command: &SharedString,
                    large: bool,
                    place: Place,
                    cx: &App| {
        let tip = tip_for(&extras.tips, command).map(|tip| badge(tip, place, cx));
        let Some(quick) = extras.quick.clone() else {
            return match tip {
                Some(tip) => div()
                    .relative()
                    .when(large, Styled::h_full)
                    .child(element)
                    .child(tip)
                    .into_any_element(),
                None => element,
            };
        };
        let command = command.clone();
        let slot = div()
            .id(key)
            .relative()
            .when(large, Styled::h_full)
            .child(element)
            .children(tip);
        context_menu(slot, move |_, cx| QuickAccess::offer(&quick, &command, cx)).into_any_element()
    };
    let offer =
        |element: AnyElement, key: ElementId, command: &SharedString, large: bool, cx: &App| {
            let place = if large && !compact {
                Place::Bottom
            } else {
                Place::Start
            };
            offer_at(element, key, command, large, place, cx)
        };
    // A menu arrow with its own key tip and, for a key tip, its menu opened as it draws.
    let arrow_with = |command: &SharedString,
                      key: ElementId,
                      arrow: CommandButton,
                      place: Place,
                      build: &Build,
                      cx: &App| {
        let open = extras.open.as_ref() == Some(command);
        let tip = tip_for(&extras.arrows, command).map(|tip| badge(tip, place, cx));
        div()
            .relative()
            .flex()
            .child(dropdown_at(key, arrow, false, Some(build.clone()), open))
            .children(tip)
            .into_any_element()
    };
    match item {
        Item::Large(command, None) => {
            let face = button(command, ButtonSize::Large, window, cx).into_any_element();
            offer(face, id("quick"), command, true, cx)
        }
        Item::Large(command, Some(build)) => {
            let face = button(command, ButtonSize::Large, window, cx).menu();
            let face = dropdown(id("menu"), face, false, Some(build.clone())).into_any_element();
            offer(face, id("quick"), command, true, cx)
        }
        Item::Small(command) => {
            let face = button(command, ButtonSize::Small, window, cx).into_any_element();
            offer(face, id("quick"), command, false, cx)
        }
        Item::Check(command) => {
            let face = button(command, ButtonSize::Small, window, cx)
                .check()
                .into_any_element();
            offer(face, id("quick"), command, false, cx)
        }
        Item::SmallMenu(command, build) => {
            let face = button(command, ButtonSize::Small, window, cx).menu();
            let face = dropdown(id("menu"), face, false, Some(build.clone())).into_any_element();
            offer(face, id("quick"), command, false, cx)
        }
        Item::LargeSplit(command, build) if !compact => {
            let m = theme::metrics();
            let action = button(command, ButtonSize::Large, window, cx);
            let label = Text::MoreOptions.fill(&[("label", &action.label)]);
            let arrow = CommandButton::new(
                id("more"),
                ButtonSize::LargeChevron,
                Glyph::ChevronDown.path(),
                label,
            )
            .disabled(action.disabled);
            let face = text::column()
                .items_stretch()
                .gap_0()
                .h_full()
                .child(div().h(px(body() - m.s16)).child(action))
                .child(arrow_with(
                    command,
                    id("more"),
                    arrow,
                    Place::Bottom,
                    build,
                    cx,
                ))
                .into_any_element();
            offer_at(face, id("quick"), command, true, Place::Start, cx)
        }
        Item::LargeSplit(command, build) => {
            let small = Item::Split(command.clone(), build.clone(), None);
            render_item(&small, id, after, compact, extras, window, cx)
        }
        Item::Split(command, build, swatch) => {
            let action = button(command, ButtonSize::Small, window, cx);
            let action = match swatch {
                Some(swatch) => action.bar(&swatch(cx)),
                None => action,
            };
            let label = Text::MoreOptions.fill(&[("label", &action.label)]);
            let chevron = CommandButton::new(
                id("more"),
                ButtonSize::Chevron,
                Glyph::ChevronDown.path(),
                label,
            )
            .disabled(action.disabled);
            let face = text::row()
                .gap_0()
                .child(action)
                .child(arrow_with(
                    command,
                    id("more"),
                    chevron,
                    Place::Fit,
                    build,
                    cx,
                ))
                .into_any_element();
            offer(face, id("quick"), command, false, cx)
        }
        Item::Icons(commands) => text::row()
            .gap(px(tip_room()))
            .children(commands.iter().map(|command| {
                let face = button(command, ButtonSize::Icon, window, cx).into_any_element();
                offer(face, id(&format!("quick-{command}")), command, false, cx)
            }))
            .into_any_element(),
        Item::Rows(rows) => text::column()
            .items_start()
            .gap(px(theme::metrics().s2))
            .children(rows.iter().enumerate().map(|(row, items)| {
                text::row()
                    .gap(px(tip_room()))
                    .children(items.iter().enumerate().map(|(at, item)| {
                        let id = |part: &str| id(&format!("r{row}-{at}-{part}"));
                        render_item(item, &id, after, compact, extras, window, cx)
                    }))
            }))
            .into_any_element(),
        Item::Control(build) => div()
            .flex()
            .items_center()
            .min_h(px(theme::metrics().control_sm))
            .child(build(window, cx))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, By};
    use gpui_kit::{AppContext, TestAppContext};

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Show(bool, Focus),
        Select(&'static str),
        Collapse(bool),
        Click(&'static str, usize),
        Clear,
    }

    #[gpui_kit::test]
    fn contextual_tabs_and_collapse_keep_a_sensible_tab(cx: &mut TestAppContext) {
        let tabs = |window: &mut Window, cx: &mut Context<Ribbon>| {
            Ribbon::new(window, cx)
                .tab(RibbonTab::new("home", "Home"))
                .tab(RibbonTab::new("view", "View"))
                .tab(RibbonTab::new("table", "Table").contextual())
        };
        use Focus::{Keep, Select as Front};
        use Step::*;
        for (steps, active, collapsed, peeking) in [
            (&[Show(true, Front)][..], "table", false, false),
            (&[Show(true, Keep)][..], "home", false, false),
            (
                &[Show(true, Keep), Select("table"), Show(false, Keep)][..],
                "home",
                false,
                false,
            ),
            (
                &[
                    Select("view"),
                    Show(true, Keep),
                    Select("table"),
                    Show(false, Keep),
                ][..],
                "view",
                false,
                false,
            ),
            (
                &[Select("view"), Show(true, Front), Show(false, Keep)][..],
                "view",
                false,
                false,
            ),
            (
                &[Show(true, Front), Select("home"), Show(true, Front)][..],
                "home",
                false,
                false,
            ),
            (
                &[Show(true, Front), Select("home"), Show(false, Keep)][..],
                "home",
                false,
                false,
            ),
            (&[Select("table")][..], "home", false, false),
            (&[Select("missing")][..], "home", false, false),
            (&[Collapse(true), Click("view", 1)][..], "view", true, true),
            (
                &[Collapse(true), Click("view", 1), Click("view", 1)][..],
                "view",
                true,
                false,
            ),
            (
                &[Click("home", 1), Click("view", 2)][..],
                "view",
                false,
                false,
            ),
            (
                &[Click("view", 1), Click("view", 2)][..],
                "view",
                true,
                false,
            ),
            (
                &[Collapse(true), Click("home", 1), Click("home", 2)][..],
                "home",
                false,
                false,
            ),
            (&[Clear][..], "", false, false),
            (&[Clear, Click("home", 1)][..], "home", false, false),
        ] {
            let (ribbon, window) = cx.add_window_view(tabs);
            window.update(|_, cx| {
                ribbon.update(cx, |ribbon, cx| {
                    for step in steps {
                        match *step {
                            Show(shown, focus) => ribbon.show_contextual("table", shown, focus, cx),
                            Select(id) => ribbon.select(id, cx),
                            Collapse(collapsed) => ribbon.set_collapsed(collapsed, cx),
                            Clear => ribbon.clear_active(cx),
                            Click(id, count) => {
                                let id = SharedString::from(id);
                                ribbon.pressed = Some(Press {
                                    was_open: ribbon.peeking && ribbon.active == id,
                                    tab: id.clone(),
                                    at: point(px(0.), px(0.)),
                                });
                                ribbon.clicked(&id, count, cx);
                            }
                        }
                    }
                    let got = (ribbon.active.as_ref(), ribbon.collapsed, ribbon.peeking);
                    assert_eq!(got, (active, collapsed, peeking), "{steps:?}");
                });
            });
            let _ = cx.new(|_| ());
        }
    }

    #[gpui_kit::test]
    fn stepping_with_no_visible_tab_stays_inactive(cx: &mut TestAppContext) {
        let (ribbon, window) = cx.add_window_view(|window, cx| {
            Ribbon::new(window, cx).tab(RibbonTab::new("table", "Table").contextual())
        });
        window.update(|_, cx| {
            ribbon.update(cx, |ribbon, cx| {
                ribbon.clear_active(cx);
                ribbon.step(true, cx);
                ribbon.step(false, cx);
                assert_eq!(ribbon.active.as_ref(), "");
            });
        });
    }

    /// What each step builds again, beside a group that collapses: how many
    /// groups, and whether the trailing element.
    #[gpui_kit::test]
    fn groups_and_the_trailing_element_build_only_when_they_change(cx: &mut TestAppContext) {
        testing::init(cx);
        let enabled = Rc::new(Cell::new(true));
        let read = enabled.clone();
        cx.update(|cx| {
            let one = crate::Command::new("one", "One").enabled_when(move |_, _| read.get());
            crate::Commands::register([one], cx).detach();
        });
        #[derive(Clone, Copy)]
        enum Act {
            Draw,
            Repaint,
            Notify,
            Collapse,
            Disable,
        }
        use Act::*;
        // (name, trailing element, tabs in a title bar, act, groups built, trailing built)
        for (name, trailing, elsewhere, act, groups, repainted) in [
            ("a draw keeps the groups", true, false, Draw, 0, true),
            ("a repaint keeps the groups", true, false, Repaint, 0, true),
            ("a draw, tabs elsewhere", true, true, Draw, 0, true),
            ("a repaint, tabs elsewhere", true, true, Repaint, 0, true),
            (
                "a notify keeps unchanged groups",
                true,
                false,
                Notify,
                0,
                true,
            ),
            (
                "collapsing builds only the trailing element",
                true,
                false,
                Collapse,
                0,
                true,
            ),
            (
                "no trailing element: a draw keeps the groups",
                false,
                false,
                Draw,
                0,
                false,
            ),
            // Once as it changes, uncached, and once more as it is cached again.
            (
                "a command's state builds its group",
                false,
                false,
                Disable,
                2,
                false,
            ),
        ] {
            enabled.set(true);
            let (ribbon, window) = cx.add_window_view(|window, cx| {
                let ribbon = Ribbon::new(window, cx).tab(
                    RibbonTab::new("home", "Home")
                        .group(RibbonGroup::new("One").large("one"))
                        .group(RibbonGroup::new("Two").collapse_order(1).large("two")),
                );
                let ribbon = if elsewhere {
                    ribbon.without_tab_row()
                } else {
                    ribbon
                };
                if trailing {
                    ribbon.trailing(|_, _| div().into_any_element())
                } else {
                    ribbon
                }
            });
            // A group is cached from its second draw.
            for _ in 0..2 {
                window.update(|window, cx| window.draw(cx).clear(cx));
            }
            let before = counts::builds();
            window.update(|_, cx| {
                ribbon.update(cx, |ribbon, cx| match act {
                    Draw => {}
                    Repaint => ribbon.repaint_trailing(cx),
                    Notify => cx.notify(),
                    Collapse => ribbon.set_collapsed(true, cx),
                    Disable => {
                        enabled.set(false);
                        cx.notify()
                    }
                })
            });
            window.update(|window, cx| window.draw(cx).clear(cx));
            let now = counts::builds();
            let seen = (now[2] - before[2], now[1] > before[1]);
            assert_eq!(seen, (groups, repainted), "{name}");
        }
    }

    /// After each change, the ribbon whose groups are cached shows what a
    /// ribbon built fresh with the same inputs shows.
    #[gpui_kit::test]
    fn cached_groups_show_what_a_fresh_ribbon_shows(cx: &mut TestAppContext) {
        use crate::title_bar::KeyTip;
        use gpui_kit::{VisualTestContext, size};
        testing::init(cx);
        // Key tips fade in; held still, a frame shows them at once.
        cx.update(|cx| cx.set_reduce_motion(true));
        #[derive(Clone, Copy, Debug)]
        enum Act {
            Disable,
            Check,
            Relabel,
            Recolour,
            Tips,
            Narrow,
            Dark,
        }
        #[derive(Clone)]
        struct Inputs {
            enabled: Rc<Cell<bool>>,
            checked: Rc<Cell<bool>>,
            label: Rc<Cell<&'static str>>,
            red: Rc<Cell<bool>>,
            tips: Rc<Cell<bool>>,
        }
        let inputs = Inputs {
            enabled: Rc::new(Cell::new(true)),
            checked: Rc::new(Cell::new(false)),
            label: Rc::new(Cell::new("One")),
            red: Rc::new(Cell::new(false)),
            tips: Rc::new(Cell::new(false)),
        };
        cx.update(|cx| {
            let (enabled, checked, label) = (
                inputs.enabled.clone(),
                inputs.checked.clone(),
                inputs.label.clone(),
            );
            let commands = [
                crate::Command::new("one", "One")
                    .enabled_when(move |_, _| enabled.get())
                    .label_when(move |_, _| label.get().into()),
                crate::Command::new("two", "Two").checked_when(move |_, _| checked.get()),
                crate::Command::new("paint", "Paint"),
            ];
            crate::Commands::register(commands, cx).detach();
        });
        fn tips(ribbon: &mut Ribbon) {
            let tip = |keys: &str| KeyTip {
                keys: SharedString::from(keys.to_string()),
                generation: 1,
            };
            ribbon.tips.1 = vec![("one".into(), tip("O")), ("paint".into(), tip("P"))];
            ribbon.tips.2 = vec![("paint".into(), tip("A"))];
        }
        fn build(inputs: &Inputs, window: &mut Window, cx: &mut Context<Ribbon>) -> Ribbon {
            let red = inputs.red.clone();
            let mut ribbon = Ribbon::new(window, cx).tab(
                RibbonTab::new("home", "Home")
                    .group(RibbonGroup::new("One").large("one").small("two"))
                    .group(
                        RibbonGroup::new("Paint")
                            .collapse_order(1)
                            .split_swatch(
                                "paint",
                                move |_| {
                                    let hue = if red.get() { 0. } else { 0.6 };
                                    Swatch::new(gpui_kit::hsla(hue, 0.8, 0.5, 1.))
                                },
                                |_, _| Menu::new(),
                            )
                            .large("two"),
                    ),
            );
            if inputs.tips.get() {
                tips(&mut ribbon);
            }
            ribbon
        }
        fn open<'a>(
            inputs: &Inputs,
            width: gpui_kit::Pixels,
            cx: &'a mut TestAppContext,
        ) -> (Entity<Ribbon>, &'a mut VisualTestContext) {
            let inputs = inputs.clone();
            let (ribbon, window) = cx.add_window_view(move |window, cx| build(&inputs, window, cx));
            window.simulate_resize(size(width, px(300.)));
            (ribbon, window)
        }
        // Draws as the platform does, without the refresh that bypasses caches.
        let draw = |window: &mut VisualTestContext| {
            window.run_until_parked();
            window.update(|window, cx| window.draw(cx).clear(cx));
        };
        let shown = |window: &mut VisualTestContext| {
            window.update(|window, _| {
                // Entity ids differ between windows; the rest must match.
                let mut shown: Vec<_> = gpui_base::test_support::snapshots(window)
                    .iter()
                    .map(|s| {
                        let text = format!("{s:?}");
                        text.split("View(EntityId(")
                            .enumerate()
                            .map(|(i, part)| {
                                if i == 0 {
                                    part
                                } else {
                                    part.split_once(")), ").map_or(part, |p| p.1)
                                }
                            })
                            .collect::<String>()
                    })
                    .collect();
                // What a snapshot leaves out, such as a key tip or a colour.
                shown.extend(window.painted_quads().iter().map(|q| format!("{q:?}")));
                shown.sort();
                shown
            })
        };
        use Act::*;
        for act in [Disable, Check, Relabel, Recolour, Tips, Narrow, Dark] {
            inputs.enabled.set(true);
            inputs.checked.set(false);
            inputs.label.set("One");
            inputs.red.set(false);
            inputs.tips.set(false);
            cx.update(|cx| theme::set_appearance(theme::Appearance::Light, cx));
            let (ribbon, window) = open(&inputs, px(900.), cx);
            for _ in 0..3 {
                draw(window);
            }
            let mut width = px(900.);
            match act {
                Disable => inputs.enabled.set(false),
                Check => inputs.checked.set(true),
                Relabel => inputs.label.set("A much longer label"),
                Recolour => inputs.red.set(true),
                Tips => {
                    inputs.tips.set(true);
                    ribbon.update(window, |ribbon, _| tips(ribbon));
                }
                Narrow => {
                    width = px(160.);
                    window.simulate_resize(size(width, px(300.)));
                }
                Dark => window.update(|_, cx| theme::set_appearance(theme::Appearance::Dark, cx)),
            }
            ribbon.update(window, |_, cx| cx.notify());
            for _ in 0..3 {
                draw(window);
            }
            let cached = shown(window);
            let (_, fresh) = open(&inputs, width, cx);
            for _ in 0..3 {
                draw(fresh);
            }
            assert_eq!(cached, shown(fresh), "{act:?}");
        }
    }

    struct Host {
        ribbon: Entity<Ribbon>,
        folded: bool,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let strip = Ribbon::tab_strip(&self.ribbon).folded(self.folded);
            div()
                .child(div().h(px(32.)).child(strip))
                .child(self.ribbon.clone())
        }
    }

    /// With the tabs in a title bar: a tab, or the folded dropdown's entry,
    /// selects, and the chevron at the end of the body collapses.
    #[gpui_kit::test]
    fn the_tab_strip_selects_folds_and_leaves_the_body_without_a_tab_row(cx: &mut TestAppContext) {
        for folded in [false, true] {
            let mut window = testing::open_view(cx, move |window, cx| Host {
                ribbon: cx.new(|cx| {
                    Ribbon::new(window, cx)
                        .without_tab_row()
                        .tab(RibbonTab::new("home", "Home"))
                        .tab(RibbonTab::new("view", "View"))
                }),
                folded,
            });
            let ribbon = window.update_view(|host, _, _| host.ribbon.clone());
            let row = window.find(By::id("ribbon-tab-home")).is_some();
            assert_eq!(row, !folded, "tabs show as a row unless folded");
            if folded {
                window.click("ribbon-tabs-menu");
                window.press("down down");
                window.activate();
            } else {
                window.click("ribbon-tab-view");
            }
            window.update(|_, cx| assert_eq!(ribbon.read(cx).active(), "view", "{folded}"));
            window.click("ribbon-collapse");
            window.update(|_, cx| assert!(ribbon.read(cx).is_collapsed(), "{folded}"));
        }
    }

    /// UI-SH-211: groups step down in collapse order, all to icons, then one
    /// by one to dropdowns, and back up only with slack to spare.
    #[test]
    fn groups_collapse_in_order_with_hysteresis() {
        use Stage::{Dropdown as D, Full as F, Icons as I};
        // Widths at full, icons and dropdown: one group that never collapses
        // and three in orders 2, 3 and 1. Levels need 660, 590, 490, 400,
        // 390, 360 and 350.
        let fit = Fit::new(
            vec![
                [200.; 3],
                [180., 80., 50.],
                [150., 60., 50.],
                [120., 50., 40.],
            ],
            &[None, Some(2), Some(3), Some(1)],
            10.,
            16.,
        );
        let mut level = 0;
        for (width, stages) in [
            (700., [F, F, F, F]),
            (660., [F, F, F, F]),
            (659., [F, F, F, I]),
            (590., [F, F, F, I]),
            (500., [F, I, F, I]),
            (400., [F, I, I, I]),
            (395., [F, I, I, D]),
            (360., [F, D, I, D]),
            (300., [F, D, D, D]),
            (355., [F, D, D, D]),
            (376., [F, D, I, D]),
            (400., [F, D, I, D]),
            (416., [F, I, I, I]),
            (675., [F, F, F, I]),
            (676., [F, F, F, F]),
            (659., [F, F, F, I]),
            (660., [F, F, F, I]),
            (2000., [F, F, F, F]),
        ] {
            level = fit.settle(width, level);
            let got: Vec<Stage> = (0..4).map(|group| fit.stage(group, level)).collect();
            assert_eq!(got, stages, "at {width} px");
        }
        // Groups sharing an order step together.
        let pair = Fit::new(vec![[100., 50., 40.]; 2], &[Some(4), Some(4)], 0., 0.);
        assert_eq!(pair.settle(150., 0), 1);
        assert_eq!((pair.stage(0, 1), pair.stage(1, 1)), (I, I));
        let wide_dropdown = Fit::new(vec![[100., 50., 60.]], &[Some(1)], 0., 0.);
        assert_eq!(wide_dropdown.stage(0, 2), I, "a dropdown must save width");
    }

    struct Sized {
        ribbon: Entity<Ribbon>,
        width: f32,
    }

    impl Render for Sized {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(self.width)).child(self.ribbon.clone())
        }
    }

    /// The drawn ribbon at three widths and back: which groups are dropdowns,
    /// named for their group, and that a contextual tab is announced.
    #[gpui_kit::test]
    fn the_drawn_ribbon_collapses_to_named_dropdowns_and_announces(cx: &mut TestAppContext) {
        let mut window = testing::open_view(cx, |window, cx| Sized {
            ribbon: cx.new(|cx| {
                let group = |name: &str, order: u8| {
                    RibbonGroup::new(name.to_string())
                        .collapse_order(order)
                        .large("one")
                        .small("two")
                        .small("three")
                        .small("four")
                        .small("five")
                        .small("six")
                        .small("seven")
                };
                Ribbon::new(window, cx)
                    .tab(
                        RibbonTab::new("home", "Home")
                            .group(RibbonGroup::new("Fixed").large("zero"))
                            .group(group("Second", 2))
                            .group(group("First", 1)),
                    )
                    .tab(RibbonTab::new("table", "Table tools").contextual())
            }),
            width: 2000.,
        });
        let ribbon = window.update_view(|host, _, _| host.ribbon.clone());
        let said = |window: &mut testing::TestWindow<Sized>| {
            window
                .find(By::role(Role::Status, "Table tools tab shown"))
                .is_some()
        };
        assert!(!said(&mut window));
        window.update(|_, cx| {
            ribbon.update(cx, |ribbon, cx| {
                ribbon.show_contextual("table", true, Focus::Keep, cx)
            })
        });
        window.draw();
        assert!(said(&mut window), "the shown tab is announced");
        assert_eq!(
            window.update(|_, cx| ribbon.read(cx).active().clone()),
            "home"
        );
        // Just wide enough for every group that collapses as a dropdown.
        let narrow = window.update(|_, cx| {
            let fit = ribbon.read(cx).body.read(cx).fit.clone();
            let fit = fit.borrow();
            fit.need(2 * fit.steps).ceil()
        });
        for (width, dropdowns) in [
            (2000., [false, false]),
            (narrow, [true, true]),
            (2000., [false, false]),
        ] {
            window.update_view(|host, _, cx| {
                host.width = width;
                cx.notify();
            });
            window.draw();
            window.draw();
            for ((index, name), dropdown) in
                [(1, "Second"), (2, "First")].into_iter().zip(dropdowns)
            {
                let found = window.find(By::id(format!("ribbon-{index}-collapsed")));
                assert_eq!(found.is_some(), dropdown, "{name} at {width} px");
                if let Some(found) = found {
                    assert_eq!(found.label(), Some(name), "the dropdown is named");
                }
            }
        }
        window.update(|_, cx| {
            ribbon.update(cx, |ribbon, cx| {
                ribbon.show_contextual("table", false, Focus::Keep, cx)
            })
        });
        window.draw();
        assert!(!said(&mut window));
    }

    /// A control group that draws wider under a bumped content key measures
    /// again without a tab switch; without the bump its old width stands.
    #[gpui_kit::test]
    fn a_widened_control_group_remeasures_under_a_bumped_content_key(cx: &mut TestAppContext) {
        testing::init(cx);
        cx.update(|cx| {
            crate::Commands::register(
                [
                    crate::Command::new("one", "One"),
                    crate::Command::new("two", "Two"),
                    crate::Command::new("three", "Three"),
                ],
                cx,
            )
            .detach();
        });
        let wide = Rc::new(Cell::new(60.));
        let key = Rc::new(Cell::new(0u64));
        let sized = wide.clone();
        let version = key.clone();
        let mut window = testing::open_view(cx, move |window, cx| Sized {
            ribbon: cx.new(|cx| {
                let sized = sized.clone();
                let version = version.clone();
                Ribbon::new(window, cx).tab(
                    RibbonTab::new("home", "Home")
                        .group(
                            RibbonGroup::new("Gallery")
                                .collapse_order(2)
                                .content_key(move |_, _| version.get())
                                .control(move |_, _| {
                                    div().w(px(sized.get())).h(px(24.)).into_any_element()
                                }),
                        )
                        .group(
                            RibbonGroup::new("Find")
                                .collapse_order(1)
                                .large("one")
                                .small("two")
                                .small("three"),
                        ),
                )
            }),
            width: 2000.,
        });
        let ribbon = window.update_view(|host, _, _| host.ribbon.clone());
        window.draw();
        window.draw();
        let fit_width = window.update(|_, cx| {
            let fit = ribbon.read(cx).body.read(cx).fit.clone();
            let fit = fit.borrow();
            fit.need(0).ceil()
        });
        let dropdown = |window: &mut testing::TestWindow<Sized>| {
            window.find(By::id("ribbon-0-collapsed")).is_some()
        };
        window.update_view(|host, _, cx| {
            host.width = fit_width;
            cx.notify();
        });
        window.draw();
        window.draw();
        assert!(!dropdown(&mut window), "both groups fit at full");
        wide.set(4000.);
        window.update(|_, cx| ribbon.update(cx, |_, cx| cx.notify()));
        window.draw();
        window.draw();
        assert!(!dropdown(&mut window), "no bump, no re-measure");
        key.set(1);
        window.update(|_, cx| ribbon.update(cx, |_, cx| cx.notify()));
        window.draw();
        window.draw();
        window.draw();
        let stage = window.update(|_, cx| {
            let fit = ribbon.read(cx).body.read(cx).fit.clone();
            let fit = fit.borrow();
            (fit.stage(1, fit.level), fit.widths[0][0])
        });
        assert!(dropdown(&mut window), "the bump re-measures in place");
        assert_eq!(stage.0, Stage::Icons, "Find stepped down to icons");
        assert!(
            stage.1 > 4000.,
            "the widened control was measured: {}",
            stage.1
        );
    }

    /// After each change only the groups it can have resized are measured, and
    /// the ribbon folds as one built fresh with the same inputs does.
    #[gpui_kit::test]
    fn a_change_measures_only_the_groups_it_can_resize(cx: &mut TestAppContext) {
        testing::init(cx);
        #[derive(Clone, Copy, Debug)]
        enum Act {
            Notify,
            Relabel,
            RelabelBesideControl,
            Bump,
            Unkeyed,
            Hide,
            TextSize,
            Density,
            ButtonPadding,
            Scale,
            Tab,
        }
        use Act::*;
        #[derive(Clone)]
        struct Inputs {
            label: Rc<Cell<&'static str>>,
            beside: Rc<Cell<&'static str>>,
            keyed: Rc<Cell<f32>>,
            unkeyed: Rc<Cell<f32>>,
            shown: Rc<Cell<bool>>,
        }
        let inputs = Inputs {
            label: Rc::new(Cell::new("One")),
            beside: Rc::new(Cell::new("Two")),
            keyed: Rc::new(Cell::new(60.)),
            unkeyed: Rc::new(Cell::new(60.)),
            shown: Rc::new(Cell::new(true)),
        };
        cx.update(|cx| {
            let (label, beside) = (inputs.label.clone(), inputs.beside.clone());
            let commands = [
                crate::Command::new("one", "One").label_when(move |_, _| label.get().into()),
                crate::Command::new("two", "Two").label_when(move |_, _| beside.get().into()),
                crate::Command::new("three", "Three"),
            ];
            crate::Commands::register(commands, cx).detach();
        });
        fn control(group: RibbonGroup, width: &Rc<Cell<f32>>) -> RibbonGroup {
            let width = width.clone();
            group.control(move |_, _| div().w(px(width.get())).h(px(24.)).into_any_element())
        }
        fn open(
            inputs: &Inputs,
            tab: &'static str,
            scale: f32,
            cx: &mut TestAppContext,
        ) -> testing::TestWindow<Sized> {
            let inputs = inputs.clone();
            let mut window = testing::open_view(cx, move |window, cx| Sized {
                ribbon: cx.new(|cx| {
                    let keyed = |width: &Rc<Cell<f32>>| {
                        let version = width.clone();
                        let group = RibbonGroup::new("Keyed")
                            .collapse_order(2)
                            .content_key(move |_, _| version.get().to_bits().into())
                            .small("two")
                            .control(|_, _| crate::Button::new("go", "Go").into_any_element());
                        control(group, width)
                    };
                    let shown = inputs.shown.clone();
                    let mut ribbon = Ribbon::new(window, cx)
                        .tab(
                            RibbonTab::new("home", "Home")
                                .group(keyed(&inputs.keyed))
                                .group(RibbonGroup::new("Labels").collapse_order(1).small("one"))
                                .group(control(RibbonGroup::new("Unkeyed"), &inputs.unkeyed))
                                .group(
                                    RibbonGroup::new("Shown")
                                        .visible_when(move |_, _| shown.get())
                                        .small("three"),
                                ),
                        )
                        // Alike in every key but the tab, and wider.
                        .tab(RibbonTab::new("view", "View").group({
                            let group = RibbonGroup::new("Keyed")
                                .collapse_order(2)
                                .content_key(|_, _| 60f32.to_bits().into())
                                .small("two");
                            control(group, &Rc::new(Cell::new(200.)))
                        }));
                    ribbon.active = tab.into();
                    ribbon
                }),
                width: 330.,
            });
            rescale(&mut window, scale);
            (0..3).for_each(|_| window.draw());
            window
        }
        fn rescale(window: &mut testing::TestWindow<Sized>, scale: f32) {
            let handle = window.update(|window, _| window.window_handle());
            window
                .app()
                .simulate_window_scale_factor_change(handle, scale);
        }
        let folded = |window: &mut testing::TestWindow<Sized>| {
            let ribbon = window.update_view(|host, _, _| host.ribbon.clone());
            window.update(|_, cx| {
                let fit = ribbon.read(cx).body.read(cx).fit.clone();
                let fit = fit.borrow();
                (fit.widths.clone(), fit.level)
            })
        };
        let theme = cx.update(|_| theme::spec());
        // The unkeyed group is measured whenever any group is. (act, groups measured)
        for (act, measured) in [
            (Notify, 0),
            (Relabel, 2),
            (RelabelBesideControl, 2),
            (Bump, 2),
            (Unkeyed, 2),
            (Hide, 1),
            (TextSize, 4),
            (Density, 4),
            (ButtonPadding, 4),
            (Scale, 4),
            (Tab, 1),
        ] {
            inputs.label.set("One");
            inputs.beside.set("Two");
            inputs.keyed.set(60.);
            inputs.unkeyed.set(60.);
            inputs.shown.set(true);
            cx.update(|cx| theme::set(theme, cx));
            let mut window = open(&inputs, "home", 2., cx);
            let was = folded(&mut window);
            let before = counts::builds()[3];
            let (mut tab, mut scale) = ("home", 2.);
            match act {
                Notify => {}
                Relabel => inputs.label.set("A much longer label"),
                RelabelBesideControl => inputs.beside.set("A much longer label"),
                Bump => inputs.keyed.set(160.),
                Unkeyed => {
                    inputs.unkeyed.set(90.);
                    inputs.label.set("Another label");
                }
                Hide => inputs.shown.set(false),
                TextSize => window.update(|_, cx| theme::update(cx, |t| t.typography.body = 16.)),
                Density => window
                    .update(|_, cx| theme::update(cx, |t| t.density = theme::Density::Compact)),
                ButtonPadding => window
                    .update(|_, cx| theme::update(cx, |t| t.components.button.padding = Some(60.))),
                Scale => scale = 1.25,
                Tab => tab = "view",
            }
            rescale(&mut window, scale);
            let ribbon = window.update_view(|host, _, _| host.ribbon.clone());
            window.update(|_, cx| {
                ribbon.update(cx, |ribbon, cx| {
                    ribbon.select(tab, cx);
                    cx.notify()
                })
            });
            (0..3).for_each(|_| window.draw());
            let now = folded(&mut window);
            assert_eq!(counts::builds()[3] - before, measured, "{act:?}");
            assert_eq!(now != was, !matches!(act, Notify), "{act:?}");
            let mut fresh = open(&inputs, tab, scale, cx);
            assert_eq!(now, folded(&mut fresh), "{act:?}");
            // An open window would measure again under the next row's theme.
            for window in [&mut window, &mut fresh] {
                window.update(|window, _| window.remove_window());
            }
        }
    }

    /// The pinned group is left of every tab's groups, contextual tabs
    /// included, full at every width and hidden while collapsed; a check
    /// row item takes a tick slot while its command is checked, like the
    /// plain small item beside it only without one.
    #[gpui_kit::test]
    fn the_pinned_group_shows_on_every_tab_and_check_items_tick(cx: &mut TestAppContext) {
        testing::init(cx);
        let read = Rc::new(Cell::new(true));
        let pinned_shown = Rc::new(Cell::new(true));
        cx.update(|cx| {
            crate::Commands::register(
                [
                    crate::Command::new("pin", "Pin"),
                    crate::Command::new("pinmenu", "Pin menu"),
                    crate::Command::new("homemenu", "Home menu"),
                    crate::Command::new("on", "Same").checked_when(move |_, _| read.get()),
                    crate::Command::new("off", "Same").checked_when(|_, _| false),
                    crate::Command::new("plain", "Same"),
                ],
                cx,
            )
            .detach();
        });
        let pinned_in = pinned_shown.clone();
        let mut window = testing::open_view(cx, move |window, cx| Sized {
            ribbon: cx.new(|cx| {
                let shown = pinned_in.clone();
                Ribbon::new(window, cx)
                    .pinned_group(
                        RibbonGroup::new("Pin")
                            .collapse_order(1)
                            .visible_when(move |_, _| shown.get())
                            .large("pin")
                            .small_split("pinmenu", |_, _| Menu::new()),
                    )
                    .tab(
                        RibbonTab::new("home", "Home").group(
                            RibbonGroup::new("One")
                                .collapse_order(1)
                                .large("one")
                                .small("two")
                                .small("three")
                                .small("four")
                                .small_split("homemenu", |_, _| Menu::new()),
                        ),
                    )
                    .tab(
                        RibbonTab::new("view", "View").group(RibbonGroup::new("Show").rows(
                            |rows| {
                                rows.row(|row| row.check("on"))
                                    .row(|row| row.check("off"))
                                    .row(|row| row.small("plain"))
                            },
                        )),
                    )
                    .tab(
                        RibbonTab::new("table", "Table").contextual().group(
                            RibbonGroup::new("Rows")
                                .collapse_order(1)
                                .large("one")
                                .small("two")
                                .small("three")
                                .small("four"),
                        ),
                    )
            }),
            width: 2000.,
        });
        let ribbon = window.update_view(|host, _, _| host.ribbon.clone());
        window.draw();
        window.draw();
        let narrow = window.update(|_, cx| {
            let fit = ribbon.read(cx).body.read(cx).fit.clone();
            let fit = fit.borrow();
            fit.need(2 * fit.steps).ceil()
        });
        let mut wide_pin: Option<f32> = None;
        // (name, tab, width, collapsed, peeking, pinned shown, tab group's dropdown)
        for (name, tab, width, collapsed, peeking, pinned, dropdown) in [
            ("home, wide", "home", 2000., false, false, true, false),
            ("home, narrow", "home", narrow, false, false, true, true),
            ("view, wide", "view", 2000., false, false, true, false),
            (
                "contextual, wide",
                "table",
                2000.,
                false,
                false,
                true,
                false,
            ),
            (
                "contextual, narrow",
                "table",
                narrow,
                false,
                false,
                true,
                true,
            ),
            ("collapsed", "table", narrow, true, false, false, false),
            ("peeking", "view", 2000., true, true, true, false),
        ] {
            window.update_view(|host, _, cx| {
                host.width = width;
                cx.notify();
            });
            window.update(|_, cx| {
                ribbon.update(cx, |ribbon, cx| {
                    ribbon.set_collapsed(collapsed, cx);
                    if tab == "table" {
                        ribbon.show_contextual("table", true, Focus::Select, cx);
                    } else {
                        ribbon.select(tab, cx);
                    }
                    if collapsed && !peeking {
                        ribbon.peeking = false;
                    }
                })
            });
            window.draw();
            window.draw();
            let pin = window.find(By::id("ribbon-0-0-pin"));
            assert_eq!(pin.is_some(), pinned, "{name}: the pinned group shows");
            if let Some(pin) = &pin {
                assert_eq!(pin.label(), Some("Pin"), "{name}");
                let pin_width = f32::from(pin.bounds().size.width);
                match wide_pin {
                    None => wide_pin = Some(pin_width),
                    Some(wide) => assert_eq!(
                        pin_width, wide,
                        "{name}: the pinned group stays Full at every width"
                    ),
                }
            }
            assert_eq!(
                window.find(By::id("ribbon-1-collapsed")).is_some(),
                dropdown,
                "{name}: the tab's group collapses instead"
            );
            if tab == "view" && pinned {
                let mut same = window.find_all(By::name("Same"));
                same.sort_by(|a, b| {
                    f32::from(a.bounds().origin.y)
                        .partial_cmp(&f32::from(b.bounds().origin.y))
                        .unwrap()
                });
                let widths: Vec<f32> = same
                    .iter()
                    .map(|e| f32::from(e.bounds().size.width))
                    .collect();
                assert_eq!(widths.len(), 3, "{name}: the three row items show");
                assert!(
                    widths[0] == widths[1] && widths[0] > widths[2],
                    "{name}: check items take a tick slot, the small item does not: {widths:?}"
                );
            }
        }
        window.update_view(|host, _, cx| {
            host.width = 2000.;
            cx.notify();
        });
        window.update(|_, cx| {
            ribbon.update(cx, |ribbon, cx| {
                ribbon.set_collapsed(false, cx);
                ribbon.select("home", cx);
            })
        });
        window.draw();
        window.draw();
        let (commands, arrows) = window.update(|window, cx| {
            let ribbon = ribbon.read(cx);
            (
                ribbon.tip_commands("home", window, cx),
                ribbon.tip_arrows("home", window, cx),
            )
        });
        let words =
            |ids: Vec<SharedString>| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert_eq!(
            words(commands),
            ["pin", "pinmenu", "one", "two", "three", "four", "homemenu"],
            "key tips walk the pinned group first"
        );
        assert_eq!(
            words(arrows),
            ["pinmenu", "homemenu"],
            "split arrows walk the pinned group first"
        );
        pinned_shown.set(false);
        window.draw();
        window.draw();
        assert!(
            window.find(By::id("ribbon-0-0-pin")).is_none(),
            "a pinned group hidden by its predicate shows no pin button"
        );
    }
}
