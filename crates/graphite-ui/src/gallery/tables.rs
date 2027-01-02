//! Tables: a sortable, resizable drawing register, an editable layer grid
//! with every cell editor, a zebra table and the empty table.
use super::GalleryPage;
use crate::theme;
use crate::{
    self as ui, Align, Badge, Cell, CellValue, Column, EmptyState, Glyph, IconButton, Menu,
    MenuItem, PanelHeader, Sort, Table, TableEvent, TableRow, TableState, Tone, reorder, text,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext, Context, Div, Entity, ExternalPaths, IntoElement, ParentElement,
    SharedString, Styled, Window, div, px,
};
use std::collections::BTreeSet;
use std::rc::Rc;

const SIDE: f32 = 320.;
const SETUPS_HEIGHT: f32 = 178.;
const EMPTY_HEIGHT: f32 = 176.;
const LAYERS_HEIGHT: f32 = 318.;
const BROWSED_STYLE: &str = r"C:\Standards\Plot Styles\Riverside monochrome.ctb";

/// Number, title, discipline, revision, layers, size in KB, status, modified.
type Sheet = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    u32,
    u32,
    (Tone, &'static str),
    &'static str,
);

const ISSUED: (Tone, &str) = (Tone::Success, "Issued");
const REVIEW: (Tone, &str) = (Tone::Warning, "In review");
const DRAFT: (Tone, &str) = (Tone::Neutral, "Draft");
const SHEETS: [Sheet; 12] = [
    (
        "A-001",
        "Cover Sheet and Drawing Index",
        "Architecture",
        "C",
        18,
        412,
        ISSUED,
        "04 Dec 2026",
    ),
    (
        "A-101",
        "Ground Floor Plan",
        "Architecture",
        "D",
        64,
        2_184,
        ISSUED,
        "04 Dec 2026",
    ),
    (
        "A-102",
        "First Floor Plan",
        "Architecture",
        "D",
        61,
        2_057,
        REVIEW,
        "05 Dec 2026",
    ),
    (
        "A-103",
        "Roof Plan",
        "Architecture",
        "B",
        37,
        968,
        ISSUED,
        "28 Nov 2026",
    ),
    (
        "A-201",
        "Elevations North and East",
        "Architecture",
        "C",
        42,
        1_536,
        ISSUED,
        "02 Dec 2026",
    ),
    (
        "A-301",
        "Building Sections A-A and B-B through the main stair and the entrance atrium",
        "Architecture",
        "B",
        48,
        1_790,
        REVIEW,
        "05 Dec 2026",
    ),
    (
        "A-501",
        "Wall Details",
        "Architecture",
        "A",
        29,
        734,
        DRAFT,
        "30 Nov 2026",
    ),
    (
        "S-101",
        "Foundation Plan",
        "Structure",
        "C",
        33,
        1_248,
        ISSUED,
        "27 Nov 2026",
    ),
    (
        "S-201",
        "Framing Plan Level 1",
        "Structure",
        "B",
        35,
        1_302,
        (Tone::Danger, "Rejected"),
        "03 Dec 2026",
    ),
    (
        "M-101",
        "Mechanical Layout",
        "Mechanical",
        "A",
        52,
        1_911,
        DRAFT,
        "01 Dec 2026",
    ),
    (
        "E-101",
        "Lighting and Power",
        "Electrical",
        "A",
        47,
        1_655,
        DRAFT,
        "01 Dec 2026",
    ),
    (
        "C-001",
        "Site Plan",
        "Civil",
        "E",
        71,
        3_420,
        ISSUED,
        "26 Nov 2026",
    ),
];
const PAGE_SETUPS: [(&str, &str, &str); 4] = [
    ("A1 PDF monochrome", "ISO A1", "1:1"),
    ("A1 colour presentation", "ISO A1", "1:1"),
    ("A3 check plot", "ISO A3", "1:2"),
    ("A0 site plan", "ISO A0", "1:1"),
];
const COLOURS: [&str; 7] = ["White", "Red", "Yellow", "Green", "Cyan", "Blue", "Magenta"];
const LINETYPES: [&str; 4] = ["Continuous", "Hidden", "Center", "Dashed"];

