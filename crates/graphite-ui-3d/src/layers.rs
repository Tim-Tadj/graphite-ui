//! The layer panel: a viewport's layers as a tree by group path, each row
//! with a visibility toggle, a kind icon, a legend swatch and a mark for
//! what the last frame left out. Rows select with Ctrl and Shift; opacity
//! and colouring are changed for the selection through
//! `Viewport3d::update_scene`, and every change is emitted.
use crate::scene::{ColorBy, Content, Layer, LayerId, Scene};
use crate::viewport::Viewport3d;
use graphite_ui::gpui_kit::component::tooltip::Tooltip;
use graphite_ui::gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use graphite_ui::strings::Text;
use graphite_ui::text::{self, TextExt};
use graphite_ui::theme::{self, palette};
use graphite_ui::{
    GeoGlyph, Glyph, IconButton, Slider, SliderEvent, SliderState, Tree, TreeEvent, TreeItem,
    TreeRow, TreeState, icon, slider_state,
};
use graphite_ui_view::Degradation;
use std::sync::Arc;

/// A row of the panel: a group by its path, or a layer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayerKey {
    Group(Arc<str>),
    Layer(LayerId),
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LayerPanelEvent {
    SelectionChanged(Vec<LayerId>),
    /// The panel changed these layers' visibility, opacity or colouring.
    Changed(Vec<LayerId>),
}

/// One node of the tree before it becomes a [`TreeItem`].
#[derive(Debug, PartialEq)]
struct Node {
    key: LayerKey,
    label: Arc<str>,
    children: Vec<Node>,
}

/// Groups in the order their first layer comes, each holding its layers
/// and subgroups; `a/b` is the group `b` inside `a`.
fn nodes(scene: &Scene) -> Vec<Node> {
    let mut top: Vec<Node> = Vec::new();
    for layer in scene.layers() {
        let mut level = &mut top;
        let mut path = String::new();
        for part in layer.group.split('/').filter(|part| !part.is_empty()) {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            let key = LayerKey::Group(path.as_str().into());
            let at = match level.iter().position(|node| node.key == key) {
                Some(at) => at,
                None => {
                    level.push(Node {
                        key,
                        label: part.into(),
                        children: Vec::new(),
                    });
                    level.len() - 1
                }
            };
            level = &mut level[at].children;
        }
        level.push(Node {
            key: LayerKey::Layer(layer.id),
            label: layer.name.clone(),
            children: Vec::new(),
        });
    }
    top
}

fn item(node: Node) -> TreeItem<LayerKey> {
    let row = TreeItem::new(node.key.clone(), node.label.to_string());
    match node.key {
        LayerKey::Group(_) => row
            .icons(Glyph::Folder, Glyph::FolderOpen)
            .container()
            .children(node.children.into_iter().map(item)),
        LayerKey::Layer(_) => row,
    }
}

fn kind(layer: &Layer) -> GeoGlyph {
    match layer.content {
        Content::Points { .. } => GeoGlyph::Crosshair,
        Content::Lines { .. } => GeoGlyph::Polyline,
        Content::Mesh { .. } | Content::Solid { .. } => GeoGlyph::Polygon,
        Content::Glyphs { .. } => GeoGlyph::Move,
        Content::Volume { .. } => GeoGlyph::ViewCube,
        _ => GeoGlyph::Basemap,
    }
}

/// The colour a layer's row shows: its uniform colour, or the middle of its ramp.
fn swatch(layer: &Layer) -> Option<crate::scene::Rgb> {
    match (&layer.content, layer.content.color()) {
        (Content::Lines { style, .. }, _) => Some(style.color),
        (_, Some(ColorBy::Uniform(color))) => Some(*color),
        (
            _,
            Some(
                ColorBy::Height { ramp, .. }
                | ColorBy::Attribute { ramp, .. }
                | ColorBy::Magnitude { ramp, .. },
            ),
        ) => Some(ramp.color(0.5)),
        _ => None,
    }
}

