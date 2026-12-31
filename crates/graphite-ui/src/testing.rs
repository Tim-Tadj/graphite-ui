//! Test kit: open a view or element in a themed headless window, drive it with
//! keys, text, clicks, wheel and commands, and read what it exposes to
//! accessibility. Enabled by the `test-support` feature; run tests with
//! `#[gpui_kit::test]`.
use crate::{Commands, theme};
use gpui_base::test_support;
pub use gpui_base::test_support::ElementSnapshot;
use gpui_kit::base::Root;
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Div, ElementId, Entity, Global, IntoElement,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, Role, ScrollDelta, ScrollEvent, ScrollSource, SharedString, Styled,
    TestAppContext, TouchPhase, VisualTestContext, Window, WindowBounds, WindowOptions, div,
};
use std::time::Duration;

/// How to find an element: by the id it was given, by its accessible name, or
/// by role and name together.
#[derive(Clone, Debug)]
pub enum By {
    Id(ElementId),
    Name(SharedString),
    Role(Role, SharedString),
}

impl By {
    pub fn id(id: impl Into<ElementId>) -> Self {
        Self::Id(id.into())
    }

    pub fn name(name: impl Into<SharedString>) -> Self {
        Self::Name(name.into())
    }

    pub fn role(role: Role, name: impl Into<SharedString>) -> Self {
        Self::Role(role, name.into())
    }

    fn find(&self, window: &Window) -> Vec<ElementSnapshot> {
        let named = |role: Option<Role>, name: &str| {
            test_support::snapshots(window)
                .into_iter()
                .filter(|e| {
                    role.is_none_or(|role| e.role() == Some(role)) && e.label() == Some(name)
                })
                .collect()
        };
        let mut found: Vec<ElementSnapshot> = match self {
            Self::Id(id) => test_support::find_all(window, &[], id),
            Self::Name(name) => named(None, name),
            Self::Role(role, name) => named(Some(*role), name),
        };
        found.retain(ElementSnapshot::visible);
        // A control and its inner frame often share a name and bounds.
        found.dedup_by_key(|e| format!("{:?}", e.bounds()));
        found
    }
}

/// An element is the `id` it was given.
impl From<&'static str> for By {
    fn from(id: &'static str) -> Self {
        Self::id(id)
    }
}

struct Ready;
impl Global for Ready {}

/// Initialises the library and the light theme once per test app.
pub fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        if !cx.has_global::<Ready>() {
            crate::init(cx);
            theme::set_appearance(theme::Appearance::Light, cx);
            cx.set_global(Ready);
        }
    });
}

/// A window under test whose root view is a `V`. Interactions run until the
/// app is parked; a lookup that finds nothing or several panics with the
/// observed paths.
pub struct TestWindow<V> {
    cx: VisualTestContext,
    view: Entity<V>,
}

/// Opens the view `build` makes inside Kit's `Root`, so overlays, toasts and
/// dialogs work. Initialises the library first if needed.
pub fn open_view<V: Render>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) -> TestWindow<V> {
    init(cx);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let shown = slot.clone();
    let window = cx.add_window(move |window, cx| {
        let view = cx.new(|cx| build(window, cx));
        *shown.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let view = slot.take().expect("the view is built with its window");
    TestWindow { cx, view }
}

/// [`open_view`] in a window at `bounds` on the screen, for a test of several
/// windows.
pub fn open_view_at<V: Render>(
    cx: &mut TestAppContext,
    bounds: Bounds<Pixels>,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) -> TestWindow<V> {
    init(cx);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let shown = slot.clone();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
    };
    let window = cx.update(|cx| {
        cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| build(window, cx));
            *shown.borrow_mut() = Some(view.clone());
            cx.new(|cx| Root::new(view, window, cx))
        })
    });
    let window = window.expect("the test platform opens windows");
    let cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let view = slot.take().expect("the view is built with its window");
    TestWindow { cx, view }
}

/// Renders whatever `build` returns on the theme's surface, again at each frame.
pub struct Fixture(Build);

type Build = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface: Div = div().size_full().bg(theme::palette().surface);
        surface.child((self.0)(window, cx))
    }
}

