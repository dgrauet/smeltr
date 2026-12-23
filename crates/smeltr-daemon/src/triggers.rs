//! Bus subscriber that watches for crash-like events and flushes the flight
//! recorder into a standalone post-mortem session on disk.

use crate::flight_recorder::FlightRecorder;
use smeltr_core::event::{Event, Payload};
use smeltr_core::session::{sessions_root, SessionId, SessionMetadata};
use std::sync::Arc;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerReason {
    CrashReport {
        path: String,
        crashed_pid: Option<u32>,
    },
    MachException {
        target_pid: u32,
    },
    MetalError {
        cb_id: u64,
        error_code: i64,
    },
    DaemonPanic {
        message: String,
    },
}

impl TriggerReason {
    pub fn label(&self) -> String {
        match self {
            Self::CrashReport { .. } => "crash-report".into(),
            Self::MachException { .. } => "mach-exception".into(),
            Self::MetalError { error_code, .. } => format!("metal-error-{error_code}"),
            Self::DaemonPanic { .. } => "daemon-panic".into(),
        }
    }
}

/// Inspects a single event and returns a TriggerReason if it should fire.
pub fn classify(ev: &Event) -> Option<TriggerReason> {
    match &ev.payload {
        Payload::CrashReportEmitted {
            path, crashed_pid, ..
        } => Some(TriggerReason::CrashReport {
            path: path.clone(),
            crashed_pid: *crashed_pid,
        }),
        Payload::MachException { target_pid, .. } => Some(TriggerReason::MachException {
            target_pid: *target_pid,
        }),
        Payload::MetalCbCompleted {
            cb_id,
            error_code: Some(c),
            ..
        } if *c != 0 => Some(TriggerReason::MetalError {
            cb_id: *cb_id,
            error_code: *c,
        }),
        _ => None,
    }
}

/// Minimum spacing between two post-mortem flushes for the same reason.
///
/// One flush snapshots the whole flight recorder (60 s), so a second one a
/// few seconds later mostly re-writes the same events. Without a limit, a
/// GPU watchdog that errors N in-flight command buffers wrote N full
/// post-mortem sessions (#242). A dropped trigger loses no event — it is
/// still in the session it was routed to — only the extra dump.
pub const TRIGGER_MIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

impl TriggerReason {
    /// The trigger recorded in the post-mortem's metadata (#267).
    fn trigger(&self) -> smeltr_core::session::PostMortemTrigger {
        let (reason, crash_report, pid) = match self {
            Self::CrashReport { path, crashed_pid } => {
                ("crash-report", Some(path.clone()), *crashed_pid)
            }
            Self::MachException { target_pid } => ("mach-exception", None, Some(*target_pid)),
            Self::MetalError { .. } => ("metal-error", None, None),
            Self::DaemonPanic { .. } => ("daemon-panic", None, None),
        };
        smeltr_core::session::PostMortemTrigger {
            reason: reason.into(),
            crash_report,
            pid,
        }
    }

    /// What the post-mortem rate limit counts as "the same reason" (#267).
    /// Metal errors form one class: one GPU fault fails every in-flight
    /// command buffer with different codes. Crashes are per process: crash
    /// reports are system-wide, and an unrelated app crashing must not
    /// suppress the recorded process's post-mortem.
    fn gate_key(&self) -> String {
        match self {
            Self::CrashReport {
                crashed_pid: Some(pid),
                ..
            } => format!("crash-report-{pid}"),
            Self::CrashReport { .. } => "crash-report".into(),
            Self::MachException { target_pid } => format!("mach-exception-{target_pid}"),
            Self::MetalError { .. } => "metal-error".into(),
            Self::DaemonPanic { .. } => "daemon-panic".into(),
        }
    }
}

/// Rate limit for post-mortem triggers, keyed on [`TriggerReason::gate_key`].
pub struct TriggerGate {
    min_interval: std::time::Duration,
    last: std::collections::HashMap<String, std::time::Instant>,
}

impl TriggerGate {
    pub fn new(min_interval: std::time::Duration) -> Self {
        Self {
            min_interval,
            last: std::collections::HashMap::new(),
        }
    }

    /// Whether `reason` may flush at `now`; records the flush if so.
    pub fn admit(&mut self, reason: &TriggerReason, now: std::time::Instant) -> bool {
        let key = reason.gate_key();
        if let Some(prev) = self.last.get(&key) {
            if now.saturating_duration_since(*prev) < self.min_interval {
                return false;
            }
        }
        self.last.insert(key, now);
        true
    }
}

pub struct FlushSummary {
    pub session_dir: std::path::PathBuf,
    pub event_count: usize,
}

/// Drains the flight recorder snapshot into a new on-disk session named
/// `post-mortem-<label>-<ts>-<short>`. Errors are returned, never panicked.
pub fn flush_post_mortem(
    fr: &Arc<FlightRecorder>,
    reason: &TriggerReason,
) -> std::io::Result<FlushSummary> {
    let events = fr.snapshot();
    if events.is_empty() {
        return Err(std::io::Error::other("flight recorder is empty"));
    }
    flush_post_mortem_events(events, reason)
}

