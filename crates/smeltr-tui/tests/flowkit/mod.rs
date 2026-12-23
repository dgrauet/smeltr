//! Event builders shared by the flow-view integration tests. Each test
//! binary compiles this module on its own, so helpers unused by one of them
//! would trip dead_code there.
#![allow(dead_code)]

use smeltr_core::event::{Event, Payload, Source};
use smeltr_core::session::MachineInfo;
use uuid::Uuid;

pub const MIB: u64 = 1 << 20;
pub const GIB: u64 = 1 << 30;
pub const SEC: u64 = 1_000_000_000;

/// The session every single-session helper writes to.
pub const S: Uuid = Uuid::from_u128(0x5e55);

pub fn ev(
    ts_mono_ns: u64,
    session: Uuid,
    source: Source,
    pid: Option<u32>,
    payload: Payload,
) -> Event {
    Event {
        ts_mono_ns,
        ts_wall_ns: ts_mono_ns,
        session_id: session,
        source,
        pid,
        seq: ts_mono_ns,
        payload,
    }
}

fn hook(ts: u64, payload: Payload) -> Event {
    ev(ts, S, Source::MetalHook, Some(100), payload)
}

fn sidecar(ts: u64, payload: Payload) -> Event {
    ev(ts, S, Source::PythonSidecar, Some(100), payload)
}

pub fn machine(ram_bytes: u64) -> MachineInfo {
    MachineInfo {
        ram_bytes,
        chip: None,
        p_cores: None,
        e_cores: None,
    }
}

pub fn alloc(ts: u64, id: u64, bytes: u64) -> Event {
    alloc_in(S, ts, id, bytes)
}

pub fn alloc_in(session: Uuid, ts: u64, id: u64, bytes: u64) -> Event {
    ev(
        ts,
        session,
        Source::MetalHook,
        Some(100),
        Payload::MetalBufferAlloc {
            buffer_id: id,
            heap_id: None,
            size_bytes: bytes,
            label: None,
        },
    )
}

pub fn free(ts: u64, id: u64) -> Event {
    hook(ts, Payload::MetalBufferFree { buffer_id: id })
}

pub fn devmem(ts: u64, allocated: u64, budget: u64) -> Event {
    hook(
        ts,
        Payload::MetalDeviceMemSample {
            allocated_bytes: allocated,
            recommended_max_bytes: budget,
            at_event: "cb_committed".into(),
        },
    )
}

pub fn mlx_poll(ts: u64, active: u64, cache: u64) -> Event {
    sidecar(
        ts,
        Payload::MlxMemoryPoll {
            active_bytes: active,
            peak_bytes: active,
            cache_bytes: cache,
        },
    )
}

pub fn footprint(ts: u64, pid: u32, bytes: u64) -> Event {
    footprint_in(S, ts, pid, bytes)
}

pub fn footprint_in(session: Uuid, ts: u64, pid: u32, bytes: u64) -> Event {
    ev(
        ts,
        session,
        Source::Proc,
        Some(pid),
        Payload::ProcFootprint {
            pid,
            name: "python3.12".into(),
            phys_footprint_bytes: bytes,
            lifetime_max_phys_footprint_bytes: bytes,
            is_traced_root: pid == 100,
            disk_read_bytes: None,
            disk_written_bytes: None,
            cpu_time_ns: None,
        },
    )
}

/// A footprint sample carrying the cumulative disk-read and CPU counters.
pub fn footprint_io(ts: u64, pid: u32, disk_read: u64, cpu_time_ns: u64) -> Event {
    ev(
        ts,
        S,
        Source::Proc,
        Some(pid),
        Payload::ProcFootprint {
            pid,
            name: "python3.12".into(),
            phys_footprint_bytes: GIB,
            lifetime_max_phys_footprint_bytes: GIB,
            is_traced_root: pid == 100,
            disk_read_bytes: Some(disk_read),
            disk_written_bytes: Some(0),
            cpu_time_ns: Some(cpu_time_ns),
        },
    )
}

