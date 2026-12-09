//! A JSON document as a collapsible tree. A container's children are made
//! when it is first opened, so a large document costs only what is shown,
//! and the rows are the virtualised ones of [`Tree`].
use crate::clipboard;
use crate::menu::{Menu, MenuItem};
use crate::strings::Text;
use crate::table::{Cell, Column};
use crate::text;
use crate::theme::{self, palette};
use crate::{Glyph, IconButton, Tree, TreeEvent, TreeItem, TreeRow, TreeState};
use gpui_kit::{
    App, AppContext, Context, ElementId, Entity, IntoElement, RenderOnce, Styled, Window,
};
use serde_json::Value;
use std::rc::Rc;

/// One step from a container to a child.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum JsonSeg {
    Key(String),
    Index(usize),
}

/// Where a value sits in its document; empty is the root.
pub type JsonPath = Vec<JsonSeg>;

fn is_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `path` as a JSONPath expression: `$.items[2].name`, with a key that is
/// not an identifier written `['a b']`.
pub fn json_path(path: &[JsonSeg]) -> String {
    path.iter().fold("$".to_owned(), |mut out, seg| {
        match seg {
            JsonSeg::Index(at) => out.push_str(&format!("[{at}]")),
            JsonSeg::Key(key) if is_identifier(key) => {
                out.push('.');
                out.push_str(key);
            }
            JsonSeg::Key(key) => {
                let key = key.replace('\\', "\\\\").replace('\'', "\\'");
                out.push_str(&format!("['{key}']"));
            }
        }
        out
    })
}

fn value_at<'a>(root: &'a Value, path: &[JsonSeg]) -> Option<&'a Value> {
    path.iter().try_fold(root, |value, seg| match (seg, value) {
        (JsonSeg::Key(key), Value::Object(map)) => map.get(key),
        (JsonSeg::Index(at), Value::Array(items)) => items.get(*at),
        _ => None,
    })
}

fn is_container(value: &Value) -> bool {
    matches!(value, Value::Object(map) if !map.is_empty())
        || matches!(value, Value::Array(items) if !items.is_empty())
}

fn label(seg: Option<&JsonSeg>) -> String {
    match seg {
        None => "$".to_owned(),
        Some(JsonSeg::Key(key)) => key.clone(),
        Some(JsonSeg::Index(at)) => format!("[{at}]"),
    }
}

fn node(path: JsonPath, value: &Value) -> TreeItem<JsonPath> {
    let item = TreeItem::new(path.clone(), label(path.last()));
    if is_container(value) {
        item.lazy()
    } else {
        item
    }
}

fn children(root: &Value, path: &[JsonSeg]) -> Vec<TreeItem<JsonPath>> {
    let child = |seg: JsonSeg, value: &Value| {
        let mut at = path.to_vec();
        at.push(seg);
        node(at, value)
    };
    match value_at(root, path) {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(key, value)| child(JsonSeg::Key(key.clone()), value))
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(at, value)| child(JsonSeg::Index(at), value))
            .collect(),
        _ => Vec::new(),
    }
}

/// What a value is copied as: a string without its quotes, anything else as
/// indented JSON.
fn copy_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// The document and the tree that shows it.
pub struct JsonViewState {
    root: Rc<Value>,
    tree: Entity<TreeState<JsonPath>>,
}

impl JsonViewState {
    pub fn new(root: Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = Rc::new(root);
        let tree: Entity<TreeState<JsonPath>> = cx.new(|cx| TreeState::new(window, cx));
        cx.subscribe(&tree, |this, tree, event, cx| {
            if let TreeEvent::Expanded { key, load: true } = event {
                let items = children(&this.root, key);
                tree.update(cx, |tree, cx| tree.set_children(key, items, cx));
            }
        })
        .detach();
        let top = vec![node(JsonPath::new(), &root)];
        let shown = root.clone();
        let start = JsonPath::new();
        tree.update(cx, |tree, cx| {
            tree.set_items(top, cx);
            tree.set_children(&start, children(&shown, &start), cx);
            tree.expand(&start, cx);
        });
        Self { root, tree }
    }

    /// Parses `text`; the error is the parser's message with its position.
    pub fn parse(
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self::new(serde_json::from_str(text)?, window, cx))
    }

    pub fn tree(&self) -> &Entity<TreeState<JsonPath>> {
        &self.tree
    }

    /// The path of the selected row, as [`json_path`] writes it.
    pub fn selected_path(&self, cx: &App) -> Option<String> {
        let tree = self.tree.read(cx);
        tree.selection(cx).single().map(|path| json_path(&path))
    }
}

