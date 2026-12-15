//! What occupies unified memory: live Metal buffers as tiles, then the rest
//! of the traced process, then the rest of the machine.
//!
//! The segments are a strict partition. The MLX cache is not one of them:
//! measured on real sessions, live buffers = device-allocated = MLX active +
//! cache at every instant, so the cache is *inside* the buffers. Its size is
//! known; which buffers it covers is not.

use super::{FOOTPRINT_STALE_NS, LONG_LIVED_NS, TILE_MIN_BYTES};
use smeltr_core::session::MachineInfo;
use std::collections::HashMap;

/// What the width of the memory bar stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    /// The machine's installed memory.
    PhysicalRam,
    /// The GPU budget Metal recommends: the fallback for sessions recorded
    /// before machine facts were stored.
    GpuBudget,
    /// Nothing to scale against yet.
    Unknown,
}

/// A buffer's role, estimated from how long it has been alive. Buffers carry
/// no label, so this is behaviour, not identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    LongLived,
    Working,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tile {
    pub buffer_id: u64,
    pub bytes: u64,
    pub born_ns: u64,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryMap {
    pub scale: Scale,
    /// Width of the bar in bytes; 0 when the scale is unknown.
    pub scale_bytes: u64,
    /// The GPU budget, drawn as a marker.
    pub budget_bytes: Option<u64>,
    /// Buffers of `TILE_MIN_BYTES` or more: long-lived first, then by birth.
    pub tiles: Vec<Tile>,
    /// Buffers under `TILE_MIN_BYTES`, drawn as one aggregate.
    pub small_count: u32,
    pub small_bytes: u64,
    /// The part of `small_bytes` in buffers classified `LongLived`.
    pub small_long_lived_bytes: u64,
    /// Buffers the device reports that the model never saw allocated: the
    /// TUI attached after the run started. Zero for a run seen from its
    /// start. Not in `buffers_bytes`.
    pub unseen_bytes: u64,
    /// Every live buffer, tiles and small ones. Measured.
    pub buffers_bytes: u64,
    /// The share of `buffers_bytes` held by long-lived buffers. Estimated.
    pub long_lived_bytes: u64,
    /// The reusable share of the buffers (MLX cache), never more than them.
    pub cache_bytes: Option<u64>,
    /// The traced process tree beyond its Metal buffers.
    pub process_rest_bytes: Option<u64>,
    /// The rest of the machine in use. `None` is unknown, not zero.
    pub other_bytes: Option<u64>,
}

impl MemoryMap {
    /// The machine with nothing traced: what is in use and what is free.
    pub fn machine_at_rest(ram_bytes: u64, in_use_bytes: u64) -> Self {
        Self {
            scale: Scale::PhysicalRam,
            scale_bytes: ram_bytes,
            budget_bytes: None,
            tiles: Vec::new(),
            small_count: 0,
            small_bytes: 0,
            small_long_lived_bytes: 0,
            unseen_bytes: 0,
            buffers_bytes: 0,
            long_lived_bytes: 0,
            cache_bytes: None,
            process_rest_bytes: None,
            other_bytes: Some(in_use_bytes.min(ram_bytes)),
        }
    }
}

/// How far above the buffers seen the first device sample must be for the
/// model to conclude it attached mid-run.
const ATTACH_TOLERANCE_BYTES: u64 = 64 << 20;

#[derive(Debug, Clone, Default)]
pub(super) struct MemoryState {
    /// buffer id → (bytes, birth).
    buffers: HashMap<u64, (u64, u64)>,
    buffers_bytes: u64,
    /// pid → (footprint bytes, sample time).
    footprints: HashMap<u32, (u64, u64)>,
    budget_bytes: Option<u64>,
    cache_bytes: Option<u64>,
    system_in_use: Option<u64>,
    /// The device's latest allocated size.
    device_bytes: Option<u64>,
    /// Decided at the first device sample: it reported well more than the
    /// buffers seen so far, so the run had started before the model did.
    attached_late: Option<bool>,
}

impl MemoryState {
    pub(super) fn alloc(&mut self, id: u64, bytes: u64, ts: u64) {
        // Metal recycles buffer addresses: an id still live here means its
        // free was missed, and the old buffer must not be counted twice.
        if let Some((old, _)) = self.buffers.insert(id, (bytes, ts)) {
            self.buffers_bytes = self.buffers_bytes.saturating_sub(old);
        }
        self.buffers_bytes = self.buffers_bytes.saturating_add(bytes);
    }

    pub(super) fn free(&mut self, id: u64) {
        if let Some((bytes, _)) = self.buffers.remove(&id) {
            self.buffers_bytes = self.buffers_bytes.saturating_sub(bytes);
        }
    }

    pub(super) fn set_budget(&mut self, bytes: u64) {
        self.budget_bytes = Some(bytes);
    }

    pub(super) fn device_sample(&mut self, allocated_bytes: u64) {
        if self.attached_late.is_none() {
            let seen = self.buffers_bytes.saturating_add(ATTACH_TOLERANCE_BYTES);
            self.attached_late = Some(allocated_bytes > seen);
        }
        self.device_bytes = Some(allocated_bytes);
    }

    /// What the device holds beyond the buffers seen, for a model attached
    /// mid-run. A run seen from its start has none: a sample above the
    /// buffer total there is two clocks disagreeing for an instant.
    fn unseen_bytes(&self) -> u64 {
        match (self.attached_late, self.device_bytes) {
            (Some(true), Some(device)) => device.saturating_sub(self.buffers_bytes),
            _ => 0,
        }
    }

    pub(super) fn set_cache(&mut self, bytes: u64) {
        self.cache_bytes = Some(bytes);
    }

    pub(super) fn set_system_in_use(&mut self, bytes: Option<u64>) {
        self.system_in_use = bytes;
    }

    pub(super) fn footprint(&mut self, pid: u32, bytes: u64, ts: u64) {
        self.footprints.insert(pid, (bytes, ts));
        // A process that stopped being sampled has exited; drop it so the
        // tree's total follows the processes that are still there.
        let newest = self
            .footprints
            .values()
            .map(|(_, t)| *t)
            .max()
            .unwrap_or(ts);
        self.footprints
            .retain(|_, (_, t)| newest.saturating_sub(*t) <= FOOTPRINT_STALE_NS);
    }

    fn tree_footprint(&self) -> Option<u64> {
        if self.footprints.is_empty() {
            return None;
        }
        Some(
            self.footprints
                .values()
                .fold(0u64, |sum, (bytes, _)| sum.saturating_add(*bytes)),
        )
    }

    pub(super) fn map(&self, now_ns: u64, machine: Option<&MachineInfo>) -> MemoryMap {
        let mut tiles = Vec::new();
        let (mut small_count, mut small_bytes, mut long_lived_bytes) = (0u32, 0u64, 0u64);
        let mut small_long_lived_bytes = 0u64;
        for (id, (bytes, born)) in &self.buffers {
            let role = if now_ns.saturating_sub(*born) >= LONG_LIVED_NS {
                long_lived_bytes = long_lived_bytes.saturating_add(*bytes);
                Role::LongLived
            } else {
                Role::Working
            };
            if *bytes >= TILE_MIN_BYTES {
                tiles.push(Tile {
                    buffer_id: *id,
                    bytes: *bytes,
                    born_ns: *born,
                    role,
                });
            } else {
                small_count = small_count.saturating_add(1);
                small_bytes = small_bytes.saturating_add(*bytes);
                if role == Role::LongLived {
                    small_long_lived_bytes = small_long_lived_bytes.saturating_add(*bytes);
                }
            }
        }
        // A stable order, so tiles do not jump around between frames.
        tiles.sort_unstable_by_key(|t| (t.role, t.born_ns, t.buffer_id));

        let (scale, scale_bytes) = match (machine, self.budget_bytes) {
            (Some(m), _) => (Scale::PhysicalRam, m.ram_bytes),
            (None, Some(budget)) => (Scale::GpuBudget, budget),
            (None, None) => (Scale::Unknown, 0),
        };

        let footprint = self.tree_footprint();
        let unseen_bytes = self.unseen_bytes();
        let held = self.buffers_bytes.saturating_add(unseen_bytes);
        let mut process_rest = footprint.map(|f| f.saturating_sub(held));
        let mut other = match (self.system_in_use, footprint) {
            (Some(system), Some(f)) => Some(system.saturating_sub(f)),
            _ => None,
        };
        // The samples come from different clocks and cadences, so their sum
        // can overshoot the bar. The buffers are the measured core and stay
        // untouched; the rest of the machine gives way first.
        if scale != Scale::Unknown {
            let mut room = scale_bytes.saturating_sub(held);
            if let Some(rest) = process_rest.as_mut() {
                *rest = (*rest).min(room);
                room -= *rest;
            }
            if let Some(o) = other.as_mut() {
                *o = (*o).min(room);
            }
        }

        MemoryMap {
            scale,
            scale_bytes,
            budget_bytes: self.budget_bytes,
            tiles,
            small_count,
            small_bytes,
            small_long_lived_bytes,
            unseen_bytes,
            buffers_bytes: self.buffers_bytes,
            long_lived_bytes,
            cache_bytes: self.cache_bytes.map(|c| c.min(self.buffers_bytes)),
            process_rest_bytes: process_rest,
            other_bytes: other,
        }
    }
}
