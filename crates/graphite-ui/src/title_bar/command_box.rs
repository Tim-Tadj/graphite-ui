//! The command box of a title bar: a field-looking button that opens the
//! command palette under itself. It holds no search of its own.
use super::{BAR_SQUARE, Fold, KeyTips, Place, badge};
use crate::CommandPalette;
use crate::button::{Join, Variant, control, tooltip};
use crate::display::key_label;
use crate::icons::{Glyph, icon, icon_at};
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::component::IconNamed;
use gpui_kit::{
    App, Bounds, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, Styled, Window, canvas, div, px,
};
use std::cell::Cell;
use std::rc::Rc;

/// The width of the field face.
const WIDTH: f32 = 240.;

type Build = Rc<dyn Fn(&Window, &App) -> CommandPalette>;

/// A button face for the command palette: a magnifier, "Search" and the
/// shortcut as a hint, or only the magnifier under 1100 px (see [`Fold`]).
/// Clicking it opens the palette `build` makes under the button. The shortcut
/// is a hint; bind it as a command, as the palette's own is.
#[derive(IntoElement)]
pub struct CommandBox {
    build: Build,
    shortcut: SharedString,
    folded: Option<bool>,
    tips: Option<Entity<KeyTips>>,
}

impl CommandBox {
    /// The element id of the button, for key tips and tests.
    pub const ID: &'static str = "command-box";

    /// `build` makes the palette each time it opens, so it lists the commands
    /// as they are then.
    pub fn new(build: impl Fn(&Window, &App) -> CommandPalette + 'static) -> Self {
        Self {
            build: Rc::new(build),
            shortcut: "ctrl-k".into(),
            folded: None,
            tips: None,
        }
    }

    /// The hint in keystroke syntax; `ctrl-k` by default.
    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.shortcut = keys.into();
        self
    }

    /// Forces the icon (true) or the field (false); by default the window's
    /// width decides, see [`Fold`].
    pub fn folded(mut self, folded: bool) -> Self {
        self.folded = Some(folded);
        self
    }

    /// Q opens it while `tips` show.
    pub fn key_tips(mut self, tips: &Entity<KeyTips>) -> Self {
        self.tips = Some(tips.clone());
        self
    }
}

impl RenderOnce for CommandBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let folded = self.folded.unwrap_or_else(|| Fold::of(window).command_icon);
        let label = Text::SearchCommands.get();
        let hint = key_label(&self.shortcut);
        let at = window.use_keyed_state("command-box-bounds", cx, |_, _| {
            Rc::new(Cell::new(Bounds::<Pixels>::default()))
        });
        let (track, read) = (at.read(cx).clone(), at.read(cx).clone());
        let build = self.build;
        let tip = self.tips.and_then(|tips| {
            let link = tips.read(cx).link();
            link.seen.set(true);
            let tip = link.tip.borrow().clone()?;
            let (build, at) = (build.clone(), read.clone());
            let open: super::key_tips::Open =
                Rc::new(move |window, cx| build(window, cx).open_below(at.get(), window, cx));
            *link.open.borrow_mut() = Some(open);
            Some(tip)
        });
        let button = control(
            Self::ID.into(),
            Variant::Ghost,
            true,
            false,
            false,
            Join::None,
        )
        .on_click(move |_, window, cx| build(window, cx).open_below(read.get(), window, cx))
        .accessibility_label(label.clone());
        let face = if folded {
            button
                .size(px(BAR_SQUARE))
                .child(icon_at(Glyph::Search.path(), m.icon))
        } else {
            button
                .w(px(WIDTH))
                .h(px(m.control_sm))
                .px(px(m.s8))
                .justify_start()
                .gap(px(m.s8))
                .border_color(p.border)
                .bg(p.sunken)
                .child(icon(Glyph::Search, m.icon).faint())
                .child(text::small(Text::Search.get()).faint())
                .child(text::spacer())
                .child(text::small(hint.clone()).faint())
        };
        let key_tip = tip;
        let tip = if folded {
            format!("{label} ({hint})").into()
        } else {
            label
        };
        div()
            .occlude()
            .flex_none()
            .relative()
            .child(tooltip(face, Some(tip)))
            .children(key_tip.map(|tip| badge(&tip, Place::Below, cx)))
            .child(
                canvas(move |bounds, _, _| track.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::host::{self, Item};
    use super::*;
    use crate::PaletteCommand;
    use gpui_kit::TestAppContext;
    use gpui_kit::component::WindowExt;

    /// Field and icon faces alike open the palette the builder makes, each
    /// time, take their own clicks and leave bare bar to the window.
    #[gpui_kit::test]
    fn the_box_opens_the_palette_in_both_faces_and_occludes(cx: &mut TestAppContext) {
        for folded in [false, true] {
            let opened = Rc::new(Cell::new(0));
            let count = opened.clone();
            let item: Item = Box::new(move |_, _| {
                let count = count.clone();
                CommandBox::new(move |window, cx| {
                    count.set(count.get() + 1);
                    let save = PaletteCommand::command("file.save", window, cx);
                    CommandPalette::new("Run a command").group("File", [save])
                })
                .folded(folded)
                .into_any_element()
            });
            let (mut window, underlay) = host::open(cx, vec![item]);
            let face = window.find(CommandBox::ID).expect("the box").bounds();
            let narrow = face.size.width < px(WIDTH);
            assert_eq!(narrow, folded, "{folded}: the width follows the fold");
            assert_eq!(
                host::leaks(&mut window, &underlay, CommandBox::ID),
                [0, 1],
                "{folded}"
            );
            opened.set(0);
            for open in 1..=2 {
                window.click(CommandBox::ID);
                window.settle();
                assert!(window.update(|window, cx| window.has_active_dialog(cx)));
                assert_eq!(opened.get(), open, "{folded}: built when it opens");
                window.press("escape");
                window.settle();
                assert!(window.update(|window, cx| !window.has_active_dialog(cx)));
            }
        }
    }
}
