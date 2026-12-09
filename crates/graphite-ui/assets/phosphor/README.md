# Phosphor Icons

Source: https://github.com/phosphor-icons/core/tree/v2.0.8/assets
Version: 2.0.8 (tag v2.0.8, commit d42782b2abe747d904b971ccab48b182a1455f86)
License: MIT; Copyright (c) 2023 Phosphor Icons. See LICENSE; it covers this
folder (regular) and the sibling `phosphor-bold`, `phosphor-fill`,
`phosphor-duotone`, `phosphor-light` and `phosphor-thin` folders.

All 1,248 files of each weight, unmodified; each folder lists its SHA-256 sums
in `SHA256SUMS`. `Glyph` and `GeoGlyph` embed a curated regular subset; the
`phosphor` and `phosphor-<weight>` cargo features embed a whole weight as
`Phosphor` or `Phosphor<Weight>`. Regenerate a weight's files and its
`src/phosphor*.rs` with `scripts/phosphor.ps1 -Source <checkout>/assets -Weight <weight>`.
