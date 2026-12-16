//! Document tabs dragged from one window to another. GPUI keeps a drag in the
//! window it started in, which goes on getting the pointer outside itself, so
//! that window's shell follows the pointer across the screen: from its
//! window's position it finds the app's window under the pointer and has that
//! window's shell show where the tab would land. A tab let go outside its
//! window reaches the application as [`ShellEvent::DocumentDropped`]; moving
//! the document is the application's.
//!
//! [`ShellEvent::DocumentDropped`]: super::ShellEvent::DocumentDropped
use super::Shell;
use super::panel::ShellPanel;
use gpui_kit::base::dock::NodeId;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, Entity, Global, Pixels, Point, SharedString, WeakEntity,
};

/// Where a document tab dragged out of its window was let go.
#[derive(Clone)]
pub enum DocumentTarget {
    /// Over the window of `shell`: [`Shell::insert_document`] puts it at `slot`.
    Shell { shell: Entity<Shell>, slot: Slot },
    /// Over no window of the app, at this point of the screen.
    Screen(Point<Pixels>),
}

/// A place in a shell's document area: before tab `index` of a group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub(super) group: Option<NodeId>,
    index: usize,
}

impl Slot {
    /// Before tab `index` of the first group.
    pub fn new(index: usize) -> Self {
        Self { group: None, index }
    }

    pub(super) fn of(group: NodeId, index: usize) -> Self {
        Self {
            group: Some(group),
            index,
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    /// The slot `by` places further on, in the same group.
    pub fn offset(self, by: usize) -> Self {
        Self {
            index: self.index + by,
            ..self
        }
    }
}

/// The shells of the app's windows, the one last active first.
#[derive(Default)]
struct Shells(Vec<(WeakEntity<Shell>, AnyWindowHandle)>);
impl Global for Shells {}

pub(super) fn register(shell: WeakEntity<Shell>, window: AnyWindowHandle, cx: &mut App) {
    let shells = &mut cx.default_global::<Shells>().0;
    shells.retain(|(shell, _)| shell.upgrade().is_some());
    shells.insert(0, (shell, window));
}

/// `shell`'s window was activated, so it is in front of the others.
pub(super) fn raise(shell: &WeakEntity<Shell>, cx: &mut App) {
    let shells = &mut cx.default_global::<Shells>().0;
    if let Some(at) = shells.iter().position(|(known, _)| known == shell) {
        let entry = shells.remove(at);
        shells.insert(0, entry);
    }
}

/// The frontmost shown shell but `except` whose window holds the screen point
/// `screen`, and that point in its window. A window's position is in its own
/// display's logical pixels, so windows are compared in device pixels: `scale`
/// is that of the window `screen` is measured in.
pub(super) fn under(
    screen: Point<Pixels>,
    scale: f32,
    except: &WeakEntity<Shell>,
    cx: &mut App,
) -> Option<(Entity<Shell>, Point<Pixels>)> {
    let shells = cx.try_global::<Shells>()?.0.clone();
    let windows: Vec<_> = shells
        .into_iter()
        .filter(|(shell, _)| shell != except)
        .filter_map(|(shell, window)| {
            let shown = |_, window: &mut gpui_kit::Window, _: &mut App| {
                let bounds = window.bounds();
                let scale = window.scale_factor();
                let extent = gpui_kit::size(bounds.size.width * scale, bounds.size.height * scale);
                let device = Bounds::new(bounds.origin * scale, extent);
                window
                    .is_visible()
                    .then_some((device, bounds.origin, scale))
            };
            let found = window.update(cx, shown).ok()??;
            Some((shell.upgrade()?, found))
        })
        .collect();
    let device = screen * scale;
    let at = pick(windows.iter().map(|(_, (bounds, ..))| *bounds), device)?;
    let (shell, (_, origin, theirs)) = windows.into_iter().nth(at)?;
    Some((shell, device / theirs - origin))
}

/// The first of `windows`, front to back, that holds `screen`.
pub(super) fn pick(
    windows: impl IntoIterator<Item = Bounds<Pixels>>,
    screen: Point<Pixels>,
) -> Option<usize> {
    windows
        .into_iter()
        .position(|bounds| bounds.contains(&screen))
}

/// The slot among tabs drawn at `tabs`, in order, that a tab let go at `x`
/// takes: before the first whose middle is past it.
pub(super) fn slot(tabs: &[Bounds<Pixels>], x: Pixels) -> usize {
    tabs.iter().take_while(|tab| tab.center().x < x).count()
}

/// Another window's document tab over this shell, in window coordinates.
#[derive(Clone)]
pub(super) struct Hover {
    pub at: Point<Pixels>,
    pub title: SharedString,
}

/// Where a document group's strip was last drawn: each visible tab by its
/// panel index, and the whole row.
#[derive(Clone)]
pub(super) struct Strip {
    pub tabs: Vec<(usize, Bounds<Pixels>)>,
    pub row: Bounds<Pixels>,
}

/// Document tabs of this shell dragged outside its window: the one dragged,
/// or every picked one when it is part of a multi-selection.
pub(super) struct Tearing {
    pub panels: Vec<Entity<ShellPanel>>,
    /// The shell under the pointer, or none outside every window.
    pub over: Option<Entity<Shell>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn the_window_in_front_and_the_slot_past_each_middle_are_chosen() {
        let windows = [at(0., 0., 800., 600.), at(500., 0., 800., 600.)];
        // (screen point, the window found)
        for (x, y, found) in [
            (100., 100., Some(0)),
            (600., 100., Some(0)),
            (1200., 100., Some(1)),
            (1400., 100., None),
            (100., 700., None),
        ] {
            assert_eq!(pick(windows, point(px(x), px(y))), found, "({x}, {y})");
        }
        let tabs = [at(0., 0., 100., 30.), at(100., 0., 60., 30.)];
        // (pointer x, the slot it lands in)
        for (x, slot_at) in [
            (10., 0),
            (49., 0),
            (51., 1),
            (129., 1),
            (131., 2),
            (900., 2),
        ] {
            assert_eq!(slot(&tabs, px(x)), slot_at, "x {x}");
        }
    }
}
