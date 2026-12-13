//! A style chip: a row of small previews, each its own focus stop with a
//! tooltip, that shows the style in force and opens the controls for it.
use crate::button::{Join, Variant, control, tooltip};
use crate::icons::{Glyph, icon};
use crate::motion;
use crate::status::count_badge;
use crate::swatch::{Paint, Swatch};
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Animation, AnimationExt, App, ClickEvent, ElementId, Global, Hsla, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use std::collections::HashMap;
use std::rc::Rc;

type Pick = Rc<dyn Fn(&usize, &mut Window, &mut App)>;

/// The longest a stroke preview is, in pixels.
const STROKE_LENGTH: f32 = 24.;
/// The thickest stroke a preview draws; thicker ones are clamped.
const STROKE_MAX: f32 = 8.;

/// How a stroke is broken up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dash {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

impl Dash {
    /// Mark and gap lengths in pixels; `None` for a solid line.
    fn pattern(self) -> Option<(f32, f32)> {
        match self {
            Dash::Solid => None,
            Dash::Dashed => Some((6., 3.)),
            Dash::Dotted => Some((2., 2.)),
        }
    }
}

#[derive(Clone)]
enum Face {
    Glyph(Glyph),
    Swatch { line: Paint, fill: Paint },
    Stroke { width: f32, dash: Dash },
    Opacity { colour: Hsla, alpha: f32 },
    Text(SharedString),
}

/// One preview in a [`Chip`].
#[derive(Clone)]
pub struct ChipPart {
    face: Face,
    tooltip: Option<SharedString>,
}

impl ChipPart {
    fn of(face: Face) -> Self {
        Self {
            face,
            tooltip: None,
        }
    }
    /// An icon, such as the glyph of the tool the chip styles.
    pub fn glyph(glyph: Glyph) -> Self {
        Self::of(Face::Glyph(glyph))
    }
    /// A square outlined in `line` and filled with `fill`; [`Swatch::none`]
    /// and [`Swatch::mixed`] give the empty and mixed looks.
    pub fn swatch(line: Swatch, fill: Swatch) -> Self {
        Self::of(Face::Swatch {
            line: line.paint(),
            fill: fill.paint(),
        })
    }
    /// A rule `width` pixels thick, broken as `dash` says.
    pub fn stroke(width: f32, dash: Dash) -> Self {
        Self::of(Face::Stroke { width, dash })
    }
    /// `colour` at `alpha` (0 to 1), with the percentage beside it.
    pub fn opacity(colour: Hsla, alpha: f32) -> Self {
        Self::of(Face::Opacity {
            colour,
            alpha: alpha.clamp(0., 1.),
        })
    }
    /// Short text, such as a unit or a precision sample.
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self::of(Face::Text(text.into()))
    }
    /// Names the part for the pointer and for a screen reader.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    fn render(&self) -> gpui_kit::AnyElement {
        let (p, m) = (palette(), theme::metrics());
        match &self.face {
            Face::Glyph(glyph) => icon(*glyph, m.icon).text_color(p.text).into_any_element(),
            Face::Swatch { line, fill } => swatch_face(*line, *fill),
            Face::Stroke { width, dash } => stroke_face(*width, *dash),
            Face::Text(text) => text::small(text.clone()).tabular().into_any_element(),
            Face::Opacity { colour, alpha } => text::row()
                .gap(px(m.s4))
                .child(
                    div()
                        .size(px(m.icon))
                        .rounded(px(m.s2))
                        .border_1()
                        .border_color(p.border_strong)
                        .bg(p.sunken)
                        .child(
                            div()
                                .size_full()
                                .rounded(px(m.s2))
                                .bg(colour.opacity(*alpha)),
                        ),
                )
                .child(text::small(format!("{}%", (alpha * 100.).round())).tabular())
                .into_any_element(),
        }
    }
}

fn swatch_face(line: Paint, fill: Paint) -> gpui_kit::AnyElement {
    let (p, m) = (palette(), theme::metrics());
    let (edge, dashed) = match line {
        Paint::Colour(colour) => (colour, false),
        Paint::None => (p.border_strong, true),
        Paint::Mixed => (p.muted, false),
    };
    let (ground, mark) = match fill {
        Paint::Colour(colour) => (colour, None),
        Paint::None => (p.surface, Some(Glyph::Close)),
        Paint::Mixed => (p.sunken, Some(Glyph::Minus)),
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(m.icon))
        .rounded(px(m.s2))
        .border(px(m.s4))
        .border_color(edge)
        .when(dashed, |this| this.border_dashed())
        .bg(ground)
        .children(mark.map(|glyph| icon(glyph, m.icon_sm / 2.).text_color(p.muted)))
        .into_any_element()
}

