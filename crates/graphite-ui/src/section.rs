//! Collapsible groups: a section header over its body, and an accordion of
//! sections that share one [`Expansion`].
use crate::button::focus_ring;
use crate::expansion::Expansion;
use crate::motion;
use crate::row::chevron;
use crate::status::count_badge;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, transparent_black,
};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Row,
    Band,
    Heading,
}

enum Open {
    Fixed,
    Given(bool),
    Own(bool),
}

type Toggled = Box<dyn Fn(&bool, &mut Window, &mut App)>;

/// A header (chevron, title, optional count, trailing actions) over the
/// children it shows while open. It keeps its own open state unless
/// [`Section::open`] hands that to the caller.
#[derive(IntoElement)]
pub struct Section {
    id: ElementId,
    title: SharedString,
    description: Option<SharedString>,
    count: Option<SharedString>,
    kind: Kind,
    open: Open,
    on_toggle: Option<Toggled>,
    actions: Vec<AnyElement>,
    body: Vec<AnyElement>,
}

impl Section {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
            count: None,
            kind: Kind::Row,
            open: Open::Own(true),
            on_toggle: None,
            actions: Vec::new(),
            body: Vec::new(),
        }
    }
    /// The sunken caption band that groups rows in a list.
    pub fn band(mut self) -> Self {
        self.kind = Kind::Band;
        self
    }
    /// A heading with room for a description, as a form section has.
    pub fn heading(mut self) -> Self {
        self.kind = Kind::Heading;
        self
    }
    pub fn description(mut self, description: Option<SharedString>) -> Self {
        self.description = description;
        self
    }
    pub fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = Some(count.into());
        self
    }
    /// A trailing action; its click does not toggle the section.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
    /// The caller owns the open state and changes it in [`Section::on_toggle`].
    pub fn open(mut self, open: bool) -> Self {
        self.open = Open::Given(open);
        self
    }
    /// The state a self-managing section starts in.
    pub fn default_open(mut self, open: bool) -> Self {
        self.open = Open::Own(open);
        self
    }
    /// Always open, with no chevron.
    pub fn fixed(mut self) -> Self {
        self.open = Open::Fixed;
        self
    }
    /// Runs with the state the section was toggled to.
    pub fn on_toggle(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(f));
        self
    }
}

/// The content shown while the section is open.
impl ParentElement for Section {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Section {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let own = match self.open {
            Open::Own(open) => Some(window.use_keyed_state(self.id.clone(), cx, |_, _| open)),
            _ => None,
        };
        let open = match (&self.open, &own) {
            (Open::Given(open), _) => *open,
            (_, Some(own)) => *own.read(cx),
            _ => true,
        };
        let collapsible = !matches!(self.open, Open::Fixed);
        let kind = self.kind;
        let title = match kind {
            Kind::Row => text::label(self.title.clone()),
            Kind::Band => text::section_label(self.title.clone()),
            Kind::Heading => text::heading(self.title.clone()),
        };
        let caption = text::column()
            .gap(px(theme::metrics().s2))
            .child(title)
            .children(self.description.map(text::hint));
        let content = |element: Div| {
            element
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(theme::metrics().s2))
                .map(|this| match kind {
                    Kind::Heading => this.items_start().py(px(theme::metrics().s8)),
                    _ => this.items_center().h_full(),
                })
        };
        let lead = match (kind, collapsible) {
            (_, true) => theme::metrics().s2,
            (Kind::Heading, false) => theme::metrics().s12,
            (_, false) => theme::metrics().s8,
        };
        let on_toggle = self.on_toggle;
        let label = if collapsible {
            BaseButton::new("toggle")
                .flex_1()
                .justify_start()
                .min_w_0()
                .h_full()
                .rounded(px(theme::metrics().s4))
                .border_1()
                .border_color(transparent_black())
                .accessibility_label(self.title)
                .aria_expanded(open)
                .focus_visible(focus_ring)
                .on_click(move |_, window, cx| {
                    if let Some(own) = &own {
                        own.update(cx, |open, cx| {
                            *open = !*open;
                            cx.notify();
                        });
                    }
                    if let Some(on_toggle) = &on_toggle {
                        on_toggle(&!open, window, cx);
                    }
                })
                .child(
                    content(div())
                        .child(chevron(open))
                        .child(caption)
                        .children(self.count.map(count_badge)),
                )
                .into_any_element()
        } else {
            content(div())
                .gap(px(theme::metrics().s8))
                .child(caption)
                .children(self.count.map(count_badge))
                .into_any_element()
        };
        let divided = match kind {
            Kind::Band => true,
            _ => open && !self.body.is_empty(),
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .pl(px(lead))
            .pr(px(if kind == Kind::Heading {
                theme::metrics().s12
            } else {
                theme::metrics().s6
            }))
            .gap(px(theme::metrics().s8))
            .map(|this| match kind {
                Kind::Row => this.h(px(theme::metrics().row)),
                Kind::Band => this.h(px(theme::metrics().section_band)).bg(p.sunken),
                Kind::Heading => this,
            })
            .when(divided, |this| this.border_b_1().border_color(p.border))
            .when(collapsible, |this| this.hover(|style| style.bg(p.hover)))
            .child(label)
            .when(!self.actions.is_empty(), |this| {
                this.child(
                    text::row()
                        .flex_none()
                        .gap(px(theme::metrics().s2))
                        .children(self.actions),
                )
            });
        // Counts openings after the first render, so each plays its entrance
        // and a section that starts open does not.
        let opened = window.use_keyed_state((self.id.clone(), "opened"), cx, |_, _| (open, 0usize));
        let (was_open, count) = *opened.read(cx);
        let count = if open && !was_open { count + 1 } else { count };
        if open != was_open {
            opened.update(cx, |state, _| *state = (open, count));
        }
        let body = (open && !self.body.is_empty()).then(|| {
            let body = text::column().w_full().children(self.body);
            match count {
                0 => body.into_any_element(),
                n => motion::present(
                    body,
                    (self.id.clone(), SharedString::from(n.to_string())),
                    motion::SECTION_RISE,
                    cx,
                ),
            }
        });
        text::column()
            .id(self.id)
            .flex_none()
            .w_full()
            .child(header)
            .children(body)
    }
}

