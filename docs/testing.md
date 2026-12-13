# Testing

One entry point, `scripts/test.ps1`, picks what to run, sets the build cache and caps
concurrency. A pull request runs only the crates its diff affects.

```
diff vs origin/main --> owning crates --> + workspace dependents --> fmt, clippy, nextest
     |
     +-- Cargo.toml, Cargo.lock, rust-toolchain.toml, clippy.toml,
         .config/nextest.toml or a build script changed --> full workspace
```

## What to run

| When | Command | Scope |
| --- | --- | --- |
| While editing | `cargo nextest run -p <crate> <module>::` | one module |
| Before a PR; reviewer on the rebased branch | `scripts/test.ps1` | affected crates |
| Fast lint loop (no test build) | `scripts/test.ps1 -Check` | affected crates; fmt and clippy only |
| Rerun failing tests | `scripts/test.ps1 -Filter 'test(=mod::name)'` | affected crates; only matching tests run |
| Nightly on main, release, dependency or toolchain bump | `scripts/test.ps1 -Full` | whole workspace |

Affected mode:

1. Changed files: diff against `origin/main` (`-Base` overrides), plus uncommitted and untracked.
2. Owning crate: longest manifest directory prefix, from `cargo metadata --no-deps`.
3. Add every workspace crate that depends on one of them, transitively, dev-dependencies included.
4. `cargo fmt --all -- --check`, then for the set `cargo clippy --all-targets -- -D warnings`
   and `cargo nextest run --tests` (both with `--all-features`; examples and benches are type-checked, not linked).
5. Only docs changed (no crate owns a changed file): no cargo, `scripts/check-docs.ps1` only.

The script prints the scope, linker, wall time and every `SLOW` line, and exits non-zero on
failure. Report the wall time and any `SLOW` line in the PR.

## Runner

cargo-nextest, configured in `.config/nextest.toml`:

- `retries = 0`: a flaky test is a bug with an issue, never a retry.
- `fail-fast = false`: one run shows every failure.
- `slow-timeout`: a test over 2 s is reported `SLOW`; over 30 s it is terminated.
- Test group `gpu`: tests that open the GPU on purpose run one at a time. The script sets
  `GRAPHITE_CANVAS_RASTERIZER` and `GRAPHITE_3D_RENDERER` to `cpu` for the rest, because a
  device opened in every test process stalls the driver past the timeout.
- Allowlist: `[[profile.default.overrides]]` entries naming a test, its budget and an issue.
  The list only shrinks.

## Build cost

`scripts/build-env.ps1` sets these for its own process only; it changes no global config.
It serves `test.ps1` and the capture scripts.

```
worktree <--junction-- %LOCALAPPDATA%\tstack\target\<repo>\src-N --cargo--> dir-N (warm)
```

- Warm shared target dirs: every worktree of a repo builds in one of `dir-0..dir-N`, held
  by a lock for the whole run (tests included), preferring the dir it used last. Cargo runs
  from the junction `src-N`, so paths and `CARGO_MANIFEST_DIR` match across worktrees and
  only crates whose files differ rebuild. Cargo trusts mtimes, so a file whose content
  differs from any build that may still be in the dir is touched first.
- sccache as `RUSTC_WRAPPER` when installed, for a cold dir.
- `rust-lld` as the linker when the toolchain ships it and a probe link works, else the default.
- `CARGO_BUILD_JOBS=7`, `CARGO_INCREMENTAL=0`.
- Machine-wide build slots: at most 3 scripts compile at once (lock files in
  `%LOCALAPPDATA%\tstack`); others wait and print so. Tests run outside the slot.
- Deleting `%LOCALAPPDATA%\tstack\target` while no script runs is safe; it costs a cold build.
- Never `cargo clean` to fix a failure; never run two cargo commands at once in one worktree.

## Test rules

- A new behaviour is a new row in an existing table test; add a `#[test]` only for a setup no
  test has, and say so in the PR.
- No `sleep` or wall-clock wait: use `run_until_parked`, `advance_clock` or a passed-in time.
- A test over 2 s needs an allowlist entry with an issue and the owner's yes.
- One integration binary per crate (`tests/it/main.rs`); no doc-tests.
- Never delete, `#[ignore]`, retry or weaken a test to pass or to meet a time budget.
