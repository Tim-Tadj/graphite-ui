//! A virtualised grid of thumbnails, decoded as they scroll into view, picked
//! with Ctrl and Shift click like the rows of a list.
use super::image::Image;
use super::paint::Fit;
use super::source::ImageSource;
use crate::scroll::{self, Handle, ScrollbarExt, ScrollbarStyle};
use crate::selection::RowSelection;
use crate::text;
use crate::theme::{self, palette};
use crate::typing::ContainerKeys;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, RenderOnce, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, canvas, div,
    px, uniform_list,
};
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;

const DEFAULT_SIZE: f32 = 120.;
const CAPTION: f32 = 16.;
const BAR: f32 = 2.;
/// Decoded thumbnails kept at once; the least recently shown are released.
const KEPT: usize = 400;
/// Thumbnails are decoded in steps of this many pixels, so that sizes share work.
const STEP: f32 = 64.;

pub enum GridEvent {
    SelectionChanged,
    /// Enter or a double click on a thumbnail.
    Activated(usize),
}

pub struct ThumbnailGridState {
    selection: RowSelection,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    width: f32,
    columns: usize,
    count: usize,
    /// One click activates, as a pane of pages to go to wants.
    single_click: bool,
    kept: VecDeque<(u64, u32, ImageSource)>,
}

impl EventEmitter<GridEvent> for ThumbnailGridState {}