/// `1234567` as `1.23M`, for a row's element count.
fn short_count(count: usize) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{:.0}k", count as f64 / 1e3),
        _ => format!("{:.2}M", count as f64 / 1e6),
    }
}

fn reason(found: &Degradation) -> String {
    format!("{:?}: {:?}", found.what, found.cause)
}

pub struct LayerPanel {
    viewport: Entity<Viewport3d>,
    tree: Entity<TreeState<LayerKey>>,
    opacity: Entity<SliderState>,
    /// The layer ids and names the tree was last built from.
    shape: Vec<(LayerId, Arc<str>, Arc<str>)>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<LayerPanelEvent> for LayerPanel {}

impl LayerPanel {
    pub fn new(viewport: &Entity<Viewport3d>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(window, cx));
        let opacity = slider_state(0., 1., 0.05, 1., cx);
        let subscriptions = [
            cx.observe(viewport, |this, _, cx| this.rebuild(cx)),
            cx.subscribe(&tree, |this, _, event: &TreeEvent<LayerKey>, cx| {
                if *event == TreeEvent::SelectionChanged {
                    cx.emit(LayerPanelEvent::SelectionChanged(this.selected(cx)));
                    cx.notify();
                }
            }),
            cx.subscribe(&opacity, |this, state, _: &SliderEvent, cx| {
                let value = state.read(cx).value().end();
                this.set_opacity(value, cx);
            }),
        ];
        let mut panel = Self {
            viewport: viewport.clone(),
            tree,
            opacity,
            shape: Vec::new(),
            _subscriptions: subscriptions,
        };
        panel.rebuild(cx);
        panel.tree.update(cx, |tree, cx| tree.expand_all(cx));
        panel
    }

    /// The selected layers, those in selected groups included.
    pub fn selected(&self, cx: &App) -> Vec<LayerId> {
        let rows = self.tree.read(cx).selection(cx).rows().clone();
        let scene = self.viewport.read(cx).scene();
        scene
            .layers()
            .iter()
            .filter(|layer| {
                rows.iter().any(|row| match row {
                    LayerKey::Layer(id) => *id == layer.id,
                    LayerKey::Group(path) => {
                        layer.group.as_ref() == path.as_ref()
                            || layer.group.starts_with(&format!("{path}/"))
                    }
                })
            })
            .map(|layer| layer.id)
            .collect()
    }

    /// Changes the selected layers through the viewport and reports them.
    pub fn update_selected(&mut self, cx: &mut Context<Self>, change: impl Fn(&mut Layer)) {
        let ids = self.selected(cx);
        if !ids.is_empty() {
            self.change(ids, cx, change);
        }
    }
    pub fn set_opacity(&mut self, opacity: f32, cx: &mut Context<Self>) {
        self.update_selected(cx, |layer| layer.opacity = opacity.clamp(0., 1.));
    }
    /// Colours the selected point and mesh layers.
    pub fn set_color(&mut self, color: ColorBy, cx: &mut Context<Self>) {
        self.update_selected(cx, |layer| {
            if let Some(style) = layer.point_style_mut() {
                style.color = color.clone();
            }
            if let Some(style) = layer.mesh_style_mut() {
                style.color = color.clone();
            }
        });
    }

    fn change(&mut self, ids: Vec<LayerId>, cx: &mut Context<Self>, change: impl Fn(&mut Layer)) {
        self.viewport.update(cx, |viewport, cx| {
            viewport.update_scene(cx, |scene| {
                for id in &ids {
                    if let Some(layer) = scene.get_mut(*id) {
                        change(layer);
                    }
                }
            })
        });
        cx.emit(LayerPanelEvent::Changed(ids));
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let scene = self.viewport.read(cx).scene();
        let shape: Vec<_> = scene
            .layers()
            .iter()
            .map(|layer| (layer.id, layer.name.clone(), layer.group.clone()))
            .collect();
        if shape != self.shape {
            let items: Vec<_> = nodes(scene).into_iter().map(item).collect();
            self.shape = shape;
            self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        }
        cx.notify();
    }
}

