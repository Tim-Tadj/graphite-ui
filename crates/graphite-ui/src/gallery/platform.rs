//! Platform helpers: path dialogs behind `PathField`, drop zones and drop
//! targets, copy of a selection as text, and the menu bar a platform draws.
use super::{FIELD_WIDTH, GalleryPage, sample, sample_group, wrap};
use crate::theme;
use crate::{
    self as ui, Button, Column, DropState, DropZone, FileDrop, FileTypes, KeyValue, List, ListRow,
    PanelHeader, PathField, PickKind, PickOptions, RowSelection, Table, TableRow, TableState, Tree,
    TreeItem, TreeState, text,
};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement,
    KeyDownEvent, ParentElement, SharedString, Styled, Window, div, px,
};
use std::path::PathBuf;

/// Name, paper, scale.
const SETUPS: [(&str, &str, &str); 4] = [
    ("Plan A1", "A1", "1:100"),
    ("Plan A3", "A3", "1:200"),
    ("Detail A3", "A3", "1:20"),
    ("Section A1", "A1", "1:50"),
];
const SELECTED: [usize; 2] = [0, 2];
const STYLES: [&str; 3] = ["Monochrome.ctb", "Colour.ctb", "Draft.stb"];
const SHEETS: [(&str, &[&str]); 2] = [
    ("Architecture", &["A-101", "A-102"]),
    ("Structure", &["S-101"]),
];
const CAD: [&str; 2] = ["dwg", "dxf"];
const PREVIEW: &str = "Select rows, press Ctrl+C, then show the clipboard.";

pub(super) struct Platform {
    file: Option<SharedString>,
    folder: Option<SharedString>,
    save: Option<SharedString>,
    dropped: Vec<PathBuf>,
    table: Entity<TableState<usize>>,
    tree: Entity<TreeState<&'static str>>,
    styles: RowSelection,
    styles_focus: FocusHandle,
    clipboard: SharedString,
}

impl Platform {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let table = cx.new(|cx| TableState::new(window, cx));
        let order: Vec<usize> = (0..SETUPS.len()).collect();
        table.update(cx, |table, cx| {
            table.select(
                |selection| {
                    for row in SELECTED {
                        selection.select(row, false, true, &order);
                    }
                },
                cx,
            );
        });
        let tree = cx.new(|cx| TreeState::new(window, cx));
        tree.update(cx, |tree, cx| {
            let sheet = |sheet: &&'static str| TreeItem::new(*sheet, *sheet);
            tree.set_items(
                SHEETS.iter().map(|(discipline, sheets)| {
                    TreeItem::new(*discipline, *discipline).children(sheets.iter().map(sheet))
                }),
                cx,
            );
            tree.set_expansion(SHEETS.iter().map(|(name, _)| *name).collect(), cx);
            tree.select(
                |selection| {
                    let visible = ["Architecture", "A-101", "A-102", "Structure", "S-101"];
                    selection.select("A-101", false, false, &visible);
                    selection.select("S-101", false, true, &visible);
                },
                cx,
            );
        });
        let mut styles = RowSelection::default();
        STYLES.iter().enumerate().for_each(|(row, _)| {
            if row != 1 {
                styles.select(row, false, true, &[0, 1, 2]);
            }
        });
        let copied: Vec<_> = SELECTED.map(|row| SETUPS[row]).to_vec();
        Self {
            file: None,
            folder: None,
            save: Some(r"C:\Projects\Riverside Clinic\Output\Issue set.pdf".into()),
            dropped: Vec::new(),
            table,
            tree,
            styles,
            styles_focus: cx.focus_handle(),
            clipboard: ui::tsv(
                copied
                    .iter()
                    .map(|(name, paper, scale)| [name, paper, scale]),
            )
            .into(),
        }
    }
}

fn names(paths: &[PathBuf]) -> String {
    let name = |path: &PathBuf| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    paths.iter().map(name).collect::<Vec<_>>().join(", ")
}

fn frame(rows: usize) -> Div {
    let m = theme::metrics();
    ui::panel()
        .flex_none()
        .h(px(m.panel_header + m.row * rows as f32 + 2.))
}

impl GalleryPage {
    pub(super) fn platform(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        (
            vec![self.dialogs(cx), self.drops(cx)],
            vec![self.copying(window, cx), self.menus_and_recent()],
        )
    }

    fn dialogs(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.weak_entity();
        let set = |pick: fn(&mut Platform, SharedString)| {
            let page = page.clone();
            move |path: PathBuf, cx: &mut App| {
                let path = SharedString::from(path.to_string_lossy().into_owned());
                page.update(cx, |page, cx| {
                    pick(&mut page.platform, path);
                    cx.notify();
                })
                .ok();
            }
        };
        let platform = &self.platform;
        let drawings = PickOptions::new().types(FileTypes::new(CAD));
        let pdf = PickOptions::new().types(FileTypes::new(["pdf"]));
        sample(
            "Path dialogs",
            sample_group("Open a file, a folder, or save as")
                .child(
                    PathField::new("pick-file", platform.file.clone())
                        .placeholder("Choose a drawing")
                        .action("Open file")
                        .browse(PickKind::File, drawings, set(|p, path| p.file = Some(path))),
                )
                .child(
                    PathField::new("pick-folder", platform.folder.clone())
                        .placeholder("Choose an output folder")
                        .action("Open folder")
                        .browse(
                            PickKind::Folder,
                            PickOptions::new(),
                            set(|p, path| p.folder = Some(path)),
                        ),
                )
                .child(
                    PathField::new("pick-save", platform.save.clone())
                        .action("Save as")
                        .browse(PickKind::Save, pdf, set(|p, path| p.save = Some(path))),
                )
                .child(text::hint(
                    "A dialog opens only on a click and filters by extension afterwards.",
                )),
        )
    }

