//! The viewport's own overlays, in the library's tokens: the orbit pivot,
//! a colour-ramp legend, a line of frame statistics and a badge while
//! frames are drawn on the CPU.
use crate::render::FrameStats;
use crate::scene::Legend;
use glam::DVec2;
use graphite_ui::gpui_kit::{
    Div, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels, Point, Rgba,
    SharedString, Styled, canvas, div, point, px,
};
use graphite_ui::strings::Text;
use graphite_ui::text::{self, TextExt};
use graphite_ui::theme::{self, palette};
use graphite_ui_view::{ScaleBar, ZoomControl};

const CARD_FILL: f32 = 0.9;
const LEGEND_STEPS: usize = 48;
const LEGEND_STEP: f32 = 3.;
const LEGEND_BAR: f32 = 8.;

/// A floating card over the viewport.
fn card() -> Div {
    let p = palette();
    div()
        .px(px(theme::metrics().s8))
        .py(px(theme::metrics().s4))
        .rounded(px(theme::metrics().radius))
        .border_1()
        .border_color(p.border)
        .bg(p.surface.opacity(CARD_FILL))
}

/// X, Y and Z in the danger, success and info tones.
pub fn axis_colors() -> [Hsla; 3] {
    let p = palette();
    [p.danger.solid, p.success.solid, p.info.solid]
}

/// A dot on the point an orbit turns about.
pub(crate) fn pivot_marker(at: Point<Pixels>) -> Div {
    let p = palette();
    let size = theme::metrics().s8;
    div()
        .absolute()
        .left(at.x - px(size / 2.))
        .top(at.y - px(size / 2.))
        .size(px(size))
        .rounded_full()
        .border_2()
        .border_color(p.surface)
        .bg(p.accent)
}

/// A value with about three significant digits.
pub(crate) fn short(value: f64) -> String {
    let digits = match value.abs() {
        v if v >= 100. => 0,
        v if v >= 10. => 1,
        _ => 2,
    };
    format!("{value:.digits$}")
}

pub(crate) fn legend(legend: &Legend) -> Div {
    let steps = (0..LEGEND_STEPS).map(|step| {
        let [r, g, b] = legend.ramp.color(step as f32 / (LEGEND_STEPS - 1) as f32);
        let color = Rgba {
            r: f32::from(r) / 255.,
            g: f32::from(g) / 255.,
            b: f32::from(b) / 255.,
            a: 1.,
        };
        div().flex_none().w(px(LEGEND_STEP)).h_full().bg(color)
    });
    let [low, high] = legend.range;
    card()
        .pb(px(theme::metrics().s6))
        .flex()
        .flex_col()
        .gap(px(theme::metrics().s4))
        .child(text::section_label(legend.title.to_string()))
        .child(
            div()
                .flex()
                .h(px(LEGEND_BAR))
                .rounded(px(theme::metrics().s2))
                .overflow_hidden()
                .children(steps),
        )
        .child(
            text::row()
                .child(text::small(short(low)).tabular())
                .child(text::spacer())
                .child(text::small(short(high)).tabular()),
        )
}

/// `1234567` as `1,234,567`.
fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() * 4 / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

pub(crate) fn stats_line(stats: &FrameStats) -> String {
    let plan = &stats.plan;
    let mut parts = vec![Text::Viewport3dPoints.fill(&[
        ("drawn", &grouped(stats.drawn)),
        ("points", &grouped(plan.points.elements)),
    ])];
    if plan.meshes.elements > 0 {
        let triangles = grouped(plan.meshes.elements);
        parts.push(Text::Viewport3dTriangles.fill(&[("count", &triangles)]));
    }
    if plan.deferred_cost > 0. {
        let share = format!("{:.0}", plan.share * 100.);
        parts.push(Text::Viewport3dPreview.fill(&[("share", &share)]));
    }
    parts.push(Text::Viewport3dMillis.fill(&[("ms", &format!("{:.1}", stats.total_ms))]));
    parts.join(" · ")
}

/// The zoom buttons; they take their own clicks.
pub(crate) fn zoom_control(control: ZoomControl) -> Div {
    div().occlude().child(control)
}

