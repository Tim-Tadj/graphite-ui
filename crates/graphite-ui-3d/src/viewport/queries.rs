use super::*;
use crate::nav::Space3d;
use crate::plan::{Coloring, Pass as DrawPass};
use crate::render::item_cuts;
use crate::render::span_of;
use crate::scene::{Content, LayerId, Mesh};
use crate::selection::{Outline, Region, SelectionSet};
use crate::software::pixel_ray;
use crate::source::Geometry;
use crate::volume::{March, Volume, box_span, offsets_of};
use glam::{DAffine3, DVec2, DVec3, Vec2, Vec3};
use graphite_ui_view::ViewQueries;
use std::collections::HashMap;
use std::sync::Arc;

impl Queries<'_> {
    /// The grid point where the ray-march under `at` first turns half
    /// opaque, nearer than `depth`.
    pub(super) fn marched(&self, at: DVec2, depth: f32) -> Option<Pick> {
        let (shown, extent) = (self.shown?, self.extent?);
        let list = &shown.list;
        let item = list
            .items
            .iter()
            .find(|item| item.pass == DrawPass::Volumes)?;
        let (Geometry::Volume(volume), Coloring::Attribute { table, range, .. }) =
            (&item.geometry, &item.style.color)
        else {
            return None;
        };
        let view = &list.view;
        let size = Vec2::new(view.width as f32, view.height as f32);
        let projector = view
            .camera
            .projector(size, view.near)
            .placed(item.eye_relative);
        let (inverse, shift) = offsets_of(&projector);
        let (origin, direction) = pixel_ray(&projector, (at * f64::from(extent.ratio())).as_vec2());
        let (origin, direction) = (inverse * origin - shift, inverse * direction);
        let [enter, leave] = box_span(origin, direction, volume.extent());
        let (cuts, march) = (
            item_cuts(list, item),
            March::new(volume, &item.style.volume, table, *range),
        );
        let span = [enter.max(projector.near), leave.min(depth)];
        let t = march
            .run(origin, direction, span, 0., |p| cuts.keeps(p))
            .half?;
        let layer = shown.scene.layers().get(item.layer)?;
        let local = (origin + direction * t).as_dvec3() + volume.origin();
        let (element, position) = voxel(
            volume,
            layer.transform,
            layer.transform.transform_point3(local),
        )?;
        Some(Pick {
            layer: layer.id,
            node: None,
            instance: None,
            element,
            id: None,
            position,
            normal: None,
        })
    }
}

/// The grid point of `volume` nearest `world`, and where it is.
pub(super) fn voxel(
    volume: &Volume,
    transform: DAffine3,
    world: DVec3,
) -> Option<(Element, DVec3)> {
    let local = transform.inverse().transform_point3(world) - volume.origin();
    let [x, y, z] = volume.nearest(local.as_vec3())?;
    let [nx, ny, _] = volume.dims();
    let at =
        volume.origin() + (volume.spacing() * Vec3::new(x as f32, y as f32, z as f32)).as_dvec3();
    Some((
        Element::Voxel(x + nx * (y + ny * z)),
        transform.transform_point3(at),
    ))
}