    fn drops(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.weak_entity();
        let dropped = move |paths: Vec<PathBuf>, _: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| {
                page.platform.dropped = paths;
                cx.notify();
            })
            .ok();
        };
        let cad = FileTypes::new(CAD);
        let zone = |zone: DropZone| div().w(px(FIELD_WIDTH)).flex().child(zone);
        let last = match self.platform.dropped.as_slice() {
            [] => "Nothing dropped yet".to_owned(),
            paths => names(paths),
        };
        sample(
            "Drop zones",
            sample_group("Drag files from the desktop onto a zone")
                .child(
                    wrap()
                        .items_stretch()
                        .child(zone(DropZone::new("drop-any").on_drop(dropped.clone())))
                        .child(zone(
                            DropZone::new("drop-cad")
                                .label("Drop drawings here")
                                .types(cad.clone())
                                .browse()
                                .on_drop(dropped.clone()),
                        )),
                )
                .child(text::section_label("While files are over"))
                .child(
                    wrap()
                        .items_stretch()
                        .child(zone(
                            DropZone::new("drop-over")
                                .types(cad.clone())
                                .state(DropState::Over),
                        ))
                        .child(zone(
                            DropZone::new("drop-rejected")
                                .types(cad.clone())
                                .state(DropState::Rejected),
                        )),
                )
                .child(text::section_label("Any element"))
                .child(
                    text::row()
                        .id("drop-row")
                        .h(px(theme::metrics().row))
                        .px(px(theme::metrics().s8))
                        .rounded(px(theme::metrics().radius))
                        .border_1()
                        .border_color(theme::palette().border)
                        .child(text::body("Drop drawings on this row"))
                        .on_file_drop(cad, dropped),
                )
                .child(KeyValue::new().label_width(96.).item("Last drop", last)),
        )
    }

    fn copying(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let platform = &self.platform;
        let focused = platform.styles_focus.contains_focused(window, cx);
        let rows: Vec<usize> = (0..STYLES.len()).collect();
        let page = cx.weak_entity();
        let table = frame(SETUPS.len() + 1)
            .child(PanelHeader::new("Table copies tab-separated values"))
            .child(
                Table::new("copy-table", &platform.table)
                    .columns([
                        Column::new("name", "Name").flex().min_width(96.),
                        Column::new("paper", "Paper").width(72.),
                        Column::new("scale", "Scale").width(72.).numeric(),
                    ])
                    .rows((0..SETUPS.len()).collect::<Vec<_>>(), |range, _, _| {
                        let row = |row: usize| {
                            let (name, paper, scale) = SETUPS[row];
                            TableRow::new().cell(name).cell(paper).cell(scale)
                        };
                        range.map(row).collect()
                    }),
            );
        let list = frame(STYLES.len())
            .child(PanelHeader::new("List copies what the application says"))
            .child(
                List::new("copy-list")
                    .focus(&platform.styles_focus)
                    .copy_text(move |_, cx| {
                        page.read_with(cx, |page, _| {
                            let chosen = page.platform.styles.rows().iter();
                            let names: Vec<_> = chosen.map(|row| STYLES[*row]).collect();
                            Some(names.join("\n"))
                        })
                        .ok()
                        .flatten()
                    })
                    .on_key(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if this.platform.styles.key_down(event, &rows, cx).is_some() {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .children(STYLES.iter().enumerate().map(|(row, name)| {
                        let rows = (0..STYLES.len()).collect::<Vec<_>>();
                        ListRow::new(("style", row), *name)
                            .selected(platform.styles.contains(row))
                            .focused(focused)
                            .cursor(focused && platform.styles.is_cursor(row))
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                this.platform.styles.click(row, event, &rows, cx);
                                cx.notify();
                            }))
                    })),
            );
        let tree = frame(5)
            .child(PanelHeader::new("Tree copies labels and cells"))
            .child(Tree::new("copy-tree", &platform.tree).multi_select());
        let clipboard = text::column()
            .gap(px(theme::metrics().s4))
            .child(
                text::row()
                    .child(text::section_label("Clipboard"))
                    .child(text::spacer())
                    .child(
                        Button::new("show-clipboard", "Show clipboard")
                            .small()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                let text = cx.read_from_clipboard().and_then(|item| item.text());
                                this.platform.clipboard = text.unwrap_or_default().into();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                text::column()
                    .p(px(theme::metrics().s8))
                    .rounded(px(theme::metrics().radius))
                    .bg(theme::palette().sunken)
                    .children(match platform.clipboard.is_empty() {
                        true => vec![text::hint(PREVIEW)],
                        false => platform
                            .clipboard
                            .lines()
                            .map(|line| text::mono(line.replace('\t', "  →  ")))
                            .collect(),
                    }),
            );
        sample(
            "Copy a selection",
            text::column()
                .gap(px(theme::metrics().s8))
                .child(table)
                .child(list)
                .child(tree)
                .child(clipboard),
        )
    }

    fn menus_and_recent(&self) -> AnyElement {
        let bar = if ui::has_native_menus() {
            "Drawn by the system"
        } else {
            "Drawn by the application"
        };
        sample(
            "Menus and recent documents",
            KeyValue::new()
                .label_width(140.)
                .item("Menu bar", bar)
                .item("Recent documents", "The platform's list"),
        )
    }
}
