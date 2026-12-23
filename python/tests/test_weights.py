"""Tests for smeltr._weights: do the weights a program loads reach the layers it runs?"""

from __future__ import annotations

import copy
import gc
from typing import Any

import pytest

from smeltr import _mlx, _modelload, _modules, _weights

mx = pytest.importorskip("mlx.core")
nn = pytest.importorskip("mlx.nn")
tree_flatten = pytest.importorskip("mlx.utils").tree_flatten
tree_map = pytest.importorskip("mlx.utils").tree_map


@pytest.fixture
def events(monkeypatch):
    """Events emitted by _weights, with every MLX hook it relies on installed."""
    out: list[dict[str, Any]] = []
    monkeypatch.setattr(_weights, "_emit", out.append)
    monkeypatch.setattr(_modules, "_emit", lambda _p: None)
    monkeypatch.setattr(_modelload, "_emit", lambda _p: None)
    _modules._reset_for_tests()
    _weights._reset_for_tests()
    _modules.install()
    _modelload.decorate_model_loads()
    _mlx.decorate_eval()
    yield out
    _mlx._undecorate_eval_for_tests()
    _modelload._undecorate_for_tests()
    _modules._reset_for_tests()
    _weights._reset_for_tests()


def of(events: list[dict[str, Any]], kind: str) -> list[dict[str, Any]]:
    return [e for e in events if e["kind"] == kind]


class Block(nn.Module):
    def __init__(self) -> None:
        super().__init__()
        self.conv = nn.Conv1d(4, 4, 1)
        self.norm = nn.GroupNorm(2, 4)

    def __call__(self, x: mx.array) -> mx.array:
        return self.norm(self.conv(x))


class Net(nn.Module):
    def __init__(self) -> None:
        super().__init__()
        self.blocks = [Block(), Block()]
        self.out = nn.Linear(4, 4)

    def __call__(self, x: mx.array) -> mx.array:
        for block in self.blocks:
            x = block(x)
        return self.out(x)


X = mx.ones((1, 3, 4))


def save(path, model: nn.Module, prefix: str = "", **extra: mx.array) -> str:
    weights = {prefix + k: v for k, v in tree_flatten(model.parameters())}
    mx.save_safetensors(str(path), {**weights, **extra})
    return str(path)


@pytest.fixture
def weights(tmp_path):
    return save(tmp_path / "net.safetensors", Net())


# --- layers that run with the weights their constructor created ------------


def test_layers_never_given_weights_are_reported_once_with_their_model(events, weights):
    """ltx-2-mlx #244: the upsampler's file was not found, it ran on random weights."""
    loaded = Net()
    loaded.load_weights(weights)
    mx.eval(loaded(X))
    assert of(events, "InitialWeightsExecuted") == []

    forgotten = Net()
    mx.eval(forgotten(X))
    mx.eval(forgotten(X))
    (e,) = of(events, "InitialWeightsExecuted")
    assert e["root_class"] == "Net"
    assert {(x["class_name"], x["instances"], x["params"]) for x in e["layers"]} == {
        ("Conv1d", 2, 2 * (16 + 4)),
        ("GroupNorm", 2, 2 * (4 + 4)),
        ("Linear", 1, 16 + 4),
    }


def test_a_layer_the_file_does_not_cover_is_reported(events, tmp_path):
    donor = Net()
    partial = {k: v for k, v in tree_flatten(donor.parameters()) if not k.startswith("out.")}
    path = str(tmp_path / "partial.safetensors")
    mx.save_safetensors(path, partial)
    net = Net()
    net.load_weights(path, strict=False)
    mx.eval(net(X))
    (e,) = of(events, "InitialWeightsExecuted")
    assert [(x["class_name"], x["instances"]) for x in e["layers"]] == [("Linear", 1)]


def test_a_program_that_loads_no_file_is_silent(events):
    """Random weights on purpose: benchmarks, unit tests, training from scratch."""
    mx.eval(Net()(X))
    assert events == []


def test_training_is_silent(events, weights):
    mx.load(weights)
    net = Net()
    step = nn.value_and_grad(net, lambda x: net(x).sum())
    mx.eval(net(X))  # validation before the first step
    mx.eval(step(X))
    assert of(events, "InitialWeightsExecuted") == []


