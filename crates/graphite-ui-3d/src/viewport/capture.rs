use super::*;
use crate::grid::{self};
use crate::plan::PlanView;
use crate::render::{Cancel, RenderSettings};
use crate::snapshot::{self, Overlays, Snapshot, SnapshotContent};
use crate::solid::Cap;
use glam::{DVec2, Vec2};
use graphite_ui::gpui_kit::App;
use graphite_ui::theme::palette;
use graphite_ui_view::{Job, PlanMode, ScaleBar, SnapshotOptions, ViewInfo};
use std::sync::Arc;

impl Viewport3d {
    /// An image of the view drawn in full, at any size: the frame alone, or
    /// with the legend, scale bar and view cube drawn in. Elements
    /// laid over the viewport by the application are not included.
    pub fn snapshot(
        &self,
        options: &SnapshotOptions,
        content: SnapshotContent,
        cx: &App,
    ) -> Job<Snapshot> {
        let logical = self
            .extent
            .map_or(Vec2::new(800., 600.), |extent| extent.logical);
        let (width, height) = options
            .size
            .unwrap_or((logical.x.round() as u32, logical.y.round() as u32));
        let scale = options.scale.max(0.01) as f32;
        let device = |length: u32| ((length as f32 * scale).round() as u32).max(1);
        let (frame_width, frame_height) = (device(width), device(height));
        let view = PlanView::new(self.camera, frame_width, frame_height, scale);
        let mut scene = (*self.scene).clone();
        scene.set_selection(self.selection.clone());
        let (caps, missing) = self.caps.lookup(&self.wanted_caps());
        let built: Vec<Cap> = missing.into_iter().map(Cap::build).collect();
        let fresh = built.iter().flat_map(|cap| cap.layers.iter().cloned());
        let older = caps.iter().filter(|cap| {
            !built
                .iter()
                .any(|b| b.source.layer == cap.source.layer && b.source.index == cap.source.index)
        });
        for layer in older.flat_map(|cap| cap.layers.clone()).chain(fresh) {
            scene.push(layer);
        }
        if let Some(grid) = self.options.grid {
            let size = DVec2::new(f64::from(width), f64::from(height));
            let ink = rgb(palette().border_strong);
            for layer in grid.layers(&self.camera, size, ink, self.background, grid::level) {
                scene.push(layer);
            }
        }
        let budgets = self
            .budget
            .budgets(&self.pacer, PlanMode::Rested, f64::INFINITY);
        let list = self.planner.plan(
            &scene,
            view,
            &budgets,
            &self.capabilities,
            PlanMode::Rested,
            &Tree::new(&self.nodes, &self.listed),
        );
        let area = options
            .region
            .map_or([0, 0, frame_width, frame_height], |region| {
                let [left, top, right, bottom] = [
                    region[0],
                    region[1],
                    region[0] + region[2],
                    region[1] + region[3],
                ]
                .map(|edge| (edge * f64::from(scale)).round().max(0.) as u32);
                let (right, bottom) = (right.min(frame_width), bottom.min(frame_height));
                let (left, top) = (
                    left.min(right.saturating_sub(1)),
                    top.min(bottom.saturating_sub(1)),
                );
                [left, top, (right - left).max(1), (bottom - top).max(1)]
            });
        let mut left_out = Vec::new();
        let overlays = (content == SnapshotContent::Composited).then(|| {
            self.overlays(
                options,
                f64::from(logical.y) / f64::from(height),
                &mut left_out,
            )
        });
        let settings = RenderSettings {
            transparent: options.transparent,
            ..self.options.settings(self.background)
        };
        let renderer = self.renderer.clone();
        Job::spawn(cx.background_executor(), move |_| {
            let cancel = Cancel::default();
            let (mut image, quality, backend) =
                snapshot::render(&renderer, Arc::new(list), settings, area, &cancel)?;
            if let Some(overlays) = overlays {
                snapshot::composite(&mut image, &overlays, scale);
            }
            Some(Snapshot {
                image,
                backend,
                quality,
                left_out,
            })
        })
    }
    /// What a composited snapshot draws, for a frame `taller` times the
    /// view's height in logical pixels.
    pub(super) fn overlays(
        &self,
        options: &SnapshotOptions,
        taller: f64,
        left_out: &mut Vec<String>,
    ) -> Overlays {
        let shown = [
            ("legend", self.options.legend),
            ("scale_bar", self.options.scale_bar),
            ("gizmo", self.options.gizmo),
            ("stats", self.options.stats),
            ("zoom_control", self.options.zoom_control),
        ];
        let wanted = |id: &str| match &options.overlays {
            Some(ids) => ids.iter().any(|wanted| wanted == id),
            None => shown.iter().any(|(name, on)| *name == id && *on),
        };
        left_out.extend(
            ["stats", "zoom_control"]
                .into_iter()
                .filter(|id| wanted(id))
                .map(str::to_owned),
        );
        let bar = ScaleBar::new(self.units_per_pixel().map(|units| units * taller))
            .unit(self.options.unit);
        let p = palette();
        let note = self.focus_note();
        let scale_bar = bar.reading().filter(|_| wanted("scale_bar"));
        Overlays {
            legend: self.scene.legend().filter(|_| wanted("legend")),
            scale_bar: scale_bar.map(|(pixels, label)| match &note {
                Some(note) => (pixels, format!("{label} {note}")),
                None => (pixels, label.to_string()),
            }),
            cube: wanted("gizmo").then(|| snapshot::CubeOverlay {
                camera: self.camera,
                labels: self.cube_labels().map(|label| label.to_string()),
                edge: rgb(p.border_strong),
            }),
            ink: rgb(p.text),
            card: rgb(p.surface),
        }
    }
}
