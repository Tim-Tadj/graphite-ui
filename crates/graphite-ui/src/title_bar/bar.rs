//! The client-drawn title bar: three slots, an optional title, the window
//! controls and the drag surface. On Windows the bar declares its regions to
//! the system (drag, minimise, maximise, close) so snap layouts, the system
//! menu and double-click work natively; elsewhere it moves the window itself.
use super::{KeyTips, MenuBar};
use crate::icons::icon_at;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::{IconName, IconNamed, TitleBar as KitTitleBar};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Decorations, Entity, Global, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, RenderOnce, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, WindowDecorations, WindowId,
    WindowOptions, div, px, rgb,
};
use std::cell::Cell;
use std::rc::Rc;

/// The default bar height in logical pixels.
const HEIGHT: f32 = 32.;
/// A Windows control's width; elsewhere the controls are as wide as the bar is high.
const CONTROL_WIDTH: f32 = 46.;
const CONTROL_GLYPH: f32 = 10.;
/// The strip above everything that always drags while the window is not maximised.
const DRAG_STRIP: f32 = 4.;
/// Kit's leading room for the macOS traffic lights.
const TRAFFIC_LIGHTS: f32 = 80.;
/// Windows' own close-hover red, the one colour the bar does not take from the theme.
const CLOSE_RED: u32 = 0xc42b1c;

/// The width classes at which the title bar's contents fold, widest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fold {
    /// The title is hidden; before that it truncates.
    pub title: bool,
    /// The command box shrinks to an icon button.
    pub command_icon: bool,
    /// Quick access moves into its menu.
    pub quick_access: bool,
    /// The ribbon tabs become one dropdown.
    pub tabs: bool,
}

impl Fold {
    /// Under 1100 px: command icon; under 900: quick access folds; under 800:
    /// no title; under 720: tabs dropdown.
    pub fn for_width(width: f32) -> Self {
        Self {
            title: width < 800.,
            command_icon: width < 1100.,
            quick_access: width < 900.,
            tabs: width < 720.,
        }
    }

    pub fn of(window: &Window) -> Self {
        Self::for_width(window.viewport_size().width / px(1.))
    }
}

/// A client-drawn title bar. Slots run left to right: `leading` (after the
/// app icon and menu bar), `center` (the title, then anything else, in the
/// room that is left), `trailing`, then the window controls. Anything
/// interactive in a slot must `.occlude()` so it takes its own clicks rather
/// than dragging the window. Open its window with [`TitleBar::window_options`].
#[derive(IntoElement)]
pub struct TitleBar {
    height: f32,
    glyph: Option<SharedString>,
    app_menu: Option<AnyElement>,
    menu_bar: Option<Entity<MenuBar>>,
    title: Option<SharedString>,
    active: Option<bool>,
    transparent: bool,
    embedded: bool,
    leading: Vec<AnyElement>,
    center: Vec<AnyElement>,
    trailing: Vec<AnyElement>,
    key_tips: Option<Entity<KeyTips>>,
}

impl Default for TitleBar {
    fn default() -> Self {
        Self {
            height: HEIGHT,
            glyph: None,
            app_menu: None,
            menu_bar: None,
            title: None,
            active: None,
            transparent: false,
            embedded: false,
            leading: Vec::new(),
            center: Vec::new(),
            trailing: Vec::new(),
            key_tips: None,
        }
    }
}

impl TitleBar {
    /// The default height in logical pixels.
    pub const HEIGHT: f32 = HEIGHT;
    pub fn new() -> Self {
        Self::default()
    }
    /// The window options a title-bar window needs on every platform. On
    /// Linux it asks for the desktop's own bar (server decorations); this
    /// bar then sits below it, and a bar holding only a title shows nothing.
    pub fn window_options() -> WindowOptions {
        let mut options = KitTitleBar::window_options();
        if cfg!(target_os = "linux") {
            options.window_decorations = Some(WindowDecorations::Server);
        }
        options
    }
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    /// An [`AppMenuButton`](crate::AppMenuButton) in the icon's place.
    pub fn app_menu(mut self, button: impl IntoElement) -> Self {
        self.app_menu = Some(button.into_any_element());
        self
    }
    pub fn menu_bar(mut self, menu_bar: &Entity<MenuBar>) -> Self {
        self.menu_bar = Some(menu_bar.clone());
        self
    }
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
    /// Forces the active or inactive look; by default it follows the window.
    pub fn active(mut self, active: bool) -> Self {
        self.active = Some(active);
        self
    }
    /// Leaves the strip unpainted, so the window material behind it shows; the border stays.
    pub fn transparent(mut self, transparent: bool) -> Self {
        self.transparent = transparent;
        self
    }
    /// A bar shown inside another view, such as a mock window: no window
    /// controls and no drag, so it never claims the real window's regions.
    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }
    /// At the left, after the icon and menu bar.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading.push(element.into_any_element());
        self
    }
    /// In the middle, after the title.
    pub fn center(mut self, element: impl IntoElement) -> Self {
        self.center.push(element.into_any_element());
        self
    }
    /// The window's key-tip layer, drawn over the bar while tips show.
    pub fn key_tips(mut self, tips: &Entity<KeyTips>) -> Self {
        self.key_tips = Some(tips.clone());
        self
    }
    /// Before the window controls, such as a command box or an account button.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }
}