/// The scale bar on a card, with what it holds for, such as the focus depth
/// in perspective, below it so the card stays narrow.
pub(crate) fn scale_bar(bar: ScaleBar, note: Option<SharedString>) -> Div {
    let note = note.map(|note| text::small(note).muted());
    card()
        .flex()
        .flex_col()
        .items_center()
        .child(bar)
        .children(note)
}

/// The viewport's own overlays in its corners, in rows and columns so that
/// none covers another at any size: the statistics line shrinks and wraps
/// first, and the scale bar stands above the legend.
pub(crate) fn corners(
    top_left: Option<impl IntoElement>,
    legend: Option<impl IntoElement>,
    scale_bar: Option<impl IntoElement>,
    stats: Option<impl IntoElement>,
) -> Div {
    fn slot(name: &'static str, element: Option<impl IntoElement>) -> Option<Div> {
        element.map(|element| div().debug_selector(|| name.into()).child(element))
    }
    let gap = px(theme::metrics().s8);
    let row = || div().flex().flex_none().gap(gap);
    div()
        .absolute()
        .size_full()
        .p(gap)
        .flex()
        .flex_col()
        .justify_between()
        .child(
            row()
                .items_start()
                .children(slot("viewport-zoom", top_left)),
        )
        .child(
            row()
                .items_end()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .items_start()
                        .gap(px(theme::metrics().s4))
                        .children(slot("viewport-scale-bar", scale_bar))
                        .children(slot("viewport-legend", legend)),
                )
                .child(div().flex_1())
                .children(
                    slot("viewport-stats", stats).map(|stats| stats.flex_shrink(1.).min_w_0()),
                ),
        )
}

/// A readout on a card whose top left is at `at`.
pub(crate) fn label(at: Point<Pixels>, text: SharedString) -> Div {
    card()
        .absolute()
        .left(at.x + px(theme::metrics().s4))
        .top(at.y + px(theme::metrics().s4))
        .px(px(theme::metrics().s4))
        .py(px(theme::metrics().s2))
        .child(text::small(text).tabular())
}

/// A square on the point the pointer snaps to.
pub(crate) fn snap_marker(at: Point<Pixels>) -> Div {
    let size = theme::metrics().s8 + theme::metrics().s2;
    div()
        .absolute()
        .left(at.x - px(size / 2.))
        .top(at.y - px(size / 2.))
        .size(px(size))
        .border_2()
        .border_color(palette().accent)
}

/// A region being dragged, in logical pixels from the viewport's corner.
pub(crate) fn outline(points: Vec<DVec2>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let p = palette();
            let at = |v: &DVec2| bounds.origin + point(px(v.x as f32), px(v.y as f32));
            let fill = p.accent.opacity(0.15);
            for (mut path, color) in [
                (PathBuilder::fill(), fill),
                (PathBuilder::stroke(px(1.)), p.accent),
            ] {
                path.move_to(at(&points[0]));
                for corner in &points[1..] {
                    path.line_to(at(corner));
                }
                path.close();
                if let Ok(built) = path.build() {
                    window.paint_path(built, color);
                }
            }
        },
    )
    .absolute()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readouts_are_grouped_and_rounded() {
        for (count, expected) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (12_345_678, "12,345,678"),
        ] {
            assert_eq!(grouped(count), expected);
        }
        for (value, expected) in [
            (0.5, "0.50"),
            (-6.54321, "-6.54"),
            (42.25, "42.2"),
            (1234.5, "1234"),
        ] {
            assert_eq!(short(value), expected);
        }
        let mut frame = FrameStats {
            drawn: 412_331,
            total_ms: 11.42,
            ..FrameStats::default()
        };
        frame.plan.points.elements = 3_000_000;
        frame.plan.deferred_cost = 2_500_000.;
        frame.plan.share = 0.166;
        assert_eq!(
            stats_line(&frame),
            "412,331 of 3,000,000 points · preview 17% · 11.4 ms"
        );
        frame.plan.deferred_cost = 0.;
        frame.plan.meshes.elements = 2_048;
        assert_eq!(
            stats_line(&frame),
            "412,331 of 3,000,000 points · 2,048 triangles · 11.4 ms"
        );
    }
}
