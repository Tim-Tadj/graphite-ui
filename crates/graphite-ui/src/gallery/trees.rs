//! Trees: a file explorer with a lazy folder, rename and drag, a layer tree
//! with toggles, a tri-state sheet picker, an xref tree table, a navigation
//! outline, a filtered tree, a property inspector and collapsible sections.
use super::GalleryPage;
use crate::theme::{self, palette};
use crate::{
    self as ui, Accordion, Badge, Cell, CellValue, Column, DropPosition, EmptyState, Expansion,
    Glyph, IconButton, InputEvent, InputState, List, ListRow, Menu, MenuItem, PanelHeader, Section,
    Tone, Tree, TreeEvent, TreeItem, TreeRow, TreeState, text,
};
use gpui_kit::{
    AppContext, Context, Div, Entity, Focusable, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px, rgb,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::time::Duration;

const LAYER_TREE: f32 = 270.;
const SHEET_PICKER: f32 = 300.;
const OUTLINE: f32 = 250.;
const FOUND: f32 = 232.;
const INSPECTOR: f32 = 296.;
const SECTIONS: f32 = 228.;
const HITS: f32 = 360.;
const ORDER: f32 = 250.;
const SWATCH: f32 = 12.;

/// Eleven rows under a panel header, for both rows of samples.
fn panel_height() -> f32 {
    let m = theme::metrics();
    m.panel_header + 11. * m.row + 2.
}
const PLAN: usize = 4;
const XREFS: usize = 10;
const ARCHIVE: usize = 11;
const QUERY: &str = "plan";

#[derive(Clone)]
enum Kind {
    Folder,
    /// A folder whose listing takes this long to arrive.
    Remote(Duration),
    Drawing(&'static str),
    File(&'static str),
}

#[derive(Clone)]
struct Entry {
    id: usize,
    name: SharedString,
    kind: Kind,
    children: Vec<Entry>,
}

fn entry(id: usize, name: &'static str, kind: Kind) -> Entry {
    Entry {
        id,
        name: name.into(),
        kind,
        children: Vec::new(),
    }
}

fn folder(id: usize, name: &'static str, children: impl IntoIterator<Item = Entry>) -> Entry {
    Entry {
        children: children.into_iter().collect(),
        ..entry(id, name, Kind::Folder)
    }
}

fn project() -> Vec<Entry> {
    let drawing = |id, name, size| entry(id, name, Kind::Drawing(size));
    vec![folder(
        1,
        "Riverside Clinic",
        [
            folder(
                2,
                "Sheets",
                [
                    drawing(3, "A-001 Cover Sheet.dwg", "412 KB"),
                    drawing(PLAN, "A-101 Ground Floor Plan.dwg", "2.1 MB"),
                    drawing(5, "A-102 First Floor Plan.dwg", "2.0 MB"),
                    drawing(6, "A-201 Elevations.dwg", "1.5 MB"),
                    folder(
                        7,
                        "Details",
                        [
                            drawing(8, "A-501 Wall Details.dwg", "734 KB"),
                            drawing(9, "A-502 Roof Details.dwg", "690 KB"),
                        ],
                    ),
                ],
            ),
            entry(XREFS, "Xrefs", Kind::Remote(Duration::from_millis(900))),
            entry(ARCHIVE, "Archive", Kind::Remote(Duration::from_secs(20))),
            folder(
                12,
                "Standards",
                [
                    entry(13, "Riverside monochrome.ctb", Kind::File("5 KB")),
                    entry(14, "Layer standards.dws", Kind::File("88 KB")),
                ],
            ),
            entry(15, "Riverside Clinic.dst", Kind::File("41 KB")),
        ],
    )]
}

/// What a remote folder turns out to hold.
fn listing(folder: usize) -> Vec<Entry> {
    let drawing = |id, name, size| entry(folder * 100 + id, name, Kind::Drawing(size));
    if folder == XREFS {
        vec![
            drawing(1, "X-Site.dwg", "4.2 MB"),
            drawing(2, "X-Grid.dwg", "186 KB"),
            drawing(3, "X-Structure.dwg", "3.4 MB"),
        ]
    } else {
        vec![
            drawing(1, "2025 Planning set.dwg", "9.8 MB"),
            drawing(2, "Superseded plans.dwg", "6.1 MB"),
        ]
    }
}

fn items(entries: &[Entry]) -> Vec<TreeItem<usize>> {
    entries
        .iter()
        .map(|entry| {
            let item = TreeItem::new(entry.id, entry.name.clone());
            match entry.kind {
                Kind::Folder => item
                    .icons(Glyph::Folder, Glyph::FolderOpen)
                    .container()
                    .children(items(&entry.children)),
                Kind::Remote(_) => item.icons(Glyph::Folder, Glyph::FolderOpen).lazy(),
                Kind::Drawing(size) => item.icon(Glyph::File).meta(size),
                Kind::File(size) => item.icon(Glyph::Tool).meta(size),
            }
        })
        .collect()
}

fn find(entries: &mut [Entry], id: usize) -> Option<&mut Entry> {
    entries.iter_mut().find_map(|entry| {
        if entry.id == id {
            Some(entry)
        } else {
            find(&mut entry.children, id)
        }
    })
}

fn take(entries: &mut Vec<Entry>, id: usize) -> Option<Entry> {
    match entries.iter().position(|entry| entry.id == id) {
        Some(at) => Some(entries.remove(at)),
        None => entries
            .iter_mut()
            .find_map(|entry| take(&mut entry.children, id)),
    }
}

/// Puts `moved` before, after or inside the entry `target`.
fn place(entries: &mut Vec<Entry>, target: usize, position: DropPosition, moved: &mut Vec<Entry>) {
    if let Some(at) = entries.iter().position(|entry| entry.id == target) {
        match position {
            DropPosition::Before => entries.splice(at..at, moved.drain(..)),
            DropPosition::After => entries.splice(at + 1..at + 1, moved.drain(..)),
            DropPosition::Inside => entries[at].children.splice(0..0, moved.drain(..)),
        };
        return;
    }
    for entry in entries {
        place(&mut entry.children, target, position, moved);
    }
}

/// Group, then its layers as name and CAD index colour.
const LAYERS: [(&str, &[(&str, u32)]); 4] = [
    (
        "Architecture",
        &[
            ("A-WALL", 0xd13438),
            ("A-WALL-FIRE", 0xe5a000),
            ("A-DOOR", 0x2a8f5b),
            ("A-GLAZ", 0x2aa5c8),
            ("A-ANNO-DIMS", 0x8b929e),
        ],
    ),
    ("Structure", &[("S-COLS", 0x3a6fd8), ("S-BEAM", 0xb146c2)]),
    ("Services", &[("M-DUCT", 0x2aa5c8), ("E-LITE", 0xe5a000)]),
    ("Xref · X-Site", &[("X-Site|C-ROAD", 0x8b929e)]),
];
const BOUND: &str = "Xref · X-Site";

/// Discipline, then its sheets as number and title with the revision.
const SHEETS: [(&str, &[(&str, &str)]); 3] = [
    (
        "Architecture",
        &[
            ("A-001 Cover Sheet", "Rev C"),
            ("A-101 Ground Floor Plan", "Rev D"),
            ("A-102 First Floor Plan", "Rev D"),
            ("A-201 Elevations", "Rev C"),
            ("A-501 Wall Details", "Rev A"),
        ],
    ),
    (
        "Structure",
        &[
            ("S-101 Foundation Plan", "Rev C"),
            ("S-201 Framing Plan", "Rev B"),
        ],
    ),
    ("Mechanical", &[("M-101 Mechanical Layout", "Rev A")]),
];
const ISSUE: &str = "Riverside Clinic · issue set";
const WITHHELD: &str = "A-501 Wall Details";

fn disciplines(revisions: bool) -> Vec<TreeItem<&'static str>> {
    let sheet = |(sheet, revision): &(&'static str, &'static str)| {
        let item = TreeItem::new(*sheet, *sheet).disabled(*sheet == WITHHELD);
        if revisions {
            item.meta(*revision)
        } else {
            item
        }
    };
    SHEETS
        .iter()
        .map(|(discipline, sheets)| {
            TreeItem::new(*discipline, *discipline).children(sheets.iter().map(sheet))
        })
        .collect()
}
const ISSUED: [&str; 5] = [
    "A-001 Cover Sheet",
    "A-101 Ground Floor Plan",
    "A-102 First Floor Plan",
    "S-101 Foundation Plan",
    "S-201 Framing Plan",
];

/// Key, name, depth, status, size and attachment type of a reference.
type Xref = (
    &'static str,
    &'static str,
    usize,
    (Tone, &'static str),
    &'static str,
    Option<usize>,
);
const HOST: (Tone, &str) = (Tone::Neutral, "Host");
const LOADED: (Tone, &str) = (Tone::Success, "Loaded");
const TYPES: [&str; 2] = ["Attach", "Overlay"];
const REFERENCES: [Xref; 10] = [
    (
        "a101",
        "A-101 Ground Floor Plan.dwg",
        0,
        HOST,
        "2.1 MB",
        None,
    ),
    ("site", "X-Site.dwg", 1, LOADED, "4.2 MB", Some(0)),
    ("survey", "X-Survey.dwg", 2, LOADED, "1.1 MB", Some(1)),
    (
        "topo",
        "X-Topo.dwg",
        2,
        (Tone::Danger, "Not found"),
        "—",
        Some(1),
    ),
    ("grid", "X-Grid.dwg", 1, LOADED, "186 KB", Some(0)),
    (
        "structure",
        "X-Structure.dwg",
        1,
        (Tone::Warning, "Needs reload"),
        "3.4 MB",
        Some(0),
    ),
    (
        "foundations",
        "X-Foundations.dwg",
        2,
        LOADED,
        "2.0 MB",
        Some(0),
    ),
    (
        "title",
        "X-Titleblock-A1.dwg",
        1,
        (Tone::Info, "Unresolved"),
        "—",
        Some(0),
    ),
    (
        "a102",
        "A-102 First Floor Plan.dwg",
        0,
        HOST,
        "2.0 MB",
        None,
    ),
    ("grid-2", "X-Grid.dwg", 1, LOADED, "186 KB", Some(1)),
];

fn references(from: &mut usize, depth: usize) -> Vec<TreeItem<&'static str>> {
    let mut items = Vec::new();
    while let Some((key, name, at, ..)) = REFERENCES.get(*from).copied() {
        if at < depth {
            break;
        }
        *from += 1;
        let icons = if at == 0 {
            Glyph::File
        } else {
            Glyph::External
        };
        items.push(
            TreeItem::new(key, name)
                .icon(icons)
                .children(references(from, at + 1)),
        );
    }
    items
}

fn navigation() -> Vec<TreeItem<&'static str>> {
    let page = |name: &'static str, glyph: Glyph| TreeItem::new(name, name).icon(glyph);
    let group = |name: &'static str| TreeItem::new(name, name).caption();
    vec![
        group("Workspace").children([
            page("Batches", Glyph::Run),
            page("Drawings", Glyph::File),
            page("Scripts", Glyph::Copy),
        ]),
        group("Library").children([
            page("Workflows", Glyph::Reload).children([
                TreeItem::new("pdf", "Issue set to PDF"),
                TreeItem::new("purge", "Purge and audit").tag("Draft"),
            ]),
            page("Tools", Glyph::Tool).child(TreeItem::new("plot", "Batch plot")),
        ]),
        group("History").children([
            page("Today", Glyph::Calendar),
            page("Earlier", Glyph::Calendar),
        ]),
    ]
}

fn count(page: &str) -> Option<&'static str> {
    Some(match page {
        "Batches" => "3",
        "Drawings" => "128",
        "Scripts" => "12",
        "Workflows" => "2",
        "Tools" => "9",
        "Today" => "4",
        "Earlier" => "27",
        _ => return None,
    })
}