#[derive(Clone)]
struct Layer {
    name: SharedString,
    colour: usize,
    linetype: usize,
    weight: f64,
    plot: bool,
    frozen: bool,
    style: SharedString,
    objects: u32,
}

/// Layers that cannot be renamed, never plot, or belong to an xref.
const ORIGIN: &str = "0";
const DEFPOINTS: &str = "Defpoints";
const XREF: &str = "X-TITLE|BORDER";

fn layer_rows() -> Vec<Layer> {
    [
        (ORIGIN, 0, 0, 0.25, true, false, "", 0),
        (
            "A-WALL",
            0,
            0,
            0.5,
            true,
            false,
            r"C:\Standards\Plot Styles\monochrome.ctb",
            1_284,
        ),
        (
            "A-DOOR",
            2,
            0,
            0.35,
            true,
            false,
            r"C:\Standards\Plot Styles\monochrome.ctb",
            212,
        ),
        (
            "A-GLAZ",
            4,
            0,
            0.18,
            true,
            false,
            r"C:\Standards\Plot Styles\monochrome.ctb",
            96,
        ),
        ("A-ANNO-DIMS", 3, 0, 2.5, true, false, "", 648),
        (
            "A-FURN",
            6,
            1,
            0.13,
            false,
            true,
            r"C:\Projects\Riverside Clinic\Standards\Presentation and marketing\colour.ctb",
            431,
        ),
        ("S-GRID", 1, 2, 0.09, true, false, "", 58),
        (DEFPOINTS, 0, 0, 0., false, false, "", 14),
        (XREF, 0, 0, 0.35, true, false, "", 37),
    ]
    .map(
        |(name, colour, linetype, weight, plot, frozen, style, objects)| Layer {
            name: name.into(),
            colour,
            linetype,
            weight,
            plot,
            frozen,
            style: style.into(),
            objects,
        },
    )
    .into()
}

fn sheets_by(sort: &Sort) -> Rc<[usize]> {
    let mut order: Vec<usize> = (0..SHEETS.len()).collect();
    order.sort_by(|a, b| {
        let (a, b) = (&SHEETS[*a], &SHEETS[*b]);
        match sort.column.as_ref() {
            "title" => a.1.cmp(b.1),
            "discipline" => a.2.cmp(b.2),
            "layers" => a.4.cmp(&b.4),
            "size" => a.5.cmp(&b.5),
            _ => a.0.cmp(b.0),
        }
    });
    if sort.descending {
        order.reverse();
    }
    order.into()
}

fn kilobytes(size: u32) -> String {
    if size >= 1_000 {
        format!("{},{:03} KB", size / 1_000, size % 1_000)
    } else {
        format!("{size} KB")
    }
}

pub(super) struct Tables {
    sheets: Entity<TableState<usize>>,
    order: Rc<[usize]>,
    hidden: BTreeSet<SharedString>,
    /// The sheet last opened with a double-click, Enter or its row action.
    opened: Option<usize>,
    layers: Entity<TableState<usize>>,
    rows: Rc<Vec<Layer>>,
    setups: Entity<TableState<usize>>,
    xrefs: Entity<TableState<usize>>,
}