impl Render for LayerPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = cx.entity();
        let viewport = self.viewport.clone();
        let tree = Tree::new("layer-panel", &self.tree)
            .multi_select()
            .rows(move |key, _, cx| {
                let LayerKey::Layer(id) = key else {
                    return TreeRow::new();
                };
                let view = viewport.read(cx);
                let Some(layer) = view.scene().get(*id) else {
                    return TreeRow::new();
                };
                let p = palette();
                let size = theme::metrics().icon_sm;
                let mut row = TreeRow::new().leading(icon(kind(layer), size).text_color(p.muted));
                if !layer.is_empty() {
                    row = row.toggle(text::small(short_count(layer.len())).tabular().muted());
                }
                if let Some([r, g, b]) = swatch(layer) {
                    let color = graphite_ui::gpui_kit::rgb(
                        (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
                    );
                    row = row.toggle(
                        div()
                            .size(px(size))
                            .rounded(px(theme::metrics().s2))
                            .border_1()
                            .border_color(p.border)
                            .bg(color),
                    );
                }
                let found = view.quality().0.iter().find(|d| *d.layer == *layer.name);
                if let Some(tip) = found.map(reason) {
                    row = row.toggle(
                        div()
                            .id(("layer-quality", id.0))
                            .child(icon(Glyph::Warning, size).text_color(p.warning.solid))
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                    );
                }
                let (shown, id, panel) = (layer.visible, *id, panel.clone());
                let name = layer.name.to_string();
                let label = Text::Viewport3dToggleLayer.fill(&[("name", &name)]);
                let glyph = if shown { Glyph::Preview } else { Glyph::Hidden };
                row.toggle(
                    IconButton::new(("layer-visible", id.0), glyph, label)
                        .small()
                        .on_click(move |_, _, cx| {
                            panel.update(cx, |panel, cx| {
                                panel.change(vec![id], cx, |layer| layer.visible = !shown)
                            })
                        }),
                )
            });
        let any = !self.tree.read(cx).selection(cx).is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(tree)
            .children(any.then(|| {
                text::row()
                    .px(px(theme::metrics().s8))
                    .gap(px(theme::metrics().s8))
                    .border_t_1()
                    .border_color(palette().border)
                    .child(text::small(Text::Viewport3dOpacity.get()).muted())
                    .child(
                        Slider::new(&self.opacity, Text::Viewport3dOpacity.get())
                            .readout(|value| format!("{:.0}%", value * 100.)),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::PointCloud;
    use crate::scene::PointStyle;
    use glam::DVec3;

    fn tree_of(scene: &Scene) -> Vec<(LayerKey, Vec<LayerKey>)> {
        fn flatten(nodes: &[Node], out: &mut Vec<(LayerKey, Vec<LayerKey>)>) {
            for node in nodes {
                out.push((
                    node.key.clone(),
                    node.children.iter().map(|c| c.key.clone()).collect(),
                ));
                flatten(&node.children, out);
            }
        }
        let mut out = Vec::new();
        flatten(&nodes(scene), &mut out);
        out
    }

    #[test]
    fn layers_nest_by_group_path_in_first_seen_order() {
        let cloud = Arc::new(PointCloud::from_world(&[DVec3::ZERO]));
        let layer = |name: &str, group: &str| {
            Layer::points(name, cloud.clone(), PointStyle::default()).group(group)
        };
        let scene = Scene::new()
            .with(layer("scan", "site/survey"))
            .with(layer("loose", ""))
            .with(layer("walls", "site"))
            .with(layer("trees", "site/survey"));
        let group = |path: &str| LayerKey::Group(path.into());
        let id = |n| LayerKey::Layer(LayerId(n));
        assert_eq!(
            tree_of(&scene),
            [
                (group("site"), vec![group("site/survey"), id(3)]),
                (group("site/survey"), vec![id(1), id(4)]),
                (id(1), vec![]),
                (id(4), vec![]),
                (id(3), vec![]),
                (id(2), vec![]),
            ]
        );
    }
}
