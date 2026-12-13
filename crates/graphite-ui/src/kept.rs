//! A part of a view drawn as a cached view of its own, built again only when
//! the key of what it shows changes.
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, IntoElement, Render, StyleRefinement,
    Window, div,
};

type Build = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[cfg(test)]
thread_local!(static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// How many kept parts have been built on this thread.
#[cfg(test)]
pub(crate) fn builds() -> usize {
    BUILDS.with(std::cell::Cell::get)
}

struct Kept(Build);

impl Render for Kept {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        BUILDS.with(|builds| builds.set(builds.get() + 1));
        (self.0)(window, cx)
    }
}

/// One kept part. A cached view drawn again draws every cached view inside it
/// again, so a slot only saves work under views that are not cached.
pub(crate) struct KeptSlot<K> {
    key: Option<K>,
    view: Option<Entity<Kept>>,
}

impl<K> Default for KeptSlot<K> {
    fn default() -> Self {
        Self {
            key: None,
            view: None,
        }
    }
}

impl<K: PartialEq> KeptSlot<K> {
    /// The part for `key`: the cached view, laid out at `style`, while the key
    /// is the one last built; otherwise `build` drawn now, and cached from the
    /// next draw. `build`'s root must take the size `style` gives.
    pub fn element(
        &mut self,
        key: K,
        style: StyleRefinement,
        build: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
        cx: &mut App,
    ) -> AnyElement {
        let view = (self.view)
            .get_or_insert_with(|| cx.new(|_| Kept(Box::new(|_, _| div().into_any_element()))))
            .clone();
        if self.key.as_ref() == Some(&key) {
            return AnyView::from(view).cached(style).into_any_element();
        }
        view.update(cx, |kept, _| kept.0 = Box::new(build));
        self.key = Some(key);
        AnyView::from(view).into_any_element()
    }
}