/// Writes the given events (possibly empty — a daemon panic must still
/// produce a session dir for its panic report) as a post-mortem session.
pub fn flush_post_mortem_events(
    events: Vec<Event>,
    reason: &TriggerReason,
) -> std::io::Result<FlushSummary> {
    let id = SessionId::new();
    let meta = crate::sessions::starting_metadata(id);
    let root = sessions_root();
    std::fs::create_dir_all(&root)?;
    let t = OffsetDateTime::parse(&meta.started_rfc3339, &Rfc3339)
        .unwrap_or_else(|_| OffsetDateTime::now_utc());
    let dir_name = format!(
        "post-mortem-{}-{:04}-{:02}-{:02}-{:02}{:02}{:02}-{}",
        reason.label(),
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        id.short(),
    );
    let dir = root.join(&dir_name);
    std::fs::create_dir_all(&dir)?;
    let events_path = dir.join("events.cbor.zst");
    let file = std::fs::File::create(&events_path)?;
    let mut enc = zstd::stream::Encoder::new(file, 3)?;
    for ev in &events {
        smeltr_core::codec::write_frame(&mut enc, ev)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
    }
    enc.finish()?;
    let now = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default();
    // Through the regular serializer (#267): a hand-written TOML here gave
    // post-mortems an undashed session id and no record of their trigger.
    let meta = SessionMetadata {
        ended_rfc3339: Some(now),
        argv: vec![format!("post-mortem:{}", reason.label())],
        name: None,
        post_mortem: Some(reason.trigger()),
        ..meta
    };
    smeltr_core::session::write_metadata(&dir, &meta)?;
    Ok(FlushSummary {
        session_dir: dir,
        event_count: events.len(),
    })
}

#[cfg(test)]
mod tests {
    fn metal_error(code: i64) -> TriggerReason {
        TriggerReason::MetalError {
            cb_id: 1,
            error_code: code,
        }
    }

    /// #242: a GPU watchdog errors every in-flight command buffer at once;
    /// each used to write its own full post-mortem.
    #[test]
    fn gate_admits_one_flush_per_reason_per_interval() {
        let mut gate = TriggerGate::new(std::time::Duration::from_secs(30));
        let t0 = std::time::Instant::now();
        assert!(gate.admit(&metal_error(5), t0));
        for i in 1..10 {
            let t = t0 + std::time::Duration::from_millis(i * 100);
            assert!(
                !gate.admit(&metal_error(5), t),
                "burst #{i} must be dropped"
            );
        }
        assert!(gate.admit(&metal_error(5), t0 + std::time::Duration::from_secs(31)));
    }

    /// #267: one GPU fault fails every in-flight command buffer, the
    /// culprit and its "innocent victims" with different error codes. Keyed
    /// on the code, each code wrote its own full 60 s dump of the same
    /// window (20 codes -> 20 post-mortems in under a second).
    #[test]
    fn metal_errors_share_one_gate_whatever_the_code() {
        let mut gate = TriggerGate::new(std::time::Duration::from_secs(30));
        let t0 = std::time::Instant::now();
        assert!(gate.admit(&metal_error(5), t0));
        for code in 1..20 {
            assert!(!gate.admit(&metal_error(code), t0), "code {code}");
        }
    }

    /// #267: crash reports are system-wide. Keyed on the bare label, any
    /// app crashing within 30 s before the recorded process suppressed the
    /// recorded process's post-mortem.
    #[test]
    fn crash_triggers_are_gated_per_crashed_process() {
        let crash = |pid| TriggerReason::CrashReport {
            path: format!("/{pid}.ips"),
            crashed_pid: Some(pid),
        };
        let mach = |pid| TriggerReason::MachException { target_pid: pid };
        let mut gate = TriggerGate::new(std::time::Duration::from_secs(30));
        let t0 = std::time::Instant::now();
        assert!(gate.admit(&crash(100), t0));
        assert!(gate.admit(&crash(200), t0), "another process crashed");
        assert!(!gate.admit(&crash(100), t0), "same process again");
        assert!(gate.admit(&mach(100), t0));
        assert!(gate.admit(&mach(200), t0));
        assert!(!gate.admit(&mach(200), t0));
        assert!(
            gate.admit(&metal_error(5), t0),
            "other reasons are independent"
        );
    }

    use super::*;
    use serial_test::serial;
    use smeltr_core::event::Source;
    use uuid::Uuid;

    fn wrap(payload: Payload) -> Event {
        Event {
            ts_mono_ns: 1,
            ts_wall_ns: 1,
            session_id: Uuid::nil(),
            source: Source::System,
            pid: None,
            seq: 1,
            payload,
        }
    }

