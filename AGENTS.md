# Graphite UI: instructions for coding agents

The session the user starts is the tstack lead: follow the `lead` skill. An
agent started by another agent is a worker: follow your role card and hand-off.
Project state is in `.tstack/` (git-ignored); read `.tstack/STATUS.md` first.

## What this is

Two crates: `crates/graphite-ui` (components, `theme`, icons, the `gallery`
feature) and `crates/graphite-ui-3d` (the 3D viewport). [`llms.txt`](llms.txt)
maps every component to its module and gallery example.

## Conventions

- **Builder style.** `new(id, ...)` plus chained `mut self` setters, or a
  function returning a Kit element; follow the nearest module.
- **Tokens only from `theme`.** No raw colours, font sizes, radii, spacing or
  control heights; use `theme::palette()`, `theme.rs` constants, `text` helpers.
- **Wrap Kit and base first** (`gpui_kit::component`, `::base`), so focus, keys
  and accessibility stay the Kit's; use `div` only when neither has it.
- **Selection is Ctrl and Shift click** through `Selection`, shown as a row
  fill and an accent bar. Never add a checkbox column for selection.
- **Prefer less chrome.** Hairlines over boxes, one primary button per
  surface, icons only where they carry meaning.
- **Callers own data.** Components report changes as events or callbacks and
  keep only view state: selection, scroll, widths, what is open.
- **Comments** say why, never what the code does. Gallery sample data is
  generic drafting data; nothing here names an application.

## Adding a component

1. Put it in its module under `crates/graphite-ui/src` and export it from `lib.rs`.
2. Show every variant and state on a gallery page under
   `crates/graphite-ui/src/gallery`; a new page also goes in `CATEGORIES` in
   `gallery/mod.rs`. A popup that is closed by default gets an entry in
   `OVERLAYS` and a `trigger` mark so that it can be captured.
3. Run `./scripts/capture-gallery.ps1 -Only <page>` and look at both images.
4. Add one row to the page's table in `docs/components/`, one line to
   `llms.txt` and, if it changes which component to pick, a line in its guide.
   `./scripts/check-docs.ps1` fails until the first two exist.

## Verification

```powershell
# The scripts/*.ps1 are Windows-only: docs/contributing.md
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-targets --all-features
./scripts/check-docs.ps1
```

## Documentation rules

- `docs/guides` are how-to guides for library users: what an area is for, which
  component to pick, how to wire it, with snippets of 15 lines or fewer; never
  paste or explain internals. Other docs show no code.
- Limits, enforced by `check-docs.ps1`: `README.md` and `AGENTS.md` 60 lines,
  `docs/adr` 80, `docs/specs` 250 (one-line requirements), all others 120.
- No history, status logs, plans or reports in the repository. Keep tests few
  and table-driven; never loosen one to make it pass.