const CHAPTERS: [(usize, &str); 2] = [(1000, "1 · Site and context"), (2000, "2 · Floor plans")];
const HITS_SHOWN: [usize; 2] = [6, 12];
const HIT_TEXT: [&str; 4] = [
    "…the external wall build-up is given in detail 4 on…",
    "…fire rated wall to the plant room, see A-501 and…",
    "…retaining wall at the north boundary is by others…",
    "…party wall survey carried out before demolition…",
];
const QUERY_HIT: &str = "wall";

fn hit_text(key: usize) -> &'static str {
    HIT_TEXT[key % HIT_TEXT.len()]
}

fn hit_page(key: usize) -> usize {
    key / 1000 * 6 + key % 1000 * 3
}

/// The bytes of `hit_text` that match the search.
fn hit_marks(text: &str) -> Vec<Range<usize>> {
    text.match_indices(QUERY_HIT)
        .map(|(at, found)| at..at + found.len())
        .collect()
}

fn hits(chapter: usize, range: Range<usize>) -> Vec<TreeItem<usize>> {
    range
        .map(|n| TreeItem::new(chapter + n, hit_text(chapter + n)))
        .collect()
}

fn chapters() -> Vec<TreeItem<usize>> {
    CHAPTERS
        .iter()
        .zip(HITS_SHOWN)
        .map(|((key, name), shown)| TreeItem::new(*key, *name).children(hits(*key, 1..shown + 1)))
        .collect()
}

