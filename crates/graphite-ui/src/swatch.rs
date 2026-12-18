//! Colour swatches: one square that shows a colour, and a grid of them that
//! takes a pick from the pointer or the keyboard.
use crate::button::{focus_ring, tooltip};
use crate::icons::{Glyph, icon};
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::accesskit::Toggled;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Bounds, ClickEvent, ElementId, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement,
    ParentElement, PathBuilder, Pixels, Refineable, RenderOnce, Rgba, Role, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, black, canvas, div, point, px,
    transparent_black, white,
};
use std::rc::Rc;

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Hover = Rc<dyn Fn(&bool, &mut Window, &mut App)>;
type Pick = Rc<dyn Fn(&usize, &mut Window, &mut App)>;

/// The most columns a grid of swatches takes by default.
pub(crate) const COLUMNS: usize = 8;

#[derive(Clone, Copy)]
enum Fill {
    Solid,
    Hollow,
    Of(Hsla),
}

#[derive(Clone, Copy)]
enum Look {
    Colour(Hsla, Fill),
    None,
    Mixed,
}

/// What a swatch stands for, without its square.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Paint {
    Colour(Hsla),
    None,
    Mixed,
}

/// A colour, drawn as a solid square, or as an outline with an optional fill
/// inside it. A selected swatch gets a ring and a check mark, so that it never
/// relies on colour alone.
#[derive(Clone, IntoElement)]
pub struct Swatch {
    id: ElementId,
    look: Look,
    name: Option<SharedString>,
    hint: Option<SharedString>,
    selected: bool,
    lit: bool,
    on_click: Option<Click>,
    on_hover: Option<Hover>,
}

impl Swatch {
    pub fn new(colour: Hsla) -> Self {
        Self::of(Look::Colour(colour, Fill::Solid))
    }
    /// "No colour": an empty box with a cross.
    pub fn none() -> Self {
        Self::of(Look::None).name(Text::SwatchNone.get())
    }
    /// "Mixed": a box with a diagonal hatch, for a selection whose members differ.
    pub fn mixed() -> Self {
        Self::of(Look::Mixed).name(Text::SwatchMixed.get())
    }
    /// The categorical colours of the current theme, named and keyed 1 to 8.
    pub fn categorical() -> Vec<Self> {
        use Text::*;
        let names = [
            ColourBlue,
            ColourOrange,
            ColourGreen,
            ColourPurple,
            ColourTeal,
            ColourMagenta,
            ColourOlive,
            ColourSlate,
        ];
        let colours = palette().categorical;
        (0..COLUMNS)
            .map(|at| {
                Self::new(colours[at])
                    .name(names[at].get())
                    .key_hint((at + 1).to_string())
            })
            .collect()
    }
    fn of(look: Look) -> Self {
        Self {
            id: "swatch".into(),
            look,
            name: None,
            hint: None,
            selected: false,
            lit: false,
            on_click: None,
            on_hover: None,
        }
    }
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }
    /// Draws the colour as an outline round `fill`; `None` leaves it hollow.
    pub fn fill(mut self, fill: Option<Hsla>) -> Self {
        if let Look::Colour(colour, _) = self.look {
            let fill = fill.map_or(Fill::Hollow, Fill::Of);
            self.look = Look::Colour(colour, fill);
        }
        self
    }
    /// The colour's name, for the tooltip and a screen reader; its hex code
    /// otherwise.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }
    /// The key that picks this swatch in a [`SwatchGrid`] or menu, drawn as a keycap on its corner.
    pub fn key_hint(mut self, key: impl Into<SharedString>) -> Self {
        self.hint = Some(key.into());
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
    /// Marks the keyboard cursor.
    pub(crate) fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }
    pub(crate) fn on_hover(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(Rc::new(f));
        self
    }
    pub(crate) fn paint(&self) -> Paint {
        match self.look {
            Look::Colour(colour, _) => Paint::Colour(colour),
            Look::None => Paint::None,
            Look::Mixed => Paint::Mixed,
        }
    }
    pub(crate) fn is_selected(&self) -> bool {
        self.selected
    }
    pub(crate) fn hint(&self) -> Option<&SharedString> {
        self.hint.as_ref()
    }
    pub(crate) fn label(&self) -> SharedString {
        match (&self.name, self.look) {
            (Some(name), _) => name.clone(),
            (None, Look::Colour(colour, _)) => hex(colour).into(),
            (None, _) => SharedString::default(),
        }
    }
}

