# smeltr — Usage Guide

A mental model + recipes for using smeltr in day-to-day Metal/MLX work on Apple Silicon.

## Architecture (one diagram)

```
┌─────────────────────────────────────────────────────────────────┐
│                    YOUR PYTHON / METAL PROCESS                  │
│                                                                 │
│   ┌──────────────────────────────────────────────────────────┐  │
│   │  libmetal_hook.dylib  (injected via DYLD_INSERT_LIBRARIES)│  │
│   │  → swizzles Metal API, captures command buffer lifecycle │  │
│   │  → events pushed into an SHM ring                        │  │
│   └──────────────────────────────────────────────────────────┘  │
└──────────────────────────────┬──────────────────────────────────┘
                               │ shm ring (shared memory)
                               ▼
┌─────────────────────────────────────────────────────────────────┐
│                       smeltrd (daemon)                          │
│                                                                 │
│   • Drains the ring                                             │
│   • Writes ~/.smeltr/sessions/<id>/events.cbor.zst              │
│   • Exposes a UNIX socket ($TMPDIR/smeltr.sock)                 │
└──────────┬────────────────────────────┬─────────────────────────┘
           │ socket                     │ disk
           ▼                            ▼
   ┌───────────────┐         ┌─────────────────────┐
   │ smeltr tui    │         │ smeltr sessions ... │
   │ smeltr mcp    │         │ smeltr analyze      │
   │ (live)        │         │ (replay)            │
   └───────────────┘         └─────────────────────┘
```

Three actors:
- **Producer** — your target process, with `libmetal_hook.dylib` injected. Captures Metal command buffers and emits events.
- **smeltrd** — long-running daemon. Drains the ring, persists sessions to disk, exposes a socket.
- **Consumers** — `smeltr tui`, `smeltr mcp`, `smeltr sessions`, `smeltr analyze`. Read from the daemon (live) or from disk (replay).

## The three usage modes

### 1. One-shot — capture a single run

Best for: a quick experiment, a single benchmark, a crash repro.

```bash
smeltr record python my_inference.py
```

`smeltr record` needs a running daemon — install it once with
`smeltr daemon install` (LaunchAgent), or start it with `smeltr daemon start`;
`record` does not start it and stops with "Is the daemon running?" otherwise.
It will:
1. Inject `libmetal_hook.dylib` into the target process via `DYLD_INSERT_LIBRARIES`
   (skip it with `--no-hook`).
2. Open a scoped session for the target and attach the per-run probes.
3. Wait for the target to exit, then flush and close the session.

