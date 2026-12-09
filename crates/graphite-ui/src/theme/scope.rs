//! Regional and per-window themes.
//!
//! A scope resolves its spec once and puts it in the theme slot while its
//! children are built, and again around their layout, prepaint and paint, when
//! components render and paint. The Kit theme, rem size and font family are
//! swapped with it, so Kit parts inside follow too.
use super::{ACTIVE, Active, ThemeSpec, is_dark, kit_rem, project, spec};
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::component::theme::{Theme, ThemeMode, ThemeTokens};
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, Element, ElementId, Empty, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Refineable, Render, Stateful,
    StyleRefinement, Styled, TextStyleRefinement, Window, px,
};
use std::rc::Rc;

fn with_active<R>(active: &Rc<Active>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Rc<Active>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(outer) = self.0.take() {
                ACTIVE.with(|slot| *slot.borrow_mut() = outer);
            }
        }
    }
    let _restore = Restore(Some(ACTIVE.with(|slot| slot.replace(active.clone()))));
    f()
}

fn resolve(edit: impl FnOnce(&mut ThemeSpec)) -> Rc<Active> {
    let mut spec = spec();
    edit(&mut spec);
    Rc::new(Active::resolve(spec, is_dark()))
}

/// Run `f` with the theme in force changed by `edit`, as [`scope`] does.
#[cfg(test)]
pub(super) fn layered<R>(edit: impl FnOnce(&mut ThemeSpec), f: impl FnOnce() -> R) -> R {
    with_active(&resolve(edit), f)
}

/// The element `build` returns, themed by the spec in force changed by `edit`:
/// palette, metrics, typography, density, scale, contrast or component
/// tokens. Build the children inside `build`; scopes nest.
pub fn scope<E: IntoElement>(
    edit: impl FnOnce(&mut ThemeSpec),
    build: impl FnOnce() -> E,
) -> Scoped {
    let active = resolve(edit);
    let child = with_active(&active, || build().into_any_element());
    Scoped {
        active,
        child,
        kit: None,
    }
}

/// A subtree drawn under its own theme; made by [`scope`].
pub struct Scoped {
    active: Rc<Active>,
    child: AnyElement,
    /// The Kit theme for the subtree, while the global one is swapped out.
    kit: Option<Theme>,
}

impl Scoped {
    fn enter<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut AnyElement, &mut Window, &mut App) -> R,
    ) -> R {
        let Self { active, child, kit } = self;
        let kit = kit.get_or_insert_with(|| {
            let mut theme = Theme::global(cx).clone();
            project(&mut theme, active);
            theme.mode = if active.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            };
            theme.tokens = ThemeTokens::from(&theme.colors);
            theme
        });
        std::mem::swap(Theme::global_mut(cx), kit);
        let text = TextStyleRefinement {
            font_family: Some(active.ui_family.clone()),
            ..Default::default()
        };
        let rem = px(kit_rem(&active.typography));
        let result = with_active(active, || {
            window.with_rem_size(Some(rem), |window| {
                window.with_text_style(Some(text), |window| f(child, window, cx))
            })
        });
        std::mem::swap(Theme::global_mut(cx), kit);
        result
    }
}

impl IntoElement for Scoped {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scoped {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = self.enter(window, cx, |child, window, cx| {
            child.request_layout(window, cx)
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.enter(window, cx, |child, window, cx| {
            child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.enter(window, cx, |child, window, cx| child.paint(window, cx));
    }
}

/// A window's own change to the theme, wrapped around its whole root,
/// dialogs, sheets and notifications included.
#[derive(Default)]
struct WindowTheme(Option<Edit>);

type Edit = Rc<dyn Fn(&mut ThemeSpec)>;

impl Render for WindowTheme {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl RootPlugin for WindowTheme {
    /// The Kit styles the root surface from the global theme before this runs.
    fn style(&self, surface: &mut Stateful<Div>, _: &mut Window, _: &mut App) {
        if let Some(edit) = &self.0 {
            let a = resolve(|spec| edit(spec));
            surface.style().refine(
                &StyleRefinement::default()
                    .font_family(a.ui_family.clone())
                    .bg(a.palette.surface)
                    .text_color(a.palette.text),
            );
        }
    }

    fn decorate(
        &self,
        surface: AnyElement,
        _: &Root,
        _: &mut Window,
        _: &mut App,
    ) -> impl IntoElement {
        match &self.0 {
            Some(edit) => scope(|spec| edit(spec), || surface).into_any_element(),
            None => surface,
        }
    }
}

pub(crate) fn init(cx: &mut App) {
    Root::register_plugin::<WindowTheme>(cx, |_, _| WindowTheme::default());
}

fn update_window(window: &mut Window, cx: &mut App, edit: Option<Edit>) {
    let plugin = window
        .root::<Root>()
        .flatten()
        .and_then(|root| root.read(cx).plugin::<WindowTheme>());
    if let Some(plugin) = plugin {
        plugin.update(cx, |theme, cx| {
            theme.0 = edit;
            cx.notify();
        });
    }
}

/// Give `window` its own theme: `edit` changes the global theme for it, and
/// keeps doing so as the global theme changes.
pub fn set_window(window: &mut Window, cx: &mut App, edit: impl Fn(&mut ThemeSpec) + 'static) {
    update_window(window, cx, Some(Rc::new(edit)));
}

/// Let `window` follow the global theme again.
pub fn clear_window(window: &mut Window, cx: &mut App) {
    update_window(window, cx, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Density, metrics};
    use gpui_kit::{
        AppContext as _, ParentElement, RenderOnce, TestAppContext, VisualTestContext, div,
    };
    use std::cell::Cell;

    type Seen = Rc<Cell<(f32, Pixels)>>;

    /// Reads the theme while it renders, which is after its parent returns.
    #[derive(IntoElement)]
    struct Probe(Seen);

    impl RenderOnce for Probe {
        fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
            self.0.set((metrics().control, Theme::global(cx).radius));
            div()
        }
    }

    struct Page([Seen; 2]);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let inner = self.0[1].clone();
            let compact = |s: &mut ThemeSpec| {
                s.density = Density::Compact;
                s.metrics.radius = 9.;
            };
            div()
                .child(Probe(self.0[0].clone()))
                .child(scope(compact, || Probe(inner)))
        }
    }

    #[gpui_kit::test]
    fn scopes_reach_rendered_children_and_windows(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let seen: [Seen; 2] = Default::default();
        let probes = seen.clone();
        let window = cx.add_window(|window, cx| {
            let page = cx.new(|_| Page(probes));
            Root::new(page, window, cx)
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let read = || seen.each_ref().map(|seen| seen.get());
        for (name, radius, expected) in [
            ("global", None, [(28., px(5.)), (24., px(9.))]),
            ("window", Some(7.), [(28., px(7.)), (24., px(9.))]),
            ("cleared", None, [(28., px(5.)), (24., px(9.))]),
        ] {
            cx.update(|window, cx| match radius {
                Some(radius) => set_window(window, cx, move |s| s.metrics.radius = radius),
                None => clear_window(window, cx),
            });
            cx.run_until_parked();
            assert_eq!(read(), expected, "{name}");
        }
    }
}