/// Parallel rules at 45 degrees, `gap` apart, clipped to `bounds`.
fn hatch(bounds: Bounds<Pixels>, gap: f32, colour: Hsla, window: &mut Window) {
    let side = f32::from(bounds.size.width.min(bounds.size.height));
    let at = |x: f32, y: f32| point(bounds.left() + px(x), bounds.top() + px(y));
    let mut path = PathBuilder::stroke(px(1.));
    let mut t = gap;
    while t < 2. * side {
        path.move_to(at((t - side).max(0.), t.min(side)));
        path.line_to(at(t.min(side), (t - side).max(0.)));
        t += gap;
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

pub(crate) fn hex(colour: Hsla) -> String {
    let c = Rgba::from(colour);
    let byte = |v: f32| (v * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

/// Black or white, whichever reads better on `ground`.
fn ink(ground: Hsla) -> Hsla {
    if theme::contrast(ground, white()) > theme::contrast(ground, black()) {
        white()
    } else {
        black()
    }
}

impl RenderOnce for Swatch {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let label = self.label();
        let inner = m.control - 4. * m.s2;
        let face = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(inner))
            .rounded(px(m.s4))
            .border_1()
            .border_color(p.border_strong);
        let (face, ground) = match self.look {
            Look::Colour(colour, Fill::Solid) => (face.bg(colour), colour),
            Look::Colour(colour, fill) => {
                let ground = match fill {
                    Fill::Of(fill) => fill,
                    _ => p.surface,
                };
                let face = face.border(px(m.s4)).border_color(colour).bg(ground);
                (face, ground)
            }
            Look::None => (
                face.bg(p.sunken)
                    .child(icon(Glyph::Close, m.icon_sm).text_color(p.muted)),
                p.sunken,
            ),
            Look::Mixed => (
                face.relative().bg(p.sunken).child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| hatch(bounds, m.s4, p.muted, window),
                    )
                    .absolute()
                    .size_full(),
                ),
                p.sunken,
            ),
        };
        let checked = self.selected && matches!(self.look, Look::Colour(..));
        let face = face.when(checked, |this| {
            this.child(icon(Glyph::Check, m.icon_sm).text_color(ink(ground)))
        });
        let tip = match &self.hint {
            Some(hint) => format!("{label} ({hint})").into(),
            None => label.clone(),
        };
        let clickable = self.on_click.is_some();
        let lit = self.lit;
        let hint = self.hint.clone();
        let mut ring = div()
            .id(self.id)
            .role(if clickable { Role::Button } else { Role::Image })
            .aria_label(label)
            .flex_none()
            .size(px(m.control))
            .p(px(m.s2))
            .rounded(px(m.radius))
            .border(px(m.s2))
            .border_color(if self.selected {
                p.text
            } else {
                transparent_black()
            })
            .when(clickable, |this| {
                this.cursor_pointer()
                    .aria_toggled(Toggled::from(self.selected))
                    .when(!self.selected, |this| {
                        this.hover(|style| style.border_color(p.border_strong))
                    })
            })
            .child(face)
            .when(hint.is_some(), |this| {
                this.relative().child(
                    div()
                        .debug_selector(|| "swatch-keycap".into())
                        .absolute()
                        .bottom(px(m.s2))
                        .right(px(m.s2))
                        .px(px(m.s2))
                        .rounded(px(m.s4))
                        .border_1()
                        .border_color(p.border_strong)
                        .bg(p.surface)
                        .child(text::small(hint.unwrap_or_default()).text_color(p.text)),
                )
            });
        if lit {
            // The accent ring of a focused control, kept over the selection ring.
            let mut style = focus_ring(StyleRefinement::default());
            if self.selected {
                style.border_color = Some(p.text);
            }
            ring.style().refine(&style);
        }
        let ring = match self.on_hover {
            Some(hover) => ring.on_hover(move |hovered, window, cx| hover(hovered, window, cx)),
            None => ring,
        };
        let ring = match self.on_click {
            Some(click) => ring.on_click(move |event, window, cx| click(event, window, cx)),
            None => ring,
        };
        tooltip(ring, Some(tip))
    }
}

/// Where a navigation key leaves a grid that has no cell that way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    To(usize),
    Out(Edge),
}

