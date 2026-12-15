//! Active session bookkeeping inside the daemon.

use crate::bus::Bus;
use crate::flight_recorder::FlightRecorder;
use smeltr_core::clock::MonoClock;
use smeltr_core::event::{Event, Payload, Source};
use smeltr_core::session::{SessionId, SessionMetadata};
use smeltr_core::writer::SessionWriter;
use std::sync::{Arc, Mutex};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

pub struct ActiveSession {
    /// Immutable, so readable after finalization (`id()` used to panic
    /// once `inner` was taken).
    id: SessionId,
    inner: Mutex<Option<Inner>>,
    flight_recorder: Option<Arc<FlightRecorder>>,
    bus: Option<Bus>,
    scope_token: Option<String>,
}

struct Inner {
    writer: SessionWriter,
    session_id: SessionId,
    clock: MonoClock,
    wall_epoch_ns: u64,
    seq: u64,
    /// Whether the writer's last write failed — set on the first failure,
    /// cleared once it writes again, so each episode is logged once (#268).
    storage_failing: bool,
    /// Dropped-event count at the last report.
    dropped_reported: u64,
    /// Whether this episode's drops were already logged.
    drop_reported: bool,
    /// Log lines emitted about storage (tests assert there is no flood).
    storage_reports: u64,
}

impl Inner {
    fn new(writer: SessionWriter, session_id: SessionId, wall_epoch_ns: u64) -> Self {
        Self {
            writer,
            session_id,
            clock: MonoClock::new(),
            wall_epoch_ns,
            seq: 0,
            storage_failing: false,
            dropped_reported: 0,
            drop_reported: false,
            storage_reports: 0,
        }
    }

    /// Log storage state changes: the first failure of an episode, the first
    /// drop, and the recovery. Not every failed Emit or periodic flush —
    /// on a full disk that was thousands of identical lines.
    fn report_storage(&mut self) {
        let session = self.session_id.short();
        match (self.writer.storage_error(), self.storage_failing) {
            (Some(error), false) => {
                tracing::error!(
                    %session,
                    %error,
                    "session storage is failing; events wait in memory until writes succeed"
                );
                self.storage_failing = true;
                self.storage_reports += 1;
            }
            (None, true) => {
                tracing::warn!(
                    %session,
                    dropped_events = self.writer.dropped_events(),
                    "session storage recovered"
                );
                self.storage_failing = false;
                self.storage_reports += 1;
            }
            _ => {}
        }
        // First drop since the last report of a drop or recovery.
        let dropped = self.writer.dropped_events();
        if dropped > self.dropped_reported && self.storage_failing {
            if !self.drop_reported {
                tracing::error!(
                    %session,
                    "storage backlog full: dropping events until the disk accepts writes"
                );
                self.storage_reports += 1;
                self.drop_reported = true;
            }
        } else if !self.storage_failing {
            self.drop_reported = false;
        }
        self.dropped_reported = dropped;
    }
}

/// What describes a scoped session at open time. Grouped rather than passed as
/// eight parameters: every capability added grew the list by one more, and the
/// ordering of adjacent `Option<String>`s was becoming a trap.
pub struct ScopedOpts {
    pub pid: u32,
    pub argv: Vec<String>,
    pub scope_token: Option<String>,
    pub name: Option<String>,
    pub chunked: bool,
    pub gputrace_path: Option<String>,
}

/// Metadata for a session the daemon is about to open, stamped with the
/// facts of the recording machine (memory size, chip, core split) so a
/// viewer can draw the session to scale.
pub(crate) fn starting_metadata(id: SessionId) -> SessionMetadata {
    let mut meta = SessionMetadata::now_starting(id);
    meta.machine = smeltr_probes_vm::machine_info();
    meta
}

impl ActiveSession {
    pub fn open_new() -> std::io::Result<Self> {
        Self::open_new_full(None, None)
    }

    pub fn open_new_with_recorder(
        flight_recorder: Option<Arc<FlightRecorder>>,
    ) -> std::io::Result<Self> {
        Self::open_new_full(flight_recorder, None)
    }