/// Opens one element, such as a component or a form, on the theme's surface.
pub fn open_element<E: IntoElement>(
    cx: &mut TestAppContext,
    build: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> TestWindow<Fixture> {
    open_view(cx, move |_, _| {
        Fixture(Box::new(move |window, cx| {
            build(window, cx).into_any_element()
        }))
    })
}

impl<V: Render> TestWindow<V> {
    pub fn view(&self) -> &Entity<V> {
        &self.view
    }

    pub fn app(&mut self) -> &mut TestAppContext {
        &mut self.cx.cx
    }

    pub fn update<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        self.cx.update(f)
    }

    /// Runs `f` on the root view.
    pub fn update_view<R>(
        &mut self,
        f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> R,
    ) -> R {
        let view = self.view.clone();
        self.cx
            .update(|window, cx| view.update(cx, |v, cx| f(v, window, cx)))
    }

    /// Runs queued work until nothing is left to run.
    pub fn settle(&mut self) {
        self.cx.run_until_parked();
    }

    /// Moves the test clock, so timers such as toast timeouts and animations fire.
    pub fn advance(&mut self, by: Duration) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(by);
        self.cx.run_until_parked();
    }

    /// Everything that registered for observation in the last frame.
    pub fn snapshots(&mut self) -> Vec<ElementSnapshot> {
        self.cx.update(|window, _| test_support::snapshots(window))
    }

    /// The visible elements that match, topmost row first.
    pub fn find_all(&mut self, by: impl Into<By>) -> Vec<ElementSnapshot> {
        let by = by.into();
        self.cx.update(|window, _| by.find(window))
    }

    /// The one visible match; `None` when there is none.
    pub fn find(&mut self, by: impl Into<By>) -> Option<ElementSnapshot> {
        let mut found = self.find_all(by);
        assert!(
            found.len() < 2,
            "{} elements match: {found:#?}",
            found.len()
        );
        found.pop()
    }

    /// Text that components painted in the last frame, in paint order.
    pub fn texts(&mut self) -> Vec<String> {
        self.cx.update(|window, _| {
            test_support::texts(window)
                .iter()
                .map(|t| t.text().to_owned())
                .collect()
        })
    }

    /// The element's centre, panicking with the observed paths if it is absent or ambiguous.
    fn centre(&mut self, by: impl Into<By>) -> Point<Pixels> {
        let by = by.into();
        self.draw();
        self.cx.update(|window, _| {
            let found = by.find(window);
            assert!(
                found.len() == 1,
                "{by:?} matches {} visible elements; registered: {}",
                found.len(),
                test_support::registered_paths(window)
            );
            found[0].bounds().center()
        })
    }

    /// Draws a frame now; interactions do so before they aim.
    pub fn draw(&mut self) {
        self.cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    /// Simulates the user closing the window; true when it may close.
    pub fn simulate_close(&mut self) -> bool {
        self.cx.simulate_close()
    }

    pub fn click(&mut self, by: impl Into<By>) {
        self.click_with(by, Modifiers::default());
    }

    /// A left click with modifiers held, such as Ctrl or Shift on a row.
    pub fn click_with(&mut self, by: impl Into<By>, modifiers: Modifiers) {
        let at = self.centre(by);
        self.cx.simulate_mouse_move(at, None, modifiers);
        self.cx.simulate_click(at, modifiers);
    }

    /// A left click at a window point, wherever it lands.
    pub fn click_at(&mut self, at: Point<Pixels>) {
        self.click_at_with(at, Modifiers::default());
    }

    pub fn click_at_with(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.draw();
        self.cx.simulate_mouse_move(at, None, modifiers);
        self.cx.simulate_click(at, modifiers);
    }

    pub fn double_click(&mut self, by: impl Into<By>) {
        self.press_at(by, MouseButton::Left, 2);
    }

    pub fn right_click(&mut self, by: impl Into<By>) {
        self.press_at(by, MouseButton::Right, 1);
    }

    fn press_at(&mut self, by: impl Into<By>, button: MouseButton, count: usize) {
        let at = self.centre(by);
        let modifiers = Modifiers::default();
        self.cx.simulate_mouse_move(at, None, modifiers);
        self.cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers,
            button,
            click_count: count,
            first_mouse: false,
        });
        self.cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers,
            button,
            click_count: count,
        });
    }

    pub fn hover(&mut self, by: impl Into<By>) {
        let at = self.centre(by);
        self.cx.simulate_event(MouseMoveEvent {
            position: at,
            modifiers: Modifiers::default(),
            pressed_button: None,
        });
    }

    /// Presses on the element and moves the pointer by `(dx, dy)` with the
    /// button held, which leaves a drag in progress.
    pub fn drag_start(&mut self, by: impl Into<By>, dx: f32, dy: f32) {
        let from = self.centre(by);
        let modifiers = Modifiers::default();
        self.cx.simulate_mouse_move(from, None, modifiers);
        self.cx
            .simulate_mouse_down(from, MouseButton::Left, modifiers);
        let to = from + gpui_kit::point(gpui_kit::px(dx), gpui_kit::px(dy));
        self.cx
            .simulate_mouse_move(to, Some(MouseButton::Left), modifiers);
        self.draw();
    }

    /// Presses the left button at a window point and keeps it down.
    pub fn pointer_down(&mut self, at: Point<Pixels>) {
        self.draw();
        self.cx.simulate_mouse_move(at, None, Modifiers::default());
        self.cx
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    }

    /// Moves the pointer with the left button held, as a drag does.
    pub fn pointer_move_held(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_move(at, Some(MouseButton::Left), Modifiers::default());
    }

    /// Lets go of the left button at a window point.
    pub fn pointer_up(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        self.settle();
    }

    /// Whether something is being dragged.
    pub fn dragging(&mut self) -> bool {
        self.cx.update(|_, cx| cx.has_active_drag())
    }

    /// Moves the held pointer onto the element and lets go there.
    pub fn drop_on(&mut self, by: impl Into<By>) {
        let at = self.centre(by);
        let modifiers = Modifiers::default();
        self.cx
            .simulate_mouse_move(at, Some(MouseButton::Left), modifiers);
        self.cx.simulate_mouse_up(at, MouseButton::Left, modifiers);
        self.settle();
    }

    /// A wheel turn over the element; a negative `y` scrolls down.
    pub fn scroll(&mut self, by: impl Into<By>, delta: ScrollDelta) {
        let at = self.centre(by);
        self.cx.simulate_event(ScrollEvent {
            position: at,
            delta,
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::default(),
        });
    }

    /// Keystrokes separated by spaces, such as `"ctrl-s"` or `"down down enter"`,
    /// sent to the focused element.
    pub fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
    }

    /// Holds `modifiers` down, or with `Modifiers::none()` lets go, as a
    /// keyboard reports it: Alt down then none is a tap of Alt alone.
    pub fn modifiers(&mut self, modifiers: Modifiers) {
        self.cx.simulate_modifiers_change(modifiers);
    }

    /// Leaves the window and comes back, as Alt+Tab away and back does.
    pub fn away_and_back(&mut self) {
        self.cx.update(|window, _| window.activate_window());
        self.cx.run_until_parked();
        self.cx.deactivate_window();
        self.cx.update(|window, _| window.activate_window());
        self.cx.run_until_parked();
    }

    /// Presses and releases Enter, which activates the focused button; `press`
    /// sends only the key going down.
    pub fn activate(&mut self) {
        self.press("enter");
        let keystroke = gpui_kit::Keystroke::parse("enter").expect("a key");
        self.cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
        self.settle();
    }

    /// Types into the focused element; click it first to focus it.
    pub fn type_text(&mut self, text: &str) {
        self.cx.simulate_input(text);
    }

    /// Runs the registered handler of a command, as a menu entry would; `false`
    /// when it is unknown or disabled. Needs no focus.
    pub fn command(&mut self, id: &str) -> bool {
        let ran = self.cx.update(|window, cx| Commands::run(id, window, cx));
        self.settle();
        ran
    }

    /// Sends the command to the focused element as a `RunCommand` action, for
    /// commands that views answer themselves; click something first to focus it.
    pub fn dispatch_command(&mut self, id: &'static str) {
        self.cx
            .update(|window, cx| Commands::dispatch(id, window, cx));
        self.settle();
    }

    /// The window as an image. Only a renderer-backed window can draw one, and
    /// the test app has none: this returns the reason. Assert on `snapshots`,
    /// `texts` and `painted_quads` instead, or take pictures of a real window
    /// with `scripts/capture-gallery.ps1`.
    pub fn capture(&mut self) -> Result<image::RgbaImage, String> {
        self.draw();
        self.cx
            .update(|window, _| window.render_to_image())
            .map_err(|error| error.to_string())
    }

    /// How many rectangles the last frame painted, a cheap check that something drew.
    pub fn painted_quads(&mut self) -> usize {
        self.cx.update(|window, _| window.painted_quads().len())
    }
}