/// Where an arrow, Home or End takes the cursor of a grid of `count` cells in
/// `columns`; `None` for any other key. With no cursor yet any of them lands
/// on the first cell.
pub(crate) fn step(key: &str, at: Option<usize>, columns: usize, count: usize) -> Option<Step> {
    let last = count.checked_sub(1)?;
    let columns = columns.max(1);
    if !matches!(key, "left" | "right" | "up" | "down" | "home" | "end") {
        return None;
    }
    let Some(at) = at else {
        return Some(Step::To(0));
    };
    Some(match key {
        "home" => Step::To(0),
        "end" => Step::To(last),
        "left" if at == 0 => Step::Out(Edge::Left),
        "left" => Step::To(at - 1),
        "right" if at == last => Step::Out(Edge::Right),
        "right" => Step::To(at + 1),
        "up" if at < columns => Step::Out(Edge::Up),
        "up" => Step::To(at - columns),
        "down" if at + columns <= last => Step::To(at + columns),
        // A short last row is reached by the cell nearest below.
        "down" if at / columns < last / columns => Step::To(last),
        _ => Step::Out(Edge::Down),
    })
}

/// The cell whose key hint is `key`.
pub(crate) fn hinted<'a>(
    key: &str,
    hints: impl IntoIterator<Item = Option<&'a SharedString>>,
) -> Option<usize> {
    hints
        .into_iter()
        .position(|hint| hint.is_some_and(|hint| hint.as_ref() == key))
}

struct GridState {
    focus: FocusHandle,
    cursor: Option<usize>,
}

/// Swatches in rows of `columns`, one tab stop: arrows, Home and End move the
/// cursor, Enter and Space pick it and a swatch's key hint picks it directly.
/// The caller keeps which swatch is selected.
#[derive(IntoElement)]
pub struct SwatchGrid {
    id: ElementId,
    swatches: Vec<Swatch>,
    columns: usize,
    name: Option<SharedString>,
    on_pick: Option<Pick>,
}