impl ThumbnailGridState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            selection: RowSelection::default(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            width: 0.,
            columns: 1,
            count: 0,
            single_click: false,
            kept: VecDeque::new(),
        }
    }

    pub fn selection(&self) -> &RowSelection {
        &self.selection
    }

    pub fn set_selection(&mut self, rows: BTreeSet<usize>, cx: &mut Context<Self>) {
        self.selection.set(rows);
        cx.emit(GridEvent::SelectionChanged);
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Scrolls the row of thumbnail `ix` into view.
    pub fn scroll_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.scroll
            .scroll_to_item(ix / self.columns, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(GridEvent::SelectionChanged);
        cx.notify();
    }

    fn click(&mut self, ix: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        let visible: Vec<usize> = (0..self.count).collect();
        self.selection.click(ix, event, &visible, cx);
        self.changed(cx);
        if event.click_count() == 2 || (self.single_click && event.click_count() == 1) {
            cx.emit(GridEvent::Activated(ix));
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let visible: Vec<usize> = (0..self.count).collect();
        let current = self
            .selection
            .cursor()
            .or(self.selection.rows().first())
            .copied();
        if key == "enter" {
            if let Some(ix) = current {
                cx.emit(GridEvent::Activated(ix));
            }
            return;
        }
        let scroll_to = match target(key, current, self.columns, self.count) {
            Some(ix) if !modifiers.secondary(cx) => {
                self.selection.select(ix, modifiers.shift, false, &visible);
                Some(ix)
            }
            _ => self
                .selection
                .key(key, modifiers.shift, modifiers.secondary(cx), &visible)
                .flatten(),
        };
        if let Some(ix) = scroll_to {
            self.scroll
                .scroll_to_item(ix / self.columns, ScrollStrategy::Nearest);
        }
        self.changed(cx);
        cx.stop_propagation();
    }

    /// Notes that a thumbnail is on show, and releases the oldest beyond [`KEPT`].
    fn keep(&mut self, source: &ImageSource, edge: u32, cx: &mut Context<Self>) {
        let identity = source.identity();
        if let Some(at) = self
            .kept
            .iter()
            .position(|(known, size, _)| *known == identity && *size == edge)
        {
            self.kept.remove(at);
        }
        self.kept.push_back((identity, edge, source.clone()));
        while self.kept.len() > KEPT {
            if let Some((_, edge, old)) = self.kept.pop_front() {
                old.forget(edge, cx);
            }
        }
    }
}

/// Where an arrow, Home, End or page key takes the cursor; `None` for any other key.
fn target(key: &str, current: Option<usize>, columns: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let page = columns * 4;
    let Some(at) = current else {
        return matches!(
            key,
            "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
        )
        .then_some(0);
    };
    Some(match key {
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(last),
        "up" => at.saturating_sub(columns),
        "down" => (at + columns).min(last),
        "pageup" => at.saturating_sub(page),
        "pagedown" => (at + page).min(last),
        "home" => 0,
        "end" => last,
        _ => return None,
    })
}

/// How many tiles of `tile` pixels fit a row of `width` pixels, at least one.
fn columns_for(width: f32, tile: f32) -> usize {
    ((width / tile).floor() as usize).max(1)
}

/// One thumbnail: what to show, its caption and what is laid over it.
pub struct ThumbnailItem {
    source: Option<ImageSource>,
    caption: Option<SharedString>,
    overlay: Option<AnyElement>,
}

impl ThumbnailItem {
    pub fn new(source: impl Into<ImageSource>) -> Self {
        Self {
            source: Some(source.into()),
            ..Self::pending()
        }
    }

    /// A thumbnail whose picture is not made yet: a blank in its place.
    pub fn pending() -> Self {
        Self {
            source: None,
            caption: None,
            overlay: None,
        }
    }

    /// An element over the picture's square, such as a frame around the
    /// part on show; position it with `absolute`.
    pub fn overlay(mut self, overlay: impl IntoElement) -> Self {
        self.overlay = Some(overlay.into_any_element());
        self
    }

    pub fn caption(mut self, caption: impl Into<SharedString>) -> Self {
        self.caption = Some(caption.into());
        self
    }
}

type Items = Rc<dyn Fn(usize) -> ThumbnailItem>;

/// `count` thumbnails built on demand by `item(index)`. Only the rows in view
/// are built, and a picture is decoded when its thumbnail is first drawn.
#[derive(IntoElement)]
pub struct ThumbnailGrid {
    id: ElementId,
    state: Entity<ThumbnailGridState>,
    count: usize,
    item: Items,
    size: f32,
    fit: Fit,
    captions: bool,
    single_click: bool,
    scrollbar: ScrollbarStyle,
}

impl ScrollbarExt for ThumbnailGrid {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl ThumbnailGrid {
    pub fn new(
        id: impl Into<ElementId>,
        state: &Entity<ThumbnailGridState>,
        count: usize,
        item: impl Fn(usize) -> ThumbnailItem + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            count,
            item: Rc::new(item),
            size: DEFAULT_SIZE,
            fit: Fit::default(),
            captions: false,
            single_click: false,
            scrollbar: ScrollbarStyle::default(),
        }
    }

    /// The edge of each picture's square, in pixels.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// Room for each item's caption under its picture.
    pub fn captions(mut self) -> Self {
        self.captions = true;
        self
    }

    /// One click reports `GridEvent::Activated`, not only Enter and a double click.
    pub fn activate_on_click(mut self) -> Self {
        self.single_click = true;
        self
    }
}

impl RenderOnce for ThumbnailGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let Self {
            id,
            state,
            count,
            item,
            size,
            fit,
            captions,
            single_click,
            scrollbar,
        } = self;
        let pad = theme::metrics().s6;
        let tile = size + 2. * pad;
        let height = tile
            + if captions {
                CAPTION + theme::metrics().s4
            } else {
                0.
            };
        let edge = ((size * window.scale_factor() / STEP).ceil() * STEP) as u32;
        let (columns, scroll) = {
            let state = state.read(cx);
            (state.columns, state.scroll.clone())
        };
        state.update(cx, |state, _| {
            state.count = count;
            state.single_click = single_click;
            state.selection.retain(|ix| *ix < count);
        });
        let rows = count.div_ceil(columns);

        let measured = state.clone();
        let sizer = canvas(
            move |bounds, window, cx| {
                let width = f32::from(bounds.size.width) - 2. * theme::metrics().s8;
                let state = measured.clone();
                window.defer(cx, move |_, cx| {
                    state.update(cx, |state, cx| {
                        if (state.width - width).abs() > 0.5 {
                            state.width = width;
                            state.columns = columns_for(width, tile);
                            cx.notify();
                        }
                    })
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let rows_state = state.clone();
        let list = uniform_list((id.clone(), "rows"), rows, move |range, window, cx| {
            let active = focus_of(&rows_state, cx).is_focused(window);
            range
                .map(|row| {
                    let tiles = (row * columns..((row + 1) * columns).min(count)).map(|ix| {
                        let (selected, cursor) = {
                            let state = rows_state.read(cx);
                            (state.selection.contains(ix), state.selection.is_cursor(ix))
                        };
                        let thumb = item(ix);
                        let target = rows_state.clone();
                        let focus = focus_of(&rows_state, cx);
                        let picture = match thumb.source {
                            Some(source) => {
                                rows_state.update(cx, |state, cx| state.keep(&source, edge, cx));
                                Image::new(("image", ix), source)
                                    .thumbnail(edge)
                                    .fit(fit)
                                    .w(px(size))
                                    .h(px(size))
                                    .flex_none()
                                    .into_any_element()
                            }
                            None => div()
                                .size(px(size))
                                .flex_none()
                                .rounded(px(theme::metrics().radius))
                                .bg(p.hover)
                                .into_any_element(),
                        };
                        let overlay = thumb.overlay.map(|overlay| {
                            div()
                                .absolute()
                                .left(px(pad))
                                .top(px(pad))
                                .size(px(size))
                                .child(overlay)
                        });
                        let fill = match (selected, active) {
                            (true, true) => Some(p.row_selected),
                            (true, false) => Some(p.row_inactive),
                            _ => None,
                        };
                        div()
                            .id(("tile", ix))
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .w(px(tile))
                            .h(px(height))
                            .p(px(pad))
                            .gap(px(theme::metrics().s4))
                            .rounded(px(theme::metrics().radius))
                            .aria_selected(selected)
                            .when_some(fill, |tile, fill| tile.bg(fill))
                            .when(!selected, |tile| tile.hover(|style| style.bg(p.hover)))
                            .child(picture)
                            .children(overlay)
                            .when_some(thumb.caption.filter(|_| captions), |tile, caption| {
                                tile.child(text::small(caption).w(px(size)).text_center())
                            })
                            .when(selected, |tile| {
                                tile.child(
                                    div()
                                        .absolute()
                                        .left(px(pad))
                                        .right(px(pad))
                                        .bottom_0()
                                        .h(px(BAR))
                                        .bg(if active { p.accent } else { p.faint }),
                                )
                            })
                            .when(cursor && active, |tile| {
                                tile.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(theme::metrics().radius))
                                        .border_1()
                                        .border_color(p.accent),
                                )
                            })
                            .on_click(move |event, window, cx| {
                                cx.stop_propagation();
                                window.focus(&focus, cx);
                                target.update(cx, |state, cx| state.click(ix, event, cx));
                            })
                            .into_any_element()
                    });
                    div()
                        .flex()
                        .h(px(height))
                        .px(px(theme::metrics().s8))
                        .children(tiles)
                        .into_any_element()
                })
                .collect::<Vec<AnyElement>>()
        })
        .track_scroll(&scroll)
        .size_full();

        let keys = state.clone();
        let clear = state.clone();
        let focus = state.read(cx).focus.clone();
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_h_0()
            .track_focus(&focus)
            .on_container_key(move |event, _, cx| keys.update(cx, |state, cx| state.key(event, cx)))
            .on_click(move |_, _, cx| {
                clear.update(cx, |state, cx| {
                    if !state.selection.is_empty() {
                        state.selection.clear();
                        state.changed(cx);
                    }
                })
            })
            .child(scroll::frame(
                "frame",
                scrollbar,
                div().relative().size_full().child(sizer).child(list),
                Some(Handle::new(&scroll)),
                None,
            ))
    }
}

fn focus_of(state: &Entity<ThumbnailGridState>, cx: &App) -> FocusHandle {
    state.read(cx).focus.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        AppContext, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput,
        RenderImage, TestAppContext, point,
    };
    use image::{Frame, RgbaImage};

    #[test]
    fn columns_fill_the_width() {
        for (width, columns) in [(0., 1), (100., 1), (264., 2), (1000., 7)] {
            assert_eq!(columns_for(width, 132.), columns, "{width}");
        }
    }

    #[test]
    fn keys_move_the_cursor_by_cell_and_row() {
        for (key, current, expected) in [
            ("right", Some(0), Some(1)),
            ("right", Some(9), Some(9)),
            ("left", Some(0), Some(0)),
            ("down", Some(2), Some(5)),
            ("down", Some(8), Some(9)),
            ("up", Some(1), Some(0)),
            ("end", Some(0), Some(9)),
            ("home", Some(7), Some(0)),
            ("pagedown", Some(0), Some(9)),
            ("down", None, Some(0)),
            ("x", Some(1), None),
        ] {
            assert_eq!(
                target(key, current, 3, 10),
                expected,
                "{key} from {current:?}"
            );
        }
        assert_eq!(target("down", Some(0), 3, 0), None);
    }

    struct Host(Entity<ThumbnailGridState>, bool);

    impl gpui_kit::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picture = RenderImage::new(vec![Frame::new(RgbaImage::new(8, 8))]);
            let source = ImageSource::render(std::sync::Arc::new(picture));
            let grid = ThumbnailGrid::new("grid", &self.0, 2_000, move |ix| match ix {
                1 => ThumbnailItem::pending().overlay(div()),
                _ => ThumbnailItem::new(source.clone()),
            });
            let grid = if self.1 {
                grid.activate_on_click()
            } else {
                grid
            };
            div().size_full().flex().flex_col().child(grid.size(72.))
        }
    }

    #[gpui_kit::test]
    fn clicks_pick_thumbnails_like_rows(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(ThumbnailGridState::new), false));
        let state = host.read_with(cx, |host, _| host.0.clone());
        let activated = std::rc::Rc::new(std::cell::Cell::new(None));
        let seen = activated.clone();
        cx.update(|_, cx| {
            cx.subscribe(&state, move |_, event: &GridEvent, _| {
                if let GridEvent::Activated(ix) = event {
                    seen.set(Some(*ix));
                }
            })
            .detach();
        });
        let draw = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx))
        };
        draw(cx);
        draw(cx);
        let tile = 72. + 2. * theme::metrics().s6;
        let click = |cx: &mut gpui_kit::VisualTestContext, ix: usize, modifiers: Modifiers| {
            let columns = state.read_with(cx, |state, _| state.columns);
            let position = point(
                px(theme::metrics().s8 + tile * (ix % columns) as f32 + 30.),
                px(tile * (ix / columns) as f32 + 30.),
            );
            let (button, click_count) = (MouseButton::Left, 1);
            let down = MouseDownEvent {
                button,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            };
            let up = MouseUpEvent {
                button,
                position,
                modifiers,
                click_count,
            };
            cx.update(|window, cx| {
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            });
            draw(cx);
            state.read_with(cx, |state, _| {
                state.selection.rows().iter().copied().collect::<Vec<_>>()
            })
        };
        let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let shift = Modifiers::shift();
        assert!(
            state.read_with(cx, |state, _| state.columns) > 3,
            "the width was measured"
        );
        assert_eq!(click(cx, 0, Modifiers::default()), [0]);
        assert_eq!(click(cx, 2, ctrl), [0, 2]);
        assert_eq!(click(cx, 4, shift), [2, 3, 4]);
        assert_eq!(activated.get(), None, "one click only selects");
        host.update(cx, |host, cx| {
            host.1 = true;
            cx.notify();
        });
        draw(cx);
        assert_eq!(click(cx, 1, Modifiers::default()), [1]);
        assert_eq!(activated.get(), Some(1), "one click activates when asked");
        state.update(cx, |state, cx| state.scroll_to(1_999, cx));
        draw(cx);
        draw(cx);
        let offset = state.read_with(cx, |state, _| state.scroll.0.borrow().base_handle.offset());
        assert!(offset.y < px(0.), "the last row was scrolled to");
    }
}
