# Media

Pictures, a zooming viewer and a thumbnail grid; which to pick and how to wire
them: [media guide](../guides/media.md). Modules are under
[`crates/graphite-ui/src/media`](../../crates/graphite-ui/src/media).

![Media](../images/gallery/media-light.png)

Example: [`gallery/media.rs`](../../crates/graphite-ui/src/gallery/media.rs).
The gallery draws and encodes its sample pictures at run time.

| Component | For | Module |
| --- | --- | --- |
| `Image`, `Fit` | A picture with fit mode, radius and aspect ratio; themed loading, failure and placeholder states; GIF and WebP with a play and pause button. | [`image.rs`](../../crates/graphite-ui/src/media/image.rs) |
| `ImageSource` | Where a picture is: a path, bytes, a URL or a decoded image, decoded on a background thread. | [`source.rs`](../../crates/graphite-ui/src/media/source.rs) |
| `ImageViewer`, `ImageViewerState` | Wheel zoom about the pointer, pan, fit to window, 1:1, a zoom readout and hard pixels when magnified. | [`viewer.rs`](../../crates/graphite-ui/src/media/viewer.rs) |
| `ViewerBindings`, `Nav` | The one value that names the viewer's keys and buttons, and the commands they issue. | [`view.rs`](../../crates/graphite-ui/src/media/view.rs) |
| `ThumbnailGrid`, `ThumbnailGridState`, `ThumbnailItem`, `GridEvent` | A virtualised grid with lazily decoded thumbnails, captions and `Selection` by Ctrl and Shift click. | [`grid.rs`](../../crates/graphite-ui/src/media/grid.rs) |
