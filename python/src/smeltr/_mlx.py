"""MLX integration: weakref-based array tracking and snapshot()."""

from __future__ import annotations

import itertools
import os
import sys
import threading
import weakref
from typing import Any

from smeltr import _weights
from smeltr._api import _detect_mlx_version, _emit, _require_attached  # type: ignore

# array_id -> (size_bytes, dtype, shape, stream)
_tracked: dict[int, tuple[int, str, list[int], str]] = {}
# Re-entrant: the SIGTERM handler (snapshot) and weakref finalizers
# (_on_free, run by GC on whatever thread allocates) can fire while their
# own thread is inside a `with _tracked_lock:` block (#239). Dict operations
# are atomic per bytecode, so a nested access cannot tear _tracked.
_tracked_lock = threading.RLock()


_STACK_CAPTURE_DEPTH = 3  # top N non-smeltr frames

# Directory prefix of the smeltr sidecar package; frames inside this prefix
# are skipped during stack capture so callers see their own code, not the
# sidecar's wrappers.
_SMELTR_PKG_DIR = os.path.realpath(os.path.dirname(os.path.abspath(__file__))) + os.sep


# filename -> "is inside the smeltr package". A code object's file does not
# move while the process runs, and realpath on every frame of every eval
# cost ~50 Âµs per mx.eval (#266). Bounded by the number of source files.
_smeltr_file_cache: dict[str, bool] = {}


def _is_smeltr_file(filename: str) -> bool:
    hit = _smeltr_file_cache.get(filename)
    if hit is None:
        hit = os.path.realpath(filename).startswith(_SMELTR_PKG_DIR)
        _smeltr_file_cache[filename] = hit
    return hit


def _stack_capture_enabled() -> bool:
    return os.environ.get("SMELTR_STACK_CAPTURE") == "1"


def _capture_stack(depth: int = _STACK_CAPTURE_DEPTH) -> list[dict]:
    """Walk sys._getframe up `depth` non-smeltr frames.

    Returns a list of {filename, lineno, funcname} dicts, top-most first.
    Returns [] if SMELTR_STACK_CAPTURE != "1" or the stack walk fails.

    Skips frames whose filename is inside the smeltr sidecar package dir.
    """
    if not _stack_capture_enabled():
        return []
    out: list[dict] = []
    try:
        # Start at caller's frame; skip _capture_stack itself.
        frame = sys._getframe(1)
    except ValueError:
        return out
    while frame is not None and len(out) < depth:
        filename = frame.f_code.co_filename
        if not _is_smeltr_file(filename):
            out.append(
                {
                    "filename": filename,
                    "lineno": frame.f_lineno,
                    "funcname": frame.f_code.co_name,
                }
            )
        frame = frame.f_back
    return out


def _array_id(obj: Any) -> int:
    return id(obj) & 0xFFFF_FFFF_FFFF_FFFF


def _shape_list(obj: Any) -> list[int]:
    shape = getattr(obj, "shape", ())
    return [int(x) for x in shape]


def _dtype_str(obj: Any) -> str:
    d = getattr(obj, "dtype", "unknown")
    return getattr(d, "name", str(d))


def _size_bytes(obj: Any) -> int:
    size = getattr(obj, "size", 0)
    itemsize = getattr(getattr(obj, "dtype", None), "itemsize", 1)
    try:
        return int(size) * int(itemsize)
    except (TypeError, ValueError):
        return int(size)


def track(array: Any, *, stream: str = "gpu") -> None:
    aid = _array_id(array)
    record = (_size_bytes(array), _dtype_str(array), _shape_list(array), stream)
    with _tracked_lock:
        _tracked[aid] = record
    try:
        weakref.finalize(array, _on_free, aid)
    except TypeError:
        pass
    try:
        _emit(
            {
                "kind": "MlxArrayAlive",
                "array_id": aid,
                "size_bytes": record[0],
                "dtype": record[1],
                "shape": record[2],
                "stream": record[3],
            }
        )
    except Exception:
        pass


def _on_free(aid: int) -> None:
    with _tracked_lock:
        _tracked.pop(aid, None)
    try:
        _emit({"kind": "MlxArrayFreed", "array_id": aid})
    except Exception:
        pass


