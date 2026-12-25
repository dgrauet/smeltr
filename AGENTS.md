# AGENTS.md — smeltr

Project: Metal/MLX observability tool for macOS Apple Silicon.

## Layout

- `crates/` — Rust workspace (12+ crates) : `smeltr-core` (event model + zstd
  session writer/reader), `smeltr-daemon` (Unix socket server +
  bus + flight recorder + triggers), `smeltr-cli` (`smeltr` binary),
  `smeltr-analyzer` (deterministic rules), `smeltr-replay`, `smeltr-tui`
  (ratatui), `smeltr-mcp` (rmcp stdio MCP server), `smeltr-probes-*` (system
  probes), `smeltr-metal-ring` (mmap ring writer/reader), `smeltr-metal-harness`.
- `metal-hook/` — ObjC++ dylib injected via `DYLD_INSERT_LIBRARIES`.
- `python/` — opt-in Python sidecar (`smeltr` package, pip-installable).
- `docs/` — ADRs + handbook (specs and plans are kept outside the repo).

## Conventions (NON-NEGOTIABLE)

- TDD strict : failing test → minimal code → green → commit.
- `cargo fmt --all` + `cargo clippy --workspace --all-targets -- -D warnings`
  must pass after every commit.
- `#[serial_test::serial]` on env-mutating tests (`SMELTR_HOME` / `SMELTR_SOCKET`).
- No `unwrap` / `expect` outside `main.rs` and tests.
- Conventional commits : `<type>(<scope>): <description>` — types `feat`,
  `fix`, `chore`, `docs`, `test`, `refactor`, `ci`, `style`, `perf`, `build`, `revert`.
  (commitlint default config-conventional set; `ci+test:` style multi-type subjects fail.)
- Python CI runs `ruff format --check` AND `ty check` (Astral type checker, NOT mypy).
  `ty` does not honor `# type: ignore[...]` — use `cast(T, x)` or fix the type properly.
  Locally before push: `cd python && .venv/bin/ruff format .`
- New workspace members are added to root `Cargo.toml` ONLY when the
  directory exists.

## Adding features

- **Additive schema fields**: use `#[serde(default, skip_serializing_if = "Option::is_none")]`
  (or `Vec::is_empty`) so pre-existing sessions decode cleanly. Required pattern; see
  `OpSample.symbol`, `SessionMetadata.name`, `MlxEvalEntered.stack_frames`.
- **Adding a `Payload` variant**: `cargo build --workspace --tests 2>&1 | grep "error\["` lists
  every literal-construction site that needs the new field. Rust requires explicit fields on
  literal construction even when `#[serde(default)]` is set on the type.
- **Ring wire format change**: bump `RING_VERSION` in BOTH `crates/smeltr-metal-ring/src/wire.rs`
  AND `crates/smeltr-metal-ring/include/smeltr_ring.h` — `header_matches` parity test enforces.
  Update BOTH `metal-hook/src/ring.c` (C writer used by the dylib) AND
  `crates/smeltr-metal-ring/src/writer.rs` (Rust writer used by the daemon) — independent
  implementations of the same byte layout.