impl Tables {
    /// Preset with a selection in both tables, an open lineweight editor and,
    /// under it, a lineweight the validator rejects.
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let mut table = || cx.new(|cx| TableState::new(window, cx));
        let (sheets, layers, setups, xrefs) = (table(), table(), table(), table());
        let sort = Sort {
            column: "number".into(),
            descending: false,
        };
        let order = sheets_by(&sort);
        sheets.update(cx, |table, cx| {
            table.set_sort(Some(sort), cx);
            table.select(
                |selection| {
                    selection.select(1, false, false, &order);
                    selection.select(2, false, true, &order);
                    selection.select(5, false, true, &order);
                },
                cx,
            );
        });
        layers.update(cx, |table, cx| {
            table.select(
                |selection| {
                    selection.select(1, false, false, &[1, 2, 3]);
                    selection.select(3, true, false, &[1, 2, 3]);
                },
                cx,
            );
            table.edit(3, "weight", cx);
        });
        cx.subscribe(&sheets, |page, _, event, cx| {
            match event {
                TableEvent::Sort(sort) => page.tables.order = sheets_by(sort),
                TableEvent::Activated(sheet) => page.tables.opened = Some(*sheet),
                _ => {}
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&layers, |page, _, event, cx| {
            page.tables.apply(event);
            cx.notify();
        })
        .detach();
        Self {
            sheets,
            order,
            hidden: BTreeSet::new(),
            opened: None,
            layers,
            rows: Rc::new(layer_rows()),
            setups,
            xrefs,
        }
    }

    fn apply(&mut self, event: &TableEvent<usize>) {
        let rows = Rc::make_mut(&mut self.rows);
        match event {
            TableEvent::Commit { row, column, value } => {
                let layer = &mut rows[*row];
                match (column.as_ref(), value) {
                    ("name", CellValue::Text(name)) => layer.name = name.clone(),
                    ("colour", CellValue::Choice(colour)) => layer.colour = *colour,
                    ("linetype", CellValue::Choice(linetype)) => layer.linetype = *linetype,
                    ("weight", CellValue::Number(weight)) => layer.weight = *weight,
                    ("plot", CellValue::Bool(plot)) => layer.plot = *plot,
                    ("frozen", CellValue::Bool(frozen)) => layer.frozen = *frozen,
                    ("style", CellValue::Text(style)) => layer.style = style.clone(),
                    _ => {}
                }
            }
            TableEvent::Browse { row, .. } => rows[*row].style = BROWSED_STYLE.into(),
            _ => {}
        }
    }
}

fn panel(height: f32) -> Div {
    ui::panel().flex_none().h(px(height))
}

impl GalleryPage {
    pub(super) fn tables(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let compact = ui::is_compact(window);
        let side = text::column()
            .flex_none()
            .gap(px(theme::metrics().s8))
            .when(!compact, |this| this.w(px(SIDE)))
            .child(self.page_setups())
            .child(self.xrefs());
        let register = self
            .trigger(
                "table-columns",
                self.trigger("table-drop", self.trigger("table-drag", self.sheets(cx))),
            )
            .when(!compact, |this| this.flex_1().min_w_0());
        text::column()
            .gap(px(theme::metrics().s8))
            .child(
                if compact {
                    text::column()
                } else {
                    div().flex().items_start()
                }
                .gap(px(theme::metrics().s8))
                .child(register)
                .child(side),
            )
            .child(self.layers())
    }