/// A markup dragged from outside the tree onto a layer.
struct Markup;

const ORDERED: [&str; 5] = ["A-WALL", "A-DOOR", "A-GLAZ", "S-COLS", "M-DUCT"];

fn ordered(order: &[&'static str], counts: &BTreeMap<&str, usize>) -> Vec<TreeItem<&'static str>> {
    order
        .iter()
        .map(|layer| TreeItem::new(*layer, *layer).meta(counts[layer].to_string()))
        .collect()
}

#[derive(Clone)]
enum Value {
    Text(SharedString),
    Number(f64),
    Choice(usize, &'static [&'static str]),
    Toggle(bool),
    Path(SharedString),
    Fixed(&'static str),
}

const COLOURS: [&str; 4] = ["Red", "Yellow", "Green", "ByLayer"];
const LINETYPES: [&str; 3] = ["Continuous", "Hidden", "Center"];

/// Category, then its properties.
fn properties() -> Vec<(&'static str, Vec<(&'static str, Value)>)> {
    vec![
        (
            "General",
            vec![
                ("Name", Value::Text("A-WALL-FIRE".into())),
                ("Colour", Value::Choice(1, &COLOURS)),
                ("Linetype", Value::Choice(0, &LINETYPES)),
                ("Lineweight (mm)", Value::Number(0.35)),
            ],
        ),
        (
            "Plot",
            vec![
                ("Plot this layer", Value::Toggle(true)),
                (
                    "Plot style table",
                    Value::Path(r"C:\Standards\Riverside monochrome.ctb".into()),
                ),
                ("Transparency (%)", Value::Number(0.)),
            ],
        ),
        ("Statistics", vec![("Objects", Value::Fixed("1,284"))]),
    ]
}

fn editor(value: &Value) -> Cell {
    let spec = || Column::new("value", "Value");
    match value {
        Value::Text(text) => Cell::text(text.clone()).edit_as(spec().text().validate(|name| {
            if name.trim().is_empty() {
                Err("A layer needs a name".into())
            } else {
                Ok(())
            }
        })),
        Value::Number(number) => Cell::text(format!("{number:.2}")).edit_as(
            spec()
                .number(ui::NumberText::point())
                .align(ui::Align::Start)
                .validate(|number| match number.trim().parse::<f64>() {
                    Ok(number) if (0. ..=100.).contains(&number) => Ok(()),
                    _ => Err("Between 0 and 100".into()),
                }),
        ),
        Value::Choice(chosen, options) => {
            Cell::text(options[*chosen]).edit_as(spec().choice(options.iter().copied()))
        }
        Value::Toggle(on) => Cell::toggle(*on).edit_as(spec().checkbox().align(ui::Align::Start)),
        Value::Path(path) => Cell::text(path.clone()).edit_as(spec().path()),
        Value::Fixed(text) => Cell::text(*text).read_only(),
    }
}

pub(super) struct Trees {
    explorer: Entity<TreeState<usize>>,
    files: Vec<Entry>,
    layers: Entity<TreeState<&'static str>>,
    hidden: BTreeSet<&'static str>,
    locked: BTreeSet<&'static str>,
    sheets: Entity<TreeState<&'static str>>,
    xrefs: Entity<TreeState<&'static str>>,
    types: Vec<Option<usize>>,
    navigation: Entity<TreeState<&'static str>>,
    found: Entity<TreeState<&'static str>>,
    query: Entity<InputState>,
    inspector: Entity<TreeState<&'static str>>,
    properties: Vec<(&'static str, Vec<(&'static str, Value)>)>,
    plot: Expansion<&'static str>,
    today: bool,
    found_hits: Entity<TreeState<usize>>,
    more_hits: usize,
    order: Entity<TreeState<&'static str>>,
    stack: Vec<&'static str>,
    counts: BTreeMap<&'static str, usize>,
}