- **Session ref resolution**: `smeltr_core::session_resolve::resolve_session(arg)` accepts short
  id (8 hex, exact — never a substring), full UUID, directory name, or `SessionMetadata.name`
  (most-recent-wins on collision). Use it in every new tool that takes a session;
  `smeltr_mcp::types::resolve_session` is a thin wrapper that only maps the error onto
  `ToolError`. CLI subcommands take `<SESSION> | --last` (mutually exclusive, clap
  `required_unless_present`/`conflicts_with`) resolved via
  `smeltr_cli::session_resolver::resolve_arg` — `--last` = most recent non-ambient session.
  "Most recent" is by `started_rfc3339` via `session_resolve::sessions_newest_first`, never by
  directory name: `post-mortem-*` directories sort after every dated one (#241).
- **Per-session caches**: `list_sessions` keeps `.list-summary.json` (event count, root
  cause) in each session directory once the session ended more than 10 min ago, keyed on
  the event file's size and mtime (#261). Anything that summarizes every session should
  follow the same rule rather than re-reading the whole store on each call.
- **New MCP tool**: file in `crates/smeltr-mcp/src/tools/<name>.rs` with `Params`/`Response`/`run`,
  register `pub mod` in `tools.rs`, add dispatch arm in `server.rs::call_tool` AND a
  `tool::<Params>(...)` entry in `list_tools()`.
- **New CLI subcommand**: file in `crates/smeltr-cli/src/commands/<name>.rs` with
  `pub fn run(...) -> anyhow::Result<()>` + `pub(crate) fn render(...) -> String` (testable
  without a child process), register `pub mod` in `commands/mod.rs`, add `Cmd::Xxx` variant +
  sync dispatch arm in `main.rs`.
- **Routing for sidecar events**: Python sidecar events are routed by `scope_token`
  (env-stamped UUID) first, then PID, then ambient. Any new client emitting via
  the daemon socket should pass `scope_token` from `SMELTR_SCOPE_TOKEN` if set,
  or routing will fall back to PID match (which breaks under `uv`/`poetry`
  launchers — see #31).
- **Structured payload fields with floats**: when a `Payload` variant gains an
  `f64` (e.g. via `FieldValue::Float`), `impl Eq for Payload {}` (and any
  transitive `Eq` impl on `Event`/`ClientToDaemon`) must be removed. `PartialEq`
  is enough for tests; verify nothing uses Payload as a HashMap/HashSet key
  (`git grep "HashMap<.*Payload"` etc.).
- **Window-based analyzers**: never rebuild eval or scope windows by hand —
  use `smeltr_analyzer::windows` (`eval_windows`, `scope_windows`,
  `ScopeSweep`, `ASYNC_GRACE_NS`). MLX returns from `mx.eval` before the GPU
  CBs complete (~5 ms eval, ~30-300 ms CB), so windows carry a 500 ms grace
  tail; without it attribution silently drops most events. Four modules used
  to reimplement this and had already diverged (`memory.rs` closed scopes by
  stack position instead of call id, misattributing on any orphan return).
  A scope closes the call its `ModuleReturned` *names*, never the stack top.
  `memory.rs` still accumulates per-sample into a `draining` list rather than
  matching windows — a different shape for a different question — but it
  takes `ASYNC_GRACE_NS` from the same place.
- **TUI flow view**: `smeltr_tui::flow` is the model, `smeltr_tui::flow_view` draws it.
  The model is pure and incremental: it must not import ratatui, must stay in bounded
  memory, and `rebuild(events)` must equal folding `ingest`
  over the same events — replay rebuilds on every backward seek. It takes machine facts
  from `SessionMetadata.machine` (stamped by the daemon via `smeltr_probes_vm::machine_info`),
  never from the machine the TUI happens to run on in replay. `FlowSet` decides which
  recording is shown; the ambient session is never one. The model pairs events (alloc/free,
  scheduled/completed), so a live pause must keep feeding it and freeze only what is drawn;
  a lost completion ages out after 60 s. Disk and CPU figures are rates derived from
  cumulative per-process counters (`ProcFootprint.disk_read_bytes`, `cpu_time_ns`): the
  processes of the first tick the model sees are baselines, one that appears later was
  born since the previous tick (its counters are all its own — `uv run`'s python), a
  counter going backwards is a reused pid, and a session without them is drawn as
  "not recorded", never as zero. The "now" figures sum per-process rates, each over its
  own interval; a tick ends when a process comes round again, so any probe period works.
  A session with no traced process (ambient, post-mortem) is drawn as the machine. Disk reads are physical — a
  page-cached load shows none. The flow view is the TUI's default; `f` shows the panels.
  `render_flow` returns the `Hits` it drew (tiles, bar regions, scopes, the lanes' rect):
  the app keeps them for the next Tab, click or wheel and drops them whenever a frame is
  not the flow view — never answer a click from an older frame. Zoom, animation phase and
  selection are app state passed in (`FlowView`, `FlowCtx.selected`), so a frame is a
  function of the recording and of them; the model knows none of it. A link animates only
  while something measured flows, and a pause stops the phase. Figures inferred rather than
  measured (buffer roles) carry a `~`; memory nothing recorded tells us about is drawn
  as unknown, never as free.
- **Display formatting**: `smeltr_core::fmt` owns `binary_bytes` (GiB/MiB/KiB,
  for tables), `decimal_gb` (GB, for jetsam prose and GPU-budget figures the
  user compares against Apple's spec sheet), `truncate` (char-safe) and
  `basename`. Do not add a local copy — five had drifted, three mislabelling
  gibibytes as "GB" and one panicking on non-ASCII input.

## Verifying a change

A green suite written together with the code shares its assumptions: on four
consecutive work sessions, real defects (a probe whose CPU % was always 0, user-visible
French strings, a wrong memory scope, GPU time overestimated) passed every test and were
found only by running smeltr for real. Before calling a change done:

- **Mutation check**: break the invariant on purpose and see tests fail; for a
  threshold, in both directions.
- **Real run**: record a real MLX workload with the build under test and read the
  recorded data (`query_events`, `breakdown`), not only synthetic events.
- **Use the build under test**, not the installed `smeltr` / MCP server, which still
  run the old binary. `smeltr record` injects the dylib **embedded in the binary**:
  rebuild `smeltr` to test a `metal-hook/` change.
- **Stage sampling runs only on a physical Mac.** The `mac-gate` VM has no stage-boundary
  counter sampling: 8 tests of `smeltr-metal-harness` (all of `sample_buffer_pool.rs` and
  `stage_backoff.rs`, `one_kernel_per_encoder_is_measured`) return early there and count as
  passed. For a change to the sampling code of `metal-hook/`, run
  `cargo test -p smeltr-metal-harness -- --nocapture` on the Mac and check that no line says
  `skipping`.
- **No test may expect a GPU kernel to be fast.** Other processes share the GPU and stretch a
  3 us kernel to milliseconds. Compare the hook's time with `GPUEndTime - GPUStartTime` of the
  same command buffer instead.
- **An issue's framing is a hypothesis.** Reproduce the behaviour and look at the data
  already recorded before implementing; three times out of three the reality was
  worse than the title. Report the measured fact and the gap in the PR.
- **A/B on GPU times**: sessions recorded before v0.28.9 under-report GPU time by
  ~35 % (events were stamped when the ring was drained). Re-record the baseline.

## Pitfalls

- **Never run a destructive reproduction on `~/.smeltr`**, with either binary
  (overwrite, delete, truncate, ENOSPC, `export_session` onto session files): use a
  copy in a sandbox `SMELTR_HOME` with a short `SMELTR_SOCKET` (`${TMPDIR}smeltr-sbx.sock`;
  longer paths exceed `SUN_LEN`). A real session was lost this way; there is no backup.
- **Never start `smeltrd` by hand on the real `SMELTR_HOME`** when the LaunchAgent is
  installed: it races launchd's KeepAlive and loops (197k failed launches once).
  Redeploy with `cargo build --release && smeltr daemon restart`.
- **No `Command::new("cargo")` inside tests**: a nested cargo blocks on the build lock
  of the outer `cargo test`. Same-package binaries: `env!("CARGO_BIN_EXE_<name>")`.
- **ARC swizzles of `new*` / `alloc*` / `copy*` methods must be `NS_RETURNS_RETAINED`**,
  or every returned object gets a phantom retain (a 7 GB "leak" in a stage-2 run).
- **Metal ids derived from pointers** (`cb_id`, buffer ids) are unique only within the
  object's lifetime: never use them as a global key.
- **`ts_wall_ns` stops while the Mac sleeps**: windows for crash / report joins come
  from the session metadata (RFC 3339) or the event file's mtime.
- **Replacing a binding crate**: diff `otool -L` of the old and new binaries. metal-rs
  linked CoreGraphics implicitly; without it `MTLCreateSystemDefaultDevice` returns nil
  on the CI runners' paravirtualized GPU (green locally, red in CI).
- **CI tracks `stable`**: when CI breaks with no related change, compare the CI rustc
  with the local one and `rustup update stable` to reproduce (new clippy lints).

## Build

```bash
cargo build --workspace
make -C metal-hook clean all      # ObjC++ dylib
pip install -e 'python/[mlx,dev]' # Python sidecar (or uv pip install)
```

## Test

```bash
cargo test --workspace
python -m pytest python/tests/
intendant audit .                                    # governance audit
```

## Wire protocol

CBOR length-prefixed frames over a Unix socket. See
`crates/smeltr-core/src/codec.rs` and
`crates/smeltr-daemon/src/protocol.rs`.

## Env vars

The full list, with defaults and the measurements behind them, is in
[`docs/env-vars.md`](docs/env-vars.md). Read it before adding, renaming or
changing the default of a `SMELTR_*` variable, and document any new one there.

## CI and the macOS runner budget

GitHub's macOS runners are scarce (jobs can queue for hours), so the macOS jobs in
`.github/workflows/ci.yml` are a final check, not the development loop: run the full
local gate before pushing and push a pull request once it is ready, not every commit.
They run on pull requests that change code, and with the full matrix on release PRs,
weekly and on demand (`gh workflow run CI`); they are skipped on draft PRs, docs-only
changes and pushes to `main`. Policy: `.github/scripts/ci-plan.sh`.

The repository owner can replace the macOS jobs of a pull request by a local run: when the
head commit carries a successful `local/macos (default)` status from the owner's account,
the plan job skips them. The status comes from [mac-gate](https://github.com/dgrauet/mac-gate),
run before pushing, and is tied to the commit: each new push needs a new run. Contributors
have nothing to do: without the status, the macOS jobs run as usual. The weekly run always
uses GitHub's runners. Its VM has fewer preinstalled tools than the runner, so a macOS job
installs every tool it needs: a test that skips itself without the tool would pass unnoticed.