def snapshot() -> None:
    try:
        _require_attached()
    except RuntimeError:
        return
    with _tracked_lock:
        records = list(_tracked.values())
    total = sum(r[0] for r in records)
    observed_streams = {r[3] for r in records}
    introspected = _introspect_mlx_streams()
    streams = sorted(observed_streams | introspected)
    try:
        _emit(
            {
                "kind": "MlxSnapshot",
                "live_arrays": len(records),
                "total_array_bytes": total,
                "streams": streams,
                "mlx_version": _detect_mlx_version(),
            }
        )
    except Exception:
        pass


def _loaded_mlx_core() -> Any | None:
    """mlx.core if the program imported it, else None.

    Reads never import it: `import mlx.core` loads the Metal backend, and a
    process that does not use MLX (a launcher under `smeltr record`) must
    not become a Metal process because of the sidecar (#266).
    """
    return sys.modules.get("mlx.core")


def _introspect_mlx_streams() -> set[str]:
    """Returns the names of MLX streams discoverable via mlx.core factories.

    MLX exposes `default_stream()`, and optionally `cpu_stream()` /
    `gpu_stream()` factories on the `mlx.core` module. Each is called and
    the result converted to a label via `repr()`. MLX does not expose
    per-stream queue depth, so this is purely an enumeration of which
    streams exist.

    Returns an empty set if the program has not imported mlx.core or none
    of the factories exist.
    """
    mx_core = _loaded_mlx_core()
    if mx_core is None:
        return set()
    out: set[str] = set()
    for factory_name in ("default_stream", "cpu_stream", "gpu_stream"):
        factory = getattr(mx_core, factory_name, None)
        if factory is None:
            continue
        try:
            stream = factory()
        except Exception:
            continue
        out.add(repr(stream))
    return out


def _reset_for_tests() -> None:
    _undecorate_eval_for_tests()
    stop_polling()
    with _tracked_lock:
        _tracked.clear()


# ---- mx.metal polling ----

_poll_thread: threading.Thread | None = None
_poll_stop = threading.Event()


def _get_mlx_memory_api() -> Any | None:
    """Returns an object exposing get_active_memory/peak/cache_memory.

    Picks the modern API (`mlx.core.get_*_memory`, MLX 0.30+) when
    available; falls back to the legacy `mlx.core.metal.get_*_memory`
    accessors (kept reachable via `_get_mx_metal` for back-compat with
    existing tests).

    Returns None if the program has not imported mlx.core or it has no
    memory accessors.
    """
    mx_core = _loaded_mlx_core()
    if mx_core is None:
        return None
    if hasattr(mx_core, "get_active_memory"):
        return mx_core
    return _get_mx_metal()


def _get_mx_metal() -> Any | None:
    """Legacy accessor — returns mlx.core.metal if present, else None.

    Kept for backward compatibility with existing tests that monkeypatch
    this function. New code should prefer `_get_mlx_memory_api`.
    """
    mx_core = _loaded_mlx_core()
    if mx_core is None:
        return None
    legacy = getattr(mx_core, "metal", None)
    if legacy is not None and hasattr(legacy, "get_active_memory"):
        return legacy
    return None


# recommendedMaxWorkingSetSize, read once: a device constant.
_recommended_working_set: int | None = None


def _read_recommended_working_set(api: Any) -> int:
    """MTLDevice.recommendedMaxWorkingSetSize, via MLX's device_info()
    (`mx.device_info` since 0.30, `mx.metal.device_info` before). 0 when
    unavailable."""
    global _recommended_working_set
    if _recommended_working_set is not None:
        return _recommended_working_set
    info_fn = getattr(api, "device_info", None) or getattr(
        getattr(api, "metal", None), "device_info", None
    )
    try:
        value = int(info_fn()["max_recommended_working_set_size"]) if info_fn else 0
    except Exception:
        value = 0
    _recommended_working_set = value
    return value


def read_device_memory_bytes() -> tuple[int, int] | None:
    """Synchronously read (allocated, recommended_max) in the units the
    Metal hook reports for the same `MetalDeviceMemSample` event:
    MTLDevice.currentAllocatedSize and recommendedMaxWorkingSetSize.

    MLX's share of the former is active + cache: cached buffers were freed
    by the program but are still allocated from Metal. Active memory alone
    understated every scope peak, and `get_memory_limit()` (absent from MLX
    0.31 anyway) is MLX's own limit, not the device budget (#243).

    Returns None if the MLX memory API is unavailable. Never raises —
    observability must not break user code.
    """
    metal = _get_mlx_memory_api()
    if metal is None:
        return None
    try:
        allocated = int(metal.get_active_memory())
    except Exception:
        return None
    try:
        if hasattr(metal, "get_cache_memory"):
            allocated += int(metal.get_cache_memory())
    except Exception:
        pass
    return allocated, _read_recommended_working_set(metal)


