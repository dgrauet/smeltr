# smeltr — environment variables

Every variable smeltr reads, with the reasons behind its defaults. Variables
read by the daemon (`smeltrd`) must be set in the daemon's environment, not
on the `smeltr record` invocation, unless noted otherwise.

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
  per-module scopes, no check of the weights the layers run with); explicit
  `smeltr.scope(...)` still works.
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