impl Trees {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        fn state<K: Ord + Clone + 'static>(
            items: Vec<TreeItem<K>>,
            open: impl IntoIterator<Item = K>,
            window: &mut Window,
            cx: &mut Context<GalleryPage>,
        ) -> Entity<TreeState<K>> {
            let state = cx.new(|cx| TreeState::new(window, cx));
            state.update(cx, |tree, cx| {
                tree.set_items(items, cx);
                tree.set_expansion(open.into_iter().collect(), cx);
            });
            state
        }
        let select = |cx: &mut Context<GalleryPage>, tree: &Entity<TreeState<_>>, key| {
            tree.update(cx, |tree, cx| {
                tree.select(|selection| selection.select_only(key), cx)
            })
        };
        let files = project();
        let explorer = state(items(&files), [1, 2], window, cx);
        explorer.update(cx, |tree, cx| {
            tree.select(|selection| selection.select_only(PLAN), cx);
            tree.expand(&ARCHIVE, cx);
        });
        cx.subscribe(&explorer, |page, _, event, cx| {
            page.trees.explorer_event(event, cx)
        })
        .detach();

        let groups = LAYERS.iter().map(|(group, layers)| {
            TreeItem::new(*group, *group)
                .icons(Glyph::Folder, Glyph::FolderOpen)
                .meta(layers.len().to_string())
                .disabled(*group == BOUND)
                .children(
                    layers
                        .iter()
                        .map(|(layer, _)| TreeItem::new(*layer, *layer)),
                )
        });
        let open = ["Architecture", "Structure", BOUND];
        let layers = state(groups.collect(), open, window, cx);
        select(cx, &layers, "A-DOOR");

        let issue = TreeItem::new(ISSUE, ISSUE).children(disciplines(true));
        let sheets = state(
            vec![issue],
            [ISSUE, "Architecture", "Structure"],
            window,
            cx,
        );
        sheets.update(cx, |tree, cx| tree.set_checked(ISSUED, cx));
        select(cx, &sheets, "A-102 First Floor Plan");

        let open = ["a101", "site", "structure", "a102"];
        let xrefs = state(references(&mut 0, 0), open, window, cx);
        select(cx, &xrefs, "grid");
        cx.subscribe(&xrefs, |page, _, event, _| {
            if let TreeEvent::Commit {
                row,
                value: CellValue::Choice(kind),
                ..
            } = event
                && let Some(at) = REFERENCES.iter().position(|xref| xref.0 == *row)
            {
                page.trees.types[at] = Some(*kind);
            }
        })
        .detach();

        let open = ["Workspace", "Library", "Workflows", "History"];
        let navigation = state(navigation(), open, window, cx);
        select(cx, &navigation, "Drawings");

        let found = state(disciplines(false), [], window, cx);
        found.update(cx, |tree, cx| tree.set_filter(QUERY, cx));
        let query = ui::input_state("Filter sheets", window, cx);
        query.update(cx, |input, cx| input.set_value(QUERY, window, cx));
        cx.subscribe(&query, |page, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = input.read(cx).value();
                page.trees
                    .found
                    .update(cx, |tree, cx| tree.set_filter(text, cx));
            }
        })
        .detach();

        let properties = properties();
        let categories = properties.iter().map(|(category, properties)| {
            TreeItem::new(*category, *category).caption().children(
                properties
                    .iter()
                    .map(|(name, _)| TreeItem::new(*name, *name)),
            )
        });
        let inspector = state(categories.collect(), ["General", "Plot"], window, cx);
        select(cx, &inspector, "Linetype");
        cx.subscribe(&inspector, |page, _, event, _| {
            page.trees.set_property(event)
        })
        .detach();

        let found_hits = state(chapters(), [1000, 2000], window, cx);
        found_hits.update(cx, |tree, cx| {
            tree.reveal(&2008, cx);
            tree.select(|selection| selection.select_only(2008), cx);
        });
        let stack = ORDERED.to_vec();
        let counts: BTreeMap<&str, usize> = ORDERED.iter().map(|layer| (*layer, 12)).collect();
        let order = state(ordered(&stack, &counts), [], window, cx);
        select(cx, &order, "A-DOOR");
        cx.subscribe(&order, |page, _, event, cx| {
            page.trees.order_event(event, cx)
        })
        .detach();

        Self {
            explorer,
            files,
            layers,
            hidden: BTreeSet::from(["A-GLAZ", "M-DUCT"]),
            locked: BTreeSet::from(["A-WALL-FIRE", "X-Site|C-ROAD"]),
            sheets,
            xrefs,
            types: REFERENCES.iter().map(|xref| xref.5).collect(),
            navigation,
            found,
            query,
            inspector,
            properties,
            plot: ["setup"].into_iter().collect(),
            today: true,
            found_hits,
            more_hits: 0,
            order,
            stack,
            counts,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<GalleryPage>) {
        self.explorer.focus_handle(cx).focus(window, cx);
    }

    fn refresh(&self, cx: &mut Context<GalleryPage>) {
        let files = items(&self.files);
        self.explorer
            .update(cx, |tree, cx| tree.set_items(files, cx));
    }

    fn explorer_event(&mut self, event: &TreeEvent<usize>, cx: &mut Context<GalleryPage>) {
        match event {
            TreeEvent::Renamed { key, label } => {
                if let Some(entry) = find(&mut self.files, *key) {
                    entry.name = label.clone();
                }
            }
            TreeEvent::Moved {
                keys,
                target,
                position,
            } => {
                let mut moved: Vec<Entry> = keys
                    .iter()
                    .filter_map(|key| take(&mut self.files, *key))
                    .collect();
                place(&mut self.files, *target, *position, &mut moved);
                if *position == DropPosition::Inside {
                    self.explorer.update(cx, |tree, cx| tree.expand(target, cx));
                }
            }
            TreeEvent::Expanded { key, load: true } => {
                let folder = *key;
                let Some(Kind::Remote(delay)) =
                    find(&mut self.files, folder).map(|entry| entry.kind.clone())
                else {
                    return;
                };
                cx.spawn(async move |page, cx| {
                    cx.background_executor().timer(delay).await;
                    page.update(cx, |page, cx| {
                        let listing = listing(folder);
                        if let Some(entry) = find(&mut page.trees.files, folder) {
                            entry.children = listing.clone();
                        }
                        page.trees.explorer.update(cx, |tree, cx| {
                            tree.set_children(&folder, items(&listing), cx)
                        });
                    })
                    .ok();
                })
                .detach();
                return;
            }
            _ => return,
        }
        self.refresh(cx);
    }

    fn order_event(&mut self, event: &TreeEvent<&'static str>, cx: &mut Context<GalleryPage>) {
        let TreeEvent::Moved {
            keys,
            target,
            position,
        } = event
        else {
            return;
        };
        self.stack.retain(|layer| !keys.contains(layer));
        if let Some(at) = self.stack.iter().position(|layer| layer == target) {
            let at = if *position == DropPosition::Before {
                at
            } else {
                at + 1
            };
            self.stack.splice(at..at, keys.iter().copied());
        }
        self.restack(cx);
    }

    fn restack(&self, cx: &mut Context<GalleryPage>) {
        let items = ordered(&self.stack, &self.counts);
        self.order.update(cx, |tree, cx| tree.set_items(items, cx));
    }

    /// Rows of the second chapter arrive in a later batch.
    fn load_more(&mut self, cx: &mut Context<GalleryPage>) {
        let first = HITS_SHOWN[1] + self.more_hits + 1;
        self.more_hits += 4;
        let items = hits(CHAPTERS[1].0, first..first + 4);
        self.found_hits
            .update(cx, |tree, cx| tree.extend(Some(&CHAPTERS[1].0), items, cx));
    }

    /// An eye press hides or shows a layer; with Alt it leaves only that one,
    /// or shows all again when it already is the only one.
    fn press_eye(&mut self, layer: &'static str, alt: bool, cx: &mut Context<GalleryPage>) {
        let others = || self.stack.iter().copied().filter(|other| *other != layer);
        if alt {
            let solo = !self.hidden.contains(layer) && others().all(|o| self.hidden.contains(o));
            self.hidden = if solo {
                BTreeSet::new()
            } else {
                others().collect()
            };
        } else if !self.hidden.remove(layer) {
            self.hidden.insert(layer);
        }
        cx.notify();
    }

    fn remove(&mut self, id: usize, cx: &mut Context<GalleryPage>) {
        take(&mut self.files, id);
        self.refresh(cx);
    }

    fn set_property(&mut self, event: &TreeEvent<&'static str>) {
        let TreeEvent::Commit { row, value, .. } = event else {
            return;
        };
        let property = self
            .properties
            .iter_mut()
            .flat_map(|(_, properties)| properties.iter_mut())
            .find(|(name, _)| name == row);
        if let Some((_, held)) = property {
            *held = match (held.clone(), value.clone()) {
                (Value::Choice(_, options), CellValue::Choice(chosen)) => {
                    Value::Choice(chosen, options)
                }
                (Value::Path(_), CellValue::Text(path)) => Value::Path(path),
                (_, CellValue::Text(text)) => Value::Text(text),
                (_, CellValue::Number(number)) => Value::Number(number),
                (_, CellValue::Bool(on)) => Value::Toggle(on),
                (held, _) => held,
            };
        }
    }
}