/// What a window asks before it closes, stored per window.
type Ask = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

#[derive(Default)]
struct CloseAsks(Vec<(WindowId, Ask)>);
impl Global for CloseAsks {}

/// Asks `ask` before `window` closes, for the desktop's close request and
/// for the drawn Close button alike; false keeps the window. Registering
/// again replaces the handler. On Windows the drawn button is the system's,
/// which asks the same way, so only the registration matters there.
#[expect(
    clippy::disallowed_methods,
    reason = "the one registration behind ask_before_close"
)]
pub fn ask_before_close(
    window: &mut Window,
    cx: &mut App,
    ask: impl Fn(&mut Window, &mut App) -> bool + 'static,
) {
    let id = window.window_handle().window_id();
    let first = {
        let stored = cx.default_global::<CloseAsks>();
        match stored.0.iter_mut().find(|(known, _)| *known == id) {
            Some((_, handler)) => {
                *handler = Rc::new(ask);
                false
            }
            None => {
                stored.0.push((id, Rc::new(ask)));
                true
            }
        }
    };
    if first {
        window.on_window_should_close(cx, asks_to_close);
    }
}

/// Runs the stored handler for `window`; true when nothing is stored. A
/// handler that allows the close is forgotten, as the window is closing.
fn asks_to_close(window: &mut Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    let ask = cx
        .try_global::<CloseAsks>()
        .and_then(|asks| asks.0.iter().find(|(known, _)| *known == id))
        .map(|(_, ask)| ask.clone());
    let Some(ask) = ask else {
        return true;
    };
    let closes = ask(window, cx);
    if closes {
        forget_asked(id, &ask, cx);
    }
    closes
}

/// Forgets the handler that ran, not a replacement registered during it.
fn forget_asked(id: WindowId, ran: &Ask, cx: &mut App) {
    if cx.has_global::<CloseAsks>() {
        cx.default_global::<CloseAsks>()
            .0
            .retain(|(known, handler)| *known != id || !Rc::ptr_eq(handler, ran));
    }
}

pub(super) fn forget_close(id: WindowId, cx: &mut App) {
    if cx.has_global::<CloseAsks>() {
        cx.default_global::<CloseAsks>()
            .0
            .retain(|(known, _)| *known != id);
    }
}

/// Whether this window draws its own minimise, maximise and close.
fn draws_controls(window: &Window) -> bool {
    controls_drawn(
        cfg!(target_os = "windows"),
        cfg!(target_os = "linux"),
        window.window_decorations(),
    )
}

fn controls_drawn(windows: bool, linux: bool, decorations: Decorations) -> bool {
    windows || (linux && matches!(decorations, Decorations::Client { .. }))
}

/// The desktop draws the bar itself: Linux with server decorations.
fn desktop_bar(linux: bool, decorations: Decorations) -> bool {
    linux && matches!(decorations, Decorations::Server)
}

fn strip_shown(on_desktop_bar: bool, embedded: bool, maximized: bool, fullscreen: bool) -> bool {
    !on_desktop_bar && !embedded && !maximized && !fullscreen
}

/// A bar with nothing but a title under the desktop's bar shows nothing:
/// the desktop's bar already carries the title.
fn shows_nothing(on_desktop_bar: bool, embedded: bool, has_content: bool) -> bool {
    on_desktop_bar && !embedded && !has_content
}

