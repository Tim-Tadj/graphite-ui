# More components

Small displays and tools that sit beside the main components: people, scores,
rich text, readings, events, structured data and colour ramps; which to pick:
[data display guide](../guides/data-display.md). Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src).

## People, text and readings

![More components](../images/gallery/more-components-light.png)

Example: [`gallery/more.rs`](../../crates/graphite-ui/src/gallery/more.rs).

| Component | For | Module |
| --- | --- | --- |
| `Avatar`, `AvatarSize` | A round picture, or the initials of a name on a tint picked from the name. | [`avatar.rs`](../../crates/graphite-ui/src/avatar.rs) |
| `AvatarGroup` | Avatars overlapping in a row, with `+N` past a limit. | [`avatar.rs`](../../crates/graphite-ui/src/avatar.rs) |
| `Rating` | Stars that show a score, or take one with `on_change`. | [`rating.rs`](../../crates/graphite-ui/src/rating.rs) |
| `Markdown` | Themed Markdown with palette-coloured code blocks; `code_highlighter` takes a language highlighter. | [`markdown.rs`](../../crates/graphite-ui/src/markdown.rs) |
| `DescriptionList`, `LabelSide` | Labels and values across columns, with spans and optional hairlines. | [`description.rs`](../../crates/graphite-ui/src/description.rs) |
| `HoverCard` | Extra detail beside a trigger while the pointer rests on it. | [`hover_card.rs`](../../crates/graphite-ui/src/hover_card.rs) |
| `Carousel`, `CarouselIndex`, `carousel_state` | One slide at a time with previous, next and the position. | [`carousel.rs`](../../crates/graphite-ui/src/carousel.rs) |
| `Gauge` | A value on a scale as a bar or a dial, tinted by `bands` of tone. | [`gauge.rs`](../../crates/graphite-ui/src/gauge.rs) |
| `Timeline`, `TimelineEvent` | Events down a line, each with a time, a tone and detail. | [`timeline.rs`](../../crates/graphite-ui/src/timeline.rs) |

![Hover card](../images/gallery/overlay-hover-card-light.png)

## Viewers and editors

![Viewers and editors](../images/gallery/viewers-and-editors-light.png)

Example: [`gallery/more.rs`](../../crates/graphite-ui/src/gallery/more.rs).

| Component | For | Module |
| --- | --- | --- |
| `JsonView`, `JsonViewState`, `json_state` | A JSON document as a lazy, virtualised tree with copy path and copy value. | [`json_view.rs`](../../crates/graphite-ui/src/json_view.rs) |
| `JsonPath`, `JsonSeg`, `json_path` | A value's place in its document, and its JSONPath text. | [`json_view.rs`](../../crates/graphite-ui/src/json_view.rs) |
| `RampEditor`, `RampState`, `RampEvent`, `ramp_state` | Add, drag, recolour and remove the stops of a gradient. | [`ramp.rs`](../../crates/graphite-ui/src/ramp.rs) |
| `ColorRamp`, `Stop` | The ramp as a value: `at`, `rgb_at` and `samples` for a lookup table. | [`ramp.rs`](../../crates/graphite-ui/src/ramp.rs) |

`LogView` gains `filters` and `follow`: level toggles with counts, a search
that keeps matching lines, and a follow-the-tail switch; see
[feedback](feedback.md).
