"""Do the weights a program loads reach the layers it runs?

Three silent failures, each a rendering bug or wasted gigabytes in
ltx-2-mlx, none visible in timings or memory:

- layers that run with the weights their constructor created, because the
  file was not found or did not cover them (#244) -> InitialWeightsExecuted;
- a model that receives weights and never runs (#220) -> ModuleWeightsUnused;
- tensors of a file that no forward pass used, left in a dict the loader
  copied them to (#238) -> LoadedTensorsUnused. `_modelload` covers the dict
  `mx.load` returns, not its copies.

Everything here is weak: no array or module is kept alive, and a doubt is
resolved as "used". A missed bug is better than a false alarm.
"""

from __future__ import annotations

import functools
import io
import os
import sys
import threading
import time
import weakref
from typing import Any

from smeltr._api import _emit as _api_emit

UNUSED_KEYS_CAP = 256
_WEIGHT_NAMES = ("weight", "bias")


def _emit(payload: dict[str, Any]) -> None:
    """Thin indirection so tests can patch it cleanly."""
    _api_emit(payload)


def _never_raise(fn: Any) -> Any:
    """Observability must never break user code."""

    @functools.wraps(fn)
    def safe(*args: Any, **kwargs: Any) -> Any:
        try:
            return fn(*args, **kwargs)
        except Exception:
            return None

    return safe


class _Load:
    """Weights given to a model that has not run yet."""

    __slots__ = ("class_name", "done", "floor", "sizes", "t_ns")

    def __init__(self, class_name: str) -> None:
        self.class_name = class_name
        self.t_ns = time.monotonic_ns()
        self.sizes: dict[str, int] = {}
        self.floor = 0  # bytes of the loads this one absorbed
        self.done = False  # executed, absorbed or reported

    def bytes(self) -> int:
        return max(self.floor, sum(self.sizes.values()))


class _ModuleState:
    __slots__ = ("executed", "initial", "load", "ref", "tree")

    def __init__(self, ref: Any) -> None:
        self.ref = ref
        self.executed = False
        # The arrays the constructor created, by parameter name.
        self.initial: dict[str, Any] | None = None
        self.load: _Load | None = None
        # ids of the module and its descendants, computed once when needed.
        self.tree: frozenset[int] | None = None


class _File:
    """One `mx.load` of one file."""

    __slots__ = ("derived", "holders", "path", "reads", "ready", "refs", "unused")

    def __init__(self, path: _Path, reads: Any) -> None:
        self.path = path
        self.reads = reads
        self.refs: dict[str, Any] = {}
        # Modules `update()` put some of these tensors in.
        self.holders: list[_ModuleState] = []
        # Refs to lazy arrays computed from them that went to a module.
        self.derived: list[Any] = []
        self.ready = False  # a model holding some of these tensors has run
        self.unused: set[str] | None = None  # as of the last sweep


class _Path:
    """What is known of a file across all its loads."""

    __slots__ = ("closed", "files", "keys", "path", "reported", "requested", "unknown", "used")

    def __init__(self, path: str, requested: str) -> None:
        self.path = path
        self.requested = requested
        self.keys: set[str] = set()
        self.used: set[str] = set()
        self.files: list[_File] = []
        # Verdict of the loads whose tensors are all released: a streaming
        # loader opens the file again at every step.
        self.closed: set[str] | None = None
        # A load was released before any model ran: it may have used anything.
        self.unknown = False
        self.reported = False

    def close_released(self) -> None:
        for file in [f for f in self.files if all(ref() is None for ref in f.refs.values())]:
            self.files.remove(file)
            if file in _waiting:
                _waiting.remove(file)
            if file.unused is None:
                # A model ran with it, but it was released before the result
                # was evaluated (the last step of a streaming loader): the
                # other loads decide.
                self.unknown = self.unknown or not file.ready
            else:
                verdict = file.unused - _reported_on_unload(file)
                self.closed = verdict if self.closed is None else self.closed & verdict