#[derive(Clone, Copy, PartialEq)]
enum Control {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl Control {
    fn name(self) -> &'static str {
        match self {
            Self::Minimize => "Minimize",
            Self::Maximize => "Maximize",
            Self::Restore => "Restore",
            Self::Close => "Close",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Minimize => "window-minimize",
            Self::Maximize | Self::Restore => "window-maximize",
            Self::Close => "window-close",
        }
    }
    fn glyph(self) -> IconName {
        match self {
            Self::Minimize => IconName::WindowMinimize,
            Self::Maximize => IconName::WindowMaximize,
            Self::Restore => IconName::WindowRestore,
            Self::Close => IconName::WindowClose,
        }
    }
    fn area(self) -> WindowControlArea {
        match self {
            Self::Minimize => WindowControlArea::Min,
            Self::Maximize | Self::Restore => WindowControlArea::Max,
            Self::Close => WindowControlArea::Close,
        }
    }

    fn button(self, height: f32, active: bool) -> impl IntoElement {
        let p = palette();
        let close = self == Self::Close;
        let width = if cfg!(target_os = "windows") {
            CONTROL_WIDTH
        } else {
            height
        };
        let red: Hsla = rgb(CLOSE_RED).into();
        let (hover, pressed, glyph) = if close {
            (red, red.opacity(0.85), gpui_kit::white())
        } else {
            (p.hover, p.pressed, p.text)
        };
        div()
            .id(self.id())
            .test_support()
            .role(Role::Button)
            .aria_label(self.name())
            .occlude()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(width))
            .h_full()
            .text_color(if active { p.text } else { p.faint })
            .hover(move |style| style.bg(hover).text_color(glyph))
            .active(move |style| style.bg(pressed).text_color(glyph))
            .child(icon_at(self.glyph().path(), CONTROL_GLYPH))
            .when(cfg!(target_os = "windows"), |this| {
                this.window_control_area(self.area())
            })
            .when(!cfg!(target_os = "windows"), |this| {
                this.on_click(move |_, window, cx| clicked(self, window, cx))
            })
    }
}

/// What a click on a drawn control does off Windows, where the system
/// declares no control areas.
fn clicked(control: Control, window: &mut Window, cx: &mut App) {
    match control {
        Control::Minimize => window.minimize_window(),
        Control::Maximize | Control::Restore => window.zoom_window(),
        Control::Close => {
            if asks_to_close(window, cx) {
                window.remove_window();
            }
        }
    }
}