fn panel(height: f32) -> Div {
    ui::panel().flex_none().h(px(height))
}

fn swatch(colour: u32) -> Div {
    div()
        .flex_none()
        .size(px(SWATCH))
        .rounded(px(theme::metrics().s2))
        .border_1()
        .border_color(palette().border_strong)
        .bg(rgb(colour))
}

impl GalleryPage {
    pub(super) fn trees(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let compact = ui::is_compact(window);
        let band = |panels: Vec<(Div, Option<f32>)>| {
            if compact {
                text::column()
            } else {
                div().flex().items_start()
            }
            .gap(px(theme::metrics().s8))
            .children(panels.into_iter().map(|(panel, width)| match width {
                Some(width) if !compact => panel.w(px(width)),
                _ => panel.flex_1().min_w_0(),
            }))
        };
        text::column()
            .gap(px(theme::metrics().s8))
            .child(band(vec![
                (self.explorer(cx), None),
                (self.layer_tree(cx), Some(LAYER_TREE)),
                (self.sheet_picker(), Some(SHEET_PICKER)),
                (self.outline(), Some(OUTLINE)),
            ]))
            .child(band(vec![
                (self.references(), None),
                (self.finder(), Some(FOUND)),
                (self.properties(), Some(INSPECTOR)),
                (self.sections(cx), Some(SECTIONS)),
            ]))
            .child(band(vec![
                (self.search_hits(cx), Some(HITS)),
                (self.layer_order(cx), Some(ORDER)),
            ]))
    }

