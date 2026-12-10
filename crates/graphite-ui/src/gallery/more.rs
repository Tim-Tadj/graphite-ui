//! Avatars, ratings, markdown, description lists, hover cards, carousels,
//! gauges and timelines; then the JSON viewer, the ramp editor and the log
//! console.
use super::{GalleryPage, sample, wrap};
use crate::theme::{self, palette};
use crate::{
    self as ui, Avatar, AvatarGroup, AvatarSize, Carousel, CarouselIndex, ColorRamp,
    DescriptionList, Gauge, HoverCard, ImageSource, JsonView, JsonViewState, KeyValue, LabelSide,
    LogView, Markdown, RampEditor, RampState, Rating, Timeline, TimelineEvent, Tone, text,
};
use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement, ParentElement, Styled, Window, div, hsla, px,
};
use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::{Value, json};
use std::io::Cursor;

const PEOPLE: [&str; 6] = [
    "Ada Lovelace",
    "Grace Hopper",
    "Edsger Dijkstra",
    "Katherine Johnson",
    "Alan Turing",
    "Margaret Hamilton",
];
const LOAD: [(f32, Tone); 3] = [
    (0., Tone::Success),
    (70., Tone::Warning),
    (90., Tone::Danger),
];
const LEVEL: [(f32, Tone); 3] = [
    (0., Tone::Danger),
    (20., Tone::Warning),
    (50., Tone::Success),
];
const SLIDES: [(&str, &str); 4] = [
    ("A-101", "Ground floor plan"),
    ("A-102", "Reflected ceiling"),
    ("A-201", "North elevation"),
    ("A-301", "Building section"),
];
const MARKDOWN: &str = "## Issue notes

Sheet **A-101** moves to revision `C`. See the [register](https://example.com/register).

- Dimensions follow the 1:100 plot scale
- Layer names are checked on export

> Frozen layers are skipped.

```lisp
;; Write every layer name.
(setq layers (tblnext \"LAYER\" T))
(princ 42)
```

| Sheet | Scale |
| ----- | ----- |
| A-101 | 1:100 |
| A-201 | 1:50  |
";
const LOG: &str = "10:24:01  Opened A-101 Ground Floor Plan.dwg
10:24:02  Warning: layer HATCH not found
10:24:03  Plotting A-101 to PDF
10:24:05  A-101 completed
10:24:06  Opened A-102 Reflected Ceiling.dwg
10:24:07  Error: command _AUDIT failed
10:24:08  Warning: 3 xrefs unresolved
10:24:09  A-102 stopping after error
10:24:10  Opened A-201 North Elevation.dwg
10:24:12  A-201 completed
10:24:13  Queued 2 more drawings";

pub struct More {
    slides: CarouselIndex,
    portrait: ImageSource,
    json: Entity<JsonViewState>,
    ramp: Entity<RampState>,
    log: Vec<String>,
}

/// A small gradient, so the avatar with a picture is not the same as one
/// with initials.
fn portrait() -> ImageSource {
    let image = RgbaImage::from_fn(48, 48, |x, y| {
        Rgba([60 + x as u8 * 3, 120, 220 - y as u8 * 3, 255])
    });
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("a PNG encodes into memory");
    ImageSource::bytes(bytes.into_inner())
}

/// A document with a long array, to show that opening it costs only the rows
/// on screen.
fn document() -> Value {
    let sheets = SLIDES.map(|(number, title)| {
        json!({"number": number, "title": title, "scale": "1:100", "frozen": number == "A-201"})
    });
    let points: Vec<Value> = (0..20_000)
        .map(|n| json!({"id": n, "x": f64::from(n) * 0.25, "y": f64::from(n % 97) * 1.5}))
        .collect();
    json!({
        "project": "Riverside Clinic",
        "revision": "C",
        "units": "mm",
        "approved": null,
        "sheets": sheets,
        "plot style": {"name": "monochrome", "lineweight": 0.25},
        "points": points,
    })
}

impl More {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let ramp = ColorRamp::new([
            (0., hsla(0.62, 0.7, 0.35, 1.)),
            (0.4, hsla(0.5, 0.65, 0.5, 1.)),
            (0.7, hsla(0.14, 0.9, 0.55, 1.)),
            (1., hsla(0.02, 0.8, 0.5, 1.)),
        ]);
        Self {
            slides: ui::carousel_state(SLIDES.len(), cx),
            portrait: portrait(),
            json: ui::json_state(document(), window, cx),
            ramp: ui::ramp_state(ramp, window, cx),
            log: LOG.lines().map(str::to_owned).collect(),
        }
    }
}

