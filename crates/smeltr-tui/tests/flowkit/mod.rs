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
    ev(
        ts,
        S,
        Source::Proc,
        Some(pid),
        Payload::ProcFootprint {
            pid,
            name: "python3.12".into(),
            phys_footprint_bytes: bytes,
            lifetime_max_phys_footprint_bytes: bytes,
            is_traced_root: pid == 100,
        },
    )
}
