//! A markups list: thousands of markups grouped by page, author, type or
//! status, filtered by chips, with search hits marked on the scrollbar.
use super::GalleryPage;
use crate::theme::{self, Tone, palette};
use crate::{
    self as ui, Cell, Column, FilterBar, Glyph, Group, InputState, Menu, MenuButton, MenuItem,
    PanelHeader, Table, TableRow, TableState, text,
};
use gpui_kit::{
    AppContext, Context, Div, Entity, ParentElement, SharedString, Styled, Window, div, px,
};
use std::collections::BTreeSet;
use std::rc::Rc;

const TOTAL: usize = 2_400;
const PAGES: usize = 12;
const HEIGHT: f32 = 520.;
const AUTHORS: [&str; 4] = ["Ana Ruiz", "Ben Okoye", "Chen Wei", "Dana Pike"];
const KINDS: [(&str, Glyph); 4] = [
    ("Text", Glyph::Edit),
    ("Cloud", Glyph::Warning),
    ("Dimension", Glyph::Ruler),
    ("Stamp", Glyph::Pin),
];
const STATUSES: [(&str, Tone); 4] = [
    ("Open", Tone::Info),
    ("Accepted", Tone::Success),
    ("Rejected", Tone::Danger),
    ("Completed", Tone::Neutral),
];
const SUBJECTS: [&str; 5] = [
    "Door D-12",
    "Clash at grid C4",
    "Fire rating",
    "Window W-03",
    "Stair core",
];
/// Grouping choices, as indexes into a markup's fields.
const GROUPS: [&str; 4] = ["Page", "Author", "Type", "Status"];
/// A hit of the search, marked on the scrollbar.
const HIT: &str = "Door";

struct Markup {
    page: usize,
    author: usize,
    kind: usize,
    status: usize,
    subject: String,
    metres: f32,
}

fn markups() -> Vec<Markup> {
    let mut seed = 7_u64;
    let mut next = |bound: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as usize) % bound
    };
    (0..TOTAL)
        .map(|at| Markup {
            page: at * PAGES / TOTAL,
            author: next(AUTHORS.len()),
            kind: next(KINDS.len()),
            status: next(STATUSES.len()),
            subject: format!("{} #{at}", SUBJECTS[next(SUBJECTS.len())]),
            metres: next(400) as f32 / 10.,
        })
        .collect()
}

/// A filter in force: a field of a markup, and the value it must have.
#[derive(Clone, Copy, PartialEq)]
struct Filter {
    field: usize,
    value: usize,
}

impl Filter {
    fn label(self) -> String {
        match self.field {
            0 => format!("Author: {}", AUTHORS[self.value]),
            1 => format!("Type: {}", KINDS[self.value].0),
            _ => format!("Status: {}", STATUSES[self.value].0),
        }
    }
    fn passes(self, markup: &Markup) -> bool {
        [markup.author, markup.kind, markup.status][self.field] == self.value
    }
}

pub(super) struct Markups {
    table: Entity<TableState<usize>>,
    search: Entity<InputState>,
    data: Rc<Vec<Markup>>,
    group: usize,
    filters: Vec<Filter>,
}

impl Markups {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let table = cx.new(|cx| TableState::new(window, cx));
        table.update(cx, |table, cx| {
            table.set_group_collapsed("0-3", true, cx);
            table.select(|selection| selection.add([1, 2, 3, 205, 206, 399, 400]), cx)
        });
        cx.observe(&table, |_, _, cx| cx.notify()).detach();
        let search = ui::input_state("Filter markups", window, cx);
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            table,
            search,
            data: Rc::new(markups()),
            group: 0,
            filters: vec![Filter { field: 2, value: 0 }, Filter { field: 0, value: 1 }],
        }
    }

    /// The markups that pass, ordered by the grouping, and its groups.
    fn view(&self, cx: &gpui_kit::App) -> (Vec<usize>, Vec<Group>) {
        let typed = self.search.read(cx).value().to_lowercase();
        let key = |m: &Markup| [m.page, m.author, m.kind, m.status][self.group];
        let mut rows: Vec<usize> = (0..TOTAL)
            .filter(|at| {
                let m = &self.data[*at];
                self.filters.iter().all(|filter| filter.passes(m))
                    && m.subject.to_lowercase().contains(&typed)
            })
            .collect();
        rows.sort_by_key(|at| key(&self.data[*at]));
        let mut groups: Vec<(usize, usize, f32)> = Vec::new();
        for at in &rows {
            let m = &self.data[*at];
            match groups.last_mut() {
                Some((k, len, metres)) if *k == key(m) => {
                    *len += 1;
                    *metres += m.metres;
                }
                _ => groups.push((key(m), 1, m.metres)),
            }
        }
        let groups = groups
            .into_iter()
            .map(|(k, len, metres)| {
                let label = match self.group {
                    0 => format!("Page {}", k + 1),
                    1 => AUTHORS[k].to_string(),
                    2 => KINDS[k].0.to_string(),
                    _ => STATUSES[k].0.to_string(),
                };
                Group::new(format!("{}-{k}", self.group), label, len)
                    .summary(format!("{metres:.1} m"))
            })
            .collect();
        (rows, groups)
    }
}