/// Everything that is not a control moves the window. Windows reads the
/// declared drag area; other platforms start the move from the pointer.
fn drag_surface(id: &'static str, moving: Rc<Cell<bool>>) -> Stateful<gpui_kit::Div> {
    let surface = div().id(id).absolute().top_0().left_0();
    if cfg!(target_os = "windows") {
        return surface.window_control_area(WindowControlArea::Drag);
    }
    let (down, away, up) = (moving.clone(), moving.clone(), moving.clone());
    surface
        .on_mouse_down(MouseButton::Left, move |_, _, _| down.set(true))
        .on_mouse_down_out(move |_, _, _| away.set(false))
        .on_mouse_up(MouseButton::Left, move |_, _, _| up.set(false))
        .on_mouse_move(move |_, window, _| {
            if moving.replace(false) {
                window.start_window_move();
            }
        })
        .on_click(|event, window, _| {
            if event.click_count() == 2 {
                if cfg!(target_os = "macos") {
                    window.titlebar_double_click();
                } else {
                    window.zoom_window();
                }
            }
        })
        .on_mouse_down(MouseButton::Right, |event, window, _| {
            if cfg!(target_os = "linux") {
                window.show_window_menu(event.position);
            }
        })
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let m = theme::metrics();
        let active = self.active.unwrap_or_else(|| window.is_window_active());
        let fold = Fold::of(window);
        let moving = window.use_keyed_state("title-bar-move", cx, |_, _| Rc::new(Cell::new(false)));
        let moving = moving.read(cx).clone();
        let ink = if active { p.text } else { p.faint };
        let leading_pad = if cfg!(target_os = "macos") {
            TRAFFIC_LIGHTS
        } else {
            m.s8
        } + if window.is_fullscreen() { m.s12 } else { 0. };
        let controls: Vec<Control> = if draws_controls(window) && !self.embedded {
            let supported = window.window_controls();
            let mut all = Vec::new();
            all.extend(supported.minimize.then_some(Control::Minimize));
            all.extend(supported.maximize.then_some(if window.is_maximized() {
                Control::Restore
            } else {
                Control::Maximize
            }));
            all.push(Control::Close);
            all
        } else {
            Vec::new()
        };
        let on_desktop_bar = desktop_bar(cfg!(target_os = "linux"), window.window_decorations());
        let strip = strip_shown(
            on_desktop_bar,
            self.embedded,
            window.is_maximized(),
            window.is_fullscreen(),
        );
        let has_content =
            !(self.leading.is_empty() && self.center.is_empty() && self.trailing.is_empty())
                || self.menu_bar.is_some()
                || self.app_menu.is_some()
                || self.glyph.is_some()
                || self.key_tips.is_some();
        if shows_nothing(on_desktop_bar, self.embedded, has_content) {
            return div().into_any_element();
        }
        let title = self
            .title
            .filter(|_| !fold.title)
            .map(|title| text::small(title).truncate().text_color(ink));
        let icon_ink = if active { p.accent } else { p.muted };

        div()
            .id("title-bar")
            .test_support()
            .role(Role::Group)
            .aria_label("Title bar")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(self.height))
            .border_b_1()
            .border_color(p.border)
            .when(!self.transparent, |this| this.bg(p.surface))
            .text_color(ink)
            .when(!self.embedded, |this| {
                this.child(drag_surface("title-bar-drag", moving.clone()).size_full())
            })
            .child(
                text::row()
                    .flex_none()
                    .h_full()
                    .gap(px(m.s8))
                    .pl(px(leading_pad))
                    .children(
                        self.glyph
                            .map(|path| icon_at(path, m.icon).text_color(icon_ink)),
                    )
                    .children(self.app_menu)
                    .children(self.menu_bar)
                    .children(self.leading),
            )
            .child(
                text::row()
                    .flex_1()
                    .h_full()
                    .justify_center()
                    .gap(px(m.s8))
                    .children(title)
                    .children(self.center),
            )
            .child(
                text::row()
                    .flex_none()
                    .h_full()
                    .gap(px(m.s8))
                    .pr(px(m.s8))
                    .children(self.trailing),
            )
            .children(
                controls
                    .into_iter()
                    .map(|control| control.button(self.height, active)),
            )
            .children(self.key_tips)
            .when(strip, |this| {
                this.child(
                    drag_surface("title-bar-strip", moving)
                        .occlude()
                        .w_full()
                        .h(px(DRAG_STRIP)),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, By};
    use gpui_kit::base::TestSupportExt;
    use gpui_kit::{TestAppContext, point};

    fn bar_bounds<V: gpui_kit::Render>(
        view: &mut testing::TestWindow<V>,
    ) -> gpui_kit::Bounds<gpui_kit::Pixels> {
        view.draw();
        let found = view.find(By::role(Role::Group, "Title bar"));
        found
            .unwrap_or_else(|| panic!("{:#?}", view.snapshots()))
            .bounds()
    }

    #[test]
    fn narrow_windows_fold_in_order() {
        // (width, title hidden, command icon, quick access folded, tabs folded)
        for (width, title, command, quick, tabs) in [
            (1280., false, false, false, false),
            (1100., false, false, false, false),
            (1000., false, true, false, false),
            (800., false, true, true, false),
            (720., true, true, true, false),
            (640., true, true, true, true),
        ] {
            let fold = Fold::for_width(width);
            let got = (fold.title, fold.command_icon, fold.quick_access, fold.tabs);
            assert_eq!(got, (title, command, quick, tabs), "{width}");
        }
    }

    /// Where a click lands: on the control in the slot, in the top strip
    /// (which drags), or on bare bar (which drags).
    #[gpui_kit::test]
    fn each_region_takes_its_own_clicks_and_the_rest_drags(cx: &mut TestAppContext) {
        let presses = Rc::new(Cell::new(0));
        let seen = presses.clone();
        let mut view = testing::open_element(cx, move |_, _| {
            let seen = seen.clone();
            TitleBar::new()
                .active(true)
                .title("A-101 Plan.pdf")
                .leading(
                    div()
                        .id("probe")
                        .test_support()
                        .occlude()
                        .w(px(60.))
                        .h(px(28.))
                        .on_click(move |_, _, _| seen.set(seen.get() + 1)),
                )
        });
        let bar = bar_bounds(&mut view);
        let probe = view.find("probe").expect("the probe").bounds();
        assert_eq!(bar.size.height, px(TitleBar::HEIGHT));
        let inside = probe.center();
        let in_strip = point(inside.x, bar.origin.y + px(2.));
        let bare = point(bar.origin.x + bar.size.width / 2., inside.y);
        // The test window reports server decorations. On Linux that is the
        // desktop's bar, with no strip, so the control at the top takes its
        // own click there too; elsewhere the strip is drawn over it.
        let after_strip = if cfg!(target_os = "linux") { 2 } else { 1 };
        for (region, at, presses_after) in [
            ("control", inside, 1),
            ("strip over the control", in_strip, after_strip),
            ("bare bar", bare, after_strip),
            ("control again", inside, after_strip + 1),
        ] {
            view.click_at(at);
            assert_eq!(presses.get(), presses_after, "{region}");
        }
    }

    #[gpui_kit::test]
    fn transparent_leaves_the_strip_unpainted(cx: &mut TestAppContext) {
        for (transparent, paints) in [(false, true), (true, false)] {
            let mut view = testing::open_element(cx, move |_, _| {
                TitleBar::new().embedded().transparent(transparent)
            });
            let bar = bar_bounds(&mut view);
            let surface = palette().surface;
            let painted = view.update(|window, _| {
                let scale = window.scale_factor();
                window.painted_quads().iter().any(|q| {
                    let b = q.bounds;
                    let scaled = gpui_kit::Bounds::new(
                        point(px(b.origin.x.0 / scale), px(b.origin.y.0 / scale)),
                        gpui_kit::size(px(b.size.width.0 / scale), px(b.size.height.0 / scale)),
                    );
                    scaled == bar && q.background.as_solid() == Some(surface)
                })
            });
            assert_eq!(painted, paints, "transparent={transparent}");
        }
    }

    #[cfg(target_os = "windows")]
    #[gpui_kit::test]
    fn windows_controls_are_46_wide_and_right_aligned(cx: &mut TestAppContext) {
        let mut view = testing::open_element(cx, |_, _| TitleBar::new());
        let bar = bar_bounds(&mut view);
        let mut right = bar.right();
        for id in ["window-close", "window-maximize", "window-minimize"] {
            let control = view.find(By::id(id)).expect(id).bounds();
            assert_eq!(control.size.width, px(46.), "{id}");
            assert_eq!(control.size.height, px(TitleBar::HEIGHT - 1.), "{id}");
            assert_eq!(control.right(), right, "{id}");
            right = control.left();
        }
    }

    #[test]
    fn decorations_decide_the_controls_the_strip_and_an_empty_bar() {
        let client = Decorations::Client {
            tiling: Default::default(),
        };
        // (windows, linux, decorations, controls)
        for (windows, linux, decorations, controls) in [
            (true, false, Decorations::Server, true),
            (true, false, client, true),
            (false, true, Decorations::Server, false),
            (false, true, client, true),
            (false, false, client, false),
            (false, false, Decorations::Server, false),
        ] {
            assert_eq!(
                controls_drawn(windows, linux, decorations),
                controls,
                "windows={windows} linux={linux} {decorations:?}"
            );
        }
        // (linux, decorations, embedded, maximized, fullscreen, has content, strip, nothing)
        for (linux, decorations, embedded, maximized, fullscreen, content, strip, nothing) in [
            (
                true,
                Decorations::Server,
                false,
                false,
                false,
                false,
                false,
                true,
            ),
            (
                true,
                Decorations::Server,
                false,
                false,
                false,
                true,
                false,
                false,
            ),
            (true, client, false, false, false, false, true, false),
            (
                false,
                Decorations::Server,
                false,
                false,
                false,
                false,
                true,
                false,
            ),
            (
                true,
                Decorations::Server,
                true,
                false,
                false,
                false,
                false,
                false,
            ),
            (true, client, false, true, false, true, false, false),
            (true, client, false, false, true, true, false, false),
        ] {
            let on_desktop_bar = desktop_bar(linux, decorations);
            assert_eq!(
                strip_shown(on_desktop_bar, embedded, maximized, fullscreen),
                strip,
                "linux={linux} {decorations:?} embedded={embedded} maximized={maximized} fullscreen={fullscreen}"
            );
            assert_eq!(
                shows_nothing(on_desktop_bar, embedded, content),
                nothing,
                "linux={linux} {decorations:?} embedded={embedded} content={content}"
            );
        }
    }

    #[test]
    fn window_options_ask_for_the_desktops_bar_on_linux_only() {
        use gpui_kit::WindowDecorations;
        let expected = cfg!(target_os = "linux").then_some(WindowDecorations::Server);
        assert_eq!(TitleBar::window_options().window_decorations, expected);
    }

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn a_title_only_bar_shows_nothing_under_the_desktops_bar(cx: &mut TestAppContext) {
        // (embedded, has leading, shows)
        for (embedded, leading, shows) in [
            (false, false, false),
            (false, true, true),
            (true, false, true),
        ] {
            let mut view = testing::open_element(cx, move |_, _| {
                let bar = TitleBar::new().title("Plan.pdf");
                let bar = if embedded { bar.embedded() } else { bar };
                if leading {
                    bar.leading(div().id("probe").w(px(10.)).h(px(10.)))
                } else {
                    bar
                }
            });
            view.draw();
            let found = view.find(By::role(Role::Group, "Title bar"));
            assert_eq!(
                found.is_some(),
                shows,
                "embedded={embedded} leading={leading}"
            );
            if let Some(bar) = found {
                assert_eq!(bar.bounds().size.height, px(TitleBar::HEIGHT));
            }
        }
    }

    #[gpui_kit::test]
    fn close_asks_the_stored_handler_once_and_forgets_it(cx: &mut TestAppContext) {
        let asks = Rc::new(Cell::new(0));
        let mut view = testing::open_element(cx, |_, _| TitleBar::new().title("Plan.pdf"));
        let say_no = asks.clone();
        view.update(|window, cx| {
            ask_before_close(window, cx, move |_, _| {
                say_no.set(say_no.get() + 1);
                false
            })
        });
        // The drawn button asks through the same stored handler.
        assert!(!view.update(asks_to_close));
        assert_eq!(asks.get(), 1);
        // The system's close request asks it too.
        assert!(!view.simulate_close());
        assert_eq!(asks.get(), 2);
        let say_yes = asks.clone();
        view.update(|window, cx| {
            ask_before_close(window, cx, move |_, _| {
                say_yes.set(say_yes.get() + 1);
                true
            })
        });
        // Re-registering replaces the handler; one is stored per window.
        let stored = view.update(|_, cx| cx.try_global::<CloseAsks>().map(|a| a.0.len()));
        assert_eq!(stored, Some(1));
        assert!(view.update(asks_to_close));
        assert_eq!(asks.get(), 3);
        // Forgotten once it may close: the next ask goes through unanswered.
        assert!(view.simulate_close());
        assert_eq!(asks.get(), 3);
    }

    #[gpui_kit::test]
    fn a_handler_registered_during_the_ask_stays(cx: &mut TestAppContext) {
        let first = Rc::new(Cell::new(0));
        let second = Rc::new(Cell::new(0));
        let mut view = testing::open_element(cx, |_, _| TitleBar::new().title("Plan.pdf"));
        let ran_first = first.clone();
        let ran_second = second.clone();
        view.update(|window, cx| {
            ask_before_close(window, cx, move |window, cx| {
                ran_first.set(ran_first.get() + 1);
                let ran_second = ran_second.clone();
                ask_before_close(window, cx, move |_, _| {
                    ran_second.set(ran_second.get() + 1);
                    false
                });
                true
            })
        });
        assert!(view.update(asks_to_close));
        assert_eq!(first.get(), 1);
        // The handler registered during the ask replaced the one that ran;
        // forgetting ran only the first leaves the second in place.
        assert!(!view.update(asks_to_close));
        assert_eq!(second.get(), 1);
    }

    #[gpui_kit::test]
    fn the_drawn_close_asks_before_it_removes_the_window(cx: &mut TestAppContext) {
        let asks = Rc::new(Cell::new(0));
        let mut view = testing::open_element(cx, |_, _| TitleBar::new().title("Plan.pdf"));
        let id = view.update(|window, _| window.window_handle().window_id());
        let alive = |view: &mut testing::TestWindow<_>| {
            view.app()
                .windows()
                .iter()
                .any(|handle| handle.window_id() == id)
        };
        let say_no = asks.clone();
        view.update(|window, cx| {
            ask_before_close(window, cx, move |_, _| {
                say_no.set(say_no.get() + 1);
                false
            })
        });
        view.update(|window, cx| clicked(Control::Close, window, cx));
        assert_eq!(asks.get(), 1);
        view.settle();
        assert!(alive(&mut view), "false keeps the window");
        let say_yes = asks.clone();
        view.update(|window, cx| {
            ask_before_close(window, cx, move |_, _| {
                say_yes.set(say_yes.get() + 1);
                true
            })
        });
        view.update(|window, cx| clicked(Control::Close, window, cx));
        assert_eq!(asks.get(), 2);
        view.settle();
        assert!(!alive(&mut view), "true closes it");
    }
}
