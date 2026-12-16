# CLAUDE.md — smeltr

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
- `docs/` — ADRs + handbook (planning docs live outside the repo per the
  global Claude instruction, in `~/Work/.superpowers/tools/{specs,plans}/`).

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

- `SMELTR_HOME` — sessions root (default `~/.smeltr`).
- `SMELTR_SOCKET` — daemon socket path (default: `$XDG_RUNTIME_DIR` →
  `$TMPDIR` → `/tmp`, + `/smeltr.sock`; on macOS `XDG_RUNTIME_DIR` is unset
  so `$TMPDIR` wins).
- `SMELTR_RING_PATH` — metal-hook mmap ring file (set by `smeltr record`). Every descendant
  of the recorded command inherits it with the hook, but one process owns the ring: the
  first to write a frame takes an exclusive `flock` for its lifetime, the others stay
  silent (two writers used to overwrite each other's frames — #264). A launcher that never
  touches Metal (`uv run`, a wrapper script) therefore never takes it from its child; a
  forked child never owns it.
- `SMELTR_DYLIB` — override path to `libmetal_hook.dylib` (dev override; smeltr ships an embedded copy by default).
- `SMELTR_HOOK_DISABLE=1` — kill switch for the metal-hook dylib.
- `SMELTR_HOOK_NO_OPS=1` — disable op-level GPU capture (per-kernel timing, `MetalCbOps`);
  CB-level capture stays on. For when counter sampling overhead matters.
- `SMELTR_HOOK_TRACE=1` — verbose hook diagnostics on the target's stderr (`[smeltr-hook
  trace]`: class lookups, swizzle installs). Debugging the hook itself.
- `SMELTR_SKIP_DYLIB_BUILD=1` — build-time: `crates/smeltr-cli/build.rs` skips
  `make -C metal-hook` (CI, cross-compile).
- `SMELTR_HOOK_FORCE_OS_MAJOR=<n>` — simulate a macOS major version
  (test override; on macOS < 14 the hook auto-skips).
- `SMELTR_HOOK_TEST_INSTALL_DELAY_US=<n>` — test override: sleep between the hook's
  "dealloc swizzle already installed?" check and the install, making the install race
  deterministic (#264; `smeltr-metal-harness/tests/dealloc_install_race.rs`).
- `SMELTR_HOOK_TEST_NO_CB_CLASS_COMMIT=1` — test override: the hook leaves the
  command-buffer class's `commit` alone, so every commit goes through the queue-level
  `commitCommandBuffer:wake:` swizzle (normally only buffers of other classes). Both
  paths share `smeltr_track_commit`; the test checks they record the same frames (#264).
- `SMELTR_HOOK_TEST_NO_STAGE_SAMPLING=1` — test override: behave like a device without
  stage-boundary counter sampling (paravirtualized GPUs, older families).
- `SMELTR_HOOK_SAMPLING_RETRY_MS=<n>` — backoff before retrying stage/dispatch
  counter sampling after it auto-disabled on sustained sample-buffer alloc
  failures (default 30000; the disable used to be permanent — #113).
  `SMELTR_HOOK_TEST_STAGE_ALLOC_FAIL_N=<n>` (test override) forces the next
  n sample-buffer allocs to fail to exercise that path.
  Stage-boundary samples live in a pool of shared sample buffers (Metal caps
  live sample buffers at ~32 per process — one per encoder ran out at MLX's
  warm-up peak, #315); each encoder takes a slot pair, recycled when its CB
  completes. `SMELTR_HOOK_TEST_STAGE_POOL_PAIRS=<n>` (test override) shrinks
  the pool to one buffer of n pairs to exercise recycling and exhaustion.
- `SMELTR_TEST_PANIC_MS=<n>` — test override: the daemon panics in a spawned
  task after n ms. Exercises the black-box panic hook (post-mortem
  `post-mortem-daemon-panic-*` session + `panic-report.txt` + abort);
  boot recovery then marks orphaned sessions `recovered-after-crash`.
- `SMELTR_HOOK_RECALIBRATE_SEC=<n>` — opt-in periodic ticks→ns
  recalibration interval (EMA, alpha=0.2). Off by default; useful on
  multi-hour sessions where thermal drift can move the CPU/GPU tick
  ratio. Sanity-rejected samples emit a throttled `MetalHookSkipped`
  diagnostic.
- `SMELTR_HOOK_DISPATCH_BOUNDARY=1` — opt-in per-dispatch GPU timing on
  M3+ devices that expose `MTLCounterSamplingPointAtDispatchBoundary`.
  Replaces the encoder-level stage-boundary + pro-rata attribution with
  exact per-dispatch ns. Auto-falls-back to stage-boundary on M1/M2 (or
  on sustained sample-buffer alloc failure).
- `SMELTR_HOOK_ML_ENCODER=1` — opt-in MTL4 machine-learning encoder
  visibility (macOS 26). Swizzles `dispatchNetworkWithIntermediatesHeap:`
  on `_MTL4MachineLearningCommandEncoder` (and Debug/Tools variants) to
  record one dispatch per network. Emits `K_MLNet_<encoder_addr>` in the
  op breakdown. `setPipelineState:` is deliberately NOT swizzled (Apple's
  ML proxy machinery crashes if it is).
- `SMELTR_AUTOLOAD=1` — set ONLY by `smeltr record` in the child env: the sidecar's `.pth`
  hook attaches automatically, no code change. Unset by default, so unrelated Python
  processes (pytest, notebooks) never attach — and the `.pth` then imports nothing. The
  sidecar never imports `mlx` itself (`import mlx.core` allocates a Metal heap, which made
  a launcher look like a Metal process — #266): mlx/safetensors instrumentation is
  installed by `smeltr._importhook.when_imported` once the program imports them, and
  every read of MLX state goes through `_mlx._loaded_mlx_core()` (`sys.modules`, never an
  import). Emits are queued and sent by a background thread (never block the program);
  overflow is dropped, counted and reported as a `smeltr: sidecar dropped events` Mark;
  the Emit carries `at_uptime_raw_ns` so the daemon dates the event when it happened.
- `SMELTR_MODULES_DISABLE=1` — the sidecar skips wrapping `mlx.nn.Module.__call__` (no
  per-module scopes); explicit `smeltr.scope(...)` still works.
- `SMELTR_DIAGNOSTIC_REPORTS_DIR` — test override: replaces the DiagnosticReports directories
  the crash/jetsam joins scan (`crash_join::diagnostic_reports_dirs`).
- `SMELTR_SCOPE_TOKEN` — UUID stamped by `smeltr record` into the child env. The
  Python sidecar reads it at `attach()` and tags every Emit so the daemon
  routes the event to the correct scoped session even when the recorded
  command is a launcher (`uv run`, `poetry run`, `python -m foo`, shell
  wrapper) and the grandchild PID differs from the spawned child PID. It is also sent in
  `Hello`, so the daemon's `Welcome.active_session_ref` names that recording
  (`smeltr.export()` defaults to it).
  Internal plumbing — not for end-user manual override.
- `SMELTR_SESSION_INDEX=1` — opt-in chunked session format (set it on the
  `smeltr record` invocation: the client forwards a per-session request to
  the daemon — #188; setting it in the daemon's environment instead makes
  chunked the global default for every session): `events.cbor.zst` is
  written as independent zstd chunks plus a CRC32-protected footer index (per
  chunk: offset, time range, source bitmap, event count). `query_events` then
  decodes only the chunks overlapping the requested `(source, time)` filter via
  `read_events_filtered`. Default remains the legacy mono-stream format; the
  reader auto-detects both. See `crates/smeltr-core/src/chunked.rs`.
- `SMELTR_SESSION_NAME` — user-facing session name (validated: cap 200, no NUL/control/`/`;
  `record --name` goes through the same `validate_session_name`, refused up front by the CLI
  and dropped by the daemon — #267);
  surfaced by `list_sessions` and accepted as an alias by every CLI/MCP session arg via
  `smeltr_mcp::types::resolve_session`.
- `SMELTR_SCOPE_MEM_SAMPLE` — on by default. Every `smeltr.scope("...")` enter and exit
  reads MLX's Metal allocation synchronously (`get_active_memory() + get_cache_memory()` —
  the MLX share of `MTLDevice.currentAllocatedSize`, which the hook's samples report — plus
  `device_info()["max_recommended_working_set_size"]` as the budget) and emits a
  `MetalDeviceMemSample` event with `at_event="scope_enter"|"scope_exit"`. Active memory
  alone understated scope peaks (#243). Set to `0` to opt out (one syscall
  per scope boundary; non-trivial in tight loops). Auto-wrapped `mlx.nn.Module.__call__`
  is NEVER bracketed — bracketing is limited to `_scope_cm` to keep Module-granular
  instrumentation free of MTL reads.
- `SMELTR_STACK_CAPTURE=1` — opt-in: capture top 3 Python frames at each `mx.eval`
  (stack walk measured at 1.4 µs/eval on an M2 Pro; it was ~53 µs while every frame went
  through `os.path.realpath` — now cached per filename, #266). Fills `MlxEvalEntered.stack_frames`; consumed by `smeltr origins` /
  `get_dispatch_origins`.
- `SMELTR_GPUTRACE_SCOPE=<name>` / `SMELTR_GPUTRACE_PATH=<path>` — set ONLY by
  `smeltr record --gputrace-scope <NAME>`. The Python sidecar wraps the named
  `smeltr.scope(...)` in a Metal capture via `mx.metal.start_capture` /
  `stop_capture`, writing a `.gputrace`. This is the useful window: the first
  N command buffers of `--gputrace` fall during model load, not in the part
  worth inspecting.
  Because MLX drives the capture, this path needs the sidecar attached but
  works **even with `--no-hook`** — verified on a real run. It fires **once per
  process**: a scope inside a denoise loop would otherwise restart the capture
  every iteration, and each bundle is gigabytes. Only explicit
  `smeltr.scope(...)` calls are eligible; auto-wrapped `mlx.nn.Module.__call__`
  frames are not. Mutually exclusive with `--gputrace`.
- `SMELTR_HOOK_GPUTRACE_CBS=<n>` / `SMELTR_HOOK_GPUTRACE_PATH=<path>` — set
  ONLY by `smeltr record --gputrace <N>`; never set them by hand. The hook
  starts an `MTLCaptureManager` capture when the first command buffer is
  created and stops it once N buffers have been committed, writing a
  `.gputrace` openable in Xcode's Metal debugger. `record` also puts
  `MTL_CAPTURE_ENABLED=1` in the child environment — Metal reads it during
  framework init, so the hook cannot set it for itself. Strict opt-in: a
  Metal capture is expensive and capturing a whole run is unusable (seconds
  of GPU work produce gigabytes). The window is bounded by command-buffer
  count only; a scope-named window would need a daemon→hook control channel,
  which does not exist (the ring is one-way, hook→daemon). Ignored under
  `--no-hook`, and no path is recorded in session metadata when the hook is
  not injected.

  The traced run completes normally: verified on a real LTX-2 distilled run
  at 72.2 s against 61-70 s uncaptured. An earlier revision of this note
  claimed the run aborts — that was a deadlock of our own making (stopping
  the capture from inside the `commit` path), not an MLX/Metal
  incompatibility, and it is fixed.

  **The bundle is large.** Five command buffers of an LTX-2 denoise produced
  6.4 GB. Keep N small and expect gigabytes.
- `SMELTR_PROC_PERIOD_MS=<n>` — cadence of the `proc` probe's system-wide
  CPU sweep (default 2000). Read by `ProcProbe::default_period()` in the
  **daemon** process — set it on the daemon's environment, not on the
  `smeltr record` invocation. The probe forks `ps -axco pid,%cpu,comm` per
  tick, measured at 0.02 s. It used to fork `top -l 1` (0.43 s/tick, 30.8 %
  of a core at 2 s, which is why #220 slowed it to 5 s) — and `top -l 1`
  reports **0.0 % for every process**, since the CPU column is a difference
  between two samples and the first has nothing to difference against.
  Do not "optimise" this into syscalls: `proc_pid_rusage` and
  `proc_pidinfo(PROC_PIDTBSDINFO)` both return EPERM on root-owned
  processes, i.e. exactly the daemons worth flagging (#217).
- `SMELTR_CPU_PERIOD_MS=<n>` — cadence of the per-core CPU load samples
  (`CpuCoreSample`, default 2000), read by `CpuProbe::default_period()` in the
  **daemon** process like the footprint one. One `host_processor_info` call per
  tick. The probe runs twice: globally (ambient session, the machine at rest) and
  once per recording, emitted under the recorded pid so a replay has the samples.
  Efficiency cores come first in the kernel's core order (measured on an M2 Pro);
  the payload says how many.
- `SMELTR_FOOTPRINT_PERIOD_MS=<n>` — sampling cadence for `phys_footprint`
  over the traced process tree (default 2000, aligned with the `proc` probe).
  Read by `FootprintProbe::default_period()`, which runs inside the
  **daemon** process — set it in the daemon's environment, not on the
  `smeltr record` invocation (measured: var on `record` gave 2 samples over a
  3 s run, i.e. the 2 s default was unaffected; var on the daemon gave 15).
  This differs from `SMELTR_SESSION_INDEX`, which the record client forwards
  per-session to the daemon (#188). The probe calls `proc_pid_rusage` per pid
  in the tree plus one `proc_listallpids` enumeration per tick — measured
  cost on this machine (~480 visible processes): `sample_tree` 562 µs/tick
  (`list_processes` ≈ 546 µs, `read_footprint` ≈ 588 ns), i.e. ~0.03 % of one
  core at the 2 s default — negligible, cadence left at 2 s. Set it lower to
  tighten the curve ahead of a jetsam death, higher on multi-hour runs.