    fn search_hits(&self, cx: &mut Context<Self>) -> Div {
        let (page, more) = (cx.weak_entity(), self.trees.more_hits);
        panel(panel_height())
            .child(
                PanelHeader::new("Search · sticky groups, gutter").child(
                    IconButton::new("more-hits", Glyph::Add, "Load more hits")
                        .small()
                        .on_click(move |_, _, cx| {
                            page.update(cx, |page, cx| page.trees.load_more(cx)).ok();
                        }),
                ),
            )
            .child(
                Tree::new("hits", &self.trees.found_hits)
                    .guides(false)
                    .sticky_headers()
                    .rows(move |key, _, _| {
                        let Some(chapter) = CHAPTERS.iter().position(|(at, _)| at == key) else {
                            let text = hit_text(*key);
                            return TreeRow::new()
                                .gutter(hit_page(*key).to_string())
                                .highlight(hit_marks(text));
                        };
                        TreeRow::new().badge((HITS_SHOWN[chapter] + chapter * more).to_string())
                    }),
            )
    }

    fn layer_order(&self, cx: &mut Context<Self>) -> Div {
        let (hidden, page) = (self.trees.hidden.clone(), cx.weak_entity());
        let dropped = page.clone();
        panel(panel_height())
            .child(
                PanelHeader::new("Layer order").child(
                    div()
                        .id("markup")
                        .child(ui::tag("Drag onto a layer"))
                        .on_drag(Markup, |_, _, _, cx| {
                            cx.new(|_| crate::list::DragPreview("Markup".into()))
                        }),
                ),
            )
            .child(
                Tree::new("layer-order", &self.trees.order)
                    .movable()
                    .guides(false)
                    .drop_target::<Markup>(
                        |_, _| true,
                        move |_, layer, _, cx| {
                            let layer = *layer;
                            dropped
                                .update(cx, |page, cx| {
                                    *page.trees.counts.entry(layer).or_default() += 1;
                                    page.trees.restack(cx);
                                })
                                .ok();
                        },
                    )
                    .rows(move |key, _, _| {
                        let layer = *key;
                        let page = page.clone();
                        let visible = !hidden.contains(layer);
                        TreeRow::new().icon_toggle(
                            "Visible",
                            Glyph::Preview,
                            Glyph::Hidden,
                            visible,
                            move |modifiers, _, cx| {
                                page.update(cx, |page, cx| {
                                    page.trees.press_eye(layer, modifiers.alt, cx)
                                })
                                .ok();
                            },
                        )
                    }),
            )
    }

