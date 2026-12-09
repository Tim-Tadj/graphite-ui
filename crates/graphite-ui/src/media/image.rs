//! A picture with the themed states of loading, failing and having nothing.
use super::paint::{self, Fit, Playback};
use super::source::{ImageSource, Loaded};
use crate::IconButton;
use crate::button::tooltip;
use crate::display::skeleton;
use crate::icons::{Glyph, icon};
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Div, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, Refineable,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window,
    canvas, div, px,
};

/// The edge of a picture's box when nothing says how big it is and it has not loaded.
const PLACEHOLDER: f32 = 96.;

enum Shown {
    Source(ImageSource),
    Loading,
    Failed(SharedString),
    Nothing,
}

/// A picture from a path, bytes, a URL or a decoded image. Size it like any
/// element: with only a width or a height it keeps its aspect ratio, and with
/// neither it takes the size of the picture, up to its container.
#[derive(IntoElement)]
pub struct Image {
    id: ElementId,
    shown: Shown,
    fit: Fit,
    radius: f32,
    aspect: Option<f32>,
    alt: Option<SharedString>,
    controls: bool,
    paused: bool,
    max_edge: u32,
    style: StyleRefinement,
}

impl Image {
    pub fn new(id: impl Into<ElementId>, source: impl Into<ImageSource>) -> Self {
        Self::with(id, Shown::Source(source.into()))
    }

    /// Shown while the application is still fetching the picture itself.
    pub fn loading(id: impl Into<ElementId>) -> Self {
        Self::with(id, Shown::Loading)
    }

    /// The failure state, with the reason in a tooltip.
    pub fn failed(id: impl Into<ElementId>, reason: impl Into<SharedString>) -> Self {
        Self::with(id, Shown::Failed(reason.into()))
    }

    /// The box of a picture there is none of yet.
    pub fn placeholder(id: impl Into<ElementId>) -> Self {
        Self::with(id, Shown::Nothing)
    }

    fn with(id: impl Into<ElementId>, shown: Shown) -> Self {
        Self {
            id: id.into(),
            shown,
            fit: Fit::default(),
            radius: theme::metrics().radius,
            aspect: None,
            alt: None,
            controls: false,
            paused: false,
            max_edge: 0,
            style: StyleRefinement::default(),
        }
    }

    /// How the picture fills a box of another shape; `Contain` by default.
    pub fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// Width over height of the box, for a picture that has not loaded yet.
    pub fn aspect_ratio(mut self, ratio: f32) -> Self {
        self.aspect = Some(ratio);
        self
    }

    /// What the picture shows, for assistive technology.
    pub fn alt(mut self, alt: impl Into<SharedString>) -> Self {
        self.alt = Some(alt.into());
        self
    }

    /// A play and pause button over an animated picture.
    pub fn controls(mut self) -> Self {
        self.controls = true;
        self
    }

    /// An animation starts on its first frame; reduced motion does this anyway.
    pub fn paused(mut self) -> Self {
        self.paused = true;
        self
    }

    /// Decode no larger than `edge` pixels on the long side, one frame only.
    pub(crate) fn thumbnail(mut self, edge: u32) -> Self {
        self.max_edge = edge;
        self
    }
}

impl Styled for Image {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

fn state_box(glyph: Glyph, caption: Option<&'static str>) -> Div {
    let p = palette();
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(theme::metrics().s4))
        .overflow_hidden()
        .bg(p.sunken)
        .text_color(p.faint)
        .child(icon(glyph, theme::metrics().icon_lg))
        .children(caption.map(|caption| text::small(caption).faint()))
}

impl RenderOnce for Image {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.clone();
        let loaded = match &self.shown {
            Shown::Source(source) => source.load(self.max_edge, window, cx),
            Shown::Loading => Loaded::Pending,
            Shown::Failed(reason) => Loaded::Failed(reason.clone()),
            Shown::Nothing => Loaded::Failed(SharedString::default()),
        };
        let (aspect, width) = match &loaded {
            Loaded::Ready(data) => {
                let size = data.size(0);
                let (w, h) = (size.width.0 as f32, size.height.0.max(1) as f32);
                (w / h, w)
            }
            _ => (1., PLACEHOLDER),
        };
        let sized = self.style.size.width.is_some() || self.style.size.height.is_some();
        let radius = px(self.radius);
        let mut frame = div().id(id.clone()).relative().overflow_hidden();
        frame.style().refine(&self.style);
        let frame = frame
            .rounded(radius)
            .role(Role::Image)
            .aspect_ratio(self.aspect.unwrap_or(aspect))
            .when(!sized, |frame| frame.w(px(width)).max_w_full())
            .when_some(self.alt.clone(), |frame, alt| frame.aria_label(alt));
        match loaded {
            Loaded::Pending => frame
                .child(div().absolute().inset_0().child(skeleton().size_full()))
                .into_any_element(),
            Loaded::Failed(reason) => {
                let (glyph, caption) = match self.shown {
                    Shown::Nothing => (Glyph::Image, None),
                    _ => (Glyph::Warning, Some("Can't load image")),
                };
                let caption = caption.filter(|_| self.max_edge == 0);
                tooltip(
                    frame.child(state_box(glyph, caption)),
                    Some(reason).filter(|reason| !reason.is_empty()),
                )
                .into_any_element()
            }
            Loaded::Ready(data) => {
                let playback =
                    window.use_keyed_state((id.clone(), "play"), cx, |_, _| Playback::default());
                if self.paused {
                    playback.update(cx, |playback, _| playback.start_paused());
                }
                let animated = data.frame_count() > 1;
                let (fit, clock) = (self.fit, playback.clone());
                let canvas = canvas(
                    move |bounds, window, cx| {
                        let frame = clock.update(cx, |clock, cx| clock.frame(&data, window, cx));
                        (bounds, frame, data)
                    },
                    move |_, (bounds, frame, data), window, _| {
                        paint::paint(window, bounds, fit, radius, &data, frame);
                    },
                );
                frame
                    .child(canvas.absolute().inset_0())
                    .when(self.controls && animated, |frame| {
                        frame.child(
                            div()
                                .absolute()
                                .left(px(theme::metrics().s4))
                                .bottom(px(theme::metrics().s4))
                                .child(
                                    play_button((id, "toggle").into(), &playback, cx).secondary(),
                                ),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

/// The button that plays or pauses `playback`.
pub(crate) fn play_button(id: ElementId, playback: &Entity<Playback>, cx: &App) -> IconButton {
    let (glyph, label) = if playback.read(cx).playing(cx) {
        (Glyph::Pause, "Pause")
    } else {
        (Glyph::Run, "Play")
    };
    let playback = playback.clone();
    IconButton::new(id, glyph, label)
        .small()
        .on_click(move |_, _, cx| {
            playback.update(cx, |playback, cx| {
                playback.toggle(cx);
                cx.notify();
            });
        })
}