type Changed<K> = Rc<dyn Fn(&Expansion<K>, &mut Window, &mut App)>;

/// Sections stacked under hairlines, one or several open at a time. It keeps
/// its own [`Expansion`] unless [`Accordion::expansion`] supplies one.
#[derive(IntoElement)]
pub struct Accordion<K: Ord + Clone + 'static> {
    id: ElementId,
    panels: Vec<(K, Section)>,
    single: bool,
    given: Option<Expansion<K>>,
    initial: Expansion<K>,
    on_change: Option<Changed<K>>,
}

impl<K: Ord + Clone + 'static> Accordion<K> {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            panels: Vec::new(),
            single: false,
            given: None,
            initial: Expansion::default(),
            on_change: None,
        }
    }
    /// Opening one panel closes the others.
    pub fn single(mut self) -> Self {
        self.single = true;
        self
    }
    pub fn panel(mut self, key: K, section: Section) -> Self {
        self.panels.push((key, section));
        self
    }
    /// The caller owns the open panels and replaces them in [`Accordion::on_change`].
    pub fn expansion(mut self, expansion: &Expansion<K>) -> Self {
        self.given = Some(expansion.clone());
        self
    }
    /// The panels a self-managing accordion starts with open.
    pub fn default_open(mut self, keys: impl IntoIterator<Item = K>) -> Self {
        self.initial = keys.into_iter().collect();
        self
    }
    /// Runs with the open panels after a toggle.
    pub fn on_change(mut self, f: impl Fn(&Expansion<K>, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl<K: Ord + Clone + 'static> RenderOnce for Accordion<K> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let initial = self.initial;
        let own = self
            .given
            .is_none()
            .then(|| window.use_keyed_state(self.id.clone(), cx, |_, _| initial));
        let expansion = match (self.given, &own) {
            (Some(given), _) => given,
            (None, Some(own)) => own.read(cx).clone(),
            (None, None) => Expansion::default(),
        };
        let (single, on_change) = (self.single, self.on_change);
        let panels = self
            .panels
            .into_iter()
            .enumerate()
            .map(|(index, (key, section))| {
                let (own, on_change, current) = (own.clone(), on_change.clone(), expansion.clone());
                let open = expansion.is_open(&key);
                div()
                    .when(index > 0, |this| {
                        this.border_t_1().border_color(palette().border)
                    })
                    .child(section.open(open).on_toggle(move |open, window, cx| {
                        let mut next = current.clone();
                        if single && *open {
                            next.open_only(key.clone());
                        } else {
                            next.set(key.clone(), *open);
                        }
                        if let Some(own) = &own {
                            own.update(cx, |state, cx| {
                                *state = next.clone();
                                cx.notify();
                            });
                        }
                        if let Some(on_change) = &on_change {
                            on_change(&next, window, cx);
                        }
                    }))
            });
        text::column()
            .id(self.id)
            .flex_none()
            .w_full()
            .children(panels)
    }
}