def start_polling(poll_hz: float) -> None:
    """Start the background memory poller. Safe to call multiple times."""
    global _poll_thread
    stop_polling()
    if poll_hz <= 0:
        return
    if _get_mlx_memory_api() is None:
        return
    _poll_stop.clear()

    def _loop():
        period = 1.0 / poll_hz
        while not _poll_stop.is_set():
            api = _get_mlx_memory_api()
            if api is None:
                return
            try:
                active = int(api.get_active_memory())
                peak = int(api.get_peak_memory())
                cache = int(api.get_cache_memory())
            except Exception:
                _poll_stop.wait(period)
                continue
            try:
                _emit(
                    {
                        "kind": "MlxMemoryPoll",
                        "active_bytes": active,
                        "peak_bytes": peak,
                        "cache_bytes": cache,
                    }
                )
            except Exception:
                pass
            _poll_stop.wait(period)

    _poll_thread = threading.Thread(target=_loop, daemon=True, name="smeltr-mx-poll")
    _poll_thread.start()


def stop_polling() -> None:
    global _poll_thread
    _poll_stop.set()
    t = _poll_thread
    if t is not None:
        t.join(timeout=2.0)
    _poll_thread = None


# ---- mx.core.eval decoration ----

_eval_decorated = False
# Lock-free ids: see smeltr._modules._call_counter.
_eval_call_counter = itertools.count(1)


def _next_call_id() -> int:
    return next(_eval_call_counter)


def decorate_eval() -> None:
    """Monkey-patch mx.core.eval to emit MlxEvalEntered/Returned events.

    No-op if MLX is not importable or if already decorated.

    The `was_async` field on MlxEvalReturned is a heuristic: calls returning
    in less than 10 ms are flagged async (work queued but not awaited),
    longer calls are flagged sync (presumably blocked on a backend sync).
    MLX does not expose a public API to know whether a sync actually
    happened, so this is the best available signal.
    """
    global _eval_decorated
    if _eval_decorated:
        return
    try:
        import mlx.core as mx_core
    except ImportError:
        return
    original = getattr(mx_core, "eval", None)
    if original is None or getattr(original, "_smeltr_wrapped", False):
        return

    import time as _time

    def wrapped(*args, **kwargs):
        call_id = _next_call_id()
        try:
            from smeltr._modules import _current_stack as _smeltr_current_stack

            _emit(
                {
                    "kind": "MlxEvalEntered",
                    "call_id": call_id,
                    "array_count": len(args),
                    "stream": "gpu",
                    "module_stack": list(_smeltr_current_stack()),
                    "stack_frames": _capture_stack(),
                }
            )
        except Exception:
            pass
        try:
            from smeltr._modelload import mark_read_in_place

            mark_read_in_place(args)
        except Exception:
            pass
        _weights.on_eval_start()
        start = _time.monotonic_ns()
        try:
            return original(*args, **kwargs)
        finally:
            end = _time.monotonic_ns()
            ASYNC_THRESHOLD_NS = (
                10_000_000  # 10 ms — empirical: faster returns are almost certainly async
            )
            duration = end - start
            try:
                _emit(
                    {
                        "kind": "MlxEvalReturned",
                        "call_id": call_id,
                        "duration_ns": duration,
                        "was_async": duration < ASYNC_THRESHOLD_NS,
                    }
                )
            except Exception:
                pass
            _weights.on_eval_end()

    wrapped._smeltr_wrapped = True  # type: ignore[attr-defined]
    wrapped._smeltr_original = original  # type: ignore[attr-defined]
    mx_core.eval = wrapped
    _eval_decorated = True


def _undecorate_eval_for_tests() -> None:
    global _eval_decorated
    _eval_decorated = False
    try:
        import mlx.core as mx_core
    except ImportError:
        return
    current = getattr(mx_core, "eval", None)
    if current is not None and getattr(current, "_smeltr_wrapped", False):
        mx_core.eval = current._smeltr_original


def _after_fork_in_child() -> None:
    # A lock held by another thread at fork() would stay held in the child
    # (#266). The poller thread does not survive fork() either.
    global _tracked_lock, _poll_thread
    _tracked_lock = threading.RLock()
    _poll_thread = None


if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=_after_fork_in_child)
