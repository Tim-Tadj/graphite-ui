//! Searchable grids of the built-in glyphs by subject and, with the
//! `phosphor` feature, the whole Phosphor set; a style check of every
//! domain icon at 16 and 20 px; and panels under theme scopes.
use super::{GalleryPage, sample, wrap};
use crate::theme::{self, Density, Seeds, ThemeSpec, palette};
use crate::{self as ui, Button, GeoGlyph, Glyph, PanelHeader, TextExt, text};
use gpui_kit::component::IconNamed;
use gpui_kit::{AnyElement, App, IntoElement, ParentElement, Styled, div, px};

/// Tiles drawn for a set before the search narrows it.
const SHOWN: usize = 240;
const TILE: f32 = 112.;

fn matching<T: Copy + std::fmt::Debug>(all: &[T], query: &str) -> Vec<(T, String)> {
    all.iter()
        .map(|glyph| (*glyph, format!("{glyph:?}")))
        .filter(|(_, name)| name.to_lowercase().contains(query))
        .collect()
}

fn set<T: IconNamed + Copy + std::fmt::Debug>(
    title: &'static str,
    all: &[T],
    query: &str,
) -> Option<AnyElement> {
    let found = matching(all, query);
    if found.is_empty() && !query.is_empty() {
        return None;
    }
    let p = palette();
    let grid = wrap().children(found.iter().take(SHOWN).map(|(glyph, name)| {
        text::column()
            .w(px(TILE))
            .items_center()
            .gap(px(theme::metrics().s4))
            .py(px(theme::metrics().s8))
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(p.border)
            .child(ui::icon(*glyph, theme::metrics().icon))
            .child(text::small(name.clone()).muted())
    }));
    let note = match found.len() {
        n if n > SHOWN => format!("{SHOWN} of {n}; search to narrow"),
        n => format!("{n} icons"),
    };
    Some(sample(
        title,
        text::column()
            .gap(px(theme::metrics().s8))
            .child(text::small(note).faint())
            .child(grid),
    ))
}

/// Each subject's icons in a row at 16 px over the same row at 20 px, so
/// drawn ones sit beside Phosphor ones of the same subject.
fn style_check() -> AnyElement {
    let row = |glyphs: &[GeoGlyph], size: f32| {
        wrap()
            .gap(px(theme::metrics().s12))
            .children(glyphs.iter().map(move |glyph| ui::icon(*glyph, size)))
    };
    sample(
        "Style check at 16 and 20 px",
        text::column()
            .gap(px(theme::metrics().s8))
            .children(GeoGlyph::CATEGORIES.iter().map(|(title, glyphs)| {
                text::column()
                    .gap(px(theme::metrics().s6))
                    .child(text::section_label(*title))
                    .child(row(glyphs, theme::metrics().icon))
                    .child(row(glyphs, theme::metrics().icon_md))
            })),
    )
}

/// The same panel under the theme in force, a compact scope, and a scope with
/// its own accent and rounder buttons.
fn scopes() -> AnyElement {
    let demo = |id: &'static str, title: &'static str| {
        ui::panel()
            .flex_1()
            .child(PanelHeader::new(title).count("2"))
            .child(
                ui::panel_body()
                    .child(
                        text::row()
                            .gap(px(theme::metrics().s8))
                            .child(Button::new((id, 0usize), "Apply").primary())
                            .child(Button::new((id, 1usize), "Cancel")),
                    )
                    .child(ui::checkbox((id, 2usize), "Snap to grid", true))
                    .child(text::small("Sizes and colours from the scope").muted()),
            )
    };
    let purple = ThemeSpec::from_seeds(Seeds {
        accent: 0x7a3fb0,
        ..Seeds::DEFAULT
    });
    sample(
        "Theme scopes",
        text::row()
            .items_start()
            .gap(px(theme::metrics().s12))
            .child(demo("regular", "Regular"))
            .child(theme::scope(
                |spec| spec.density = Density::Compact,
                || demo("compact", "Compact"),
            ))
            .child(theme::scope(
                |spec| {
                    (spec.light, spec.dark) = (purple.light, purple.dark);
                    spec.components.button.radius = Some(14.);
                },
                || demo("accent", "Accent"),
            )),
    )
}

impl GalleryPage {
    pub(super) fn icons(&self, cx: &App) -> AnyElement {
        let query = self.icon_search.read(cx).value().to_lowercase();
        let query = query.trim();
        text::column()
            .gap(px(theme::metrics().s8))
            .child(
                div()
                    .w(px(super::FIELD_WIDTH))
                    .child(ui::search_field(&self.icon_search)),
            )
            .children(query.is_empty().then(scopes))
            .children(query.is_empty().then(style_check))
            .children(set("Glyph: application", Glyph::ALL, query))
            .children(
                GeoGlyph::CATEGORIES
                    .iter()
                    .filter_map(|(title, glyphs)| set(title, glyphs, query)),
            )
            .children(phosphor(query))
            .into_any_element()
    }
}

#[cfg(feature = "phosphor")]
fn phosphor(query: &str) -> Option<AnyElement> {
    set("Phosphor", crate::Phosphor::ALL, query)
}

#[cfg(not(feature = "phosphor"))]
fn phosphor(_: &str) -> Option<AnyElement> {
    None
}
