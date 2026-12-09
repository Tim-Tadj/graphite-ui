//! A person or thing as a round picture, or its initials on a tinted disc,
//! and a stack of them.
use crate::ids::part_id;
use crate::media::{Fit, Image, ImageSource};
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, Tone, palette};
use gpui_kit::base::{Avatar as BaseAvatar, AvatarFallback};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

/// The width of an avatar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AvatarSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl AvatarSize {
    fn edge(self) -> f32 {
        let m = theme::metrics();
        match self {
            Self::Small => m.control_sm,
            Self::Medium => m.icon_lg,
            Self::Large => m.row_two,
        }
    }
}

/// Up to two initials: the first letters of the first two words.
fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// The same name always gets the same tone, so a person keeps their colour.
fn tone_of(name: &str) -> Tone {
    const TONES: [Tone; 4] = [Tone::Info, Tone::Success, Tone::Warning, Tone::Danger];
    let sum = name.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(usize::from(b))
    });
    TONES[sum % TONES.len()]
}

/// A round avatar: the picture when there is one, else the initials of
/// `name`, which is also what a screen reader announces.
#[derive(IntoElement)]
pub struct Avatar {
    id: Option<ElementId>,
    name: SharedString,
    image: Option<ImageSource>,
    size: AvatarSize,
    tone: Option<Tone>,
}

impl Avatar {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            id: None,
            name: name.into(),
            image: None,
            size: AvatarSize::default(),
            tone: None,
        }
    }
    /// Tells apart two avatars of the same person on one surface; the name
    /// is the id otherwise.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }
    pub fn image(mut self, source: impl Into<ImageSource>) -> Self {
        self.image = Some(source.into());
        self
    }
    pub fn size(mut self, size: AvatarSize) -> Self {
        self.size = size;
        self
    }
    /// A fixed tint instead of the one picked from the name.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let edge = self.size.edge();
        let tone = p.tone(self.tone.unwrap_or_else(|| tone_of(&self.name)));
        let size_text = match self.size {
            AvatarSize::Small => theme::typography().small,
            _ => theme::typography().body,
        };
        let id = self
            .id
            .unwrap_or_else(|| ElementId::from(self.name.clone()));
        let content = match self.image {
            Some(source) => Image::new(part_id(&id, "image"), source)
                .fit(Fit::Cover)
                .radius(edge)
                .alt(self.name.clone())
                .size_full()
                .into_any_element(),
            None => BaseAvatar::new()
                .size_full()
                .fallback(
                    AvatarFallback::new()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(tone.tint)
                        .text_color(tone.text)
                        .text_size(px(size_text))
                        .font_weight(text::MEDIUM)
                        .child(initials(&self.name)),
                )
                .into_any_element(),
        };
        div()
            .id(id)
            .role(Role::Image)
            .aria_label(self.name)
            .flex_none()
            .size(px(edge))
            .rounded_full()
            .overflow_hidden()
            .border_1()
            .border_color(p.border)
            .child(content)
    }
}

/// Avatars overlapping in a row, with `+N` for those past the limit.
#[derive(IntoElement)]
pub struct AvatarGroup {
    avatars: Vec<Avatar>,
    limit: usize,
    size: AvatarSize,
}

impl Default for AvatarGroup {
    fn default() -> Self {
        Self::new()
    }
}

impl AvatarGroup {
    pub fn new() -> Self {
        Self {
            avatars: Vec::new(),
            limit: 4,
            size: AvatarSize::default(),
        }
    }
    pub fn avatar(mut self, avatar: Avatar) -> Self {
        self.avatars.push(avatar);
        self
    }
    pub fn avatars(mut self, avatars: impl IntoIterator<Item = Avatar>) -> Self {
        self.avatars.extend(avatars);
        self
    }
    /// How many are drawn before the count of the rest.
    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit.max(1);
        self
    }
    pub fn size(mut self, size: AvatarSize) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for AvatarGroup {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let size = self.size;
        let hidden = self.avatars.len().saturating_sub(self.limit);
        let overlap = -size.edge() * 0.25;
        let more = (hidden > 0).then(|| {
            div()
                .id("avatar-more")
                .role(Role::Image)
                .aria_label(Text::AvatarMore.fill(&[("count", &hidden)]))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(size.edge()))
                .ml(px(overlap))
                .rounded_full()
                .border_1()
                .border_color(p.border)
                .bg(p.sunken)
                .child(text::small(format!("+{hidden}")).tabular())
        });
        text::row()
            .gap(px(0.))
            .children(
                self.avatars
                    .into_iter()
                    .take(self.limit)
                    .enumerate()
                    .map(|(at, avatar)| {
                        div()
                            .flex_none()
                            .when(at > 0, |this| this.ml(px(overlap)))
                            .child(avatar.size(size))
                    }),
            )
            .children(more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_take_two_words_and_tones_are_stable() {
        for (name, expected) in [
            ("Ada Lovelace", "AL"),
            ("ada", "A"),
            ("  grace  brewster hopper ", "GB"),
            ("", ""),
            ("élan vital", "ÉV"),
        ] {
            assert_eq!(initials(name), expected, "{name}");
        }
        assert_eq!(tone_of("Ada Lovelace"), tone_of("Ada Lovelace"));
    }
}