fn kind_cell(kind: usize) -> Cell {
    Cell::element(ui::icon(KINDS[kind].1, theme::metrics().icon_sm).text_color(palette().muted))
        .tooltip(KINDS[kind].0)
}

fn status_cell(status: usize) -> Cell {
    let (name, tone) = STATUSES[status];
    Cell::element(
        div()
            .flex()
            .items_center()
            .gap(px(theme::metrics().s6))
            .child(text::dot(tone))
            .child(text::small(name)),
    )
    .tooltip(name)
}

impl GalleryPage {
    pub(super) fn markups(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.markups;
        let (rows, groups) = state.view(cx);
        let shown = rows.len();
        let data = state.data.clone();
        let hits: BTreeSet<usize> = rows
            .iter()
            .copied()
            .filter(|at| data[*at].subject.contains(HIT))
            .collect();
        let page = cx.entity();
        let chips = state.filters.iter().copied().enumerate().fold(
            FilterBar::new("markup-filters")
                .field(&state.search)
                .count(format!("{shown}/{TOTAL}")),
            |bar, (at, filter)| {
                let page = page.clone();
                bar.chip(filter.label(), move |_, cx| {
                    page.update(cx, |page, cx| {
                        page.markups.filters.remove(at);
                        cx.notify();
                    })
                })
            },
        );
        let (add, regroup) = (page.clone(), page.clone());
        let bar = chips.add_menu(move |_, cx| {
            let active = add.read(cx).markups.filters.clone();
            let mut menu = Menu::new();
            for (field, values) in [(0, AUTHORS.len()), (1, KINDS.len()), (2, STATUSES.len())] {
                for value in 0..values {
                    let filter = Filter { field, value };
                    let page = add.clone();
                    menu = menu.item(
                        MenuItem::new(filter.label())
                            .disabled(active.contains(&filter))
                            .on_click(move |_, _, cx| {
                                page.update(cx, |page, cx| {
                                    page.markups.filters.push(filter);
                                    cx.notify();
                                })
                            }),
                    );
                }
                menu = menu.separator();
            }
            menu
        });
        let group = state.group;
        let by = MenuButton::new("group-by", format!("Group by {}", GROUPS[group]))
            .small()
            .menu(move |_, _| {
                let page = regroup.clone();
                Menu::new().choice(GROUPS, Some(group), move |at, _, cx| {
                    let at = *at;
                    page.update(cx, |page, cx| {
                        page.markups.group = at;
                        cx.notify();
                    })
                })
            });
        let keys: Rc<[usize]> = rows.into();
        let order = keys.clone();
        let table = state.table.clone();
        let selected = {
            let chosen = table.read(cx).selection();
            keys.iter().filter(|key| chosen.contains(*key)).count()
        };
        let marked = hits.clone();
        let grid = Table::new("markups", &state.table)
            .columns([
                Column::new("kind", "").width(32.),
                Column::new("subject", "Subject").flex().min_width(160.),
                Column::new("author", "Author").width(110.),
                Column::new("status", "Status").width(110.),
                Column::new("length", "Length").width(80.).numeric(),
            ])
            .group_by(groups)
            .markers(
                {
                    let table = state.table.clone();
                    move |cx| table.read(cx).marks(&marked)
                },
                Tone::Warning,
            )
            .rows(keys, move |range, _, _| {
                range
                    .map(|position| {
                        let m = &data[order[position]];
                        TableRow::new()
                            .cell(kind_cell(m.kind))
                            .cell(SharedString::from(m.subject.clone()))
                            .cell(AUTHORS[m.author])
                            .cell(status_cell(m.status))
                            .cell(format!("{:.1} m", m.metres))
                    })
                    .collect()
            });
        ui::panel()
            .flex_none()
            .h(px(HEIGHT))
            .child(
                PanelHeader::new("Markups")
                    .selected(selected, shown)
                    .child(by),
            )
            .child(ui::panel_toolbar().child(bar))
            .child(grid)
    }
}
