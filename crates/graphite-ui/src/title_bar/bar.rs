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
    AnyElement, App, Decorations, Entity, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, WindowControlArea, WindowOptions, div, px, rgb,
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
    /// The window options a title-bar window needs on every platform.
    pub fn window_options() -> WindowOptions {
        KitTitleBar::window_options()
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

/// Whether this window draws its own minimise, maximise and close.
fn draws_controls(window: &Window) -> bool {
    cfg!(target_os = "windows")
        || cfg!(target_os = "linux")
            && matches!(window.window_decorations(), Decorations::Client { .. })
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
                this.on_click(move |_, window, _| match self {
                    Self::Minimize => window.minimize_window(),
                    Self::Maximize | Self::Restore => window.zoom_window(),
                    Self::Close => window.remove_window(),
                })
            })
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
        let strip = !self.embedded && !window.is_maximized() && !window.is_fullscreen();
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
        for (region, at, presses_after) in [
            ("control", inside, 1),
            ("strip over the control", in_strip, 1),
            ("bare bar", bare, 1),
            ("control again", inside, 2),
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
}
