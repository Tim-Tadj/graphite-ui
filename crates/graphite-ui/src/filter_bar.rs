//! A filter bar: a search field, the filters in force as removable chips, a
//! menu to add one and the count of rows that pass.
use crate::field::search_field;
use crate::icons::{Glyph, icon, icon_at};
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
use crate::{Menu, MenuButton};
use gpui_kit::ElementId;
use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::IconNamed;
use gpui_kit::component::ThemeStyled;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Entity, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use std::rc::Rc;

type Remove = Rc<dyn Fn(&mut Window, &mut App)>;
type Build = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

/// A row of filters over a list or table. Chips take focus in Tab order;
/// Backspace or Delete on one removes it, as does its cross.
#[derive(IntoElement)]
pub struct FilterBar {
    id: ElementId,
    field: Option<Entity<InputState>>,
    chips: Vec<(Option<SharedString>, SharedString, Remove)>,
    add: Option<Build>,
    count: Option<SharedString>,
}

impl FilterBar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            field: None,
            chips: Vec::new(),
            add: None,
            count: None,
        }
    }
    /// The search field, which fills the spare width.
    pub fn field(mut self, state: &Entity<InputState>) -> Self {
        self.field = Some(state.clone());
        self
    }
    /// A filter in force, such as `Status: Open`; `on_remove` drops it.
    pub fn chip(
        mut self,
        label: impl Into<SharedString>,
        on_remove: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.chips.push((None, label.into(), Rc::new(on_remove)));
        self
    }
    /// A filter in force whose value carries a glyph, such as a markup type.
    pub fn chip_with_icon(
        mut self,
        label: impl Into<SharedString>,
        glyph: impl IconNamed,
        on_remove: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.chips
            .push((Some(glyph.path()), label.into(), Rc::new(on_remove)));
        self
    }
    /// The menu of the filters that can be added, built each time it opens.
    pub fn add_menu(mut self, build: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.add = Some(Rc::new(build));
        self
    }
    /// How many rows pass, such as `12/240`, at the end of the bar.
    pub fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = Some(count.into());
        self
    }
}

impl RenderOnce for FilterBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let m = theme::metrics();
        let typed = self
            .field
            .as_ref()
            .is_some_and(|field| !field.read(cx).value().is_empty());
        let active = typed || !self.chips.is_empty();
        let id = self.id.clone();
        let chips: Vec<_> = self
            .chips
            .into_iter()
            .enumerate()
            .map(|(at, (glyph, label, remove))| {
                let focus = window
                    .use_keyed_state((id.clone(), format!("chip-{at}")), cx, |_, cx| {
                        cx.focus_handle().tab_stop(true)
                    })
                    .read(cx)
                    .clone();
                let lit = focus.is_focused(window) && window.last_input_was_keyboard();
                let (by_key, by_click) = (remove.clone(), remove);
                text::row()
                    .id((id.clone(), format!("chip-{at}")))
                    .role(Role::ListItem)
                    .aria_label(label.clone())
                    .track_focus(&focus)
                    .flex_none()
                    .max_w_full()
                    .h(px(m.tag_chip))
                    .pl(px(m.s6))
                    .rounded(px(m.s4))
                    .border_1()
                    .border_color(p.border_strong)
                    .bg(p.surface)
                    .when(lit, |this| this.focus_ring_style(window, cx))
                    .on_key_down(move |event, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "backspace" | "delete") {
                            cx.stop_propagation();
                            by_key(window, cx);
                        }
                    })
                    .children(glyph.map(|path| icon_at(path, m.icon_sm).text_color(p.text)))
                    .child(text::small(label.clone()).text_color(p.text).truncate())
                    .child(
                        BaseButton::new((id.clone(), format!("remove-{at}")))
                            .tab_stop(false)
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(m.tag_chip - 2.))
                            .rounded(px(m.s2))
                            .text_color(p.faint)
                            .accessibility_label(Text::RemoveFilter.fill(&[("filter", &label)]))
                            .hover(|style| style.text_color(p.text))
                            .on_click(move |_, window, cx| by_click(window, cx))
                            .child(icon(Glyph::Close, m.tag_remove)),
                    )
            })
            .collect();
        text::row()
            .id(self.id.clone())
            .role(Role::Group)
            .aria_label(Text::Filters.get())
            .flex_wrap()
            .w_full()
            .min_w_0()
            .gap(px(m.s4))
            .child(icon(Glyph::Filter, m.icon_sm).text_color(if active {
                p.accent
            } else {
                p.faint
            }))
            .children(self.field.map(|field| {
                div()
                    .flex_1()
                    .min_w(px(m.tag_entry_min))
                    .child(search_field(&field))
            }))
            .children(chips)
            .children(self.add.map(|build| {
                MenuButton::icon_only((self.id.clone(), "add"), Glyph::Add, Text::AddFilter.get())
                    .ghost()
                    .small()
                    .menu(move |window, cx| build(window, cx))
            }))
            .children(self.count.map(|count| text::small(count).flex_none()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Context, Render, TestAppContext, div};
    use std::cell::RefCell;

    struct Bar {
        removed: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let drop = |name: &'static str, removed: &Rc<RefCell<Vec<&'static str>>>| {
                let removed = removed.clone();
                move |_: &mut Window, _: &mut App| removed.borrow_mut().push(name)
            };
            div().child(
                FilterBar::new("filters")
                    .chip("Status: Open", drop("status", &self.removed))
                    .chip_with_icon("Layer: A-WALL", Glyph::Layers, drop("layer", &self.removed))
                    .count("2/240"),
            )
        }
    }

    #[test]
    fn an_icon_chip_stores_its_glyph_and_a_plain_chip_none() {
        let bar = FilterBar::new("filters")
            .chip("Status: Open", |_, _| {})
            .chip_with_icon("Type: Area", Glyph::Chart, |_, _| {});
        let stored: Vec<(Option<SharedString>, SharedString)> = bar
            .chips
            .iter()
            .map(|(glyph, label, _)| (glyph.clone(), label.clone()))
            .collect();
        assert_eq!(
            stored,
            [
                (None, SharedString::from("Status: Open")),
                (Some(Glyph::Chart.path()), SharedString::from("Type: Area")),
            ],
            "the glyph rides before its label"
        );
    }

    #[gpui_kit::test]
    fn backspace_and_delete_remove_the_focused_chip(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let removed = Rc::new(RefCell::new(Vec::new()));
        let seen = removed.clone();
        let (_, cx) = cx.add_window_view(|_, _| Bar { removed: seen });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // Tab is `focus_next` here, as in the Kit's own tests: it walks the tab stops.
        for (key, expected) in [
            ("backspace", &["status"][..]),
            ("delete", &["status", "layer"]),
        ] {
            cx.update(|window, cx| window.focus_next(cx));
            cx.simulate_keystrokes(key);
            assert_eq!(*removed.borrow(), expected, "Tab then {key}");
        }
    }
}