    #[test]
    fn crash_report_fires() {
        let ev = wrap(Payload::CrashReportEmitted {
            path: "/tmp/foo.ips".into(),
            crashed_pid: Some(123),
            signal: Some("SIGSEGV".into()),
            exception_codes: vec![],
            summary: "boom".into(),
            proc_name: Some("python".into()),
        });
        assert!(matches!(
            classify(&ev),
            Some(TriggerReason::CrashReport { .. })
        ));
    }

    #[test]
    fn mach_exception_fires() {
        let ev = wrap(Payload::MachException {
            target_pid: 42,
            exception_type: 0,
            codes: vec![],
        });
        assert!(matches!(
            classify(&ev),
            Some(TriggerReason::MachException { target_pid: 42 })
        ));
    }

    #[test]
    fn metal_completed_with_error_fires() {
        let ev = wrap(Payload::MetalCbCompleted {
            cb_id: 99,
            queue_id: 1,
            status: 4,
            error_code: Some(14),
            error_domain: Some("IOGPU".into()),
            error_message: None,
            in_flight_ns: 9_000_000_000,
        });
        assert!(matches!(
            classify(&ev),
            Some(TriggerReason::MetalError {
                cb_id: 99,
                error_code: 14
            })
        ));
    }

    #[test]
    fn metal_completed_with_zero_error_does_not_fire() {
        let ev = wrap(Payload::MetalCbCompleted {
            cb_id: 1,
            queue_id: 1,
            status: 4,
            error_code: Some(0),
            error_domain: None,
            error_message: None,
            in_flight_ns: 0,
        });
        assert!(classify(&ev).is_none());
    }

    #[test]
    fn ordinary_mark_does_not_fire() {
        let ev = wrap(Payload::Mark {
            label: "x".into(),
            fields: Default::default(),
        });
        assert!(classify(&ev).is_none());
    }

    #[test]
    #[serial]
    fn flush_writes_session_dir_with_events() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());

        let fr = std::sync::Arc::new(crate::flight_recorder::FlightRecorder::new(
            std::time::Duration::from_secs(60),
        ));
        for i in 0..5 {
            fr.push(Event {
                ts_mono_ns: i * 100,
                ts_wall_ns: 0,
                session_id: uuid::Uuid::nil(),
                source: smeltr_core::event::Source::Mark,
                pid: None,
                seq: i,
                payload: Payload::Mark {
                    label: format!("e-{i}"),
                    fields: Default::default(),
                },
            });
        }
        let reason = TriggerReason::MetalError {
            cb_id: 1,
            error_code: 14,
        };
        let summary = flush_post_mortem(&fr, &reason).unwrap();
        assert_eq!(summary.event_count, 5);
        assert!(summary
            .session_dir
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("metal-error-14"));
        let evs = smeltr_core::reader::read_events(&summary.session_dir).unwrap();
        assert_eq!(evs.len(), 5);
    }

    /// #267: a post-mortem did not record what triggered it, so
    /// `get_crash_report` returned whichever crash in the 60 s snapshot was
    /// newest — any app on the machine. Its metadata was also written by
    /// hand, with an undashed session id.
    #[test]
    #[serial]
    fn post_mortem_metadata_records_its_trigger() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let reason = TriggerReason::CrashReport {
            path: "/r/python-1.ips".into(),
            crashed_pid: Some(4242),
        };
        let summary = flush_post_mortem_events(Vec::new(), &reason).unwrap();
        let meta = smeltr_core::reader::read_metadata(&summary.session_dir).unwrap();
        let pm = meta.post_mortem.expect("post-mortem trigger recorded");
        assert_eq!(pm.reason, "crash-report");
        assert_eq!(pm.crash_report.as_deref(), Some("/r/python-1.ips"));
        assert_eq!(pm.pid, Some(4242));
        let raw = std::fs::read_to_string(summary.session_dir.join("metadata.toml")).unwrap();
        assert!(
            raw.contains(&meta.session_id.0.hyphenated().to_string()),
            "session id written as a dashed UUID, like every other session: {raw}"
        );
    }

    #[test]
    fn daemon_panic_label() {
        let r = TriggerReason::DaemonPanic {
            message: "boom".into(),
        };
        assert_eq!(r.label(), "daemon-panic");
    }

    #[test]
    #[serial]
    fn flush_post_mortem_events_accepts_empty_and_names_dir() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let r = TriggerReason::DaemonPanic {
            message: "boom".into(),
        };
        let summary = flush_post_mortem_events(Vec::new(), &r).unwrap();
        assert_eq!(summary.event_count, 0);
        let name = summary
            .session_dir
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("post-mortem-daemon-panic-"), "got {name}");
        #[cfg(target_os = "macos")]
        {
            let meta = smeltr_core::reader::read_metadata(&summary.session_dir).unwrap();
            assert!(
                meta.machine.is_some_and(|m| m.ram_bytes > 0),
                "post-mortem sessions record machine facts too"
            );
        }
        std::env::remove_var("SMELTR_HOME");
    }
}
