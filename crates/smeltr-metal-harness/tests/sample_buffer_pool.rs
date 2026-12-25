//! #315: the hook allocated one 2-sample `MTLCounterSampleBuffer` per compute
//! encoder and kept it alive as long as the encoder. Metal allows a process
//! only a few dozen live sample buffers (32 measured on an M2 Pro), and an
//! encoder outlives its command buffer's completion until its autorelease pool
//! drains. Sequential encoders therefore exhausted the quota after 32 of them
//! — on MLX runs, after ~20 s — and every op after that was apportioned.
//! Encoders now take a slot pair in a shared pool, released when their
//! command buffer completes.

#![cfg(target_os = "macos")]

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

use serial_test::serial;

use smeltr_metal_ring::{create_ring, open_for_read, DecodedFrame, DecodedOpSample};

fn dylib_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../metal-hook/build/libmetal_hook.dylib")
}

/// What one harness run recorded.
struct HarnessRun {
    /// Every op the hook wrote, with its command buffer's id.
    ops: Vec<(u64, DecodedOpSample)>,
    stdout: String,
    stderr: String,
    /// Whether stage sampling ran.
    stage: bool,
}

/// Runs `encoders` loop encoders under the hook. The tests are serial, so
/// that two harnesses never compete for the GPU, but other processes still
/// do: no test here may expect a kernel to be fast.
fn run_ops(encoders: &str, extra: &[(&str, &str)]) -> HarnessRun {
    assert!(dylib_path().exists(), "run `make -C metal-hook all` first");
    let dir = tempfile::tempdir().unwrap();
    let ring = dir.path().join("ring.bin");
    drop(create_ring(&ring, 1 << 24).unwrap());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_smeltr-metal-harness"));
    cmd.env("DYLD_INSERT_LIBRARIES", dylib_path())
        .env("SMELTR_RING_PATH", &ring)
        .env("SMELTR_HARNESS_ENCODERS", encoders);
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "harness failed: {stderr}");
    let stage = stderr.contains("stage_sampling enabled");
    let mut ops = Vec::new();
    let mut reader = open_for_read(&ring).unwrap();
    while let Ok(Some(ev)) = reader.next() {
        if let DecodedFrame::CbOps { cb_id, ops: o } = ev.frame {
            ops.extend(o.into_iter().map(|op| (cb_id, op)));
        }
    }
    HarnessRun {
        ops,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr,
        stage,
    }
}

/// Like `run_ops`, counting the light loop kernel's (measured, apportioned)
/// ops. The harness's first dispatch goes through plain
/// `computeCommandEncoder`, which the hook does not sample: it is the one
/// apportioned op of a healthy run.
fn run(encoders: &str, extra: &[(&str, &str)]) -> (usize, usize, String, bool) {
    let r = run_ops(encoders, extra);
    let light = r
        .ops
        .iter()
        .filter(|(_, o)| o.symbol.as_deref() == Some("gemm_test_kernel"));
    let apportioned = light.clone().filter(|(_, o)| o.apportioned_ns > 0).count();
    (light.count() - apportioned, apportioned, r.stderr, r.stage)
}

#[test]
#[serial]
fn sequential_encoders_stay_measured_past_the_sample_buffer_quota() {
    let (measured, apportioned, stderr, stage) = run("200", &[]);
    if !stage {
        eprintln!("skipping: stage sampling unsupported on this device");
        return;
    }
    assert!(
        !stderr.contains("sample buffer alloc failed"),
        "sample buffers ran out:\n{stderr}"
    );
    assert!(
        apportioned <= 1,
        "{measured} measured, {apportioned} apportioned"
    );
    assert!(measured >= 200, "{measured} measured");
}

#[test]
#[serial]
fn pipelined_encoders_stay_measured_past_the_sample_buffer_quota() {
    // All CBs committed back-to-back: hundreds of encoders in flight at once.
    let (measured, apportioned, stderr, stage) = run("500", &[("SMELTR_HARNESS_NO_WAIT", "1")]);
    if !stage {
        eprintln!("skipping: stage sampling unsupported on this device");
        return;
    }
    assert!(
        !stderr.contains("sample buffer alloc failed"),
        "sample buffers ran out:\n{stderr}"
    );
    assert!(
        apportioned <= 1,
        "{measured} measured, {apportioned} apportioned"
    );
    assert!(measured >= 500, "{measured} measured");
}