_states: dict[int, _ModuleState] = {}
_loads: dict[int, _Load] = {}  # id(load) -> load, until it is settled
_paths: dict[str, _Path] = {}
_origin: dict[int, tuple[Any, _File, str]] = {}  # id(array) -> (ref, file, key)
_waiting: list[_File] = []  # files no model has run with yet
_tls = threading.local()
_file_loaded = False
_training = False
_executed_classes: set[str] = set()
_interrupted = False
_evals_in_flight = 0
_evals_lock = threading.Lock()


# ---- modules ---------------------------------------------------------------


@functools.cache
def _is_mlx_layer(cls: type) -> bool:
    """Is it, or does it derive from, a layer MLX provides? Their `weight` and
    `bias` are weights for sure; a custom module's arrays may be constants."""
    return any(c.__module__.startswith("mlx.nn.") and c.__name__ != "Module" for c in cls.__mro__)


def _state(module: Any) -> _ModuleState:
    key = id(module)
    state = _states.get(key)
    if state is None or state.ref() is not module:
        state = _ModuleState(weakref.ref(module, functools.partial(_forget_module, key)))
        _states[key] = state
    return state


def _tree(state: _ModuleState) -> frozenset[int]:
    if state.tree is None:
        module = state.ref()
        state.tree = frozenset(id(m) for m in module.modules()) if module is not None else None
    return state.tree or frozenset()


def _forget_module(key: int, ref: Any) -> None:
    state = _states.get(key)
    if state is not None and state.ref is ref:
        del _states[key]


@_never_raise
def on_module_init(module: Any) -> None:
    """After a constructor returned (each class of the hierarchy, last wins)."""
    if not _is_mlx_layer(type(module)):
        return
    arrays = {k: weakref.ref(module[k]) for k in _WEIGHT_NAMES if _is_array(module.get(k))}
    if arrays:
        _state(module).initial = arrays


def on_module_enter(module: Any) -> None:
    # Runs on every module call: `try` rather than the decorator, and nothing
    # more than two lookups once the module has run.
    try:
        depth = getattr(_tls, "depth", 0)
        _tls.depth = depth + 1
        if depth == 0:
            _tls.root = _state(module)
            _sweep()
        state = _states.get(id(module))
        if state is None or state.ref() is not module:
            state = _state(module)
        if not state.executed:
            _first_run(module, state)
    except Exception:
        pass


def _first_run(module: Any, state: _ModuleState) -> None:
    state.executed = True
    _executed_classes.add(type(module).__name__)
    if state.load is not None:
        _executed_classes.add(state.load.class_name)
        _settle(state.load)
        state.load = None
    initial, state.initial = state.initial, None
    if initial and _file_loaded and not _training:
        kept = [k for k, ref in initial.items() if (a := ref()) is not None and module.get(k) is a]
        if kept:
            entry = _initial_layers().setdefault(type(module).__name__, [0, 0])
            entry[0] += 1
            entry[1] += sum(int(module[k].size) for k in kept)


def on_module_exit() -> None:
    try:
        _tls.depth = depth = max(getattr(_tls, "depth", 1) - 1, 0)
        if depth == 0:
            _outermost_returned()
    except Exception:
        pass


def _outermost_returned() -> None:
    if _waiting:
        _mark_ready(_tls.root)
    layers = _initial_layers()
    if layers:
        payload = {
            "kind": "InitialWeightsExecuted",
            "root_class": type(_tls.root.ref()).__name__,
            "layers": [
                {"class_name": name, "instances": n, "params": params}
                for name, (n, params) in layers.items()
            ],
        }
        layers.clear()
        _emit(payload)


def _mark_ready(root: _ModuleState) -> None:
    """`root` just ran: so did the files whose tensors it holds, or whose
    tensors went to a model `root` is a part of (`vae.decode(x)` only calls
    layers). Not decided when a layer is called: compiled ones are not."""
    root_id = id(root.ref())
    for file in list(_waiting):
        if any(
            holder is root or root_id in _tree(holder) or id(holder.ref()) in _tree(root)
            for holder in file.holders
            if holder.ref() is not None
        ):
            file.ready = True
            _waiting.remove(file)


