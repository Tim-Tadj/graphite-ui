//! Labelled values in a grid of columns, for the properties of one thing.
use crate::text;
use crate::theme;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList as KitList};
use gpui_kit::component::{Sizable, Size};
use gpui_kit::{AnyElement, App, IntoElement, RenderOnce, SharedString, Window, px};

/// Where [`DescriptionList`] puts a label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LabelSide {
    /// Beside the value, with the labels aligned.
    #[default]
    Beside,
    /// Above the value.
    Above,
}

/// Labels and values flowing across `columns`. Unlike
/// [`KeyValue`](crate::KeyValue), which is one column, an item may span
/// several, and the grid can be drawn with hairlines.
#[derive(IntoElement)]
pub struct DescriptionList {
    items: Vec<(SharedString, AnyElement, usize)>,
    columns: usize,
    side: LabelSide,
    label_width: f32,
    bordered: bool,
}

impl Default for DescriptionList {
    fn default() -> Self {
        Self::new()
    }
}

impl DescriptionList {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            columns: 2,
            side: LabelSide::default(),
            label_width: theme::metrics().fact_label,
            bordered: false,
        }
    }
    /// How many columns an item can span; two by default.
    pub fn columns(mut self, columns: usize) -> Self {
        self.columns = columns.max(1);
        self
    }
    pub fn labels(mut self, side: LabelSide) -> Self {
        self.side = side;
        self
    }
    pub fn label_width(mut self, width: f32) -> Self {
        self.label_width = width;
        self
    }
    /// Hairlines between the items.
    pub fn bordered(mut self, bordered: bool) -> Self {
        self.bordered = bordered;
        self
    }
    pub fn item(self, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.row(label, text::body(value), 1)
    }
    /// An item that takes `span` columns and shows any element.
    pub fn row(
        mut self,
        label: impl Into<SharedString>,
        value: impl IntoElement,
        span: usize,
    ) -> Self {
        let value = value.into_any_element();
        self.items.push((label.into(), value, span.max(1)));
        self
    }
}

impl RenderOnce for DescriptionList {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let list = KitList::new()
            .columns(self.columns)
            .bordered(self.bordered)
            .label_width(px(self.label_width))
            .layout(match self.side {
                LabelSide::Beside => gpui_kit::Axis::Horizontal,
                LabelSide::Above => gpui_kit::Axis::Vertical,
            })
            .with_size(Size::Medium);
        self.items
            .into_iter()
            .fold(list, |list, (label, value, span)| {
                list.child(
                    DescriptionItem::new(text::small(label).into_any_element())
                        .value(value)
                        .span(span),
                )
            })
    }
}