fn stroke_face(width: f32, dash: Dash) -> gpui_kit::AnyElement {
    let ink = palette().text;
    let thick = px(width.clamp(1., STROKE_MAX));
    let line = div().flex().items_center().w(px(STROKE_LENGTH));
    match dash.pattern() {
        None => line.child(div().w_full().h(thick).bg(ink)),
        Some((mark, gap)) => line.gap(px(gap)).children(
            (0..(STROKE_LENGTH / (mark + gap)).ceil() as usize)
                .map(|_| div().flex_none().w(px(mark)).h(thick).bg(ink)),
        ),
    }
    .into_any_element()
}

/// Which part of which chip flashed last, and how often it has.
#[derive(Default)]
struct Flashes(HashMap<ElementId, (usize, usize)>);

impl Global for Flashes {}

/// A compact summary of a style: [`ChipPart`]s side by side, optional corner
/// handles when the style belongs to a selection, and a count badge. Each part
/// is a tab stop and reports its index through [`Chip::on_click`].
#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    name: Option<SharedString>,
    parts: Vec<ChipPart>,
    handles: bool,
    badge: Option<usize>,
    on_click: Option<Pick>,
}

impl Chip {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            name: None,
            parts: Vec::new(),
            handles: false,
            badge: None,
            on_click: None,
        }
    }
    /// What the chip styles, for a screen reader.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }
    pub fn part(mut self, part: ChipPart) -> Self {
        self.parts.push(part);
        self
    }
    /// Corner handles, as a selection has on the page: the chip edits the
    /// selection rather than a tool's defaults.
    pub fn handles(mut self, handles: bool) -> Self {
        self.handles = handles;
        self
    }
    /// A count, such as the size of the selection.
    pub fn badge(mut self, count: usize) -> Self {
        self.badge = Some(count);
        self
    }
    /// Called with the index of the part pressed.
    pub fn on_click(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
    /// Briefly lights part `part` of the chip `id`, to show that a key press
    /// changed it. Instant, and so no flash, under reduced motion.
    pub fn flash(id: impl Into<ElementId>, part: usize, cx: &mut App) {
        let id = id.into();
        let flashes = cx.default_global::<Flashes>();
        let count = flashes.0.get(&id).map_or(0, |(_, n)| *n);
        flashes.0.insert(id, (part, count + 1));
        cx.refresh_windows();
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let flash = cx
            .try_global::<Flashes>()
            .and_then(|flashes| flashes.0.get(&self.id).copied())
            .filter(|_| !motion::reduced(cx));
        let step = theme::motion().slow;
        let last = self.parts.len().saturating_sub(1);
        let chip_id = self.id.clone();
        let parts = self.parts.iter().enumerate().flat_map(|(at, part)| {
            let id = (chip_id.clone(), format!("part-{at}"));
            let button = control(
                ElementId::from(id.clone()),
                Variant::Ghost,
                false,
                false,
                false,
                Join::None,
            )
            .h_full()
            .px(px(m.s6))
            .rounded(px(m.s4))
            .child(part.render())
            .when_some(part.tooltip.clone(), |this, label| {
                this.accessibility_label(label)
            })
            .when_some(self.on_click.clone(), |this, pick| {
                this.on_click(move |_: &ClickEvent, window, cx| pick(&at, window, cx))
            });
            let button = tooltip(button, part.tooltip.clone());
            let lit = flash.filter(|(part, _)| *part == at).map(|(_, count)| {
                div()
                    .absolute()
                    .size_full()
                    .rounded(px(m.s4))
                    .bg(p.accent)
                    .with_animation(
                        (chip_id.clone(), format!("flash-{count}")),
                        Animation::new(step),
                        move |this, t| this.opacity(p.alpha.mark * (1. - t)),
                    )
            });
            let cell = div().relative().h_full().child(button).children(lit);
            let rule = (at < last).then(|| text::v_divider().mx_0());
            [
                Some(cell.into_any_element()),
                rule.map(IntoElement::into_any_element),
            ]
        });
        let corner = |top: bool, left: bool| {
            div()
                .absolute()
                .size(px(m.s6))
                .bg(p.surface)
                .border_1()
                .border_color(p.accent)
                .map(|this| {
                    if top {
                        this.top(px(-m.s4))
                    } else {
                        this.bottom(px(-m.s4))
                    }
                })
                .map(|this| {
                    if left {
                        this.left(px(-m.s4))
                    } else {
                        this.right(px(-m.s4))
                    }
                })
        };
        text::row()
            .relative()
            .flex_none()
            .h(px(m.control_sm))
            .gap(px(m.s2))
            .px(px(m.s2))
            .rounded(px(m.radius))
            .border_1()
            .border_color(p.border_strong)
            .bg(p.surface)
            .id(self.id)
            .role(Role::Group)
            .when_some(self.name, |this, name| this.aria_label(name))
            .children(parts.flatten())
            .children(
                self.badge
                    .map(|count| count_badge(count.to_string()).ml(px(m.s2))),
            )
            .when(self.handles, |this| {
                this.child(corner(true, true))
                    .child(corner(true, false))
                    .child(corner(false, true))
                    .child(corner(false, false))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Context, KeyDownEvent, KeyUpEvent, Keystroke, Render, TestAppContext};
    use std::cell::RefCell;

    type Log = Rc<RefCell<Vec<usize>>>;

    struct Host(Log);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (log, p) = (self.0.clone(), palette());
            Chip::new("chip")
                .part(ChipPart::glyph(Glyph::Check).tooltip("Tool"))
                .part(ChipPart::swatch(Swatch::new(p.accent), Swatch::none()).tooltip("Colour"))
                .part(ChipPart::stroke(2., Dash::Dashed).tooltip("Stroke"))
                .part(ChipPart::opacity(p.accent, 0.6).tooltip("Opacity"))
                .part(ChipPart::text("0.000").tooltip("Precision"))
                .badge(3)
                .handles(true)
                .on_click(move |at, _, _| log.borrow_mut().push(*at))
        }
    }

    #[gpui_kit::test]
    fn every_part_is_a_tab_stop_that_reports_its_index(cx: &mut TestAppContext) {
        cx.update(crate::init);
        for (keys, picked) in [
            (&["next", "enter"][..], &[0][..]),
            (&["next", "next", "next", "space"], &[2]),
            (&["next", "next", "next", "next", "enter"], &[3]),
            (&["next", "next", "prev", "enter"], &[0]),
            (&["next", "next", "next", "next", "next", "enter"], &[4]),
        ] {
            let log = Log::default();
            let (_, cx) = cx.add_window_view(|_, _| Host(log.clone()));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            for key in keys {
                match *key {
                    "next" => cx.update(|window, cx| window.focus_next(cx)),
                    "prev" => cx.update(|window, cx| window.focus_prev(cx)),
                    key => {
                        let keystroke = Keystroke::parse(key).unwrap();
                        cx.simulate_event(KeyDownEvent {
                            keystroke: keystroke.clone(),
                            is_held: false,
                            prefer_character_input: false,
                        });
                        cx.simulate_event(KeyUpEvent { keystroke });
                    }
                }
                cx.update(|window, cx| window.draw(cx).clear(cx));
            }
            assert_eq!(*log.borrow(), picked, "{keys:?}");
        }
    }

    #[gpui_kit::test]
    fn a_flash_names_the_part_and_counts_each_one(cx: &mut TestAppContext) {
        let seen =
            |cx: &TestAppContext| cx.read(|cx| cx.global::<Flashes>().0[&ElementId::from("chip")]);
        cx.update(|cx| {
            Chip::flash("chip", 1, cx);
            Chip::flash("chip", 2, cx);
        });
        assert_eq!(seen(cx), (2, 2));
    }

    #[test]
    fn dash_patterns_leave_a_solid_line_whole() {
        for (dash, pattern) in [
            (Dash::Solid, None),
            (Dash::Dashed, Some((6., 3.))),
            (Dash::Dotted, Some((2., 2.))),
        ] {
            assert_eq!(dash.pattern(), pattern, "{dash:?}");
        }
    }
}