def _initial_layers() -> dict[str, list[int]]:
    d = getattr(_tls, "initial_layers", None)
    if d is None:
        d = _tls.initial_layers = {}
    return d


@_never_raise
def on_module_update(root: Any, parameters: Any) -> None:
    """After `root.update(parameters)`, which `load_weights` goes through."""
    leaves: list[tuple[str, Any]] = []
    _collect(parameters, "", leaves)
    if not leaves:
        return
    state = _state(root)
    if _origin:
        _note_tensors(state, [array for _, array in leaves])
    if state.executed:
        return
    states = [_state(m) for m in root.modules()]
    if any(s.executed for s in states):
        return
    load = state.load
    if load is None or load.done:
        load = _Load(type(root).__name__)
        _loads[id(load)] = load
        weakref.finalize(root, _on_root_freed, load).atexit = False
    for s in states:
        if s.load is not None and s.load is not load and not s.load.done:
            load.floor = max(load.floor, s.load.bytes())
            _settle(s.load)
        s.load = load
    for name, array in leaves:
        load.sizes[name] = int(array.nbytes)


def _note_tensors(state: _ModuleState, arrays: list[Any]) -> None:
    files: set[_File] = set()
    derived: list[Any] = []
    for array in arrays:
        hit = _origin.get(id(array))
        if hit is not None and hit[0]() is array:
            _, file, key = hit
            file.path.used.add(key)
            files.add(file)
        elif _is_lazy(array, "Load"):
            derived.append(weakref.ref(array))
    for file in files:
        if state not in file.holders:
            file.holders.append(state)
    if derived:
        # Converted tensors do not say where they come from. Those given
        # along with tensors of a file are taken to be from it too.
        for file in files or {file for _, file, _ in list(_origin.values())}:
            file.derived.extend(derived)


def _collect(tree: Any, prefix: str, out: list[tuple[str, Any]]) -> None:
    if isinstance(tree, dict):
        items: Any = tree.items()
    elif isinstance(tree, list | tuple):
        items = enumerate(tree)
    else:
        if _is_array(tree):
            out.append((prefix, tree))
        return
    for k, v in items:
        _collect(v, f"{prefix}.{k}", out)


def _settle(load: _Load) -> None:
    load.done = True
    _loads.pop(id(load), None)


@_never_raise
def _on_root_freed(load: _Load) -> None:
    if load.done:
        return
    _settle(load)
    # What gives the bug away is another instance that ran in its place. A
    # component of which none ran is optional or read directly (a video
    # encoder loaded for its statistics), and its lazy weights cost nothing.
    # After an interruption, the program just had no time.
    if load.class_name not in _executed_classes or _interrupted:
        return
    _emit(
        {
            "kind": "ModuleWeightsUnused",
            "class_name": load.class_name,
            "bytes": load.bytes(),
            "t_loaded_ns": load.t_ns,
        }
    )


# ---- files -----------------------------------------------------------------


def on_file_loaded() -> None:
    global _file_loaded
    _file_loaded = True


@_never_raise
def track_file(tensors: Any, path: str, requested: str, reads: Any) -> None:
    """Follow the arrays `mx.load` returned, whichever dict they end up in."""
    known = _paths.get(path)
    if known is None:
        known = _paths[path] = _Path(path, requested)
    known.close_released()
    file = _File(known, reads)
    for key, array in dict.items(tensors):
        if _is_array(array):
            i = id(array)
            ref = weakref.ref(array, functools.partial(_forget_array, i))
            file.refs[key] = ref
            _origin[i] = (ref, file, key)
            known.keys.add(key)
    known.files.append(file)
    _waiting.append(file)


def _forget_array(key: int, ref: Any) -> None:
    hit = _origin.get(key)
    if hit is not None and hit[0] is ref:
        del _origin[key]


def on_eval_start() -> None:
    global _evals_in_flight
    with _evals_lock:
        _evals_in_flight += 1