    pub fn open_new_full(
        flight_recorder: Option<Arc<FlightRecorder>>,
        bus: Option<Bus>,
    ) -> std::io::Result<Self> {
        let id = SessionId::new();
        let meta = starting_metadata(id);
        let writer = SessionWriter::create(meta)?;
        let wall_epoch_ns = now_unix_ns();
        let s = Self {
            id,
            inner: Mutex::new(Some(Inner::new(writer, id, wall_epoch_ns))),
            flight_recorder,
            bus,
            scope_token: None,
        };
        s.append_internal(
            Source::System,
            None,
            None,
            Payload::SessionStarted {
                wall_unix_ns: wall_epoch_ns,
            },
        )?;
        Ok(s)
    }

    pub fn open_scoped(
        opts: ScopedOpts,
        flight_recorder: Option<Arc<FlightRecorder>>,
        bus: Option<Bus>,
    ) -> std::io::Result<Self> {
        let ScopedOpts {
            pid,
            argv,
            scope_token,
            name,
            chunked,
            gputrace_path,
        } = opts;
        let id = SessionId::new();
        let mut meta = starting_metadata(id);
        meta.kind = smeltr_core::session::SessionKind::Scoped { pid, argv };
        meta.scope_token = scope_token.clone();
        meta.gputrace_path = gputrace_path;
        if let Some(n) = name
            .as_deref()
            .and_then(smeltr_core::session::validate_session_name)
        {
            meta.name = Some(n);
        }
        let writer = SessionWriter::create_with_format(meta, chunked)?;
        let wall_epoch_ns = now_unix_ns();
        let s = Self {
            id,
            inner: Mutex::new(Some(Inner::new(writer, id, wall_epoch_ns))),
            flight_recorder,
            bus,
            scope_token,
        };
        s.append_internal(
            Source::System,
            Some(pid),
            None,
            Payload::SessionStarted {
                wall_unix_ns: wall_epoch_ns,
            },
        )?;
        Ok(s)
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    pub fn scope_token(&self) -> Option<&str> {
        self.scope_token.as_deref()
    }

    pub fn append(
        &self,
        source: Source,
        pid: Option<u32>,
        payload: Payload,
    ) -> std::io::Result<Event> {
        self.append_internal(source, pid, None, payload)
    }

    /// [`append`](Self::append) for an event stamped where it happened, on
    /// the `uptime_raw_ns` clock (the Metal hook's ring frames, #244).
    pub fn append_at(
        &self,
        source: Source,
        pid: Option<u32>,
        uptime_raw_ns: u64,
        payload: Payload,
    ) -> std::io::Result<Event> {
        self.append_internal(source, pid, Some(uptime_raw_ns), payload)
    }

    fn append_internal(
        &self,
        source: Source,
        pid: Option<u32>,
        uptime_raw_ns: Option<u64>,
        payload: Payload,
    ) -> std::io::Result<Event> {
        let mut guard = self.inner.lock().unwrap();
        let inner = guard
            .as_mut()
            .ok_or_else(|| std::io::Error::other("session already finalized"))?;
        let ts_mono = match uptime_raw_ns {
            Some(raw) => inner.clock.at_raw_ns(raw),
            None => inner.clock.now_ns(),
        };
        let ts_wall = inner.wall_epoch_ns + ts_mono;
        inner.seq += 1;
        let ev = Event {
            ts_mono_ns: ts_mono,
            ts_wall_ns: ts_wall,
            session_id: inner.session_id.0,
            source,
            pid,
            seq: inner.seq,
            payload,
        };
        let written = inner
            .writer
            .write_event(&ev)
            .map_err(|e| std::io::Error::other(e.to_string()));
        inner.report_storage();
        written?;
        drop(guard);
        if let Some(fr) = &self.flight_recorder {
            fr.push(ev.clone());
        }
        if let Some(b) = &self.bus {
            b.publish(ev.clone());
        }
        Ok(ev)
    }

    /// Whether the session's last write to disk failed (events are waiting
    /// in memory). False once finalized.
    pub fn storage_failing(&self) -> bool {
        let guard = self.inner.lock().unwrap();
        guard.as_ref().is_some_and(|i| i.storage_failing)
    }

    /// How many storage log lines this session emitted.
    pub fn storage_reports(&self) -> u64 {
        let guard = self.inner.lock().unwrap();
        guard.as_ref().map_or(0, |i| i.storage_reports)
    }

    /// Flushes the writer if the session is still active. Idempotent.
    pub fn flush(&self) -> std::io::Result<()> {
        let mut guard = self.inner.lock().unwrap();
        match guard.as_mut() {
            Some(inner) => {
                let r = inner.writer.flush();
                inner.report_storage();
                r
            }
            None => Ok(()),
        }
    }

    /// Panic-safe flush: never blocks, never panics. Returns Ok(false) when
    /// the session lock is held by another thread (skipped); a poisoned lock
    /// is recovered. A finalized session reports Ok(true) (nothing to do).
    pub fn try_flush(&self) -> std::io::Result<bool> {
        let Some(mut guard) = crate::sync_util::try_lock_recover(&self.inner) else {
            return Ok(false);
        };
        match guard.as_mut() {
            Some(inner) => {
                let r = inner.writer.flush().map(|_| true);
                inner.report_storage();
                r
            }
            None => Ok(true),
        }
    }

    /// Idempotent. Subsequent calls are no-ops.
    pub fn finalize(
        &self,
        exit_code: Option<i32>,
        term_signal: Option<i32>,
        reason: &str,
    ) -> std::io::Result<()> {
        let _ = self.append(
            Source::System,
            None,
            Payload::SessionEnded {
                wall_unix_ns: now_unix_ns(),
                reason: reason.to_string(),
            },
        );
        let inner = {
            let mut guard = self.inner.lock().unwrap();
            guard.take()
        };
        let Some(inner) = inner else { return Ok(()) };
        let ended = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into());
        inner
            .writer
            .finalize_with_signal(exit_code, term_signal, ended)
    }
}

