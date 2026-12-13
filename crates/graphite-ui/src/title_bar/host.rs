//! A host for the title-bar pieces: a command scope over an underlay that
//! counts the presses reaching it, as the window's drag surface does, with the
//! items in a row on top.
use crate::testing::{self, TestWindow};
use crate::{Command, Commands, Glyph, command_scope};
use gpui_kit::{
    AnyElement, App, Context, FocusHandle, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Styled, Subscription, TestAppContext, Window, div, point, px,
};
use std::cell::Cell;
use std::rc::Rc;

pub(super) type Item = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub(super) struct Bar {
    focus: FocusHandle,
    items: Vec<Item>,
    underlay: Rc<Cell<usize>>,
    _commands: Subscription,
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let underlay = self.underlay.clone();
        let items: Vec<AnyElement> = self.items.iter().map(|item| item(window, cx)).collect();
        command_scope(div().id("root").track_focus(&self.focus))
            .relative()
            .size_full()
            .child(
                div()
                    .id("underlay")
                    .absolute()
                    .size_full()
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        underlay.set(underlay.get() + 1)
                    }),
            )
            .child(div().flex().items_center().h(px(32.)).children(items))
    }
}

/// The commands the sample bars run: id, label, enabled.
pub(super) const COMMANDS: [(&str, &str, bool); 5] = [
    ("file.new", "New window", true),
    ("file.save", "Save", true),
    ("edit.undo", "Undo", false),
    ("edit.redo", "Redo", true),
    ("app.exit", "Exit", true),
];

/// Opens a bar of `items` in a 1280 px window with [`COMMANDS`] registered and
/// focus in the scope; the cell counts presses that reach bare bar.
pub(super) fn open(
    cx: &mut TestAppContext,
    items: Vec<Item>,
) -> (TestWindow<Bar>, Rc<Cell<usize>>) {
    let underlay = Rc::new(Cell::new(0));
    let seen = underlay.clone();
    let mut window = testing::open_view(cx, move |window, cx| {
        let commands = COMMANDS.map(|(id, label, enabled)| {
            Command::new(id, label)
                .icon(Glyph::File)
                .enabled_when(move |_, _| enabled)
        });
        Bar {
            focus: cx.focus_handle(),
            items,
            underlay: seen,
            _commands: Commands::register_in(window, commands, cx),
        }
    });
    let focus = window.update_view(|bar, _, _| bar.focus.clone());
    window.update(|window, cx| focus.focus(window, cx));
    window.draw();
    (window, underlay)
}

/// Clicks `id`, closes what it opened, then bare bar, and returns how many presses leaked through
/// to the underlay each time.
pub(super) fn leaks(
    window: &mut TestWindow<Bar>,
    underlay: &Cell<usize>,
    id: &'static str,
) -> [usize; 2] {
    let at = window
        .find(id)
        .unwrap_or_else(|| panic!("{id}"))
        .bounds()
        .center();
    window.click(id);
    let on_item = underlay.take();
    // Whatever the click opened closes before the bare-bar click.
    window.press("escape");
    window.settle();
    window.click_at(point(px(900.), at.y));
    [on_item, underlay.take()]
}
