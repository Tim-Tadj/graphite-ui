//! Text and icon buttons on Kit's unstyled button, which owns focus, keyboard
//! activation and accessibility.
use super::text::{self, TextExt};
use crate::icons::{Glyph, icon, icon_at};
use crate::theme::{self, palette};
use gpui_kit::base::{Button as BaseButton, Selectable};
use gpui_kit::component::IconNamed;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, BoxShadow, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window, point,
    px, transparent_black,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub(super) type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Which half of a joined pair a control is; the shared edge is squared.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Join {
    #[default]
    None,
    Leading,
    Trailing,
}

pub(super) fn focus_ring(style: StyleRefinement) -> StyleRefinement {
    let accent = palette().accent;
    style.border_color(accent).shadow(vec![BoxShadow {
        color: accent.opacity(theme::palette().alpha.focus_ring),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(theme::metrics().s2),
        inset: false,
    }])
}

/// The status ring sits inside the pill: spread outward it would cross the
/// bar's border, which sits `s2` from a `status_bar - 2*s2` pill.
pub(super) fn status_focus_ring(style: StyleRefinement) -> StyleRefinement {
    let accent = palette().accent;
    style.border_color(accent).shadow(vec![BoxShadow {
        color: accent.opacity(theme::palette().alpha.focus_ring),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(theme::metrics().s2),
        inset: true,
    }])
}

pub(super) fn tooltip<E: StatefulInteractiveElement>(element: E, text: Option<SharedString>) -> E {
    match text {
        Some(text) => {
            element.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
        }
        None => element,
    }
}

struct Skin {
    bg: Hsla,
    fg: Hsla,
    border: Hsla,
    hover: Hsla,
    hover_fg: Hsla,
    active: Hsla,
}

fn skin(variant: Variant, quiet: bool) -> Skin {
    let p = palette();
    match variant {
        Variant::Primary => Skin {
            bg: p.accent,
            fg: p.on_accent,
            border: transparent_black(),
            hover: p.accent_hover,
            hover_fg: p.on_accent,
            active: p.accent_active,
        },
        Variant::Danger => Skin {
            bg: p.danger.solid,
            fg: p.on_accent,
            border: transparent_black(),
            hover: p.danger_hover,
            hover_fg: p.on_accent,
            active: p.danger_active,
        },
        Variant::Secondary => Skin {
            bg: p.surface,
            fg: p.text,
            border: p.border_strong,
            hover: p.hover,
            hover_fg: p.text,
            active: p.pressed,
        },
        Variant::Ghost => Skin {
            bg: transparent_black(),
            fg: if quiet { p.muted } else { p.text },
            border: transparent_black(),
            hover: p.hover,
            hover_fg: p.text,
            active: p.pressed,
        },
    }
}

/// The shared control box: colours, border, radius and every interaction state.
pub(super) fn control(
    id: ElementId,
    variant: Variant,
    quiet: bool,
    selected: bool,
    disabled: bool,
    join: Join,
) -> BaseButton {
    let p = palette();
    let skin = skin(variant, quiet);
    let solid = matches!(variant, Variant::Primary | Variant::Danger);
    BaseButton::new(id)
        .flex_none()
        .rounded(px(theme::components().button.radius))
        .border_1()
        .border_color(skin.border)
        .map(|this| match join {
            Join::None => this,
            Join::Leading => this.rounded_r(px(0.)),
            Join::Trailing => this
                .rounded_l(px(0.))
                .border_l_0()
                .when(solid, |this| this.ml(px(1.))),
        })
        .bg(skin.bg)
        .text_color(skin.fg)
        .text_size(px(theme::typography().body))
        .selected(selected)
        .disabled(disabled)
        .styles(|styles| {
            styles
                .selected(|style| style.when(!solid, |s| s.bg(p.selected).text_color(p.text)))
                .disabled(|style| style.opacity(theme::palette().alpha.disabled))
        })
        .focus_visible(focus_ring)
        .when(!disabled, |this| {
            this.hover(|style| {
                style
                    .bg(if selected && !solid {
                        p.selected
                    } else {
                        skin.hover
                    })
                    .text_color(skin.hover_fg)
            })
            .active(|style| style.bg(skin.active))
        })
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: Variant,
    small: bool,
    icon: Option<SharedString>,
    selected: bool,
    disabled: bool,
    caret: bool,
    join: Join,
    fill: bool,
    tooltip: Option<SharedString>,
    on_click: Option<Click>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: Variant::Secondary,
            small: false,
            icon: None,
            selected: false,
            disabled: false,
            caret: false,
            join: Join::None,
            fill: false,
            tooltip: None,
            on_click: None,
        }
    }
    /// A trailing chevron, as on a button that opens a menu.
    pub(super) fn caret(mut self) -> Self {
        self.caret = true;
        self
    }
    pub(super) fn join(mut self, join: Join) -> Self {
        self.join = join;
        self
    }
    pub(super) fn fill(mut self) -> Self {
        self.fill = true;
        self
    }
    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }
    pub fn primary(self) -> Self {
        self.variant(Variant::Primary)
    }
    pub fn ghost(self) -> Self {
        self.variant(Variant::Ghost)
    }
    pub fn danger(self) -> Self {
        self.variant(Variant::Danger)
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.icon = Some(glyph.path());
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (height, inset, glyph) = if self.small {
            (
                theme::metrics().control_sm,
                theme::metrics().s8,
                theme::metrics().icon_sm,
            )
        } else {
            let button = theme::components().button;
            (button.height, button.padding, theme::metrics().icon)
        };
        let button = control(
            self.id,
            self.variant,
            false,
            self.selected,
            self.disabled,
            self.join,
        )
        .h(px(height))
        .px(px(inset))
        .gap(px(theme::metrics().s6))
        .when(self.fill, |this| this.flex_1().w_full().justify_between())
        .accessibility_label(self.label.clone())
        .children(self.icon.map(|path| icon_at(path, glyph)))
        .child(
            if matches!(self.variant, Variant::Primary | Variant::Danger) {
                text::heading(self.label)
            } else {
                text::body(self.label)
            }
            .when(self.fill, |this| this.flex_1()),
        )
        .when(self.caret, |this| {
            this.child(icon(Glyph::ChevronDown, theme::metrics().icon_sm))
        })
        .when_some(self.on_click, |this, f| this.on_click(f));
        tooltip(button, self.tooltip)
    }
}