fn avatars(more: &More) -> AnyElement {
    let sizes = [AvatarSize::Small, AvatarSize::Medium, AvatarSize::Large];
    sample(
        "Avatars and ratings",
        text::column()
            .gap(px(theme::metrics().s12))
            .child(wrap().children(sizes.map(|size| {
                Avatar::new(PEOPLE[0])
                    .id(("size", size as usize))
                    .size(size)
            })))
            .child(
                wrap()
                    .child(
                        Avatar::new(PEOPLE[1])
                            .id("row-portrait")
                            .image(more.portrait.clone()),
                    )
                    .children(PEOPLE.iter().skip(2).map(|name| Avatar::new(*name)))
                    .child(Avatar::new("Sheet check").tone(Tone::Neutral)),
            )
            .child(
                AvatarGroup::new()
                    .avatars(PEOPLE.map(|name| Avatar::new(name).id(format!("stack-{name}"))))
                    .limit(4),
            )
            .child(
                wrap()
                    .gap(px(theme::metrics().s16))
                    .child(Rating::new("rating-read", 3).name("Review score"))
                    .child(
                        Rating::new("rating-edit", 2)
                            .name("Your score")
                            .max(7)
                            .on_change(|_, _, _| {}),
                    ),
            ),
    )
}

fn descriptions() -> AnyElement {
    let list = |side| {
        DescriptionList::new()
            .labels(side)
            .item("Sheet", "A-101")
            .item("Revision", "C")
            .item("Scale", "1:100 at A1")
            .item("Layers", "42, 3 frozen")
            .row(
                "Path",
                text::mono(r"C:\Projects\Riverside Clinic\A-101.dwg"),
                2,
            )
    };
    sample(
        "Description list",
        text::column()
            .gap(px(theme::metrics().s12))
            .child(list(LabelSide::Beside))
            .child(list(LabelSide::Above).bordered(true)),
    )
}

fn hover_cards(page: &GalleryPage, more: &More) -> AnyElement {
    let sheet = HoverCard::new("hover-sheet")
        .trigger(
            page.trigger(
                "hover-card",
                div()
                    .id("hover-sheet-trigger")
                    .child(text::body("A-101 Ground Floor Plan").text_color(palette().accent)),
            ),
        )
        .content(|_, _| {
            KeyValue::new()
                .label_width(theme::metrics().fact_label * 0.75)
                .item("Revision", "C")
                .item("Scale", "1:100 at A1")
                .item("Issued", "02 Dec 2026")
        });
    let person = HoverCard::new("hover-person")
        .trigger(
            Avatar::new(PEOPLE[1])
                .id("hover-portrait")
                .image(more.portrait.clone()),
        )
        .content(|_, _| {
            text::column()
                .child(text::heading(PEOPLE[1]))
                .child(text::hint("Drafting lead · 14 sheets this week"))
        });
    sample(
        "Hover card",
        text::column()
            .gap(px(theme::metrics().s8))
            .child(text::hint("Rest the pointer on a name or a face."))
            .child(wrap().child(sheet).child(person)),
    )
}

