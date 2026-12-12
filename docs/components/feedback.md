# Feedback

Status carriers: badges, tags, progress, banners, the empty state and the log
view; which to pick: [feedback and layout guide](../guides/feedback-layout.md).
Modules are under [`crates/graphite-ui/src`](../../crates/graphite-ui/src).
Toasts and confirmations are under [overlays](overlays.md); loading
placeholders are under [data display](data-display.md).

Every status colour is a `Tone`: neutral, info, success, warning or danger.

## Status

![Status](../images/gallery/status-light.png)

Example: [`gallery/status.rs`](../../crates/graphite-ui/src/gallery/status.rs).

| Component | For | Module |
| --- | --- | --- |
| `Tone` | The five status tones every component below takes. | [`theme/palette.rs`](../../crates/graphite-ui/src/theme/palette.rs) |
| `Badge` | A toned pill with an optional dot or icon. | [`status.rs`](../../crates/graphite-ui/src/status.rs) |
| `count_badge` | A neutral pill for a count. | [`status.rs`](../../crates/graphite-ui/src/status.rs) |
| `tag` | A small outlined label. | [`status.rs`](../../crates/graphite-ui/src/status.rs) |
| `dot` | A small filled circle in a tone. | [`text.rs`](../../crates/graphite-ui/src/text.rs) |
| `tone_icon`, `tone_glyph` | The icon that stands for a tone, drawn in its colour, or just its glyph. | [`status.rs`](../../crates/graphite-ui/src/status.rs) |
| `progress_bar` | A thin determinate bar in a tone. | [`status.rs`](../../crates/graphite-ui/src/status.rs) |
| `spinner` | An indeterminate activity mark, usually beside a line of text. | [`status.rs`](../../crates/graphite-ui/src/status.rs) |
| `Banner` | A toned band with an icon, a message and optional trailing actions. | [`status.rs`](../../crates/graphite-ui/src/status.rs) |
| `EmptyState` | An icon, a title, a hint and an optional action in place of missing content. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `LogView` | A virtualised monospaced log: per-line tone, highlighted paths, search matches, and optionally console commands and prompts; `filters` adds level toggles, a search and follow-the-tail. | [`log.rs`](../../crates/graphite-ui/src/log.rs) |
