//! Date fields, the calendar, tag inputs, the command palette and pagination.
use super::{FIELD_WIDTH, GalleryPage, sample, sample_group, wrap};
use crate::theme;
use crate::{
    self as ui, Button, Calendar, CalendarState, CommandPalette, DatePickerState, FormRow,
    FormSection, Glyph, Pagination, PaletteCommand, TagInput, TagInputState, TagsChanged, TextExt,
    Tone, text,
};
use gpui_kit::component::Sizable;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Styled, Window, div,
    px,
};

const LAYERS: [&str; 4] = ["A-WALL", "A-DOOR", "A-GLAZ", "A-FURN"];
const DRAWINGS: usize = 248;
const PER_PAGE: usize = 25;

pub struct Picks {
    issued: Entity<DatePickerState>,
    due: Entity<DatePickerState>,
    form_due: Entity<DatePickerState>,
    calendar: Entity<CalendarState>,
    layers: Entity<TagInputState>,
    no_layers: Entity<TagInputState>,
    form_layers: Entity<TagInputState>,
    fixed_layers: Entity<TagInputState>,
    page: usize,
}

impl Picks {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let tags = |tags: &[&'static str], window: &mut Window, cx: &mut Context<GalleryPage>| {
            ui::tag_input_state("Add a layer", tags.iter().copied(), window, cx)
        };
        let form_layers = tags(&LAYERS[..1], window, cx);
        cx.subscribe(&form_layers, |_, _, _: &TagsChanged, cx| cx.notify())
            .detach();
        Self {
            issued: ui::date_state(Some("2026-12-02"), window, cx),
            due: ui::date_state(None, window, cx),
            form_due: ui::date_state(Some("2026-11-20"), window, cx),
            calendar: cx.new(|cx| CalendarState::new(window, cx)),
            layers: tags(&LAYERS, window, cx),
            no_layers: tags(&[], window, cx),
            form_layers,
            fixed_layers: tags(&LAYERS[..2], window, cx),
            page: 4,
        }
    }
}

pub(super) fn palette(window: &mut Window, cx: &mut App) {
    let said = |what: &'static str| {
        move |window: &mut Window, cx: &mut App| ui::notify(Tone::Neutral, what, window, cx)
    };
    CommandPalette::new("Run a command or open a page")
        .group(
            "Batch",
            [
                PaletteCommand::new("Run batch")
                    .icon(Glyph::Run)
                    .shortcut("f5")
                    .on_run(said("Run batch")),
                PaletteCommand::new("Add drawings…")
                    .icon(Glyph::Add)
                    .shortcut("ctrl-o")
                    .keywords(["open", "dwg"])
                    .on_run(said("Add drawings")),
                PaletteCommand::new("Save as preset")
                    .icon(Glyph::Save)
                    .shortcut("ctrl-shift-s")
                    .on_run(said("Save as preset")),
            ],
        )
        .group(
            "Go to",
            [
                PaletteCommand::new("History")
                    .keywords(["runs", "log"])
                    .on_run(said("History")),
                PaletteCommand::new("Script library")
                    .icon(Glyph::Folder)
                    .on_run(said("Script library")),
                PaletteCommand::new("Settings")
                    .icon(Glyph::Settings)
                    .shortcut("ctrl-,")
                    .on_run(said("Settings")),
            ],
        )
        .open(window, cx)
}

impl GalleryPage {
    pub(super) fn picks(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let picks = &self.picks;
        let compact = ui::is_compact(window);
        let dates = sample_group("A date that opens the calendar and can be cleared")
            .child(
                wrap()
                    .child(ui::date_field(&picks.issued, "Issue date", FIELD_WIDTH))
                    .child(self.trigger(
                        "date-picker",
                        ui::date_field(&picks.due, "Due date", FIELD_WIDTH),
                    )),
            )
            .child(text::section_label("Calendar, inline"))
            .child(div().flex().child(Calendar::new(&picks.calendar).small()));
        let tags = sample_group("Enter or a comma adds a tag; Backspace removes the last")
            .child(TagInput::new(&picks.layers))
            .child(TagInput::new(&picks.no_layers))
            .child(text::section_label("Disabled"))
            .child(TagInput::new(&picks.fixed_layers).disabled(true));
        let few = picks.form_layers.read(cx).tags().len() < 2;
        let form = FormSection::new("In a form")
            .description("Dates and tags take their error from FormRow::error too.")
            .child(
                FormRow::new("Due date")
                    .fit()
                    .error(Some("The due date is before the issue date."))
                    .compact(compact)
                    .child(ui::date_field(&picks.form_due, "Due date", FIELD_WIDTH)),
            )
            .child(
                FormRow::new("Layers to plot")
                    .hint("At least two.")
                    .error(few.then_some("Add at least two layers."))
                    .compact(compact)
                    .child(div().flex_1().child(TagInput::new(&picks.form_layers))),
            );
        (
            vec![sample("Date field and calendar", dates)],
            vec![sample("Tag input", tags), form.into_any_element()],
        )
    }

    pub(super) fn finders(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let page = self.picks.page;
        let pages = DRAWINGS.div_ceil(PER_PAGE);
        let turn = cx.listener(|gallery, page: &usize, _, cx| {
            gallery.picks.page = *page;
            cx.notify();
        });
        let first = (page - 1) * PER_PAGE + 1;
        let last = (page * PER_PAGE).min(DRAWINGS);
        let command = sample_group("Search, arrow keys and Enter; grouped, with shortcut hints")
            .child(
                text::row()
                    .gap(px(theme::metrics().s12))
                    .child(
                        Button::new("open-palette", "Open command palette")
                            .icon(Glyph::Search)
                            .on_click(|_, window, cx| palette(window, cx)),
                    )
                    .child(ui::kbd("ctrl-shift-p")),
            );
        let paging = sample_group("Numbered, with the range it stands for")
            .child(
                wrap()
                    .justify_between()
                    .child(
                        text::small(format!("Drawings {first} to {last} of {DRAWINGS}"))
                            .flex_none()
                            .tabular(),
                    )
                    .child(
                        Pagination::new("drawing-pages")
                            .current_page(page)
                            .total_pages(pages)
                            .small()
                            .on_click(turn),
                    ),
            )
            .child(text::section_label("Compact, and a single page"))
            .child(
                wrap()
                    .child(
                        Pagination::new("compact-pages")
                            .current_page(page)
                            .total_pages(pages)
                            .compact()
                            .small(),
                    )
                    .child(
                        Pagination::new("one-page")
                            .current_page(1)
                            .total_pages(1)
                            .small(),
                    ),
            );
        (
            vec![sample("Command palette", command)],
            vec![sample("Pagination", paging)],
        )
    }
}