    fn explorer(&self, cx: &mut Context<Self>) -> Div {
        let tree = &self.trees.explorer;
        let page = cx.weak_entity();
        let (rename, remove, renamed, removed) =
            (tree.clone(), page.clone(), tree.clone(), page.clone());
        panel(panel_height())
            .child(
                PanelHeader::new("Explorer · F2 renames, drag moves").child(
                    IconButton::new("collapse-files", Glyph::ChevronUp, "Collapse all")
                        .small()
                        .on_click({
                            let tree = tree.clone();
                            move |_, _, cx| tree.update(cx, |tree, cx| tree.collapse_all(cx))
                        }),
                ),
            )
            .child(
                Tree::new("explorer", tree)
                    .multi_select()
                    .movable()
                    .validate_name(|name| {
                        if name.trim().is_empty() {
                            Err("A file needs a name".into())
                        } else {
                            Ok(())
                        }
                    })
                    .rows(move |key, _, _| {
                        let (key, rename, remove) = (*key, rename.clone(), remove.clone());
                        TreeRow::new()
                            .action(
                                IconButton::new("rename", Glyph::Edit, "Rename")
                                    .small()
                                    .on_click(move |_, _, cx| {
                                        rename.update(cx, |tree, cx| tree.rename(key, cx))
                                    }),
                            )
                            .action(
                                IconButton::new("remove", Glyph::Remove, "Remove")
                                    .small()
                                    .on_click(move |_, _, cx| {
                                        remove
                                            .update(cx, |page, cx| page.trees.remove(key, cx))
                                            .ok();
                                    }),
                            )
                    })
                    .context_menu(move |key, _, _| {
                        let (key, renamed, removed) = (*key, renamed.clone(), removed.clone());
                        let rename = MenuItem::new("Rename").icon(Glyph::Edit).shortcut("f2");
                        let rename = rename.on_click(move |_, _, cx| {
                            renamed.update(cx, |t, cx| t.rename(key, cx))
                        });
                        let remove = MenuItem::new("Remove").icon(Glyph::Remove).danger();
                        let remove = remove.on_click(move |_, _, cx| {
                            removed.update(cx, |p, cx| p.trees.remove(key, cx)).ok();
                        });
                        Menu::new().item(rename).separator().item(remove)
                    }),
            )
    }

