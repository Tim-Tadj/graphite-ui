//! The viewport's own overlays, in the library's tokens: an orientation
//! gizmo, a colour-ramp legend, a line of frame statistics and a badge while
//! frames are drawn on the CPU.
use crate::camera::Camera;
use crate::render::FrameStats;
use crate::scene::Legend;
use glam::Vec3;
use graphite_ui::gpui_kit::component::tooltip::Tooltip;
use graphite_ui::gpui_kit::{
    Div, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder, Rgba,
    StatefulInteractiveElement, Styled, canvas, div, point, px,
};
use graphite_ui::strings::Text;
use graphite_ui::text::{self, TextExt};
use graphite_ui::theme::{self, palette};
use graphite_ui::{Badge, Tone};
use graphite_ui_view::{CpuReason, ScaleBar, ZoomControl};

const GIZMO: f32 = 72.;
const GIZMO_ARM: f32 = 23.;
const GIZMO_TIP: f32 = 16.;
const GIZMO_TAIL: f32 = 6.;
const GIZMO_LINE: f32 = 2.;
const GIZMO_LABEL: f32 = 10.;
const CARD_FILL: f32 = 0.9;
const LEGEND_STEPS: usize = 48;
const LEGEND_STEP: f32 = 3.;
const LEGEND_BAR: f32 = 8.;

/// A floating card in a corner of the viewport.
fn card() -> Div {
    let p = palette();
    div()
        .absolute()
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

pub(crate) fn gizmo(camera: &Camera) -> Div {
    let p = palette();
    let [right, up, forward] = camera.basis().map(|axis| axis.as_vec3());
    let centre = GIZMO * 0.5;
    let colors = axis_colors();
    // Each end of each axis: where it is on screen, how far away, and its look.
    let mut ends: Vec<(f32, f32, f32, usize, bool)> = [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .enumerate()
        .flat_map(|(axis, direction)| [(axis, direction, true), (axis, -direction, false)])
        .map(|(axis, direction, positive)| {
            let x = centre + direction.dot(right) * GIZMO_ARM;
            let y = centre - direction.dot(up) * GIZMO_ARM;
            (x, y, direction.dot(forward), axis, positive)
        })
        .collect();
    ends.sort_by(|a, b| b.2.total_cmp(&a.2));
    let arms: Vec<(f32, f32, Hsla)> = ends
        .iter()
        .filter(|end| end.4)
        .map(|&(x, y, _, axis, _)| (x, y, colors[axis]))
        .collect();
    let lines = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            for (x, y, color) in arms {
                let mut line = PathBuilder::stroke(px(GIZMO_LINE));
                line.move_to(at(centre, centre));
                line.line_to(at(x, y));
                if let Ok(line) = line.build() {
                    window.paint_path(line, color);
                }
            }
        },
    )
    .absolute()
    .size_full();
    let tips = ends.into_iter().map(|(x, y, _, axis, positive)| {
        let size = if positive { GIZMO_TIP } else { GIZMO_TAIL };
        let tip = div()
            .absolute()
            .left(px(x - size * 0.5))
            .top(px(y - size * 0.5))
            .size(px(size))
            .rounded_full();
        if !positive {
            return tip.bg(colors[axis].opacity(0.45));
        }
        tip.bg(colors[axis])
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(GIZMO_LABEL))
            .line_height(px(GIZMO_LABEL))
            .font_weight(text::STRONG)
            .text_color(p.on_accent)
            .child(["X", "Y", "Z"][axis])
    });
    div()
        .absolute()
        .top(px(theme::metrics().s8))
        .right(px(theme::metrics().s8))
        .size(px(GIZMO))
        .rounded_full()
        .border_1()
        .border_color(p.border)
        .bg(p.surface.opacity(CARD_FILL))
        .child(lines)
        .children(tips)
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

pub(crate) fn cpu_badge(reason: CpuReason) -> impl IntoElement {
    let tip = Text::Viewport3dCpuTip.fill(&[("reason", &reason.describe())]);
    div()
        .id("viewport-backend")
        .absolute()
        .top(px(theme::metrics().s8))
        .left(px(theme::metrics().s8))
        .child(Badge::new(Text::Viewport3dCpu.get(), Tone::Warning).dot())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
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
        .bottom(px(theme::metrics().s8))
        .left(px(theme::metrics().s8))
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

fn stats_line(stats: &FrameStats) -> String {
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

pub(crate) fn stats(stats: &FrameStats) -> Div {
    card()
        .bottom(px(theme::metrics().s8))
        .right(px(theme::metrics().s8))
        .child(text::small(stats_line(stats)).tabular())
}

/// The zoom buttons in the top left corner; they take their own clicks.
pub(crate) fn zoom_control(control: ZoomControl) -> Div {
    div()
        .absolute()
        .top(px(theme::metrics().s8))
        .left(px(theme::metrics().s8))
        .occlude()
        .child(control)
}

/// The scale bar on a card at the bottom, in the middle.
pub(crate) fn scale_bar(bar: ScaleBar) -> Div {
    div()
        .absolute()
        .bottom(px(theme::metrics().s8))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(card().relative().child(bar))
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
