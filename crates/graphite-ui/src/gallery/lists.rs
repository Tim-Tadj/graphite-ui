//! Lists: Ctrl and Shift multi-select, reorderable rows, two-line rows under
//! sections, static zebra rows and the empty list.
use super::{GalleryPage, SAMPLE_HEIGHT};
use crate::theme;
use crate::{
    self as ui, Badge, Button, EmptyState, Glyph, IconButton, List, ListRow, PanelHeader,
    Selection, Tone,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, IntoElement, KeyDownEvent,
    ParentElement, ScrollHandle, Styled, Window, px,
};

/// Name, modified, and whether the file is missing from disk.
const DRAWINGS: [(&str, &str, bool); 8] = [
    ("A-001 Cover Sheet.dwg", "Today 09:12", false),
    ("A-101 Ground Floor Plan.dwg", "Today 08:47", false),
    ("A-102 First Floor Plan.dwg", "Yesterday", false),
    ("A-201 Elevations North and East.dwg", "Yesterday", false),
    ("A-301 Building Sections.dwg", "02 Dec", false),
    ("A-501 Wall Details.dwg", "02 Dec", false),
    ("S-101 Foundation Plan.dwg", "Not found", true),
    ("M-101 Mechanical Layout.dwg", "28 Nov", false),
];
const SCRIPTS: [(&str, &str); 4] = [
    ("LAYERREPORT", "layer-report.lsp"),
    ("PURGEALL", "cleanup.lsp"),
    ("SETPLOTSTYLE", "plot-setup.lsp"),
    ("EXPORTPDF", "plot-setup.lsp"),
];
/// Runs before this index happened today.
const EARLIER: usize = 2;
const RUNS: [(&str, &str, Tone, &str); 5] = [
    (
        "Plot issue set to PDF",
        "Today at 10:24 · 12 drawings · 1 min 48 s",
        Tone::Success,
        "Succeeded",
    ),
    (
        "Purge and audit",
        "Today at 09:02 · 12 drawings · 3 warnings",
        Tone::Warning,
        "Needs review",
    ),
    (
        "Layer report",
        "04 Dec 2026 at 16:40 · 8 drawings",
        Tone::Success,
        "Succeeded",
    ),
    (
        "Bind xrefs, purge, audit and export every sheet of the issued-for-construction set to DWF and PDF",
        r"03 Dec 2026 at 11:15 · C:\Projects\Riverside Clinic\Architecture\Sheets\Issued for construction\Revision C",
        Tone::Danger,
        "Failed",
    ),
    (
        "Set plot styles",
        "01 Dec 2026 at 14:05 · 12 drawings",
        Tone::Neutral,
        "Stopped",
    ),
];
const PLOT_SETTINGS: [(&str, &str); 6] = [
    ("Plotter", "DWG To PDF.pc3"),
    ("Paper size", "ISO full bleed A1 (841 × 594 mm)"),
    ("Plot area", "Layout"),
    ("Plot scale", "1:1"),
    ("Plot style table", "monochrome.ctb"),
    ("Orientation", "Landscape"),
];

fn present() -> Vec<usize> {
    (0..DRAWINGS.len())
        .filter(|row| !DRAWINGS[*row].2)
        .collect()
}

/// The position a script is dragged from.
struct MovedScript(usize);

pub(super) struct Lists {
    drawings_focus: FocusHandle,
    runs_focus: FocusHandle,
    runs_scroll: ScrollHandle,
    drawings: Selection<usize>,
    scripts: Vec<usize>,
    script: usize,
    run: usize,
}

impl Lists {
    pub fn new(cx: &mut App) -> Self {
        let mut drawings = Selection::default();
        for row in [1, 2, 4] {
            drawings.select(row, false, true, &present());
        }
        Self {
            drawings_focus: cx.focus_handle(),
            runs_focus: cx.focus_handle(),
            runs_scroll: ScrollHandle::new(),
            drawings,
            scripts: (0..SCRIPTS.len()).collect(),
            script: 2,
            run: 1,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.drawings_focus, cx);
    }
}

fn frame(rows: usize, row: f32, bands: f32) -> Div {
    ui::panel().flex_none().h(px(theme::metrics().panel_header
        + bands
        + rows as f32 * row
        + 2.))
}

impl GalleryPage {
    pub(super) fn lists(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let empty = ui::panel()
            .flex_none()
            .h(px(SAMPLE_HEIGHT))
            .child(PanelHeader::new("External references").count("0"))
            .child(
                EmptyState::new(Glyph::Empty, "No external references")
                    .hint("The drawings in this batch attach no xrefs."),
            );
        (
            vec![
                self.drawings(window, cx),
                self.scripts(cx),
                empty.into_any_element(),
            ],
            vec![self.runs(window, cx), plot_settings()],
        )
    }

