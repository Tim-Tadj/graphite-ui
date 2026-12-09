//! Files dropped from the desktop: [`FileDrop::on_file_drop`] makes any element
//! a target, and [`DropZone`] is the labelled target for a page. A target
//! tints while files are over it, in the danger tone when none would be
//! accepted, and reports only the accepted paths.
use crate::button::Button;
use crate::icons::{Glyph, icon_at};
use crate::paths::{FileTypes, PickKind, PickOptions, pick_path};
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::component::IconNamed;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, ElementId, ExternalPaths, Hsla, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, px,
};
use std::path::PathBuf;
use std::rc::Rc;

type Dropped = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// What a drop target shows while files are dragged over the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropState {
    Over,
    /// Nothing the target accepts.
    Rejected,
}

impl DropState {
    fn colours(self) -> (Hsla, Hsla) {
        let p = palette();
        match self {
            DropState::Over => (p.selected, p.accent),
            DropState::Rejected => (p.danger.tint, p.danger.solid),
        }
    }
}

pub trait FileDrop: InteractiveElement + Sized {
    /// Calls `f` with the dropped paths `types` accepts, when there are any.
    /// The element tints while files are over it; give it a border to see the
    /// border change colour too.
    fn on_file_drop(
        self,
        types: FileTypes,
        f: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static,
    ) -> Self {
        let hovering = types.clone();
        self.drag_over::<ExternalPaths>(move |style, dragged, _, _| {
            let accepted = dragged.paths().iter().any(|path| hovering.accepts(path));
            let (fill, border) = if accepted {
                DropState::Over
            } else {
                DropState::Rejected
            }
            .colours();
            style.bg(fill).border_color(border)
        })
        .on_drop::<ExternalPaths>(move |dropped, window, cx| {
            let accepted = types.retain(dropped.paths().iter().cloned());
            if !accepted.is_empty() {
                f(accepted, window, cx);
            }
        })
    }
}

impl<E: InteractiveElement> FileDrop for E {}

/// A bordered target that says what it takes. With [`Self::browse`] it also
/// holds a button that opens the file dialog, for keyboard users.
#[derive(IntoElement)]
pub struct DropZone {
    id: ElementId,
    label: SharedString,
    types: FileTypes,
    glyph: SharedString,
    state: Option<DropState>,
    browse: bool,
    on_drop: Option<Dropped>,
}

impl DropZone {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            label: Text::DropFiles.get(),
            types: FileTypes::any(),
            glyph: Glyph::Upload.path(),
            state: None,
            browse: false,
            on_drop: None,
        }
    }
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }
    pub fn types(mut self, types: FileTypes) -> Self {
        self.types = types;
        self
    }
    pub fn glyph(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = glyph.path();
        self
    }
    /// Shows `state` whatever is dragged, for a zone the application drives
    /// itself, such as one that lights up while a drag is over its window.
    pub fn state(mut self, state: impl Into<Option<DropState>>) -> Self {
        self.state = state.into();
        self
    }
    /// Adds a button that picks files of the zone's types and reports them as a drop does.
    pub fn browse(mut self) -> Self {
        self.browse = true;
        self
    }
    pub fn on_drop(mut self, f: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for DropZone {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let shown = self.state.map(DropState::colours);
        let hint = (!self.types.is_any())
            .then(|| Text::DropTypes.fill(&[("types", &self.types.summary())]));
        let (types, on_drop) = (self.types.clone(), self.on_drop.clone());
        let browse = self.browse.then(|| {
            let (types, on_drop) = (types.clone(), on_drop.clone());
            Button::new((self.id.clone(), "browse"), Text::Browse.get()).on_click(
                move |_, window, cx| {
                    let (handle, on_drop) = (window.window_handle(), on_drop.clone());
                    let options = PickOptions::new().types(types.clone());
                    pick_path(PickKind::Files, options, cx, move |paths, cx| {
                        if let Some(f) = on_drop {
                            cx.update_window(handle, |_, window, cx| f(paths, window, cx))
                                .ok();
                        }
                    });
                },
            )
        });
        text::column()
            .id(self.id)
            .w_full()
            .role(Role::Group)
            .aria_label(self.label.clone())
            .items_center()
            .justify_center()
            .gap(px(m.s4))
            .p(px(m.s16))
            .rounded(px(m.panel_radius))
            .border_1()
            .border_dashed()
            .border_color(shown.map_or(p.border_strong, |(_, border)| border))
            .bg(shown.map_or(p.sunken, |(fill, _)| fill))
            .child(icon_at(self.glyph, m.icon_md).faint())
            .child(text::label(self.label))
            .children(hint.map(text::hint))
            .children(browse.map(|browse| text::row().pt(px(m.s4)).child(browse)))
            .when_some(on_drop, |this, f| {
                this.on_file_drop(types, move |p, w, c| f(p, w, c))
            })
    }
}