impl Queries<'_> {
    pub(super) fn hit(&self, at: DVec2) -> Option<(&Shown, crate::render::Hit, DVec3)> {
        let (shown, extent) = (self.shown?, self.extent?);
        let ratio = f64::from(extent.ratio());
        let pixel = (at * ratio).floor();
        let radius = (f64::from(PICK_RADIUS) * ratio).round() as i32;
        let hit = shown.picks.pick(pixel.x as i32, pixel.y as i32, radius)?;
        let world = shown
            .camera()
            .unproject(at, f64::from(hit.depth), extent.logical.as_dvec2());
        Some((shown, hit, world))
    }
    pub(super) fn pick(&self, at: DVec2) -> Option<Pick> {
        let hit = self.hit(at);
        let depth = hit.as_ref().map_or(f32::INFINITY, |(_, hit, _)| hit.depth);
        if let Some(pick) = self.marched(at, depth) {
            return Some(pick);
        }
        let (shown, hit, world) = hit?;
        let item = shown.list.items.get(hit.item)?;
        if let Geometry::Mesh(mesh) = &item.geometry
            && let Some(cap) =
                (self.caps.iter()).find(|c| c.fill().is_some_and(|f| Arc::ptr_eq(f, mesh)))
        {
            let triangle = item.element(hit.index);
            return Some(Pick {
                layer: cap.source.layer,
                node: None,
                instance: None,
                element: Element::Cap {
                    section: cap.source.index,
                    triangle,
                },
                id: None,
                position: world,
                normal: world_normal(mesh, triangle, item.eye_relative),
            });
        }
        let layer = shown.scene.layers().get(item.layer)?;
        let place = layer.placement(item.instance);
        let (mut id, mut normal) = (None, None);
        let index = item.element(hit.index);
        let (element, position) = match &item.geometry {
            Geometry::Points(cloud) => {
                let local = cloud.position(index)?;
                (Element::Point(index), place.transform_point3(local))
            }
            Geometry::Glyphs(glyphs) => {
                let local = glyphs.position(index)?;
                (Element::Glyph(index), place.transform_point3(local))
            }
            Geometry::Lines(lines) => {
                let polyline = lines.polyline_of(index)?;
                id = lines.id(polyline);
                (Element::Segment { index, polyline }, world)
            }
            Geometry::Mesh(_) | Geometry::Solid(_) => {
                let mesh = item.geometry.surface()?;
                id = mesh.group(index);
                normal = world_normal(mesh, index, item.eye_relative);
                match &layer.content {
                    Content::HeightGrid { grid, style } => {
                        let lift = DVec3::new(1., 1., style.exaggeration);
                        let flat = place.inverse().transform_point3(world) / lift;
                        let ([column, row], at) = grid.cell_at(flat)?;
                        let index = column + row * (grid.dims()[0] - 1);
                        let cell = Element::Cell { index, column, row };
                        (cell, place.transform_point3(at))
                    }
                    _ => (Element::Triangle(index), world),
                }
            }
            Geometry::Volume(volume) => voxel(volume, place, world)?,
        };
        Some(Pick {
            layer: layer.id,
            node: item.node,
            instance: item.instance,
            element,
            id,
            position,
            normal,
        })
    }
}

/// Triangle `index`'s unit normal in the world, from its item's placement.
pub(super) fn world_normal(mesh: &Mesh, index: usize, place: DAffine3) -> Option<DVec3> {
    let local = mesh.face_normal(index)?.as_dvec3();
    let normal = place.matrix3.inverse().transpose() * local;
    (normal.length_squared() > 0.).then(|| normal.normalize())
}

impl Queries<'_> {
    /// The elements drawn inside `region` in the frame on screen, read
    /// back from the frame's ids over the region's bounds only.
    pub(super) fn seen(&self, region: &Region) -> Option<SelectionSet> {
        let (shown, extent) = (self.shown?, self.extent?);
        let ratio = f64::from(extent.ratio());
        let outline = Outline::new(region.outline());
        let (low, high) = (outline.points.iter())
            .fold((DVec2::MAX, DVec2::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        let frame = DVec2::new(f64::from(extent.width), f64::from(extent.height));
        let from = (low * ratio).floor().max(DVec2::ZERO);
        let to = (high * ratio).ceil().min(frame);
        let size = (to - from).max(DVec2::ZERO);
        let (origin, size) = (
            [from.x as i32, from.y as i32],
            [size.x as i32, size.y as i32],
        );
        let ids = shown.picks.ids(origin, size)?;
        let mut found: HashMap<LayerId, Vec<usize>> = HashMap::new();
        for (cell, id) in ids.into_iter().enumerate() {
            let (column, row) = (cell as i32 % size[0], cell as i32 / size[0]);
            let pixel = DVec2::new(f64::from(origin[0] + column), f64::from(origin[1] + row));
            let Some(span) = span_of(&shown.list.spans, id).filter(|span| span.pickable) else {
                continue;
            };
            if !outline.holds((pixel + 0.5) / ratio) {
                continue;
            }
            let item = &shown.list.items[span.item];
            let slot = (id - span.base) as usize;
            let found = found.entry(item.id).or_default();
            match (
                shown.scene.layers().get(item.layer).map(|l| &l.content),
                item.cell(slot),
            ) {
                (Some(Content::HeightGrid { grid, .. }), Some((cell, level))) => {
                    found.extend(grid.cells(cell, level));
                }
                _ => found.push(item.element(slot)),
            }
        }
        let mut set = SelectionSet::new();
        for (layer, indices) in found {
            set.insert(layer, indices);
        }
        Some(set)
    }
}

impl ViewQueries<Space3d> for Queries<'_> {
    fn size(&self) -> DVec2 {
        self.extent
            .map_or(DVec2::ONE, |extent| extent.logical.as_dvec2())
    }
    fn point_at(&self, screen: DVec2) -> Option<DVec3> {
        self.hit(screen).map(|(.., world)| world)
    }
    fn bounds(&self) -> Option<[DVec3; 2]> {
        let bounds = self.scene.bounds();
        (!bounds.is_empty()).then_some([bounds.min, bounds.max])
    }
    fn selection_center(&self) -> Option<DVec3> {
        self.selection_center
    }
}
