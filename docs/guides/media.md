# Media

Pictures from a path, bytes, a URL or a decoded image: PNG, JPEG, GIF, WebP,
AVIF, TIFF, BMP, ICO and SVG, decoded off the UI thread by GPUI. Examples:
[`gallery/media.rs`](../../crates/graphite-ui/src/gallery/media.rs).

## Which one

| Need | Use |
| --- | --- |
| One picture in a layout, with loading and error states | `Image::new(id, source)` |
| A picture to inspect: zoom, pan, fit, 1:1 | `ImageViewer` with an `ImageViewerState` |
| Many pictures to browse and pick from | `ThumbnailGrid` with a `ThumbnailGridState` |
| Thousands of keyed tiles to pick, reorder and drop files on | `TileGrid` with a `TileGridState<K>` |
| An animation the user can stop | `Image::controls()` |

## Sources

`ImageSource::path(p)`, `bytes(b)`, `url(u)` and `render(image)` say where the
picture is; a `PathBuf` or an `Arc<RenderImage>` converts with `into()`. Bytes
are recognised by content, not by a name. A URL needs the application's GPUI
HTTP client, and shows the error state without one. If the application
fetches pictures itself, show `Image::loading(id)` meanwhile and
`Image::failed(id, reason)` after a failure; `Image::placeholder(id)` is the
box of a picture there is none of yet.

## Image

```rust
Image::new("cover", ImageSource::path("sheets/a-101.png"))
    .w(px(160.)).h(px(100.))
    .fit(Fit::Cover)
    .radius(0.)
    .alt("Ground floor plan")
```

A box of its own shape takes `fit`: `Contain` (default), `Cover`, `Fill`,
`ScaleDown` or `Actual`. With neither width nor height the box is the
picture's size, up to its container; with one it keeps the aspect ratio.
Loading is a skeleton, a failure an icon with the reason in a tooltip. An
animated GIF or WebP plays by itself; `controls()` adds a play and pause
button and `paused()` starts it on its first frame. With reduced motion on,
animations start paused and playing is the user's choice.

## ImageViewer

```rust
let state = cx.new(ImageViewerState::new);
// in render:
ImageViewer::new("viewer", &state, source.clone()).h(px(360.))
```

The picture starts fitted to the window and refits when the window resizes,
until the user zooms or pans. The band under it shows the zoom and the fit,
1:1, zoom out and zoom in buttons, and play and pause for an animation.

| Input | Does |
| --- | --- |
| Wheel | Zoom about the pointer; passing 100% stops there |
| Middle button or left drag | Pan |
| `+`, `-` | Zoom in and out |
| `0`, `1` | Fit to the window; actual size |

From 200% every picture pixel is drawn as a hard square, not blurred. A
different `source` starts from fit again. `state.zoom()` and `state.is_fit()`
read the view; `state.navigate(Nav::Fit, cx)` drives it from a command.

### Other bindings

Every key and button the viewer reacts to is one `ViewerBindings` value:

```rust
const BINDINGS: ViewerBindings = ViewerBindings {
    pan_buttons: &[MouseButton::Right],
    zoom_in: &["]"],
    ..ViewerBindings::DEFAULT
};
ImageViewer::new("viewer", &state, source).bindings(BINDINGS)
```

## ThumbnailGrid

```rust
let state = cx.new(ThumbnailGridState::new);
ThumbnailGrid::new("sheets", &state, files.len(), move |ix| {
    ThumbnailItem::new(files[ix].clone()).caption(names[ix].clone())
})
.size(96.)
.captions()
```

Only the rows in view are built, so the item function runs for those alone,
and a picture is decoded, shrunk to the thumbnail size, when it first scrolls
into view; the last 400 are kept. Selection is the shared `Selection`: click,
Ctrl click and Shift click, arrow keys, Home and End, Ctrl+A and Escape, with
the row fill and accent bar, never checkboxes. Read it with
`state.selection()` and replace it with `set_selection`. Subscribe to
`GridEvent::SelectionChanged` and `GridEvent::Activated(index)` (Enter or a
double click, or one click with `activate_on_click`) to react.
`state.scroll_to(index)` brings a thumbnail into view,
`ThumbnailItem::pending()` stands in for a picture not made yet and
`overlay(element)` lays an element over the picture's square.

## TileGrid

```rust
let state = cx.new(TileGridState::<PageId>::new);
state.update(cx, |s, cx| s.set_keys(ids, cx));
TileGrid::new("pages", &state)
    .tile_size(96.)
    .tile(|id, tile| thumbnail_or_placeholder(id, tile))
    .label(|id| name_of(id))
    .multi_select()
    .on_reorder(|moved, at, _, cx| apply(moved, at, cx))
```

The grid keys tiles by identity and builds only the rows in view, so ten
thousand tiles scroll like ten. The `tile` closure draws one square and
returns `tile_placeholder()` while its picture loads; read `tile.selected`,
`current`, `focused` and `dragging` to draw state. `badge(Corner, ..)` and
the current ring are laid over the tile apart from it. Arrows, Home, End, Page
keys and Enter move through the wrapped grid. `reorder(&mut keys, moved, at)`
applies `on_reorder`, dragged near an edge the grid scrolls, Escape cancels.
`on_context_menu(|keys, ..| Menu)` and `on_drop_files(types, |paths, at, ..|)`
cover the menu and files dropped from the desktop; labels are the accessible names.