/// A per-core load sample of the recording `S`.
pub fn cores(ts: u64, busy_permille: &[u16], efficiency_cores: u8) -> Event {
    cores_in(S, Some(100), ts, busy_permille, efficiency_cores)
}

pub fn cores_in(
    session: Uuid,
    pid: Option<u32>,
    ts: u64,
    busy_permille: &[u16],
    efficiency_cores: u8,
) -> Event {
    ev(
        ts,
        session,
        Source::Proc,
        pid,
        Payload::CpuCoreSample {
            busy_permille: busy_permille.to_vec(),
            efficiency_cores,
        },
    )
}

pub fn committed(ts: u64, cb: u64) -> Event {
    hook(
        ts,
        Payload::MetalCbCommitted {
            cb_id: cb,
            queue_id: 1,
            queue_depth: 1,
            label: None,
        },
    )
}

pub fn scheduled(ts: u64, cb: u64) -> Event {
    hook(
        ts,
        Payload::MetalCbScheduled {
            cb_id: cb,
            queue_id: 1,
        },
    )
}

pub fn completed(ts: u64, cb: u64) -> Event {
    hook(
        ts,
        Payload::MetalCbCompleted {
            cb_id: cb,
            queue_id: 1,
            status: 4,
            error_code: None,
            error_domain: None,
            error_message: None,
            in_flight_ns: 0,
        },
    )
}

pub fn entered(ts: u64, call: u64, parent: Option<u64>, qualname: &str) -> Event {
    sidecar(
        ts,
        Payload::ModuleEntered {
            module_call_id: call,
            module_def_id: call,
            qualname: qualname.into(),
            class_name: qualname.into(),
            parent_call_id: parent,
            depth: u16::from(parent.is_some()),
            fields: Default::default(),
        },
    )
}

pub fn returned(ts: u64, call: u64) -> Event {
    sidecar(
        ts,
        Payload::ModuleReturned {
            module_call_id: call,
        },
    )
}

pub fn model_load(ts: u64, path: &str, size: u64) -> Event {
    sidecar(
        ts,
        Payload::ModelLoad {
            path: path.into(),
            size_bytes: size,
            t_start_ns: ts,
            t_end_ns: ts,
            sha8: None,
            framework: Some("mlx".into()),
        },
    )
}

pub fn model_unload(ts: u64, path: &str) -> Event {
    model_unload_as(ts, path, None)
}

/// An unload carrying the path the program passed, as the sidecar sends it
/// when the canonical path is a hash-named Hugging Face blob.
pub fn model_unload_as(ts: u64, path: &str, requested: Option<&str>) -> Event {
    sidecar(
        ts,
        Payload::ModelUnload {
            path: path.into(),
            t_ns: ts,
            sha8: None,
            tensor_count: None,
            unread_count: None,
            unread_keys: Vec::new(),
            requested_path: requested.map(Into::into),
        },
    )
}

pub fn mark(ts: u64, label: &str) -> Event {
    ev(
        ts,
        S,
        Source::Mark,
        None,
        Payload::Mark {
            label: label.into(),
            fields: Default::default(),
        },
    )
}

/// `pid` is `Some` for a recording (`smeltr record`), `None` for the
/// daemon's ambient session.
pub fn started(ts: u64, session: Uuid, pid: Option<u32>) -> Event {
    ev(
        ts,
        session,
        Source::System,
        pid,
        Payload::SessionStarted { wall_unix_ns: ts },
    )
}

pub fn ended(ts: u64, session: Uuid) -> Event {
    ev(
        ts,
        session,
        Source::System,
        None,
        Payload::SessionEnded {
            wall_unix_ns: ts,
            reason: "test".into(),
        },
    )
}

/// A system memory sample, as the global probe emits it: ambient session.
pub fn vm(ts: u64, wired: u64, active: u64, compressed: u64) -> Event {
    ev(
        ts,
        Uuid::from_u128(1),
        Source::Vm,
        None,
        Payload::VmSample {
            wired_bytes: wired,
            active_bytes: active,
            compressed_bytes: compressed,
            swap_used_bytes: 0,
            page_outs_per_sec: 0.0,
        },
    )
}