def on_eval_end() -> None:
    global _evals_in_flight
    with _evals_lock:
        _evals_in_flight -= 1
    _sweep()


@_never_raise
def _sweep() -> None:
    """See which tensors are still unevaluated now that a model has run.

    MLX loads lazily and drops the `Load` primitive of an array once anything
    computed from it is evaluated: a tensor that still has it was never used.
    """
    # Reading a graph another thread is evaluating is not safe.
    if _evals_in_flight or not any(f.ready for p in _paths.values() for f in p.files):
        return
    for path in _paths.values():
        for file in path.files:
            if file.ready:
                _sweep_file(file)


def _sweep_file(file: _File) -> None:
    used = file.path.used
    lazy: set[str] = set()
    alive = False
    for key, ref in list(file.refs.items()):
        array = ref()
        if array is None:
            del file.refs[key]
            continue
        alive = True
        if _is_lazy(array, "Load"):
            lazy.add(key)
        else:
            used.add(key)
            del file.refs[key]
    # Converted weights whose model has not run yet: too early to tell which
    # tensors they came from.
    file.derived = [r for r in file.derived if (a := r()) is not None and _is_lazy(a, "Load")]
    # Once the program has released everything, the last verdict taken while
    # tensors were there stands.
    if alive and not file.derived:
        file.unused = lazy


def _reported_on_unload(file: _File) -> set[str]:
    """Keys whose value was never read: `ModelUnload` carries them."""
    return set(file.reads.unread()) if file.reads is not None else set()


def _report_unused_tensors(path: _Path) -> None:
    path.close_released()
    if path.reported or path.unknown:
        return
    verdicts = [path.closed] if path.closed is not None else []
    for file in path.files:
        if file.unused is None:
            return
        verdicts.append(file.unused - _reported_on_unload(file))
    if not verdicts:
        return
    unused = set.intersection(*verdicts) - path.used
    if not unused:
        return
    path.reported = True
    payload: dict[str, Any] = {
        "kind": "LoadedTensorsUnused",
        "path": path.path,
        "tensor_count": len(path.keys),
        "unused_count": len(unused),
        "unused_keys": sorted(unused)[:UNUSED_KEYS_CAP],
    }
    if os.path.basename(path.requested) != os.path.basename(path.path):
        payload["requested_path"] = path.requested
    _emit(payload)


def _is_array(value: Any) -> bool:
    mx = sys.modules.get("mlx.core")
    return mx is not None and isinstance(value, mx.array)


def _is_lazy(array: Any, primitive: str) -> bool:
    """Does `array` still depend on an unevaluated `primitive`? Never evaluates
    it. ~1 us for a loaded tensor."""
    export = getattr(sys.modules["mlx.core"], "export_to_dot", None)
    if export is None:
        return False
    out = io.StringIO()
    export(out, array)
    return f'label ="{primitive}"' in out.getvalue()


# ---- program ---------------------------------------------------------------


def on_training() -> None:
    """Gradients are computed: initial weights are expected."""
    global _training
    _training = True


def program_interrupted() -> None:
    """Uncaught exception or SIGTERM: what did not run proves nothing."""
    global _interrupted
    _interrupted = True


@_never_raise
def flush() -> None:
    """Report what only the end of the program can tell."""
    for load in list(_loads.values()):
        _on_root_freed(load)
    if _interrupted:
        return
    _sweep()
    for path in _paths.values():
        _report_unused_tensors(path)


def _reset_for_tests() -> None:
    global _file_loaded, _training, _interrupted, _evals_in_flight
    _file_loaded = _training = _interrupted = False
    _evals_in_flight = 0
    for load in list(_loads.values()):
        _settle(load)
    for registry in (_states, _paths, _origin, _waiting, _executed_classes):
        registry.clear()
    _tls.__dict__.clear()


def _after_fork_in_child() -> None:
    global _evals_lock, _evals_in_flight
    _evals_lock = threading.Lock()
    _evals_in_flight = 0


if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=_after_fork_in_child)