/// Builds the state of a [`JsonView`] over `root`.
pub fn json_state(root: Value, window: &mut Window, cx: &mut App) -> Entity<JsonViewState> {
    cx.new(|cx| JsonViewState::new(root, window, cx))
}

/// A collapsible JSON document with the value beside each key, and
/// buttons, shown on hover, that copy a row's path or value.
#[derive(IntoElement)]
pub struct JsonView {
    id: ElementId,
    state: Entity<JsonViewState>,
}

impl JsonView {
    pub fn new(id: impl Into<ElementId>, state: &Entity<JsonViewState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
        }
    }
}

fn summary(value: &Value) -> gpui_kit::Div {
    let p = palette();
    match value {
        Value::Null => text::mono("null").text_color(p.faint),
        Value::Bool(on) => text::mono(on.to_string()).text_color(p.warning.text),
        Value::Number(number) => text::mono(number.to_string()).text_color(p.info.text),
        Value::String(text) => text::mono(format!("\"{text}\"")).text_color(p.success.text),
        Value::Array(items) => text::mono(format!("[{}]", items.len())).text_color(p.faint),
        Value::Object(map) => text::mono(format!("{{{}}}", map.len())).text_color(p.faint),
    }
}

impl RenderOnce for JsonView {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (root, tree) = {
            let state = self.state.read(cx);
            (state.root.clone(), state.tree.clone())
        };
        let rows_root = root.clone();
        let menu_root = root;
        Tree::new(self.id, &tree)
            .columns([
                Column::new("key", Text::Property.get()).width(theme::metrics().name_column * 1.5),
                Column::new("value", Text::Value.get()).flex(),
            ])
            .header(false)
            .rows(move |path, _, _| {
                let Some(value) = value_at(&rows_root, path) else {
                    return TreeRow::new();
                };
                let (text, name) = (copy_text(value), json_path(path));
                let button = |kind: &'static str, glyph, label: Text, payload: String| {
                    let id = ElementId::Name(format!("{kind} {name}").into());
                    IconButton::new(id, glyph, label.get())
                        .small()
                        .on_click(move |_, _, cx| clipboard::write(payload.clone(), cx))
                };
                TreeRow::new()
                    .cell(Cell::element(summary(value)))
                    .action(button(
                        "copy-path",
                        Glyph::Link,
                        Text::CopyPath,
                        name.clone(),
                    ))
                    .action(button("copy-value", Glyph::Copy, Text::CopyValue, text))
            })
            .context_menu(move |path, _, _| {
                let value = value_at(&menu_root, path)
                    .map(copy_text)
                    .unwrap_or_default();
                let name = json_path(path);
                let item = |label: Text, glyph, payload: String| {
                    MenuItem::new(label.get())
                        .icon(glyph)
                        .on_click(move |_, _, cx| clipboard::write(payload.clone(), cx))
                };
                Menu::new()
                    .item(item(Text::CopyPath, Glyph::Link, name))
                    .item(item(Text::CopyValue, Glyph::Copy, value))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use JsonSeg::{Index, Key};
    use serde_json::json;

    #[test]
    fn paths_are_written_as_jsonpath() {
        let key = |text: &str| Key(text.to_owned());
        for (path, expected) in [
            (vec![], "$"),
            (vec![key("items"), Index(2), key("name")], "$.items[2].name"),
            (vec![key("a b"), key("x_1")], "$['a b'].x_1"),
            (vec![key("it's"), key("1st")], "$['it\\'s']['1st']"),
            (vec![Index(0), Index(10)], "$[0][10]"),
            (vec![key("")], "$['']"),
        ] {
            assert_eq!(json_path(&path), expected);
        }
    }

    #[test]
    fn a_path_finds_its_value_and_children_extend_it() {
        let doc = json!({"a": [10, {"b": null}], "c": {}});
        let path = vec![Key("a".into()), Index(1), Key("b".into())];
        assert_eq!(value_at(&doc, &path), Some(&Value::Null));
        assert_eq!(value_at(&doc, &[Index(0)]), None);
        let kids: Vec<_> = children(&doc, &[Key("a".into())]);
        assert_eq!(kids.len(), 2);
        assert_eq!(copy_text(&json!("text")), "text");
        assert_eq!(copy_text(&json!(1.5)), "1.5");
        assert!(!is_container(&doc["c"]) && is_container(&doc["a"]));
    }
}