@pytest.mark.parametrize("how", ["assign", "update", "quantize", "cast"])
def test_every_way_of_replacing_weights_counts(events, weights, how):
    raw = mx.load(weights)
    net = nn.Linear(64, 64)
    initial = net.weight, net.bias  # still alive somewhere
    new = mx.random.normal((64, 64))
    if how == "assign":
        net.weight, net.bias = new, mx.zeros((64,))
    elif how == "update":
        net.update({"weight": new, "bias": mx.zeros((64,))})
    elif how == "cast":
        net.load_weights([("weight", new), ("bias", mx.zeros((64,)))])
        net.set_dtype(mx.float16)
    else:
        net.load_weights([("weight", new), ("bias", mx.zeros((64,)))])
        net = nn.Sequential(net)
        nn.quantize(net, group_size=64, bits=4)
    mx.eval(net(mx.ones((1, 64))))
    assert of(events, "InitialWeightsExecuted") == []
    del raw, initial


def test_constants_a_custom_module_builds_are_not_weights(events, weights):
    class Rope(nn.Module):
        def __init__(self) -> None:
            super().__init__()
            self.weight = mx.arange(4)

        def __call__(self, x: mx.array) -> mx.array:
            return x * self.weight

    mx.load(weights)
    mx.eval(Rope()(X))
    assert events == []


def test_wrapped_init_keeps_its_signature_and_models_stay_copyable(events, weights):
    import inspect

    assert list(inspect.signature(nn.Linear.__init__).parameters)[1:3] == [
        "input_dims",
        "output_dims",
    ]
    net = Net()
    net.load_weights(weights)
    mx.eval(copy.deepcopy(net)(X))
    assert of(events, "InitialWeightsExecuted") == []


def test_uninstall_restores_module_methods(events):
    _modules.uninstall()
    assert not hasattr(nn.Linear.__init__, "_smeltr_wrapped")
    assert not hasattr(nn.Module.update, "_smeltr_wrapped")
    assert not hasattr(mx.value_and_grad, "_smeltr_wrapped")


# --- models that receive weights and never run -----------------------------


def test_a_model_loaded_then_dropped_without_running_is_reported(events, weights):
    """ltx-2-mlx #220: 11 GB reloaded, the old transformer kept being used."""
    used = Net()
    used.load_weights(weights)
    mx.eval(used(X))
    reloaded = Net()
    reloaded.load_weights(weights)
    del reloaded
    gc.collect()
    (e,) = of(events, "ModuleWeightsUnused")
    assert e["class_name"] == "Net"
    assert e["bytes"] == sum(v.nbytes for _, v in tree_flatten(used.parameters()))
    assert e["t_loaded_ns"] > 0


def test_a_model_still_alive_at_exit_is_reported_by_flush_once(events, weights):
    used, idle = Net(), Net()
    used.load_weights(weights)
    idle.load_weights(weights)
    mx.eval(used(X))
    assert of(events, "ModuleWeightsUnused") == []
    _weights.flush()
    _weights.flush()
    assert len(of(events, "ModuleWeightsUnused")) == 1
    del idle
    gc.collect()
    assert len(of(events, "ModuleWeightsUnused")) == 1


def test_running_only_a_part_of_the_model_counts(events, weights):
    """`vae.decode(x)` never calls the VAE itself."""
    net = Net()
    net.load_weights(weights)
    mx.eval(net.blocks[0](X))
    del net
    gc.collect()
    assert of(events, "ModuleWeightsUnused") == []


@pytest.mark.parametrize("ran", ["model", "one block"])
def test_weights_given_after_the_run_are_not_reported(events, weights, ran):
    """The last optimizer step, or clean weights put back for the next request."""
    net = Net()
    net.load_weights(weights)
    mx.eval(net(X) if ran == "model" else net.blocks[0](X))
    net.update(tree_map(lambda p: p * 2, net.parameters()))
    del net
    gc.collect()
    assert of(events, "ModuleWeightsUnused") == []


def test_a_program_that_runs_no_model_is_silent(events, weights):
    """Converters load a model, transform it and save it."""
    net = Net()
    net.load_weights(weights)
    del net
    gc.collect()
    _weights.flush()
    assert events == []


def test_an_interrupted_program_does_not_report_what_it_had_no_time_to_run(events, weights):
    used, idle = Net(), Net()
    used.load_weights(weights)
    mx.eval(used(X))
    idle.load_weights(weights)
    _weights.program_interrupted()
    _weights.flush()
    del idle
    gc.collect()
    assert events == []


# --- tensors of a file the model runs with, never used ---------------------