    fn sheets(&self, cx: &mut Context<Self>) -> Div {
        let table = &self.tables.sheets;
        let order = self.tables.order.clone();
        let selected = table.read(cx).selection().len();
        let (page, moving, held) = (cx.entity(), cx.entity(), order.clone());
        let title = match self.tables.opened {
            Some(sheet) => format!("Drawing register · opened {}", SHEETS[sheet].0),
            None => "Drawing register · double-click or Enter opens".into(),
        };
        let columns = [
            Column::new("number", "Sheet").width(84.).sortable(),
            Column::new("title", "Title")
                .flex()
                .min_width(180.)
                .sortable(),
            Column::new("discipline", "Discipline")
                .width(120.)
                .sortable(),
            Column::new("revision", "Rev")
                .width(56.)
                .align(Align::Center)
                .resizable(false),
            Column::new("layers", "Layers")
                .width(84.)
                .numeric()
                .sortable(),
            Column::new("size", "Size").width(100.).numeric().sortable(),
            Column::new("status", "Status").width(120.),
            Column::new("modified", "Modified").width(116.),
            Column::new("open", "").width(48.).resizable(false),
        ];
        let shown = columns
            .each_ref()
            .map(|column| !self.tables.hidden.contains(&column.id));
        let choices: Vec<_> = columns
            .iter()
            .zip(shown)
            .filter(|(column, _)| column.id != "open")
            .map(|(column, shown)| (column.id.clone(), column.label.clone(), shown))
            .collect();
        let columns = columns.into_iter().zip(shown).filter(|(_, shown)| *shown);
        let picking = cx.entity();
        panel(SETUPS_HEIGHT + theme::metrics().s8 + EMPTY_HEIGHT)
            .child(
                PanelHeader::new(title)
                    .selected(selected, SHEETS.len())
                    .child(
                        IconButton::new("plot-sheets", Glyph::Run, "Plot selected")
                            .small()
                            .disabled(selected == 0),
                    ),
            )
            .child(
                Table::new("sheets", table)
                    .columns(columns.map(|(column, _)| column))
                    .header_menu(move |_, _| {
                        let menu = Menu::new().label("Columns");
                        choices.iter().fold(menu, |menu, (id, label, shown)| {
                            let (page, id, shown) = (picking.clone(), id.clone(), *shown);
                            let item = MenuItem::new(label.clone())
                                .checked(shown)
                                .disabled(id == "title");
                            menu.item(item.on_click(move |_, _, cx| {
                                page.update(cx, |page, cx| {
                                    let hidden = &mut page.tables.hidden;
                                    if shown {
                                        hidden.insert(id.clone());
                                    } else {
                                        hidden.remove(&id);
                                    }
                                    cx.notify();
                                })
                            }))
                        })
                    })
                    .on_context_menu(|_, sheets, _, _| {
                        let noun = if sheets.len() == 1 { "sheet" } else { "sheets" };
                        Menu::new()
                            .item(MenuItem::new(format!("Plot {} {noun}", sheets.len())))
                            .item(MenuItem::new("Copy number"))
                    })
                    .drag_label(|sheets, _| match sheets {
                        [sheet] => SHEETS[*sheet].0.into(),
                        _ => format!("{} sheets", sheets.len()).into(),
                    })
                    .drop_caption(move |_, at, _| match at {
                        Some(at) if at.copy => "Sheets are not copied".into(),
                        Some(at) => format!("\u{2192} place {}", at.place + 1).into(),
                        None => SharedString::default(),
                    })
                    .on_drop(move |sheets, at, _, cx| {
                        moving.update(cx, |page, cx| {
                            if !at.copy {
                                let mut order = held.to_vec();
                                reorder(&mut order, sheets, at.place);
                                page.tables.order = order.into();
                                page.tables
                                    .sheets
                                    .update(cx, |table, cx| table.set_sort(None, cx));
                            }
                            cx.notify();
                        })
                    })
                    .drop_target::<ExternalPaths>(|_, at, _| Some(at.clone()), |_, _, _, _| {})
                    .rows(order.clone(), move |range, _, _| {
                        range
                            .map(|row| {
                                let (
                                    number,
                                    title,
                                    discipline,
                                    revision,
                                    layers,
                                    size,
                                    status,
                                    modified,
                                ) = SHEETS[order[row]];
                                let (page, sheet) = (page.clone(), order[row]);
                                let above = row.checked_sub(1).map(|above| SHEETS[order[above]].2);
                                let cells = [
                                    Cell::text(number).tooltip(format!("{number} {title}.dwg")),
                                    title.into(),
                                    discipline.into(),
                                    revision.into(),
                                    layers.to_string().into(),
                                    kilobytes(size).into(),
                                    Cell::element(Badge::new(status.1, status.0)),
                                    Cell::text(modified).read_only(),
                                    Cell::action(
                                        IconButton::new("open", Glyph::External, "Open")
                                            .small()
                                            .on_click(move |_, _, cx| {
                                                page.update(cx, |page, cx| {
                                                    page.tables.opened = Some(sheet);
                                                    cx.notify();
                                                })
                                            }),
                                    ),
                                ];
                                let row = TableRow::new()
                                    .strong_line(above.is_some_and(|above| above != discipline));
                                let cells = cells.into_iter().zip(shown);
                                cells
                                    .filter(|(_, shown)| *shown)
                                    .fold(row, |row, (cell, _)| row.cell(cell))
                            })
                            .collect()
                    }),
            )
    }