    fn drawings(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let lists = &self.lists;
        let selection = &lists.drawings;
        let focused = lists.drawings_focus.contains_focused(window, cx);
        let rows = DRAWINGS
            .iter()
            .enumerate()
            .map(|(row, (name, modified, missing))| {
                ListRow::new(("drawing", row), *name)
                    .meta(*modified)
                    .selected(selection.contains(row))
                    .cursor(focused && selection.is_cursor(row))
                    .focused(focused)
                    .disabled(*missing)
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.lists.drawings.click(row, event, &present(), cx);
                        cx.notify();
                    }))
                    .action(IconButton::new("folder", Glyph::FolderOpen, "Open folder").small())
                    .action(IconButton::new("remove", Glyph::Remove, "Remove").small())
            });
        let bulk = |id: &'static str, glyph: Glyph, label: &'static str| {
            IconButton::new(id, glyph, label)
                .small()
                .disabled(selection.is_empty())
        };
        frame(DRAWINGS.len(), theme::metrics().row, 0.)
            .child(
                PanelHeader::new("Drawings")
                    .selected(selection.len(), DRAWINGS.len())
                    .child(
                        Button::new("add-drawings", "Add drawings")
                            .small()
                            .icon(Glyph::Add),
                    )
                    .child(bulk("plot-selected", Glyph::Run, "Plot selected"))
                    .child(bulk("remove-selected", Glyph::Remove, "Remove selected")),
            )
            .child(
                List::new("drawings")
                    .focus(&lists.drawings_focus)
                    .on_key(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if this
                            .lists
                            .drawings
                            .key_down(event, &present(), cx)
                            .is_some()
                        {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_click_empty(cx.listener(|this, _, _, cx| {
                        this.lists.drawings.clear();
                        cx.notify();
                    }))
                    .children(rows),
            )
            .into_any_element()
    }

    fn scripts(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .lists
            .scripts
            .iter()
            .enumerate()
            .map(|(position, script)| {
                let (name, file) = SCRIPTS[*script];
                let script = *script;
                ListRow::new(("script", script), name)
                    .index(position + 1)
                    .mono()
                    .tag(file)
                    .selected(self.lists.script == script)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.lists.script = script;
                        cx.notify();
                    }))
                    .reorderable(
                        MovedScript(position),
                        name,
                        cx.listener(move |this, moved: &MovedScript, _, cx| {
                            let script = this.lists.scripts.remove(moved.0);
                            this.lists.scripts.insert(position, script);
                            cx.notify();
                        }),
                    )
                    .into_any_element()
            });
        frame(SCRIPTS.len(), theme::metrics().row, 0.)
            .child(PanelHeader::new("Load order · drag the grip to reorder"))
            .child(List::new("scripts").children(rows))
            .into_any_element()
    }

    fn runs(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.lists.runs_focus.contains_focused(window, cx);
        let row = |run: usize| {
            let (name, detail, tone, state) = RUNS[run];
            ListRow::new(("run", run), name)
                .leading(ui::dot(tone))
                .secondary(detail)
                .selected(self.lists.run == run)
                .focused(focused)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lists.run = run;
                    cx.notify();
                }))
                .child(Badge::new(state, tone))
        };
        frame(RUNS.len(), theme::metrics().row_two, 48.)
            .child(PanelHeader::new("Run history").count(RUNS.len().to_string()))
            .child(
                List::new("runs")
                    .focus(&self.lists.runs_focus)
                    .scroll(&self.lists.runs_scroll)
                    .on_key(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        let rows: Vec<usize> = (0..RUNS.len()).collect();
                        let key = &event.keystroke.key;
                        if let Some(run) = Selection::step(Some(&this.lists.run), key, &rows) {
                            cx.stop_propagation();
                            let sections = 1 + usize::from(run >= EARLIER);
                            this.lists.run = run;
                            this.lists.runs_scroll.scroll_to_item(run + sections);
                            cx.notify();
                        }
                    }))
                    .child(ui::list_section("Today"))
                    .children((0..EARLIER).map(row))
                    .child(ui::list_section("Earlier"))
                    .children((EARLIER..RUNS.len()).map(row)),
            )
            .into_any_element()
    }
}

fn plot_settings() -> AnyElement {
    let rows = PLOT_SETTINGS
        .iter()
        .enumerate()
        .map(|(row, (setting, value))| {
            ListRow::new(("setting", row), *setting)
                .meta(*value)
                .separator(false)
                .striped(row % 2 == 1)
        });
    frame(PLOT_SETTINGS.len(), theme::metrics().row, 0.)
        .child(PanelHeader::new("Plot settings · static rows, zebra"))
        .child(List::new("plot-settings").children(rows))
        .into_any_element()
}