`--exact-ops` measures per-kernel GPU time instead of estimating it (MLX
only; see [Per-kernel times: measured or estimated](#per-kernel-times-measured-or-estimated)).

Opt-in Metal captures, openable in Xcode's Metal debugger: `--gputrace <N>`
records the first N command buffers; `--gputrace-scope <NAME>` records the
work of one named `smeltr.scope(...)` (needs the Python sidecar). Both
produce gigabytes — keep them narrow.

The session lands in `~/.smeltr/sessions/<timestamp>-<id>/`.

> **MLX workloads:** for module/scope attribution the target environment
> needs the Python sidecar installed — see
> [Python sidecar — installation & auto-attach](#python-sidecar--installation--auto-attach).
> Without it, only Metal-level (CB/kernel) capture is available and the
> breakdown tree is entirely `<unscoped>`.

### 2. Always-on — persistent daemon via LaunchAgent

Best for: regular dogfooding, multiple back-to-back runs, leaving the TUI or MCP server attached across sessions.

```bash
# One-time install:
smeltr daemon install

# Then anytime:
smeltr record python run_A.py
smeltr record python run_B.py
```

The LaunchAgent (`~/Library/LaunchAgents/com.smeltr.daemon.plist`):
- Starts `smeltrd` at every login.
- Restarts it on crash (`KeepAlive=true`, `ThrottleInterval=5s`).
- Logs to `~/.smeltr/smeltrd.log`.

To uninstall:
```bash
smeltr daemon uninstall
```

### 3. Analyze — exploit recorded sessions

| Tool | When | What |
|---|---|---|
| `smeltr tui` | During or after a run | Live UI: event feed, timeline, queue depth, MLX memory; opens on the flow view (memory map, disk, CPU and GPU activity, scopes); `f` switches to the classic panels (event feed, timeline, queue depth, MLX memory), where `K` toggles a rolling top-5 hot-kernels panel |
| `smeltr sessions ls` | After | List sessions on disk |
| `smeltr sessions show <id>` | After | Session metadata, then every event, one per line |
| `smeltr memory <id> \| --last [--timeline]` | After | Per-scope memory, process footprint, MLX allocator; `--timeline` for per-bucket peaks and over-budget windows (`--bucket` seconds) |
| `smeltr analyze <id>` | After | Run analyzer rules → findings (queue pressure, crash correlation, etc.) |
| `smeltr breakdown [--last] [<id>]` | After | Per-module + per-op GPU time breakdown for an MLX inference session |
| `smeltr mcp` (in Claude) | After | Query sessions from a Claude conversation via MCP tools |

### TUI controls — replay and live monitoring

The TUI runs live via `smeltr tui`, or in replay mode via `smeltr sessions open <id> [--speed N]`:

**Replay scrubbing** (replay mode only): `←`/`→` seek ±5 s, `Shift+←`/`Shift+→` ±30 s,
`Home`/`End` jump to start/end, `Space` pauses the virtual clock. The title bar shows
`▶ mm:ss / mm:ss` (rolling over to `h:mm:ss` past an hour; `⏸` when paused, `■` at the end)
with a progress bar.

**Other controls** (both modes): press `K` to toggle a rolling top-5 hot-kernels panel, press `M` to toggle the Models view.

**Daemon restarts** (live mode): the TUI reconnects automatically with backoff and
shows a persistent `daemon disconnected — reconnecting (attempt N)` banner until
the connection is back.

### TUI flow view — what is in memory, what the disk, CPU and GPU are doing

The TUI opens on the flow view in both modes; `f` switches to the classic panels and
back. On a terminal smaller than 60x15 the panels are shown instead, with a notice. The flow view and the Models view (`M`) replace each other; leaving the Models view returns to the view you were on. `/` leaves the flow view,
since the filter prompt lives in the notices panel: `Esc` cancels the prompt and returns to the flow view; a filter applied with `Enter` stays on the panels, where its effect shows (`f` goes back). `r` resets the panels' counters from the panels only. In live mode `Space` freezes what is
drawn while the flow model keeps up underneath, so resuming shows the present state. It follows one traced process — in live mode the most recently started
`smeltr record`; when several recordings are kept, `n` follows the next one. When a
recording ends, its final state stays on screen until another starts.

Keys and mouse in the flow view:

| Key | Mouse | What it does |
|---|---|---|
| `+` / `-` / `0` | wheel over the lanes | Zoom the lanes' time axis: live, from the last 15 s to the last 30 min (2 min by default); replay, the whole session halved per step around the cursor, down to 5 s. `0` resets. |
| `Tab` / `Shift-Tab` | click | Select the next / previous thing on screen — a buffer tile, a region of the memory bar, a scope (where many short scopes share a column, the one drawn there). It is drawn reversed and the step card describes it: size, role and age of a buffer; start, end and length of a scope. |
| `Esc` | click on nothing | Let go of the selection (`Esc` with nothing selected quits). |
| `m` | | Give the mouse back to the terminal, to select and copy text; `m` again takes it. The panels never take the mouse, including when they stand in for the flow view on a terminal too small for it. |

```
flow · live · 88cdc564 · f: panels
┌SSD — reading 1.21 GiB/s─┐┌Unified memory — 14.90 GiB / 32.00 GiB — 38 % of GPU budget──────┐
│unet.safetensors 3.65 GiB││                                                   ▼            │
│vae.safetensors  2.12 GiB││ long-lived │ working │small│process│ other │      free         │
│                         ││■ long-lived~ 8.10 GiB  ■ working~ 2.00 GiB  ■ process …        │
│                         ││        └─ 3.00 GiB reusable (MLX cache) ─┘                     │
└read 4.02 GiB from disk──┘└────────────────────────────────────────────────────────────────┘
┌CPU──────────────────────────────────────────┐┌GPU──────────────────────────────────────────┐
│P ▇▆▅▃▂▁  E ▂▁▁▁   process 312 %             ││███████    62 % busy · 3 in flight · conv2d 41 %│
└─────────────────────────────────────────────┘└─────────────────────────────────────────────┘
          -02:00            ▏                                                          now ▾
disk         ▃██████▅
memory    ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄
                         ▂▄▆████████████████████████████████████████████████████████████████
gpu                              ████████  █████████   ██████████████████████████████████████
cpu          ▂▃▅▅▃▂▁▁▁▁▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂
scopes        load───┤ denoise───────────────────────────────────────────────────────────────
▸ denoise · UNet · 14th pass · 3.00 GiB reusable in the MLX cache
```

- **Unified memory** — the whole machine's RAM as one bar. Each Metal buffer of 16 MiB
  or more is a tile: amber when it has lived more than 10 s (weights, typically), blue
  otherwise, brighter when just allocated. The smaller buffers of each role follow its
  tiles as one muted block — weights are mostly small tensors, so that block is large.
  Then come the rest of the traced process, the rest of the machine, and free memory.
  `▼` marks the GPU budget (`recommendedMaxWorkingSetSize`).
- **`~` marks an estimate.** Buffers carry no label: "long-lived" and "working" are
  inferred from how long a buffer has been alive, not measured. `process~` is the
  process footprint minus its buffers, which assumes every buffer byte is resident.
- **The cache bracket gives a size, not a place.** MLX's reusable cache lives inside the
  buffers, but which buffers it holds is not recorded.
- **`other ?` and a striped tail** mean the session holds no system-wide memory sample
  (a replayed recording never does): that part of the machine is unknown, not free.
- **`before attach`** appears when the TUI was started after the run: the device reports
  more memory than the buffers the TUI saw allocated, and the difference is drawn as its
  own block and counted in the totals.
- **`not recorded`** in the CPU box, or across the disk and cpu lanes, means the session
  was recorded by smeltr 0.32 or earlier, before these were sampled. It is not an idle
  machine. **`waiting for the first sample`** is the same place during a recording's
  first seconds: the probes tick every 2 s.
- **`no traced process`** means the session holds machine samples only — the daemon's
  ambient session, or a post-mortem. Replaying one shows the machine's memory in use
  and its cores, nothing else.
- **With no recording running**, the live view shows the machine at rest — memory in
  use and the cores — and waits for a `smeltr record`.
- **`process X / RAM` in the title** (instead of a plain figure) means no system-wide
  sample exists: only the traced process is known.
- **SSD** lists the model files opened, most recent first. MLX loads lazily, so this
  is what was opened, not how much of it has reached memory. The title gives what the
  traced process tree is reading from storage right now (`reading 1.21 GiB/s`, `idle`
  under 1 MiB/s) and the bottom border what it has read since the recording started
  (since the TUI attached, if it was started mid-run). A child process is counted from
  its birth, so a load done by the `python` behind `uv run` is not lost.
  **These are physical reads**: a file already in the system's page cache loads without
  touching the disk and shows no flow — reloading a model you used a minute ago reads
  `idle`, and that is what happened. Compare the bottom figure with the file sizes to
  tell a cold load from a cached one. The rate is an average over one probe period (2 s by
  default): a 0.4 s burst at 5 GiB/s reads as about 1 GiB/s, and the disk lane spreads
  it over that period. A file from the Hugging
  Face cache shows its hash name for the instant before its real name arrives.
- **CPU** — one glyph per logical core, performance cores (`P`) first, efficiency
  cores (`E`) after, each showing that core's load over the last sample; then the CPU the
  traced process tree is using, in percent of one core (`312 %` is a little over three
  cores). The cores are the whole machine's: other programs show up there too.
- **GPU** — the share of the last 5 s with a command buffer running, the command
  buffers in flight, and the kernel with the most GPU time.
- **Lanes** — disk reads (scaled to the busiest moment shown), device memory against
  the GPU budget (dashed line), GPU occupancy, mean load of the machine's cores, and
  top-level scopes, over the last two minutes in live mode or the whole session in
  replay — there the lanes show the whole session, ahead of the `▾` cursor too, while
  the boxes and the step card show the scrub position. `▏` on the ruler is a mark.
- **Links** — an arrow crosses the gap between the SSD box and the memory box while the
  traced tree reads from storage (1 MiB/s or more), and three `↓` on the GPU box's top
  border light in turn while command buffers are in flight. Nothing moves otherwise:
  not under the floor, not after the recording ended, not while paused.
- **Step card** (last line) — the scope the program is in and for how long, the child module it entered
  most recently, which pass of that child this is, where the GPU time goes, and what MLX
  could reuse from its cache; on a narrow terminal whole parts are dropped from the end.
  A module call returns before the GPU runs what it built, so the pass stays shown
  after the call returned. No event
  carries a total, so none is shown. Module calls
  return before the GPU runs what they built, so without explicit `smeltr.scope(...)`
  blocks the card mostly reads `no scope open · last: <module>` and the scope lane shows
  short ticks, each named in the gap after it.

Sessions recorded before machine facts were kept in the metadata scale the bar to the
GPU budget instead of the machine's RAM, and say so in the title: the bar then shows
the buffers against the budget, and what is left is headroom. The full view needs
100×28 under the 3-row header; from 80×18 the map is kept on two rows labelled `now`
— the memory bar with its figures, then what the SSD, CPU and GPU boxes say — above the
lanes; from 60×12 only the lanes and the step card are drawn;
below that the classic panels stay and the header says the terminal is too small.

The map, the tiles, the lanes and the measured-versus-estimated tagging are inspired by
[tensor-transit](https://github.com/imagilux/tensor-transit) (MIT), which replays
hand-written scenarios; smeltr draws the same kind of picture from what it measured.

### Breakdown — recipe

```
smeltr record python my_inference.py
smeltr breakdown --last --top-ops 10
```

Output: a tree of MLX modules with their cumulative GPU time, and
under each leaf an indented list of the top-N kernels that ran during
that module's evaluations:

```
Transformer                          1     45.300us self    45.300us subtree   30.2%
  Linear                             1     18.100us self    18.100us subtree   12.0%
    └ op:K_3900_128x33x1             3      6.200us
    └ op:K_5b00_0x0x0                1      1.500us
```

Kernel names are synthetic: `K_<pso_hash>_<tg_w>x<tg_h>x<tg_d>`.
`<pso_hash>` is the bottom 16 bits of the kernel's
`MTLComputePipelineState` pointer; threadgroup dims help distinguish
the same kernel launched with different shapes. `0x0x0` indicates an
indirect dispatch (count computed at runtime by the GPU).

Useful flags on `smeltr breakdown`:

| Flag | Effect |
|---|---|
| `--top-ops N` | Max kernels shown per module leaf (default 5). |
| `--no-ops` | Hide kernel lines (module tree only). |
| `--ops-flat` | Flat cross-module kernel table instead of the tree. |
| `--flamegraph out.svg` | Folded-stack flamegraph SVG (via `inferno`). |
| `--chrome-trace out.json` | Chrome Trace Event Format, open in Perfetto or Speedscope. |

When a forward pass collapses into a single top-level MLX eval — or the
workload barely calls `mx.eval` at all (fully lazy pipelines) — command
buffers with no eval window are attributed to the innermost
`smeltr.scope(...)`/module window open at commit time, so the breakdown
tree stays meaningful instead of dumping everything into `<unscoped>`.
Only CBs outside every window remain `<unscoped>`; the op-level
breakdown still decomposes that residual bucket by kernel signature.

**Known limitation — fully-lazy pipelines (#163):** when the whole step
graph is built under module forwards but evaluated by a *single*
pipeline-level `mx.eval(...)` (i.e. the eval runs outside any module
call, with an empty `module_stack`), the GPU work lands inside that
eval's window and is attributed to `<unscoped>` — the scope fallback
above never applies because the CBs *do* have an eval window.
Attribution through the lazy graph itself would require MLX-side node
tagging that does not exist. `smeltr breakdown`, `smeltr analyze` and
`get_inference_breakdown` detect this pattern (≥50 % of GPU time in
empty-module-stack eval windows) and print an explicit
`module attribution gap` notice. Remedies:

- wrap pipeline stages in `smeltr.scope("...")` **containing their
  eval** (see "Profiling scopes" below), or
- record with `SMELTR_STACK_CAPTURE=1` and use `smeltr origins` for
  file:line attribution (it will point at the `mx.eval` call site).

#### Per-kernel times: measured or estimated

The GPU timestamps each compute encoder at its start and end (stage-boundary
sampling); it does not timestamp each dispatch. An encoder that runs one
kernel is therefore measured. An encoder that runs several has its time
split between them **by dispatch count**, and MLX puts dozens of kernels in
one encoder: a large GEMM and thirty small elementwise kernels each get one
thirty-first. The split looks exact and is not.

On a bench of eight bf16 GEMMs (2048×3072 @ 3072×3072), each followed by
thirty small elementwise ops, 20 steps, M2 Pro (two runs each, quiet GPU):

| | Matmul | Elementwise | `op times estimated` | ms/step |
|---|---|---|---|---|
| Ground truth (each group timed alone) | ~97 % | ~3 % | — | 73–80 |
| `smeltr record` | 73 % | 26 % | 27–28 % | 74–77 |
| `smeltr record --exact-ops` | 95 % | 4 % | 3 % (no warning) | 85 |

The 23 points that the elementwise ops gain in the default recording are
the GEMM time they were handed, and the warning measures that share.

smeltr reports how much of the op time was split this way. `smeltr
breakdown`, `smeltr origins`, `smeltr analyze`, `get_inference_breakdown`,
`get_op_summary`, `get_dispatch_origins` and `get_session_summary` print an
`op times estimated: N%` warning when it is 5 % or more; `smeltr compare`
and `compare_sessions` name the side(s) concerned, since an op-kind delta
between two estimates can come from where the encoders fell rather than
from a change in cost. Each op row carries `apportioned_ns`, the part of
its `gpu_ns` that was split rather than measured. Sessions recorded before
smeltr 0.31 do not carry it and get no warning.

To measure every kernel:

- `smeltr record --exact-ops -- python …` sets `MLX_MAX_OPS_PER_BUFFER=1` in
  the target: MLX commits a command buffer after every op or two, so each
  encoder holds one kernel (rarely two, and those are still reported as
  estimated). More command buffers cost time, so use it to read per-kernel
  shares, not to compare scope totals with a run recorded without it.
- On M3 and later, `SMELTR_HOOK_DISPATCH_BOUNDARY=1` timestamps each dispatch
  without changing the program.

Inside one encoder MLX dispatches concurrently, so even a measured encoder
time covers kernels that overlap; only one kernel per encoder (or per-dispatch
timestamps) gives a per-kernel figure.

Kill switch: `SMELTR_HOOK_NO_OPS=1` disables op-level capture entirely
(module-level breakdown stays active). See the
[ADR](adr/0002-op-attribution-pso-signature.md) for the design
rationale behind PSO-signature naming and stage-boundary timing.

#### MCP equivalents

- `get_inference_breakdown` — returns the `ModuleBreakdown` tree
  including ops. Accepts `max_depth` (default 6), `top_n` (nodes kept over
  the whole tree, heaviest first, like `smeltr breakdown --top`; default
  20), `min_gpu_ns`, `include_ops`, `top_ops_per_leaf` (default 5);
  `elided_nodes` counts what the bounds cut.
- `get_op_summary` — flat list of kernel signatures with GPU time and
  percentage, aggregated across all module leaves.

### Profiling scopes

Annotate code blocks with `smeltr.scope("name")` to attribute Metal kernel
time to semantic regions instead of relying on `mlx.nn.Module` class names
alone. Scopes nest freely and interleave with module-call tracking.

```python
import smeltr
smeltr.attach()

@smeltr.scope("denoise.guided_step")
def guided_step(...): ...

with smeltr.scope("denoise.pass:cond"):
    cond_x0 = model(**cond_kwargs)
    mx.eval(cond_x0)  # eval must occur inside the scope
```

`get_inference_breakdown` then returns a tree where `denoise.pass:cond`
appears as a node with its rolled-up `gpu_ns_subtree`, `kernel_count`,
and top kernel ops.

**Important:** kernels are attributed by the `module_stack` snapshot
taken at `mx.eval()` time. If your eval (or implicit eval at array
materialization) happens *outside* the `with smeltr.scope(...)` block,
the kernels go into `unscoped_gpu_ns`. The general pattern is "compute
and materialize inside the scope".

**Scopes are thread-local.** A scope active on the thread that opened the
`with` block is invisible to work submitted to other threads (e.g. a
`ThreadPoolExecutor`). Open a scope inside the worker if you need
attribution there.

**Async and generators:** the decorator form (`@smeltr.scope("...")`) is
rejected for `async def` functions and generator functions, because the
scope would enter and exit before the coroutine or generator body runs.
Use the `with` form inside the body instead.

**Structured metadata via `**fields`:** attach typed key/value pairs to a
scope without encoding them in the name:

```python
with smeltr.scope("denoise.step", step=step_idx, sigma=float(sigma)):
    cond_x0 = model(**cond_kwargs)
    mx.eval(cond_x0)

@smeltr.scope("forward", layer=3)
def forward(self, x): ...
```

Field values accepted natively: `bool`, `int`, `float`, `str`. Other
types are stringified via `str()` so the call never raises. Fields land
in the `ModuleEntered` event payload's `fields` map (CBOR-typed, decoded
on the Rust side as `FieldValue::{Bool,Int,Float,String}`).

Fields surface in: `query_events` payload (`fields` map), `export_session
--format json`, `export_session --format chrome-trace` (merged into the
chrome-trace `args` object), and `get_inference_breakdown` (per-scope
`fields` map). Sibling scopes with the same `qualname` but distinct
field values appear as separate nodes in the breakdown tree, so the
analyzer naturally distinguishes them.

### Symbolic kernel names

The Metal hook captures each Compute Pipeline State Object's underlying
function name at creation time (`MTLDevice newComputePipelineStateWithFunction:error:`).
Op rows in `get_inference_breakdown` and `get_op_summary` carry two
enrichment fields:

- `symbol` — the MLX shader name, e.g. `gemm_t_n_bf16_64_64_32_2_2_8`.
- `kind` — a canonical op label derived from `symbol`, e.g. `Matmul`.
  Computed via a static pattern table in `smeltr-analyzer`; returns
  `None` when no pattern matches.

`name` (the legacy `K_<pso_hash>_<wxhxd>` fingerprint) is preserved as a
secondary identifier — useful for distinguishing same-kind dispatches
that share a `symbol` but differ by tile size.

The pattern table is MLX-version-sensitive; new MLX releases may add
shaders not yet covered. Unknown symbols still surface as `symbol`
without a `kind`.

### Naming sessions

Label a recording with `smeltr record --name`, or with `SMELTR_SESSION_NAME`
in `record`'s environment (`--name` wins). Outside `smeltr record` the
variable names nothing — the run is not recorded:

```bash
smeltr record --name "ltx2-batched-cfg" -- ./pipeline.py
SMELTR_SESSION_NAME="ltx2-baseline-480x704x33" smeltr record -- ./pipeline.py
```

`smeltr sessions ls` shows the name (when set) as a `name="..."` suffix.
`list_sessions` (MCP) surfaces it as the `name` field per session.

Any MCP tool or CLI command that takes a session id (short id, full
UUID, directory name) also accepts the name. On collision (multiple sessions sharing
a name), the **most recent** wins — use the short id when you need a
specific older session.

**Validation:** names are trimmed and capped at 200 chars; inputs
containing NUL, control characters, or `/` are silently dropped (the
session records with no name and a warning is logged). The session
directory format (`YYYY-MM-DD-HHMMSS-<8hex>`) is unchanged — the name
is metadata only.

### Exporting sessions

Dump a recorded session to chrome-trace JSON for visual analysis:

```bash
smeltr export ltx2-baseline --format chrome-trace --output trace.json
# then open trace.json in chrome://tracing, Perfetto, or Speedscope
```

Equivalent paths:

- **CLI:** `smeltr export <session-ref> [--format chrome-trace|json] [--output PATH] [--force]` — never writes inside the sessions store; an existing file is replaced only with `--force` (#287)
  (default format chrome-trace, default output `<short_id>.json`, use `-` for stdout).
- **MCP:** `export_session(session, format, output_path, overwrite)` writes the
  file and returns its path. `output_path` must be absolute, its directory
  must exist, and it may not lie inside `$SMELTR_HOME/sessions`; an existing
  file is an error unless `overwrite: true`.
- **Python:** `smeltr.export(filepath, format="chrome-trace", session=None)`.
  With no `session`, exports this process's recording when it runs under
  `smeltr record` (the daemon matches its `SMELTR_SCOPE_TOKEN`), else the
  daemon's ambient session. Drop it in an `atexit` or `finally` block to
  dump traces at end of a CI run — it covers what was recorded up to that
  point.

The chrome-trace output uses three swimlanes:

- **Python** — user scopes (`smeltr.scope(...)` and `mlx.nn.Module`
  calls) and instant marks.
- **Metal CBs** — command-buffer commits with `in_flight_ns` duration,
  grouped by queue (`tid="queue_<id>"`).
- **Kernels** — per-op events labeled by `symbol` (the MLX shader name)
  when available, falling back to the legacy `K_xxxx_AxBxC` fingerprint.
  Grouped by CB (`tid="cb_<id>"`).

Sessions without a `symbol` (recorded before symbolic kernel name
capture landed) export with only the fingerprint name on the Kernels
lane — still useful, just less readable.

### Diffing sessions

Compare two recorded sessions to surface scope-level and op-kind
deltas — useful for spotting which scope an optimization (or
regression) hit:

```bash
smeltr compare ltx2-baseline ltx2-batched-cfg --top 10
```

Output sections (each capped at `--top N`, default 20):

- **SCOPE DELTAS** — `qualname` present in both sessions, sorted by
  `|delta_gpu_ns|` descending. Both parents and leaves of the scope
  tree appear independently.
- **OP KIND DELTAS** — ops aggregated cross-session by canonical
  `kind` (Matmul, ScaledDotProductAttention, …), falling back to
  `symbol` and then raw name when no `kind` resolves.
- **SCOPES ONLY IN A / ONLY IN B** — scopes whose qualname appears in
  one session but not the other (e.g. an "E2 skip" pass dropped
  between iterations).

The MCP `compare_sessions` tool returns the same four arrays in its
response (`scope_deltas`, `op_deltas`, `scopes_only_in_a`,
`scopes_only_in_b`) on top of the legacy `a`/`b`/`delta` stats.

All times in seconds; deltas show the sign (`+` slower, `-` faster)
and percentage (`(n/a)` when the baseline is zero).

### GPU errors

When a command buffer fails, `smeltr analyze` names the reason the driver
gives in the error text (`MetalCbCompleted.error_message`), not only the
public Metal code: when macOS stops a job that keeps the display waiting,
the public code is 1, "internal", and only the text says
`kIOGPUCommandBufferCallbackErrorImpactingInteractivity`. That watchdog,
timeouts and out-of-memory errors are root causes; buffers that failed only
because another one did (`InnocentVictim`, `SubmissionsIgnored`) are not.
Sessions recorded before this field existed fall back to the name of the
public code.

### Memory tracking

Per-scope GPU memory usage helps debug
`kIOGPUCommandBufferCallbackErrorImpactingInteractivity` watchdog
OOMs by surfacing which scope hit peak memory.

```bash
smeltr memory ltx2-baseline --top 10
```

Two sections:

- **SCOPE PEAK MEMORY** — `MTLDevice.currentAllocatedSize` sampled at
  CB Committed and CB Completed for every kernel dispatch.
  Aggregated per scope as peak / avg / end / growth / sample count.
  PEAK, AVG and END are process-wide readings taken while the scope was
  active (including the async-grace tail below), so they say how much
  memory was in use, not how much the scope allocated. **GROWTH**
  (`growth_bytes`) is the per-scope figure: the rise above the scope's
  first sample while it ran, grace tail excluded, largest across calls.
  For an explicit `smeltr.scope` the first sample is its synchronous
  `scope_enter` reading.
- **HEAP PEAK** — for each scope, the maximum number of live
  `MTLHeap` objects (and their total `size_bytes`) seen during the
  scope window. Derived from `MetalHeapAlloc/Free` events. When every
  scope saw the same heaps (typical for MLX, which allocates plain
  buffers), the table collapses to one line.

The MCP `get_memory_breakdown` tool returns the same two arrays. Both
surfaces add notes when the tables cannot answer "which scope used the
memory": most scopes sharing one peak (auto-wrapped modules under lazy
evaluation only build the graph; memory moves at `mx.eval`, so wrap
pipeline stages in `smeltr.scope(...)`), uniform heap rows, or MLX
loaded but idle while another framework (e.g. PyTorch MPS) drove Metal,
in which case the MLX ALLOCATOR row is replaced by that note.

**Async-grace window:** because MLX schedules GPU work asynchronously
(`mx.eval` returns before the CB completes), the analyzer holds each
scope "open for samples" for an additional 500 ms past `ModuleReturned`
so the late-arriving `MetalDeviceMemSample` events still attribute to
the right scope. Without this, short scopes around lazy-materialized
work would report `sample_count = 0`.

**Per-scope synchronous samples:** every `smeltr.scope("name")` enter
and exit reads MLX's Metal allocation (active + cache — the MLX share of
`MTLDevice.currentAllocatedSize`, the quantity the Metal hook samples) and
the device's recommended working set, emitted as a `MetalDeviceMemSample`
event with `at_event="scope_enter"` or `"scope_exit"`. This guarantees `sample_count >= 2` for every user
scope even when the scope is too short to hit the async sampler.
Auto-wrapped `mlx.nn.Module.__call__` calls do NOT trigger these reads
(would balloon overhead at module granularity — thousands of MTL reads
per inference step). Disable with `SMELTR_SCOPE_MEM_SAMPLE=0` if the
extra reads are unwanted.

Memory comparison: `smeltr compare` and the MCP `compare_sessions`
tool now include a `MEMORY DELTAS` section / `memory_deltas` field
showing per-scope peak deltas — useful for confirming an
optimization reduced peak memory (or that a regression bumped it).

**Limitations:** v1 walks events single-threaded (no per-tid
attribution). MLX is typically single-thread on the producer side so
this matches real workloads. Multi-thread cases may misattribute
samples to the wrong scope.

### Model load tracking

Surface every `safetensors.safe_open` / `safetensors.torch.load_file` /
`mlx.core.load` call as a first-class `ModelLoad` event — with the
canonical file path, size in bytes, start/end monotonic timestamps, and
a stable 8-char path hash (`sha8`) used as a color key in the TUI and
chrome-trace.

Motivation: catches "Gemma loaded twice" type bugs that look like GPU
memory pressure or thermal-watchdog issues but are actually a model
being mapped into VRAM more than once.

The sidecar auto-wraps these calls when `smeltr record` is the parent
process (or after `smeltr.attach()` in always-on mode). No code change
required in the target program.

**Three ways to see it:**

- **TUI** — press `M` to toggle the *Models* view. Top pane: one
  colored bar per load with size; bottom pane: cumulative GPU memory
  joined from `MetalDeviceMemSample` events.
- **Analyzer rule** — `smeltr analyze <session>` emits a
  `[Warning] Model <basename> loaded N times` finding when the exact
  same canonical path is loaded more than once in a session.
- **Chrome-trace export** — `smeltr export <session> --format chrome-trace`
  adds a dedicated *Model Loads* swim lane (`pid=4`) plus one counter
  track per model (`name="model:<basename>"`). Opens natively as a
  stacked-area chart in Perfetto / chrome://tracing.
- **MCP** — `get_model_loads(session)` returns each load with
  `duplicate_of: usize | null` populated for repeats, plus a
  `duplicate_count` rollup.

**What it misses:** loads that bypass safetensors/MLX (a bare `mmap`
from C++, a raw `numpy.load`, a torch `.bin`). For LTX / MLX
workloads this isn't a concern — every weight load goes through one
of the three wrapped entrypoints. For exotic stacks, you'd need an
additional mmap hook (not implemented).

#### Tensors loaded but never read

A loader that silently drops part of a weights file leaves no error
and no timing or memory anomaly. In ltx-2-mlx #235, the block-streaming
LoRA source iterated every key of the distilled LoRA but only read the
transformer-block ones, so 56 projection and AdaLN factors were never
applied.

For `mlx.core.load` and `safetensors.torch.load_file`, the sidecar
records which keys of the returned dict had their **value** read. When
the dict is released (or at exit), `ModelUnload` carries `tensor_count`,
`unread_count` and up to 256 `unread_keys`. The `unread-model-tensors`
rule turns that into a warning listing the unread keys by pattern, with
numeric path segments collapsed to `*`, so a missing family of layers
reads as one line:

```
[Warning] ltx-2.3-22b-distilled-lora-384.safetensors: 56 of 3320 loaded tensor(s) were never read
  ...
  Keys never read, by pattern:
    diffusion_model.adaln_single.*  ×6
    diffusion_model.audio_adaln_single.*  ×6
    ... (6 more AdaLN modules)
    diffusion_model.patchify_proj.*  ×2
    diffusion_model.proj_out.*  ×2
    ...
```

When the full keys do not fit in 12 lines, the patterns are cut to the
deepest prefix that does. In the real run above, every other file
(transformer, Gemma, VAE, upscaler) was fully read and raised nothing.
After the ltx-2-mlx fix, the same run reports 0 unread tensors.

For files from the Hugging Face cache, `ModelUnload` also carries
`requested_path`: the path the program passed. The canonical `path` is a
hash-named blob, so `requested_path` is the only readable name.

`get_model_loads` reports the same fields per load.

What counts as a read: `d[k]`, `get`, `pop`, `setdefault`, `popitem`.
Iterating keys, `len` and `in` do not. Anything that may let values
escape unseen counts every value as read, so the rule stays silent
rather than raise a false alarm: `items()`, `values()`, `copy()`,
`dict(d)`, `{**d}`, `update(d)` and `mx.eval(d)`. The next check takes
over for the tensors that such a copy keeps. `safetensors.safe_open` returns a handle, not a dict, and is not
tracked. Keys that are legitimately unused, such as another component's
weights in a shared file, also show up in the warning.

#### Tensors loaded but never used

In ltx-2-mlx #238, the loader merged the file into a plain dict
(`merged.update(mx.load(path))`) and only used the transformer blocks: 59
of 7355 tensors stayed in that dict, and stage 2 ran with the projections
of another checkpoint. For `mlx.core.load`, the sidecar also follows the
arrays themselves, whichever dict they end up in. MLX loads lazily, so a
tensor that is still unevaluated after a model holding other tensors of the
same file ran was not used. At exit, `LoadedTensorsUnused` lists the tensors
that no load of the file used, and the same rule reports them:

```
[Warning] transformer-distilled.safetensors: 59 of 7355 loaded tensor(s) were never used
```

It says nothing when in doubt: a tensor that was put in a layer counts as
used even if that layer does not run, a file with one load released before
any model ran is skipped, and so is a program stopped by an exception. A
loader that filters the keys and drops the rest at once is not caught.
Needs `mx.export_to_dot`.

#### Weights that miss the layers that run

Two more silent failures, with their own rules:

- **`initial-weights-executed`**: MLX layers (`Linear`, `Conv*`, norms,
  `Embedding`, and classes derived from them) ran with the `weight` or
  `bias` their constructor created. In ltx-2-mlx #244 the upsampler's file
  was not found, so stage 2 went through random weights and rendered a
  mosaic. Silent when the program loads no weights file, and once it asks
  MLX for gradients (`mx.grad`, `value_and_grad`).
- **`unused-module-weights`**: a model was given at least 100 MiB of weights
  and neither it nor any of its layers was called, while another instance of
  the same class ran. In ltx-2-mlx #220 the transformer was reloaded, but the
  code kept using the previous one.

```
[Warning] LatentUpsampler ran 36 layer(s) with their initial weights (126250624 parameters)
[Warning] LTXModel was given 10.54 GiB of weights and never ran
```

Both need the module tracking that `SMELTR_MODULES_DISABLE=1` turns off, and
so does the check on unused tensors.

### Dispatch origins

Map kernel dispatches back to the Python source file:line that
triggered them. Useful for confirming "this Matmul came from
`attention.py:127`" — combined with op kinds and scopes, you get
full top-down attribution from a user code line to GPU time.

```bash
SMELTR_STACK_CAPTURE=1 smeltr record -- ./pipeline.py
smeltr origins --last --top 10
```

The `SMELTR_STACK_CAPTURE=1` env var is **opt-in** because the stack
walk adds ~1.5 µs per `mx.eval` (measured on an M2 Pro). Without it the session works as
normal and `smeltr origins` shows an empty table with a hint.

Output: per-(kind, file:line), sum GPU time + dispatch count.

- **CLI:** `smeltr origins <session-ref> [--top N]`.
- **MCP:** `get_dispatch_origins(session)` returns the same list.
- **Compare:** `smeltr compare` and the MCP `compare_sessions` tool
  include an `ORIGIN DELTAS` section / `origin_deltas` field showing
  per-(kind, file:line) GPU time deltas between two sessions.

The top non-smeltr Python frame is used for attribution; deeper
frames are still recorded in the event log but not aggregated.
File names are reduced to basename (`attention.py:127`) so moves
keep grouping intact; renaming functions loses correlation.

**Lazy workloads:** dispatches that fall outside every eval window
(pipelines that barely call `mx.eval`) are attributed to the innermost
open `smeltr.scope(...)`/module window instead and appear as
`scope:<qualname>` rows — coarser than a file:line, but the GPU time
is accounted for rather than dropped. Eval windows always win when
both match.

**Async-grace window:** the analyzer applies a 500 ms grace to
`MlxEvalReturned.t_out` when `was_async=true`, so command buffers that
complete after the synchronous return still attribute to the originating
eval call. Without this, real workloads (where `mx.eval` typically
returns in ~5 ms while CBs complete tens to hundreds of ms later) would
return an empty origins list.

### `smeltr tail` — real-time event stream (NDJSON)

`smeltr tail` subscribes to the daemon's live event bus and writes one JSON
object per event to stdout (NDJSON), flushed per event. Default is all active
sessions (firehose); each line carries `session_id`. Use `--session <ref>`
(short id / UUID / name) to follow one session.

It is **live only** (events from connection onward) and aimed at fast consumers
(dashboards, SSE bridges, `jq` pipelines). If the upstream bus drops events
because a consumer lagged, `tail` emits a marker line
`{"_smeltr_tail":"gap","session_id":...,"skipped":N}` so the drop is explicit.
For complete history use `subscribe_live`, `query_events`, or `export_session`.

```bash
smeltr tail                       # firehose, all sessions
smeltr tail --session my-run | jq # one session, filtered downstream
```

## Migrating from a bespoke MLX profiler?

If your project ships its own `profiling.section(name, **fields)` /
`event(label, **fields)` pattern, see
[`docs/migration-from-bespoke-profilers.md`](migration-from-bespoke-profilers.md)
for a side-by-side API mapping and a removal checklist.

## Typical workflow

```
[once]      smeltr daemon install              ← persistent daemon
[per run]   smeltr record <your-cmd>           ← capture
[live]      smeltr tui                         ← watch in real time (optional)
[analysis]  Ask Claude: "list my smeltr sessions" or "compare A and B"
            → Claude calls the smeltr MCP tools
```

## Getting smeltr on your PATH

Symlink the release binaries into a PATH directory:

```bash
mkdir -p ~/.local/bin
ln -sf $(pwd)/target/release/smeltr  ~/.local/bin/smeltr
ln -sf $(pwd)/target/release/smeltrd ~/.local/bin/smeltrd
```

`~/.local/bin` is already on the PATH on most setups. The symlinks follow the build target, so `cargo build --release` automatically updates them.

## Python sidecar — installation & auto-attach

The Metal hook gives CB- and kernel-level capture on any target. Everything
**semantic** — the module tree in `breakdown`, `smeltr.scope(...)`, eval
windows, `smeltr origins`, model-load tracking — comes from the Python
sidecar, and the sidecar must be installed **in the target process's own
environment** (each venv separately). It is not published on PyPI; install
it from the smeltr clone:

```bash
# inside the environment your workload runs in
pip install -e /path/to/smeltr/python/           # or '.../python/[mlx]'
```

**How auto-attach works:** installing the package drops a
`smeltr-autoload.pth` into `site-packages`. At interpreter startup it
imports `smeltr._autoload` only when `SMELTR_AUTOLOAD=1` is present in the
environment — and `smeltr record` sets exactly that variable in the child
it spawns. Any other Python invocation (pytest, notebooks, unrelated tools)
is untouched and pays nothing. MLX is instrumented when the program
imports it; the sidecar never imports it itself, so a launcher (`uv run`,
a wrapper script) does not load the Metal backend. No code change is needed in the
target program; calling `smeltr.attach()` manually is only for processes
*not* launched via `smeltr record` (always-on mode).

**Verify it attached:** `smeltr sessions show <ref>` should list
`PythonSidecarHello`, `ModuleEntered` and `MlxEvalEntered` events. A
session with Metal CBs but none of those means the target environment is
missing the package — `smeltr breakdown` will be 100 % `<unscoped>`.

## MCP integration (Claude Code / Claude Desktop)

Add to `~/.claude.json` (under `mcpServers`):

```json
"smeltr": {
  "type": "stdio",
  "command": "/Users/<you>/.local/bin/smeltr",
  "args": ["mcp"],
  "env": {}
}
```

`smeltr mcp --http` serves the same MCP server over streamable HTTP at
`http://127.0.0.1:8848/mcp` (pass an explicit loopback `ADDR` to change it).
The bind is loopback-only — no auth is implemented; for remote access use an
SSH tunnel (`ssh -L 8848:127.0.0.1:8848 <host>`).

MCP resources: sessions are exposed as `smeltr://session/{ref}` (full dump),
plus lightweight `.../metadata` and `.../summary` views; `{ref}` accepts a
directory name, 8-hex short id, full UUID, or session name.

The MCP server declares resources.listChanged and notifies connected clients
within ~2 s when the set of sessions on disk changes.

From any Claude session, you can then ask things like:
- "List my smeltr sessions"
- "Compare sessions A and B"
- "Find correlations around the queue depth peak in session X"
- "Get the crash report for the last session"

### Tool catalog (for agents)

Every tool accepts a session ref as short id (8 hex), full UUID, or
`SessionMetadata.name` (see [Naming sessions](#naming-sessions)).

Results stay under an MCP client's tool-output limit (Claude Code's default
is 25 000 tokens). Count arguments have small defaults and hard caps
(`query_events`/`get_metal_cb_history` `limit` 100, at most 1000;
`find_correlations` `max_events` 50/500; `list_sessions` `limit` 50/200;
`get_crash_report` `max_chars` 20 000/50 000); 0 or a value above the cap
is an invalid-params error. On top of that, a result is sent as one JSON text
block of at most 60 000 characters: a larger one is cut — the largest list
first, from its end — and carries a `_truncated` object listing each cut
(`path` as a JSON pointer, `kept` of `of`) with a `hint` on how to narrow or
page the call.

| Tool | Use when | Returns |
|---|---|---|
| `list_sessions` | Starting point: enumerate available sessions | short_id, full_id, name, started/ended, exit_code, event_count, root_cause_title |
| `get_session_summary` | Quick overview of one session | counts, time range, root cause |
| `query_events` | Raw event stream with filters | events filtered by source, kind, limit |
| `find_correlations` | Events from other sources around a focal event | Capped (default 50, `max_events`), notable events first (errors, marks, crashes) then telemetry by proximity; dropped events summarized per kind in `elided` |
| `get_crash_report` | Session had a crash | parsed crash dumps |
| `get_metal_cb_history` | Inspect Metal command-buffer activity | CB committed/scheduled/completed events |
| `get_inference_breakdown` | Per-scope GPU time tree | Hierarchical: scope → child scopes + ops; `op_times_estimated` when per-kernel times are split by dispatch count |
| `get_op_summary` | Flat cross-scope op stats | Aggregated by op `kind` (Matmul, SDPA, …), with per-row `apportioned_ns` and `op_times_estimated` |
| `get_memory_breakdown` | Per-scope memory peak/avg/end + heap | `scope_memory`, `heap_memory` arrays |
| `get_dispatch_origins` | Per-(kind, file:line) attribution | requires `SMELTR_STACK_CAPTURE=1` at record time |
| `compare_sessions` | A/B regression analysis | `scope_deltas`, `op_deltas`, `memory_deltas`, `origin_deltas`, scopes-only-in-A/B |
| `export_session` | Dump for external viewer | writes chrome-trace JSON (or raw JSON) to `output_path` |
| `get_model_loads` | Inspect safetensors / `mlx.load` calls + flag duplicates and tensors never read | `loads[].{path,size_bytes,duration_ns,sha8,duplicate_of,tensor_count,unread_count,unread_keys}`, `duplicate_count` |
| `subscribe_live` | Poll a running session for a delta summary since a cursor (live tail; turn-based, not a push stream) | `cursor`, `new_events`, `by_payload`, `gpu`, `top_ops`, `memory`, `model_loads`; pass `cursor`+`session_id` back next poll |

### Typical agent workflow

For "find the bottleneck in a 30-step CFG denoising loop":

1. `list_sessions` → pick recent session by name or short_id.
2. `get_inference_breakdown` → identify the top-level scope dominating GPU time (e.g. `denoise.guided_step`).
3. `get_op_summary` → see which op kinds dominate (e.g. `Matmul` 4.31s, `ScaledDotProductAttention` 1.72s).
4. `get_dispatch_origins` (if session was recorded with `SMELTR_STACK_CAPTURE=1`) → pin the dominant Matmul to a specific `attention.py:127`.
5. After implementing an optimization, record a second session, then `compare_sessions` between baseline and optimized → confirm `scope_deltas` / `op_deltas` / `memory_deltas` shifted in the expected direction.
6. Optionally `export_session --format chrome-trace` and open in chrome://tracing or Perfetto for visual inspection.

## Files & directories

| Path | Purpose |
|---|---|
| `~/.smeltr/sessions/<id>/events.cbor.zst` | Captured event stream |
| `~/.smeltr/sessions/<id>/metadata.toml` | Session metadata (argv, start/end times, …) |
| `~/.smeltr/smeltrd.log` | Daemon logs (managed by LaunchAgent) |
| `~/.smeltr/smeltrd.pid` | Current daemon PID |
| `$TMPDIR/smeltr.sock` | UNIX socket the daemon listens on (resolution order: `$SMELTR_SOCKET` → `$XDG_RUNTIME_DIR` → `$TMPDIR` → `/tmp`; on macOS `XDG_RUNTIME_DIR` is unset, so `$TMPDIR` wins) |
| `~/Library/LaunchAgents/com.smeltr.daemon.plist` | LaunchAgent definition |

## Common pitfalls

### Dev dylib override

For development against an uninstalled dylib build:

```bash
SMELTR_DYLIB=$(pwd)/metal-hook/build/libmetal_hook.dylib smeltr record python my_inference.py
```

`smeltr` ships its own copy of `libmetal_hook.dylib` embedded in the binary,
so end users never need to set `SMELTR_DYLIB`. A `cargo build --release`
rebuilds both halves together — no version skew is possible.

### Two `smeltrd` processes running

Symptom: `ps aux | grep smeltrd` shows two PIDs.

Cause: an orphan daemon (from a manual `smeltrd &`) is still running alongside the LaunchAgent-managed one.

Fix: identify the LaunchAgent-managed one (`launchctl list com.smeltr.daemon` returns its PID) and kill the other(s).

### Socket-path errors on macOS

If you see `bind: invalid argument` and your `SMELTR_SOCKET` env var is set to something like `$XDG_RUNTIME_DIR/smeltr.sock`: unset it. `XDG_RUNTIME_DIR` is a Linux convention and is empty on macOS, which collapses the path to `/smeltr.sock` (too long after expansion or invalid). Default is `$TMPDIR/smeltr.sock`, which works.

## See also

- `docs/dogfood-findings.md` — real-world findings from production validation
- `README.md` — project overview
- `docs/adr/` — architecture decision records