    fn layer_tree(&self, cx: &mut Context<Self>) -> Div {
        let (hidden, locked) = (self.trees.hidden.clone(), self.trees.locked.clone());
        let page = cx.weak_entity();
        panel(panel_height())
            .child(PanelHeader::new("Layers").count("10"))
            .child(
                Tree::new("layers", &self.trees.layers).rows(move |key, _, _| {
                    let layer = *key;
                    let Some(colour) = LAYERS
                        .iter()
                        .flat_map(|(_, layers)| layers.iter())
                        .find(|(name, _)| *name == layer)
                        .map(|(_, colour)| *colour)
                    else {
                        return TreeRow::new();
                    };
                    let toggle = |id: &'static str,
                                  glyph: Glyph,
                                  label: &'static str,
                                  on: bool,
                                  set: fn(&mut Trees) -> &mut BTreeSet<&'static str>| {
                        let page = page.clone();
                        IconButton::new(id, glyph, label)
                            .small()
                            .selected(on)
                            .on_click(move |_, _, cx| {
                                page.update(cx, |page, cx| {
                                    let set = set(&mut page.trees);
                                    if !set.remove(layer) {
                                        set.insert(layer);
                                    }
                                    cx.notify();
                                })
                                .ok();
                            })
                    };
                    let (off, held) = (hidden.contains(layer), locked.contains(layer));
                    TreeRow::new()
                        .leading(swatch(colour))
                        .toggle(toggle(
                            "visible",
                            if off { Glyph::Hidden } else { Glyph::Preview },
                            if off { "Show layer" } else { "Hide layer" },
                            false,
                            |trees| &mut trees.hidden,
                        ))
                        .toggle(toggle(
                            "lock",
                            if held { Glyph::Lock } else { Glyph::Unlock },
                            if held { "Unlock layer" } else { "Lock layer" },
                            held,
                            |trees| &mut trees.locked,
                        ))
                }),
            )
    }

    fn sheet_picker(&self) -> Div {
        let tree = &self.trees.sheets;
        let all = tree.clone();
        panel(panel_height())
            .child(
                PanelHeader::new("Sheets to issue · Space checks").child(
                    IconButton::new("expand-sheets", Glyph::ChevronDown, "Expand all")
                        .small()
                        .on_click(move |_, _, cx| all.update(cx, |tree, cx| tree.expand_all(cx))),
                ),
            )
            .child(Tree::new("sheets", tree).checkable())
    }

    fn outline(&self) -> Div {
        panel(panel_height())
            .child(PanelHeader::new("Navigation · captions and counts"))
            .child(
                Tree::new("navigation", &self.trees.navigation)
                    .guides(false)
                    .rows(|key, _, _| match count(key) {
                        Some(count) => TreeRow::new().toggle(ui::count_badge(count)),
                        None => TreeRow::new(),
                    }),
            )
    }

    fn references(&self) -> Div {
        let types = self.trees.types.clone();
        panel(panel_height())
            .child(PanelHeader::new("External references · tree table").count("8"))
            .child(
                Tree::new("xrefs", &self.trees.xrefs)
                    .columns([
                        Column::new("name", "Reference").flex().min_width(190.),
                        Column::new("status", "Status").width(108.),
                        Column::new("size", "Size").width(68.).numeric(),
                        Column::new("type", "Type").width(88.).choice(TYPES),
                    ])
                    .rows(move |key, _, _| {
                        let Some(at) = REFERENCES.iter().position(|xref| xref.0 == *key) else {
                            return TreeRow::new();
                        };
                        let (_, _, _, (tone, status), size, _) = REFERENCES[at];
                        TreeRow::new()
                            .cell(Cell::element(Badge::new(status, tone)))
                            .cell(Cell::text(size).read_only())
                            .cell(match types[at] {
                                Some(kind) => Cell::text(TYPES[kind]),
                                None => Cell::text("—").read_only(),
                            })
                    }),
            )
    }

    fn finder(&self) -> Div {
        panel(panel_height())
            .child(PanelHeader::new("Filter"))
            .child(ui::panel_toolbar().child(ui::search_field(&self.trees.query)))
            .child(
                Tree::new("found", &self.trees.found).empty(
                    EmptyState::new(Glyph::Search, "No matching sheets")
                        .hint("Matches show with the disciplines that hold them."),
                ),
            )
    }

    fn properties(&self) -> Div {
        let properties = self.trees.properties.clone();
        panel(panel_height())
            .child(PanelHeader::new("Properties · inspector"))
            .child(
                Tree::inspector("inspector", &self.trees.inspector).rows(move |key, _, _| {
                    let value = properties
                        .iter()
                        .flat_map(|(_, properties)| properties.iter())
                        .find(|(name, _)| name == key);
                    match value {
                        Some((_, value)) => TreeRow::new().cell(editor(value)),
                        None => TreeRow::new(),
                    }
                }),
            )
    }

    fn sections(&self, cx: &mut Context<Self>) -> Div {
        let setting = |id: &'static str, name: &'static str, value: &'static str| {
            ListRow::new(id, name).meta(value).separator(false)
        };
        let accordion = Accordion::new("plot-sections")
            .single()
            .expansion(&self.trees.plot)
            .on_change(cx.listener(|page, open: &Expansion<&'static str>, _, cx| {
                page.trees.plot = open.clone();
                cx.notify();
            }))
            .panel(
                "setup",
                Section::new("setup", "Page setup")
                    .count("3")
                    .action(IconButton::new("add-setup", Glyph::Add, "Add page setup").small())
                    .child(setting("plotter", "Plotter", "DWG To PDF.pc3"))
                    .child(setting("paper", "Paper size", "ISO A1"))
                    .child(setting("style", "Plot style", "monochrome.ctb")),
            )
            .panel(
                "area",
                Section::new("area", "Plot area")
                    .child(setting("what", "What to plot", "Layout"))
                    .child(setting("scale", "Scale", "1:1")),
            )
            .panel(
                "options",
                Section::new("options", "Plot options").count("4"),
            );
        let run = |id: &'static str, name: &'static str, tone: Tone| {
            ListRow::new(id, name).leading(ui::dot(tone))
        };
        panel(panel_height())
            .child(PanelHeader::new("Sections · accordion"))
            .child(accordion)
            .child(ui::divider())
            .child(
                List::new("runs-by-day")
                    .child(
                        ui::list_section("Today")
                            .count("2")
                            .open(self.trees.today)
                            .on_toggle(cx.listener(|page, open: &bool, _, cx| {
                                page.trees.today = *open;
                                cx.notify();
                            }))
                            .child(run("plot", "Plot issue set to PDF", Tone::Success))
                            .child(run("purge", "Purge and audit", Tone::Warning)),
                    )
                    .child(
                        ui::list_section("Earlier")
                            .count("27")
                            .default_open(false)
                            .child(run("report", "Layer report", Tone::Success)),
                    ),
            )
    }
}