/// A slot pair goes back to the pool when its command buffer completes, not
/// when the encoder is freed: with two pairs, 200 sequential encoders (which
/// this harness never frees before exit) are all measured.
#[test]
#[serial]
fn slots_are_recycled_when_their_command_buffer_completes() {
    let (measured, apportioned, stderr, stage) =
        run("200", &[("SMELTR_HOOK_TEST_STAGE_POOL_PAIRS", "2")]);
    if !stage {
        eprintln!("skipping: stage sampling unsupported on this device");
        return;
    }
    assert!(
        !stderr.contains("sample buffer alloc failed"),
        "slots were not recycled:\n{stderr}"
    );
    assert!(
        apportioned <= 1,
        "{measured} measured, {apportioned} apportioned"
    );
    assert!(measured >= 200, "{measured} measured");
}

/// A full pool takes the existing failure path: the encoder is apportioned,
/// and sustained exhaustion disables stage sampling until the backoff retry.
#[test]
#[serial]
fn an_exhausted_pool_falls_back_to_apportioned_time() {
    let (_, _, stderr, stage) = run(
        "100",
        &[
            ("SMELTR_HOOK_TEST_STAGE_POOL_PAIRS", "2"),
            ("SMELTR_HARNESS_NO_WAIT", "1"),
            ("SMELTR_HARNESS_HEAVY", "1"),
        ],
    );
    if !stage {
        eprintln!("skipping: stage sampling unsupported on this device");
        return;
    }
    assert!(
        stderr.contains("stage sample buffer alloc failed"),
        "two pairs cannot cover 100 queued encoders:\n{stderr}"
    );
}

/// Each encoder reads its own slot pair. Every command buffer holds one
/// encoder, so the time sampled for the encoder must be the GPU time Metal
/// itself reports for that command buffer (equal to one 41 ns tick on an
/// M2 Pro). Other processes sharing the GPU stretch a 3 us kernel to
/// milliseconds, but they stretch both figures alike; an encoder that read
/// another one's pair reports a time its own command buffer did not take.
/// Heavy and light encoders alternate, with many queued at once, so that
/// neighbouring pairs hold very different times.
#[test]
#[serial]
fn each_encoder_reads_its_own_slot_pair() {
    let r = run_ops(
        "40",
        &[
            ("SMELTR_HARNESS_ALTERNATE", "1"),
            ("SMELTR_HARNESS_NO_WAIT", "1"),
        ],
    );
    if !r.stage {
        eprintln!("skipping: stage sampling unsupported on this device");
        return;
    }
    let reference: HashMap<u64, u64> = r
        .stdout
        .lines()
        .filter_map(|l| l.strip_prefix("cb_gpu_ns "))
        .map(|l| {
            let (id, ns) = l.split_once(' ').unwrap();
            (id.parse().unwrap(), ns.parse().unwrap())
        })
        .collect();
    assert_eq!(reference.len(), 40, "{}", r.stdout);

    // (sampled, reference) of every measured loop encoder of a kernel.
    let measured = |sym: &str| -> Vec<(u64, u64)> {
        r.ops
            .iter()
            .filter(|(_, o)| o.symbol.as_deref() == Some(sym) && o.apportioned_ns == 0)
            .filter_map(|(cb, o)| Some((o.gpu_ns, *reference.get(cb)?)))
            .collect()
    };
    let (heavy, light) = (measured("busy_kernel"), measured("gemm_test_kernel"));
    assert_eq!((heavy.len(), light.len()), (20, 20), "{}", r.stderr);

    // The two clocks agree to a tick; the margin covers the hook's
    // ticks-to-ns ratio, which it calibrates over 50 ms.
    let foreign: Vec<_> = heavy
        .iter()
        .chain(&light)
        .filter(|(sampled, own)| sampled.abs_diff(*own) > 1_000 + own / 1_000)
        .collect();
    assert!(
        foreign.is_empty(),
        "encoders whose sampled time is not their command buffer's, \
         as (sampled, command buffer) ns: {foreign:?}"
    );

    // The check above only means something if neighbours differ. The median:
    // a few light kernels may be slow on a busy GPU, not most of them.
    let mut light_ns: Vec<u64> = light.iter().map(|(_, own)| *own).collect();
    light_ns.sort_unstable();
    let min_heavy = heavy.iter().map(|(_, own)| *own).min().unwrap();
    assert!(
        light_ns[light_ns.len() / 2] * 10 < min_heavy,
        "light and heavy kernels take similar times: {light_ns:?} against {min_heavy} ns"
    );
}