class Streamer:
    """The shape of ltx-2-mlx's BlockStreamer: files merged in a plain dict."""

    def __init__(self, path: str) -> None:
        self.path = path
        self.weights: dict[str, mx.array] = {}
        self.reload()

    def reload(self) -> None:
        self.weights = {}
        self.weights.update(mx.load(self.path))

    def bind(self, block: nn.Module, idx: int) -> None:
        prefix = f"blocks.{idx}."
        if prefix + "conv.weight" not in self.weights:
            self.reload()
        block.load_weights(
            [(k[len(prefix) :], v) for k, v in self.weights.items() if k.startswith(prefix)]
        )
        for k in [k for k in self.weights if k.startswith(f"blocks.{idx - 1}.")]:
            del self.weights[k]


class Streamed(nn.Module):
    def __init__(self, streamer: Streamer) -> None:
        super().__init__()
        self.block = Block()
        self.out = nn.Linear(4, 4)
        self._streamer = streamer

    def __call__(self, x: mx.array) -> mx.array:
        for i in range(2):
            self._streamer.bind(self.block, i)
            x = self.block(x)
            mx.eval(x)
        return self.out(x)


def run_streamed(path: str, resident: dict[str, mx.array]) -> None:
    streamer = Streamer(path)
    model = Streamed(streamer)
    model.load_weights([(k, v) for k, v in resident.items()], strict=False)
    for _ in range(3):
        mx.eval(model(X))
        streamer.bind(model.block, 1)
    streamer.weights = {}


def test_tensors_left_in_a_merged_dict_are_reported(events, tmp_path):
    """ltx-2-mlx #238: the streamer never applied the file's non-block weights."""
    dev = save(tmp_path / "dev.safetensors", Net())
    distilled = save(tmp_path / "distilled.safetensors", Net())
    raw = mx.load(dev)
    run_streamed(distilled, {k: raw[k] for k in raw if k.startswith("out.")})
    del raw
    _weights.flush()
    _weights.flush()
    (e,) = of(events, "LoadedTensorsUnused")
    assert e["path"].endswith("distilled.safetensors")
    assert e["unused_keys"] == ["out.bias", "out.weight"]
    assert (e["unused_count"], e["tensor_count"]) == (2, 10)


def test_the_same_file_loaded_twice_for_two_purposes_is_silent(events, weights):
    """The fixed pipeline: residents come from their own load of the same file."""
    raw = mx.load(weights)
    run_streamed(weights, {k: raw[k] for k in raw if k.startswith("out.")})
    del raw
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_a_fully_used_file_is_silent_even_when_weights_are_converted(events, weights):
    raw = dict(mx.load(weights).items())
    net = Net()
    net.load_weights([(k, v.astype(mx.float16) if v.ndim > 1 else v) for k, v in raw.items()])
    mx.eval(net(X))
    mx.eval(net(X))
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_converted_weights_waiting_for_their_model_hold_the_verdict(events, tmp_path):
    """One file for two models, converted lazily, the second one not run yet."""
    path = save(tmp_path / "all.safetensors", Net(), "dit.", **{"vae.weight": mx.ones((4, 4))})
    raw = dict(mx.load(path).items())
    dit, vae = Net(), nn.Linear(4, 4, bias=False)
    dit.load_weights([(k[4:], v) for k, v in raw.items() if k.startswith("dit.")])
    vae.load_weights([("weight", raw["vae.weight"].T)])
    mx.eval(dit(X))
    del raw
    gc.collect()
    mx.eval(vae(X))
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_keys_the_unload_event_already_reports_are_not_repeated(events, tmp_path):
    path = save(tmp_path / "f.safetensors", Net(), extra=mx.ones((2,)))
    raw = mx.load(path)
    net = Net()
    net.load_weights([(k, raw[k]) for k in raw if k != "extra"])
    mx.eval(net(X))
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_tracking_does_not_keep_weights_alive(events, weights):
    import weakref

    raw = dict(mx.load(weights).items())
    refs = [weakref.ref(v) for v in raw.values()]
    del raw
    gc.collect()
    assert [r for r in refs if r() is not None] == []


def merged(path: str) -> dict[str, mx.array]:
    out: dict[str, mx.array] = {}
    out.update(mx.load(path))
    return out


def run_with(raw: dict[str, mx.array], net: Net | None = None) -> None:
    net = net or Net()
    net.load_weights([(k, v) for k, v in raw.items() if k != "extra"])
    mx.eval(net(X))


@pytest.fixture
def with_extra(tmp_path):
    return save(tmp_path / "extra.safetensors", Net(), extra=mx.ones((2,)))


def test_one_unused_tensor_in_a_merged_dict_is_reported(events, with_extra):
    raw = merged(with_extra)
    run_with(raw)
    _weights.flush()
    (e,) = of(events, "LoadedTensorsUnused")
    assert e["unused_keys"] == ["extra"]