    fn layers(&self) -> AnyElement {
        let rows = self.tables.rows.clone();
        let keys: Vec<usize> = (0..rows.len()).collect();
        panel(LAYERS_HEIGHT)
            .child(
                PanelHeader::new("Layers · click a cell, or press Enter, F2 or a character")
                    .count(rows.len().to_string()),
            )
            .child(
                Table::new("layers", &self.tables.layers)
                    .columns([
                        Column::new("name", "Layer")
                            .flex()
                            .min_width(160.)
                            .text()
                            .validate(|name| {
                                if name.trim().is_empty() {
                                    Err("A layer needs a name".into())
                                } else {
                                    Ok(())
                                }
                            }),
                        Column::new("colour", "Colour").width(120.).choice(COLOURS),
                        Column::new("linetype", "Linetype")
                            .width(130.)
                            .choice(LINETYPES),
                        Column::new("weight", "Lineweight (mm)")
                            .width(130.)
                            .number(ui::NumberText::point())
                            .validate(|weight| match weight.trim().parse::<f64>() {
                                Ok(weight) if (0. ..=2.11).contains(&weight) => Ok(()),
                                _ => Err("Between 0.00 and 2.11 mm".into()),
                            }),
                        Column::new("plot", "Plot")
                            .width(56.)
                            .checkbox()
                            .resizable(false),
                        Column::new("frozen", "Frozen")
                            .width(72.)
                            .switch()
                            .resizable(false),
                        Column::new("style", "Plot style table").width(280.).path(),
                        Column::new("objects", "Objects").width(84.).numeric(),
                    ])
                    .rows(keys, move |range, _, _| {
                        range
                            .map(|row| {
                                let layer = &rows[row];
                                let name = Cell::text(layer.name.clone());
                                let plot = Cell::toggle(layer.plot);
                                TableRow::new()
                                    .cell(if layer.name == ORIGIN {
                                        name.read_only()
                                    } else {
                                        name
                                    })
                                    .cell(COLOURS[layer.colour])
                                    .cell(LINETYPES[layer.linetype])
                                    .cell(format!("{:.2}", layer.weight))
                                    .cell(if layer.name == DEFPOINTS {
                                        plot.read_only()
                                    } else {
                                        plot
                                    })
                                    .cell(layer.frozen)
                                    .cell(layer.style.clone())
                                    .cell(Cell::text(layer.objects.to_string()).read_only())
                                    .disabled(layer.name == XREF)
                            })
                            .collect()
                    })
                    .grid(),
            )
            .into_any_element()
    }

    fn page_setups(&self) -> Div {
        panel(SETUPS_HEIGHT)
            .child(PanelHeader::new("Page setups · zebra"))
            .child(
                Table::new("page-setups", &self.tables.setups)
                    .columns([
                        Column::new("name", "Name").flex().min_width(120.),
                        Column::new("paper", "Paper").width(76.),
                        Column::new("scale", "Scale").width(64.).numeric(),
                    ])
                    .rows((0..PAGE_SETUPS.len()).collect::<Vec<_>>(), |range, _, _| {
                        range
                            .map(|row| {
                                let (name, paper, scale) = PAGE_SETUPS[row];
                                TableRow::new().cell(name).cell(paper).cell(scale)
                            })
                            .collect()
                    })
                    .striped()
                    .separators(false),
            )
    }

    fn xrefs(&self) -> Div {
        panel(EMPTY_HEIGHT)
            .child(PanelHeader::new("External references").count("0"))
            .child(
                Table::new("xrefs", &self.tables.xrefs)
                    .columns([
                        Column::new("name", "Reference").flex(),
                        Column::new("status", "Status").width(96.),
                    ])
                    .empty(
                        EmptyState::new(Glyph::Empty, "No external references")
                            .hint("The drawings in this batch attach no xrefs."),
                    ),
            )
    }
}