/// A square, icon-only action. The label is both tooltip and accessible name.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    glyph: SharedString,
    label: SharedString,
    variant: Variant,
    small: bool,
    selected: bool,
    disabled: bool,
    join: Join,
    on_click: Option<Click>,
}

impl IconButton {
    pub fn new(
        id: impl Into<ElementId>,
        glyph: impl IconNamed,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            glyph: glyph.path(),
            label: label.into(),
            variant: Variant::Ghost,
            small: false,
            selected: false,
            disabled: false,
            join: Join::None,
            on_click: None,
        }
    }
    pub fn secondary(self) -> Self {
        self.variant(Variant::Secondary)
    }
    pub(super) fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }
    pub(super) fn join(mut self, join: Join) -> Self {
        self.join = join;
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (size, glyph) = if self.small {
            (theme::metrics().control_sm, theme::metrics().icon_sm)
        } else {
            (theme::components().button.height, theme::metrics().icon)
        };
        let button = control(
            self.id,
            self.variant,
            true,
            self.selected,
            self.disabled,
            self.join,
        )
        .size(px(size))
        .accessibility_label(self.label.clone())
        .child(icon_at(self.glyph, glyph))
        .when_some(self.on_click, |this, f| this.on_click(f));
        tooltip(button, Some(self.label))
    }
}

/// A status bar item: a ghost pill `s2` clear of the bar's top and bottom,
/// at least `control_sm` wide, with `small` tabular text and `icon_sm` glyphs.
/// Its focus ring sits inside the pill, never crossing the bar's edge.
/// The label of an icon-only item is its tooltip and accessible name.
#[derive(IntoElement)]
pub struct StatusItem {
    id: ElementId,
    label: SharedString,
    glyph: Option<SharedString>,
    icon_only: bool,
    selected: bool,
    disabled: bool,
    tooltip: Option<SharedString>,
    on_click: Option<Click>,
}

impl StatusItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            glyph: None,
            icon_only: false,
            selected: false,
            disabled: false,
            tooltip: None,
            on_click: None,
        }
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    /// Show only the glyph; the label becomes the tooltip and accessible name.
    pub fn icon_only(mut self) -> Self {
        self.icon_only = true;
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for StatusItem {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let m = theme::metrics();
        let tip = self
            .tooltip
            .or_else(|| self.icon_only.then(|| self.label.clone()));
        let button = control(
            self.id,
            Variant::Ghost,
            self.icon_only,
            self.selected,
            self.disabled,
            Join::None,
        )
        .focus_visible(status_focus_ring)
        .h(px(m.status_bar - 2. * m.s2))
        .min_w(px(m.control_sm))
        .px(px(m.s6))
        .gap(px(m.s6))
        .items_center()
        .accessibility_label(self.label.clone())
        .children(self.glyph.map(|path| icon_at(path, m.icon_sm)))
        .when(!self.icon_only, |this| {
            this.child(text::small(self.label.clone()).tabular())
        })
        .when_some(self.on_click, |this, f| this.on_click(f));
        tooltip(button, tip)
    }
}

macro_rules! selectable {
    ($name:ident) => {
        /// Lets a popover or menu hold its trigger in the selected state while open.
        impl Selectable for $name {
            fn selected(self, selected: bool) -> Self {
                $name::selected(self, selected)
            }
            fn is_selected(&self) -> bool {
                self.selected
            }
        }
    };
}
selectable!(Button);
selectable!(IconButton);
selectable!(StatusItem);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_is_off_until_asked_for() {
        for (fill, expected) in [(false, false), (true, true)] {
            let button = Button::new("id", "Label").when(fill, Button::fill);
            assert_eq!(button.fill, expected, "fill={fill}");
        }
    }

    #[test]
    fn the_status_ring_sits_inside_the_pill() {
        let m = theme::metrics();
        let style = status_focus_ring(StyleRefinement::default());
        assert_eq!(style.border_color, Some(palette().accent));
        let shadows = style.box_shadow.as_deref().expect("one ring shadow");
        assert_eq!(shadows.len(), 1, "one ring shadow");
        let shadow = &shadows[0];
        assert!(shadow.inset, "the ring is drawn inside the pill");
        assert_eq!(f32::from(shadow.spread_radius), m.s2);
        assert_eq!(f32::from(shadow.blur_radius), 0.);
        assert_eq!(shadow.offset, point(px(0.), px(0.)));
        let plain = focus_ring(StyleRefinement::default());
        let plain = plain.box_shadow.as_deref().expect("one plain ring shadow");
        assert_eq!(plain.len(), 1, "one plain ring shadow");
        assert!(!plain[0].inset, "the plain ring spreads outward");
    }
}