def test_a_layer_that_holds_a_tensor_but_does_not_run_is_silent(events, with_extra):
    """An audio branch in a video-only render: the loader did its job."""

    class WithBranch(Net):
        def __init__(self) -> None:
            super().__init__()
            self.extra = mx.zeros((2,))

    raw = merged(with_extra)
    net = WithBranch()
    net.load_weights(list(raw.items()))
    mx.eval(net(X))
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_a_tensor_taken_by_an_earlier_load_of_the_file_is_silent(events, with_extra):
    first = merged(with_extra)
    first.pop("extra")
    run_with(first)
    del first
    for _ in range(2):
        raw = merged(with_extra)
        run_with(raw)
        del raw
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_a_load_released_before_any_run_leaves_the_file_undecided(events, with_extra):
    first = merged(with_extra)
    doubled = first["extra"] * 2
    del first
    raw = merged(with_extra)
    run_with(raw)
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []
    del doubled


def test_a_file_whose_model_has_not_run_is_silent(events, weights, with_extra):
    raw = merged(with_extra)
    other = Net()
    other.load_weights(weights)
    mx.eval(other(X))
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []
    del raw


def test_nothing_is_inspected_while_another_eval_runs(events, with_extra):
    raw = merged(with_extra)
    _weights.on_eval_start()
    run_with(raw)
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_a_tensor_used_after_the_model_ran_is_silent(events, with_extra):
    """Per-channel statistics applied to the output, read from the same file."""
    raw = merged(with_extra)
    run_with(raw)
    out = mx.ones((2,)) * raw["extra"]
    mx.eval(out)
    _weights.flush()
    assert of(events, "LoadedTensorsUnused") == []


def test_a_compiled_block_still_counts_as_the_model_running(events, with_extra):
    """mx.compile stops calling the block in Python after the first trace."""

    class Compiled(nn.Module):
        def __init__(self) -> None:
            super().__init__()
            self.net = Net()
            self._fn = mx.compile(lambda p, x: x @ p)

        def __call__(self, x: mx.array) -> mx.array:
            return self._fn(self.net.out.weight, x)

    raw = merged(with_extra)
    model = Compiled()
    model.net.load_weights([(k, v) for k, v in raw.items() if k != "extra"])
    mx.eval(model(X))
    _weights.flush()
    (e,) = of(events, "LoadedTensorsUnused")
    assert e["unused_keys"] == ["extra"]


def test_a_method_other_than_call_counts_as_the_model_running(events, with_extra):
    """`vae.decode(x)`: only the layers are called."""
    raw = merged(with_extra)
    net = Net()
    net.load_weights([(k, v) for k, v in raw.items() if k != "extra"])
    mx.eval(net.out(X))
    _weights.flush()
    (e,) = of(events, "LoadedTensorsUnused")
    assert e["unused_keys"] == ["extra"]


def test_converted_weights_of_another_file_do_not_hold_the_verdict(events, tmp_path, with_extra):
    """ltx-2-mlx keeps a duration head it never runs, some weights split lazily."""
    head = save(tmp_path / "head.safetensors", Net())
    raw = merged(with_extra)
    waiting = Net()
    waiting.load_weights([(k, v if v.ndim == 1 else v * 1) for k, v in mx.load(head).items()])
    run_with(raw)
    _weights.flush()
    (e,) = of(events, "LoadedTensorsUnused")
    assert e["path"].endswith("extra.safetensors")
    del waiting


def test_a_component_no_instance_of_which_runs_is_silent(events, weights, tmp_path):
    """A video encoder loaded for its statistics only: lazy weights cost nothing."""

    class Encoder(Net):
        pass

    run_with(dict(mx.load(weights).items()))
    encoder = Encoder()
    encoder.load_weights(weights)
    del encoder
    gc.collect()
    _weights.flush()
    assert of(events, "ModuleWeightsUnused") == []


def test_a_last_load_released_before_its_result_is_evaluated_is_ignored(events, with_extra):
    """The streamer closes after the last step, then the latents are evaluated."""
    raw = merged(with_extra)
    run_with(raw)
    raw = merged(with_extra)
    net = Net()
    net.load_weights([(k, v) for k, v in raw.items() if k != "extra"])
    out = net(X)
    del raw, net
    mx.eval(out)
    _weights.flush()
    (e,) = of(events, "LoadedTensorsUnused")
    assert e["unused_keys"] == ["extra"]
