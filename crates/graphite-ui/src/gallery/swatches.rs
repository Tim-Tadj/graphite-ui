//! Swatches, swatch grids, and the colour and style pickers of a menu.
use super::{GalleryPage, sample, sample_group, wrap};
use crate::theme::{self, palette};
use crate::{
    Button, Chip, ChipPart, ColourPicker, ColourPickerEvent, ColourPickerState, Dash, GalleryItem,
    Glyph, Menu, MenuButton, Swatch, SwatchGrid, TextExt, colour_picker_state, hex_string, text,
};
use gpui_kit::{
    AnyElement, Context, Entity, Hsla, IntoElement, ParentElement, Styled, Window, div, hsla, px,
};

/// Line weights, as pixels of a drawn rule.
const STYLES: [(&str, f32); 4] = [
    ("Hairline", 1.),
    ("Light", 2.),
    ("Regular", 4.),
    ("Heavy", 8.),
];

/// The nine colours an active palette holds.
const PALETTE: usize = 9;

pub struct Swatches {
    colour: usize,
    style: usize,
    picker: Entity<ColourPickerState>,
    shown: String,
    added: Vec<Hsla>,
}

impl Swatches {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let start = palette().categorical[2];
        let picker = colour_picker_state(start, window, cx);
        cx.subscribe(&picker, |page, _, event: &ColourPickerEvent, cx| {
            page.swatches.shown = match event {
                ColourPickerEvent::Preview(c) => format!("Previewing {}", hex_string(*c)),
                ColourPickerEvent::Commit(c) => format!("Committed {}", hex_string(*c)),
                ColourPickerEvent::Cancel(c) => format!("Cancelled, back to {}", hex_string(*c)),
            };
            cx.notify();
        })
        .detach();
        Self {
            colour: 0,
            style: 0,
            picker,
            shown: format!("Starts at {}", hex_string(start)),
            added: vec![],
        }
    }
}

fn faces() -> impl IntoElement {
    let p = palette();
    let blue = p.categorical[0];
    wrap()
        .child(Swatch::new(blue).name("Solid"))
        .child(
            Swatch::new(blue)
                .fill(Some(p.categorical[1]))
                .name("Outline and fill"),
        )
        .child(Swatch::new(blue).fill(None).name("Outline only"))
        .child(Swatch::none())
        .child(Swatch::mixed())
        .child(Swatch::new(blue).selected(true).name("Selected solid"))
        .child(
            Swatch::new(p.categorical[2])
                .fill(None)
                .selected(true)
                .name("Selected outline"),
        )
        .child(
            Swatch::new(hsla(0., 0., 1., 1.))
                .selected(true)
                .name("Selected white"),
        )
        .child(Swatch::none().selected(true))
}

fn chips(cx: &mut Context<GalleryPage>) -> impl IntoElement {
    let p = palette();
    let (blue, orange) = (p.categorical[0], p.categorical[1]);
    let full = |id: &'static str| {
        Chip::new(id)
            .part(ChipPart::glyph(Glyph::Edit).tooltip("Pen tool"))
            .part(ChipPart::swatch(Swatch::new(blue), Swatch::new(orange)).tooltip("Line and fill"))
            .part(ChipPart::stroke(2., Dash::Dashed).tooltip("Dashed, 2 pt"))
            .part(ChipPart::opacity(blue, 0.6).tooltip("Opacity 60%"))
    };
    let page_id = cx.entity();
    let flash = Button::new("chip-flash", "Flash opacity")
        .small()
        .on_click(move |_, _, cx| {
            Chip::flash("chip-live", 3, cx);
            page_id.update(cx, |_, cx| cx.notify());
        });
    text::column()
        .items_start()
        .gap(px(theme::metrics().s16))
        .child(full("chip-tool").name("Tool defaults"))
        .child(
            full("chip-selection")
                .name("Selection style")
                .handles(true)
                .badge(3),
        )
        .child(
            Chip::new("chip-mixed")
                .name("Mixed selection")
                .part(ChipPart::glyph(Glyph::Edit).tooltip("Selection"))
                .part(ChipPart::swatch(Swatch::mixed(), Swatch::none()).tooltip("Mixed line, no fill"))
                .part(ChipPart::stroke(6., Dash::Dotted).tooltip("Dotted, 6 pt"))
                .handles(true)
                .badge(12),
        )
        .child(
            Chip::new("chip-measure")
                .name("Measure tool")
                .part(ChipPart::glyph(Glyph::Ruler).tooltip("Measure tool"))
                .part(ChipPart::text("m").tooltip("Unit: metres"))
                .part(ChipPart::text("0.000").tooltip("Precision: 3 places")),
        )
        .child(
            wrap()
                .child(full("chip-live").name("Live chip"))
                .child(flash),
        )
        .child(text::small("Each part is a tab stop with a tooltip; handles mark a selection and the badge counts it.").muted())
}