impl SwatchGrid {
    pub fn new(id: impl Into<ElementId>, swatches: impl IntoIterator<Item = Swatch>) -> Self {
        Self {
            id: id.into(),
            swatches: swatches.into_iter().collect(),
            columns: COLUMNS,
            name: None,
            on_pick: None,
        }
    }
    pub fn columns(mut self, columns: usize) -> Self {
        self.columns = columns.max(1);
        self
    }
    /// What the colours are for, for a screen reader.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }
    /// Called with the index of the swatch picked.
    pub fn on_pick(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for SwatchGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state: Entity<GridState> =
            window.use_keyed_state((self.id.clone(), "grid"), cx, |_, cx| GridState {
                focus: cx.focus_handle(),
                cursor: None,
            });
        let (focus, cursor) = {
            let state = state.read(cx);
            (state.focus.clone(), state.cursor)
        };
        let focused = focus.is_focused(window);
        let (columns, count) = (self.columns, self.swatches.len());
        let hints: Vec<Option<SharedString>> =
            self.swatches.iter().map(|s| s.hint.clone()).collect();
        let pick = self.on_pick;
        let choose = {
            let (state, pick) = (state.clone(), pick.clone());
            move |at: usize, window: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| {
                    state.cursor = Some(at);
                    cx.notify();
                });
                if let Some(pick) = &pick {
                    pick(&at, window, cx);
                }
            }
        };
        let keys = {
            let (state, choose) = (state.clone(), choose.clone());
            move |event: &gpui_kit::KeyDownEvent, window: &mut Window, cx: &mut App| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let key = event.keystroke.key.as_str();
                let at = state.read(cx).cursor;
                let picked = match key {
                    "enter" | "space" => at,
                    _ => hinted(key, hints.iter().map(Option::as_ref)),
                };
                if let Some(at) = picked {
                    choose(at, window, cx);
                } else if let Some(Step::To(to)) = step(key, at, columns, count) {
                    state.update(cx, |state, cx| {
                        state.cursor = Some(to);
                        cx.notify();
                    });
                } else {
                    return;
                }
                cx.stop_propagation();
            }
        };
        let cells = self.swatches.into_iter().enumerate().map(|(at, swatch)| {
            let (choose, focus) = (choose.clone(), focus.clone());
            swatch
                .id((self.id.clone(), format!("cell-{at}")))
                .lit(focused && cursor == Some(at))
                .on_click(move |_, window, cx| {
                    window.focus(&focus, cx);
                    choose(at, window, cx);
                })
        });
        let rows: Vec<_> = cells.collect();
        let rows = rows.chunks(columns).map(|row| {
            text::row()
                .flex_none()
                .gap(px(0.))
                .children(row.iter().cloned())
        });
        div()
            .id(self.id)
            .role(Role::Group)
            .when_some(self.name, |this, name| this.aria_label(name))
            .track_focus(&focus)
            .on_key_down(move |event, window, cx| keys(event, window, cx))
            .flex()
            .flex_col()
            .flex_none()
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Context, Modifiers, Render, TestAppContext, point};
    use std::cell::RefCell;

    #[test]
    fn arrows_walk_the_grid_and_leave_by_its_edges() {
        use Edge::*;
        use Step::*;
        // Seven cells in rows of three: a short last row.
        for (key, at, expected) in [
            ("right", Some(0), Some(To(1))),
            ("right", Some(6), Some(Out(Right))),
            ("left", Some(0), Some(Out(Left))),
            ("left", Some(4), Some(To(3))),
            ("down", Some(1), Some(To(4))),
            ("down", Some(5), Some(To(6))),
            ("down", Some(6), Some(Out(Down))),
            ("up", Some(4), Some(To(1))),
            ("up", Some(2), Some(Out(Up))),
            ("home", Some(5), Some(To(0))),
            ("end", Some(0), Some(To(6))),
            ("down", None, Some(To(0))),
            ("a", Some(1), None),
        ] {
            assert_eq!(step(key, at, 3, 7), expected, "{key} from {at:?}");
        }
        assert_eq!(step("down", None, 3, 0), None);
    }

    #[test]
    fn a_key_hint_names_its_cell() {
        let hints: Vec<Option<SharedString>> = vec![Some("1".into()), None, Some("2".into())];
        let find = |key| hinted(key, hints.iter().map(Option::as_ref));
        assert_eq!((find("1"), find("2"), find("3")), (Some(0), Some(2), None));
    }

    struct KeycapHost(Option<&'static str>);

    impl Render for KeycapHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let swatch = Swatch::new(gpui_kit::rgb(0xff0000).into());
            let swatch = match self.0 {
                Some(key) => swatch.key_hint(key),
                None => swatch,
            };
            div().child(swatch)
        }
    }

    #[gpui_kit::test]
    fn a_key_hint_draws_its_keycap(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        for (hint, shown) in [(Some("1"), true), (None, false)] {
            let (_, cx) = cx.add_window_view(|_, _| KeycapHost(hint));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(
                cx.debug_bounds("swatch-keycap").is_some(),
                shown,
                "hint {hint:?}"
            );
        }
    }

    #[test]
    fn a_name_defaults_to_the_hex_code() {
        assert_eq!(hex(gpui_kit::rgb(0x2a67ad).into()), "#2a67ad");
    }

    type Log = Rc<RefCell<Vec<usize>>>;

    struct Host(Log);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let log = self.0.clone();
            let swatches = Swatch::categorical()
                .into_iter()
                .chain([Swatch::none()])
                .collect::<Vec<_>>();
            SwatchGrid::new("grid", swatches)
                .columns(4)
                .on_pick(move |at, _, _| log.borrow_mut().push(*at))
        }
    }

    #[gpui_kit::test]
    fn keys_move_the_cursor_and_pick(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        // The first click puts the cursor on swatch 0 and the focus on the grid.
        for (name, keys, picked) in [
            ("enter picks the cursor", &["enter"][..], &[0, 0][..]),
            ("arrows then enter", &["right", "down", "enter"], &[0, 5]),
            ("space picks", &["end", "space"], &[0, 8]),
            ("a key hint picks", &["3"], &[0, 2]),
            ("an unhinted digit does nothing", &["9"], &[0]),
        ] {
            let log = Log::default();
            let (_, cx) = cx.add_window_view(|_, _| Host(log.clone()));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let size = theme::metrics().control;
            cx.simulate_click(point(px(size / 2.), px(size / 2.)), Modifiers::default());
            for key in keys {
                cx.simulate_keystrokes(key);
            }
            assert_eq!(*log.borrow(), picked, "{name}");
        }
    }
}