fn now_unix_ns() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    now.as_secs() * 1_000_000_000 + (now.subsec_nanos() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use smeltr_core::reader::{list_sessions, read_events, read_metadata};

    fn temp_home() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", d.path());
        d
    }

    /// A viewer draws a session's memory to the scale of the machine that
    /// recorded it, so every session the daemon opens carries those facts.
    #[cfg(target_os = "macos")]
    #[test]
    #[serial]
    fn ambient_and_scoped_sessions_record_machine_facts() {
        let _home = temp_home();
        let ambient = ActiveSession::open_new().unwrap();
        ambient.finalize(Some(0), None, "test").unwrap();
        let scoped = ActiveSession::open_scoped(
            ScopedOpts {
                pid: 1234,
                argv: vec!["python".into()],
                scope_token: None,
                name: None,
                chunked: false,
                gputrace_path: None,
            },
            None,
            None,
        )
        .unwrap();
        scoped.finalize(Some(0), None, "test").unwrap();
        let dirs = list_sessions().unwrap();
        assert_eq!(dirs.len(), 2);
        for dir in dirs {
            let machine = read_metadata(&dir).unwrap().machine;
            let ram = machine.as_ref().map(|m| m.ram_bytes).unwrap_or(0);
            assert!(ram > 0, "{}: machine = {machine:?}", dir.display());
        }
    }

    #[test]
    #[serial]
    fn open_scoped_writes_scoped_metadata() {
        let _home = temp_home();
        let s = ActiveSession::open_scoped(
            ScopedOpts {
                pid: 1234,
                argv: vec!["python".into(), "x.py".into()],
                scope_token: None,
                name: None,
                chunked: false,
                gputrace_path: None,
            },
            None,
            None,
        )
        .unwrap();
        s.finalize(Some(0), None, "test").unwrap();
        let dirs = list_sessions().unwrap();
        let meta = read_metadata(&dirs[0]).unwrap();
        match meta.kind {
            smeltr_core::session::SessionKind::Scoped { pid, argv } => {
                assert_eq!(pid, 1234);
                assert_eq!(argv, vec!["python".to_string(), "x.py".to_string()]);
            }
            other => panic!("expected Scoped, got {other:?}"),
        }
        let evs = read_events(&dirs[0]).unwrap();
        let started = evs
            .iter()
            .find(|e| matches!(e.payload, Payload::SessionStarted { .. }))
            .expect("SessionStarted event must exist");
        assert_eq!(
            started.pid,
            Some(1234),
            "SessionStarted must carry pid=Some(pid)"
        );
    }

    /// #244: an event carrying the Metal hook's raw stamp is dated when it
    /// happened, not when the ring was drained.
    #[test]
    #[serial]
    fn append_at_dates_the_event_from_its_raw_stamp() {
        let _home = temp_home();
        let s = ActiveSession::open_new().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let raw = smeltr_core::clock::uptime_raw_ns() - 5_000_000;
        let ev = s
            .append_at(
                Source::MetalHook,
                None,
                raw,
                Payload::Mark {
                    label: "hook".into(),
                    fields: Default::default(),
                },
            )
            .unwrap();
        let now = s
            .append(
                Source::Mark,
                None,
                Payload::Mark {
                    label: "now".into(),
                    fields: Default::default(),
                },
            )
            .unwrap();
        let lag = now.ts_mono_ns - ev.ts_mono_ns;
        assert!((5_000_000..6_000_000).contains(&lag), "lag {lag}");
        assert_eq!(
            ev.ts_wall_ns - ev.ts_mono_ns,
            now.ts_wall_ns - now.ts_mono_ns
        );
    }

    #[test]
    #[serial]
    fn session_lifecycle_appends_start_and_end() {
        let _home = temp_home();
        let s = ActiveSession::open_new().unwrap();
        s.append(
            Source::Mark,
            None,
            Payload::Mark {
                label: "hi".into(),
                fields: Default::default(),
            },
        )
        .unwrap();
        s.finalize(Some(0), None, "test").unwrap();

        let dirs = list_sessions().unwrap();
        assert_eq!(dirs.len(), 1);
        let events = read_events(&dirs[0]).unwrap();
        // Expected: SessionStarted, Mark, SessionEnded
        assert_eq!(events.len(), 3);
        assert!(matches!(events[0].payload, Payload::SessionStarted { .. }));
        assert!(matches!(events[1].payload, Payload::Mark { .. }));
        assert!(matches!(events[2].payload, Payload::SessionEnded { .. }));

        let meta = read_metadata(&dirs[0]).unwrap();
        assert_eq!(meta.exit_code, Some(0));
        assert!(meta.ended_rfc3339.is_some());
    }

    #[test]
    #[serial]
    fn finalize_works_even_with_outstanding_arc_clones() {
        let _home = temp_home();
        let s = std::sync::Arc::new(ActiveSession::open_new().unwrap());
        let s_clone = s.clone();

        s.finalize(Some(7), None, "shutdown").unwrap();

        let dirs = list_sessions().unwrap();
        let meta = read_metadata(&dirs[0]).unwrap();
        assert_eq!(meta.exit_code, Some(7));
        assert!(meta.ended_rfc3339.is_some());
        drop(s_clone);
    }

    #[test]
    #[serial]
    fn open_scoped_persists_scope_token() {
        let _h = temp_home();
        let s = ActiveSession::open_scoped(
            ScopedOpts {
                pid: 4242,
                argv: vec!["python".into()],
                scope_token: Some("tok-XYZ".into()),
                name: None,
                chunked: false,
                gputrace_path: None,
            },
            None,
            None,
        )
        .unwrap();
        assert_eq!(s.scope_token(), Some("tok-XYZ"));
        s.finalize(Some(0), None, "test").unwrap();

        // Re-read metadata from disk and check scope_token survived.
        let dirs = smeltr_core::reader::list_sessions().unwrap();
        let meta = smeltr_core::reader::read_metadata(&dirs[0]).unwrap();
        assert_eq!(meta.scope_token.as_deref(), Some("tok-XYZ"));
    }

    #[test]
    #[serial]
    fn open_scoped_without_token_is_none() {
        let _h = temp_home();
        let s = ActiveSession::open_scoped(
            ScopedOpts {
                pid: 7,
                argv: vec!["x".into()],
                scope_token: None,
                name: None,
                chunked: false,
                gputrace_path: None,
            },
            None,
            None,
        )
        .unwrap();
        assert!(s.scope_token().is_none());
    }

    #[test]
    #[serial]
    fn open_scoped_persists_name() {
        let _h = temp_home();
        std::env::remove_var("SMELTR_SESSION_NAME");
        let s = ActiveSession::open_scoped(
            ScopedOpts {
                pid: 4242,
                argv: vec!["python".into()],
                scope_token: Some("tok-T".into()),
                name: Some("my-run".into()),
                chunked: false,
                gputrace_path: None,
            },
            None,
            None,
        )
        .unwrap();
        s.finalize(Some(0), None, "test").unwrap();

        let dirs = smeltr_core::reader::list_sessions().unwrap();
        let meta = smeltr_core::reader::read_metadata(&dirs[0]).unwrap();
        assert_eq!(meta.name.as_deref(), Some("my-run"));
    }

    /// #267: `record --name` bypassed the validation SMELTR_SESSION_NAME
    /// gets (cap 200, no control characters, no '/'): 5000-character names
    /// and raw terminal escapes were stored and printed by `sessions ls`.
    #[test]
    #[serial]
    fn open_scoped_validates_the_explicit_name() {
        let open = |name: &str| {
            let _h = temp_home();
            std::env::remove_var("SMELTR_SESSION_NAME");
            let s = ActiveSession::open_scoped(
                ScopedOpts {
                    pid: 4242,
                    argv: vec!["python".into()],
                    scope_token: None,
                    name: Some(name.into()),
                    chunked: false,
                    gputrace_path: None,
                },
                None,
                None,
            )
            .unwrap();
            s.finalize(Some(0), None, "test").unwrap();
            let dirs = smeltr_core::reader::list_sessions().unwrap();
            smeltr_core::reader::read_metadata(&dirs[0]).unwrap().name
        };
        assert_eq!(open("ctl\u{1b}[31mRED\u{7}"), None);
        assert_eq!(open("a/b"), None);
        assert_eq!(open("   "), None);
        assert_eq!(open("x".repeat(5000).as_str()).map(|n| n.len()), Some(200));
        assert_eq!(open("  ok-run ").as_deref(), Some("ok-run"));
    }

    #[test]
    #[serial]
    fn open_scoped_without_name_falls_back_to_env() {
        let _h = temp_home();
        std::env::set_var("SMELTR_SESSION_NAME", "from-env");
        let s = ActiveSession::open_scoped(
            ScopedOpts {
                pid: 4242,
                argv: vec!["python".into()],
                scope_token: None,
                name: None,
                chunked: false,
                gputrace_path: None,
            },
            None,
            None,
        )
        .unwrap();
        s.finalize(Some(0), None, "test").unwrap();
        std::env::remove_var("SMELTR_SESSION_NAME");

        let dirs = smeltr_core::reader::list_sessions().unwrap();
        let meta = smeltr_core::reader::read_metadata(&dirs[0]).unwrap();
        assert_eq!(meta.name.as_deref(), Some("from-env"));
    }

    #[test]
    #[serial]
    fn append_pushes_to_flight_recorder() {
        let _home = temp_home();
        let fr = std::sync::Arc::new(crate::flight_recorder::FlightRecorder::new(
            std::time::Duration::from_secs(60),
        ));
        let s = ActiveSession::open_new_with_recorder(Some(fr.clone())).unwrap();
        s.append(
            Source::Mark,
            None,
            Payload::Mark {
                label: "x".into(),
                fields: Default::default(),
            },
        )
        .unwrap();
        // SessionStarted (emitted by constructor) + Mark = 2 events in the ring.
        assert_eq!(fr.len(), 2);
        s.finalize(Some(0), None, "test").unwrap();
    }

    #[test]
    #[serial]
    fn try_flush_flushes_when_uncontended() {
        let _h = temp_home();
        let s = ActiveSession::open_new().unwrap();
        assert!(s.try_flush().unwrap(), "uncontended try_flush must flush");
    }

    #[test]
    #[serial]
    fn try_flush_skips_when_lock_held() {
        let _h = temp_home();
        let s = std::sync::Arc::new(ActiveSession::open_new().unwrap());
        let guard = s.inner.lock().unwrap();
        assert!(
            !s.try_flush().unwrap(),
            "held lock must be skipped, not deadlock"
        );
        drop(guard);
        assert!(s.try_flush().unwrap());
    }

    /// A mounted 4 MB HFS+ image, detached on drop (#268). `None` (with a
    /// message) when hdiutil is unavailable.
    struct TinyVolume {
        _tmp: tempfile::TempDir,
        mount: std::path::PathBuf,
    }

    impl TinyVolume {
        fn new() -> Option<Self> {
            use std::process::Command;
            let tmp = tempfile::tempdir().ok()?;
            let dmg = tmp.path().join("v.dmg");
            let mount = tmp.path().join("mnt");
            std::fs::create_dir_all(&mount).ok()?;
            let ok = Command::new("hdiutil")
                .args(["create", "-quiet", "-size", "4m", "-fs", "HFS+"])
                .args(["-volname", "smeltrtest"])
                .arg(&dmg)
                .status()
                .is_ok_and(|s| s.success())
                && Command::new("hdiutil")
                    .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
                    .arg(&mount)
                    .arg(&dmg)
                    .status()
                    .is_ok_and(|s| s.success());
            if !ok {
                eprintln!("SKIP: hdiutil could not create/attach a test volume");
                return None;
            }
            Some(Self { _tmp: tmp, mount })
        }

        fn fill(&self) -> std::path::PathBuf {
            use std::io::Write;
            let p = self.mount.join("filler");
            let mut f = std::fs::File::create(&p).unwrap();
            for size in [64 * 1024, 512, 1] {
                let buf = vec![0xA5u8; size];
                while f.write_all(&buf).is_ok() {}
            }
            p
        }
    }

    impl Drop for TinyVolume {
        fn drop(&mut self) {
            use std::process::Command;
            let detached = Command::new("hdiutil")
                .args(["detach", "-quiet"])
                .arg(&self.mount)
                .status()
                .is_ok_and(|s| s.success());
            if !detached {
                let _ = Command::new("hdiutil")
                    .args(["detach", "-quiet", "-force"])
                    .arg(&self.mount)
                    .status();
            }
        }
    }

    /// #268: a full disk is reported once per episode, not once per Emit or
    /// per periodic flush, and its end is reported too.
    #[test]
    #[serial]
    fn storage_failure_is_reported_once_per_episode() {
        let Some(vol) = TinyVolume::new() else { return };
        std::env::set_var("SMELTR_HOME", &vol.mount);
        let s = ActiveSession::open_new().unwrap();
        s.flush().unwrap();
        let filler = vol.fill();
        for i in 0..3000u32 {
            let _ = s.append(
                Source::Mark,
                None,
                Payload::Mark {
                    label: format!("{i:08}-{}", "x".repeat(200)),
                    fields: Default::default(),
                },
            );
            if i % 100 == 99 {
                let _ = s.flush();
            }
        }
        assert!(s.storage_failing(), "the full disk must be noticed");
        assert_eq!(s.storage_reports(), 1, "one report for the whole episode");

        std::fs::remove_file(filler).unwrap();
        s.flush().unwrap();
        assert!(!s.storage_failing(), "recovery must be noticed");
        assert_eq!(s.storage_reports(), 2, "failure + recovery");
        s.finalize(Some(0), None, "test").unwrap();
    }
}