impl GalleryPage {
    pub(super) fn swatches(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let (colour, style) = (self.swatches.colour, self.swatches.style);
        // Index 0 is "no colour"; the rest are the categorical colours.
        let all = move || {
            std::iter::once(Swatch::none().key_hint("0"))
                .chain(Swatch::categorical())
                .enumerate()
                .map(move |(at, swatch)| swatch.selected(at == colour))
                .collect::<Vec<_>>()
        };
        let pick_colour = cx.listener(|page, at: &usize, _, cx| {
            page.swatches.colour = *at;
            cx.notify();
        });
        let pick_colour = std::rc::Rc::new(pick_colour);
        let (for_grid, for_menu) = (pick_colour.clone(), pick_colour);
        let grid = SwatchGrid::new("swatch-grid", all())
            .name("Line colour")
            .columns(9)
            .on_pick(move |at, window, cx| for_grid(at, window, cx));
        let colour_menu = move |_: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
            let pick = for_menu.clone();
            Menu::new()
                .label("Line colour")
                .swatches(all(), move |at, window, cx| pick(at, window, cx))
        };
        let styles = {
            let page = cx.entity();
            move |_: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
                let items = STYLES.iter().enumerate().map(|(at, (label, weight))| {
                    let page = page.clone();
                    let weight = *weight;
                    GalleryItem::new(label.to_lowercase(), *label)
                        .preview(move || div().w(px(48.)).h(px(weight)).bg(palette().text))
                        .checked(at == style)
                        .on_click(move |_, _, cx| {
                            page.update(cx, |page, cx| {
                                page.swatches.style = at;
                                cx.notify();
                            })
                        })
                });
                Menu::new()
                    .label("Line weight")
                    .gallery(2, items.collect::<Vec<_>>())
            }
        };
        let m = theme::metrics();
        let first = vec![
            sample(
                "Swatch faces",
                text::column()
                    .gap(px(m.s8))
                    .child(faces())
                    .child(text::small("Solid, outline with fill, outline, none, mixed; selected adds a ring and a check.").muted()),
            ),
            sample(
                "Swatch grid",
                text::column()
                    .gap(px(m.s8))
                    .child(grid)
                    .child(text::small("Arrows move, Enter picks, 0 to 8 pick directly.").muted()),
            ),
        ];
        let added = self.swatches.added.clone();
        let page = cx.entity();
        let picker = ColourPicker::new("colour-picker", &self.swatches.picker)
            .can_add(added.len() < PALETTE)
            .on_add(move |colour, _, cx| {
                let colour = *colour;
                page.update(cx, |page, cx| {
                    page.swatches.added.push(colour);
                    cx.notify();
                })
            });
        let picker = text::column()
            .gap(px(m.s8))
            .items_start()
            .child(picker)
            .child(
                wrap().children(
                    added
                        .into_iter()
                        .map(Swatch::new),
                ),
            )
            .child(text::small(self.swatches.shown.clone()).muted())
            .child(text::small("Drag the square or strip, or use arrows (Shift for 10 times); release or Enter commits, Esc restores.").muted());
        let second = vec![
            sample("Custom colour", picker),
            sample("Style chip", chips(cx)),
            sample(
                "In menus",
                sample_group("Menu::swatches and Menu::gallery").child(
                    wrap()
                        .child(self.trigger(
                            "swatch-menu",
                            MenuButton::new("swatch-menu-button", "Colour").menu(colour_menu),
                        ))
                        .child(self.trigger(
                            "style-gallery",
                            MenuButton::new("style-gallery-button", "Weight").menu(styles),
                        )),
                ),
            ),
        ];
        (first, second)
    }
}