fn gauges() -> AnyElement {
    let gap = px(theme::metrics().s12);
    sample(
        "Gauges",
        text::column()
            .gap(gap)
            .child(
                Gauge::linear("gauge-cpu", "Plot queue", 42.)
                    .unit("%")
                    .bands(LOAD),
            )
            .child(
                Gauge::linear("gauge-disk", "Disk", 78.)
                    .unit("%")
                    .bands(LOAD),
            )
            .child(
                Gauge::linear("gauge-full", "Archive", 94.)
                    .unit("%")
                    .bands(LOAD),
            )
            .child(
                Gauge::linear("gauge-plain", "Progress", 6.5)
                    .range(0., 10.)
                    .decimals(1)
                    .unit("of 10"),
            )
            .child(
                wrap()
                    .gap(px(theme::metrics().s16))
                    .child(
                        Gauge::radial("dial-ok", "Memory", 42.)
                            .unit("%")
                            .bands(LOAD),
                    )
                    .child(Gauge::radial("dial-warn", "CPU", 78.).unit("%").bands(LOAD))
                    .child(Gauge::radial("dial-bad", "Disk", 94.).unit("%").bands(LOAD))
                    .child(
                        Gauge::radial("dial-low", "Battery", 18.)
                            .unit("%")
                            .bands(LEVEL),
                    ),
            ),
    )
}

fn markdown() -> AnyElement {
    sample("Markdown", Markdown::new("markdown-sample", MARKDOWN))
}

fn carousel(more: &More) -> AnyElement {
    let slides = SLIDES.map(|(number, title)| {
        let p = palette();
        text::column()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(theme::metrics().s4))
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(p.border)
            .bg(p.sunken)
            .child(text::title(number))
            .child(text::small(title))
    });
    let carousel = slides.into_iter().fold(
        Carousel::new("carousel-sheets", &more.slides)
            .name("Sheets")
            .height(theme::metrics().fill_min_height * 0.5),
        |carousel, slide| carousel.slide(slide),
    );
    sample("Carousel", carousel)
}

fn timeline() -> AnyElement {
    sample(
        "Timeline",
        Timeline::new("timeline-run", "Batch run")
            .event(
                TimelineEvent::new("10:24", "Batch started").detail("4 drawings, headless console"),
            )
            .event(
                TimelineEvent::new("10:25", "A-101 completed")
                    .tone(Tone::Success)
                    .glyph(ui::Glyph::Success),
            )
            .event(
                TimelineEvent::new("10:26", "Layer HATCH not found")
                    .tone(Tone::Warning)
                    .detail("Continued with the default layer."),
            )
            .event(
                TimelineEvent::new("10:27", "A-102 failed")
                    .tone(Tone::Danger)
                    .detail("Later drawings were not run."),
            ),
    )
}

impl GalleryPage {
    pub(super) fn more(&self) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let more = &self.more;
        (
            vec![
                avatars(more),
                descriptions(),
                hover_cards(self, more),
                gauges(),
            ],
            vec![markdown(), carousel(more), timeline()],
        )
    }

    pub(super) fn tools(&self, cx: &App) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let more = &self.more;
        let height = theme::metrics().fill_min_height * 1.6;
        let swatch = theme::metrics().icon_md;
        let output = more.ramp.read(cx).ramp().samples(12);
        let json = sample(
            "JSON viewer",
            div()
                .h(px(height))
                .flex()
                .child(JsonView::new("json-sample", &more.json)),
        );
        let ramp =
            sample(
                "Gradient ramp",
                text::column()
                    .gap(px(theme::metrics().s8))
                    .child(RampEditor::new("ramp-sample", &more.ramp))
                    .child(text::section_label("Output: 12 samples"))
                    .child(text::row().gap(px(0.)).children(output.into_iter().map(
                        |[r, g, b]| div().size(px(swatch)).bg(gpui_kit::Rgba { r, g, b, a: 1. }),
                    ))),
            );
        let log = sample(
            "Log console",
            div().h(px(height)).flex().child(
                LogView::new("log-console")
                    .lines(more.log.iter().cloned())
                    .filters(true)
                    .follow(true),
            ),
        );
        (vec![json, ramp], vec![log])
    }
}
