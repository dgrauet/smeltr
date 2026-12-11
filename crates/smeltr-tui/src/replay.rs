//! Replay mode adapter: load a session from disk into a ScrubState the TUI
//! drives with its virtual clock (seek/pause), replacing the old
//! fire-and-forget channel stream.

use crate::scrub::ScrubState;
use smeltr_core::session::MachineInfo;
use smeltr_replay::Replayer;
use std::path::Path;

pub fn load(dir: &Path, speed: f64) -> std::io::Result<ScrubState> {
    let r = Replayer::from_dir(dir)?;
    Ok(ScrubState::new(r.events().to_vec(), speed))
}

/// The machine the session was recorded on. `None` for a session recorded
/// before the facts were kept, or one whose metadata cannot be read.
pub fn load_machine(dir: &Path) -> Option<MachineInfo> {
    smeltr_core::reader::read_metadata(dir).ok()?.machine
}

#[cfg(test)]
mod tests {
    use super::*;
    use smeltr_core::event::{Event, Payload, Source};
    use smeltr_core::session::{MachineInfo, SessionId, SessionMetadata};
    use smeltr_core::writer::SessionWriter;
    use uuid::Uuid;

    fn mk_event(ts: u64, label: &str) -> Event {
        Event {
            ts_mono_ns: ts,
            ts_wall_ns: ts,
            session_id: Uuid::nil(),
            source: Source::Mark,
            pid: None,
            seq: ts,
            payload: Payload::Mark {
                label: label.into(),
                fields: Default::default(),
            },
        }
    }

    fn temp_session_with_two_events() -> (tempfile::TempDir, std::path::PathBuf) {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let meta = SessionMetadata::now_starting(SessionId::new());
        let mut w = SessionWriter::create(meta).unwrap();
        for ev in [mk_event(0, "a"), mk_event(100, "b")] {
            w.write_event(&ev).unwrap();
        }
        let dir = w.dir().to_path_buf();
        w.finalize(Some(0), "2026-05-14T00:00:00Z".into()).unwrap();
        (home, dir)
    }

    fn temp_session(machine: Option<MachineInfo>) -> (tempfile::TempDir, std::path::PathBuf) {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let mut meta = SessionMetadata::now_starting(SessionId::new());
        meta.machine = machine;
        let w = SessionWriter::create(meta).unwrap();
        let dir = w.dir().to_path_buf();
        w.finalize(Some(0), "2026-12-11T00:00:00Z".into()).unwrap();
        (home, dir)
    }

    #[test]
    #[serial_test::serial]
    fn load_machine_reads_the_facts_recorded_with_the_session() {
        let facts = MachineInfo {
            ram_bytes: 32 << 30,
            chip: Some("Apple M2 Pro".into()),
            p_cores: Some(6),
            e_cores: Some(4),
        };
        let (_home, dir) = temp_session(Some(facts.clone()));
        assert_eq!(load_machine(&dir), Some(facts));
    }

    #[test]
    #[serial_test::serial]
    fn load_machine_is_none_for_older_sessions_and_missing_directories() {
        let (home, dir) = temp_session(None);
        assert_eq!(load_machine(&dir), None);
        assert_eq!(load_machine(&home.path().join("no-such-session")), None);
    }

    #[test]
    #[serial_test::serial]
    fn load_builds_scrub_state_from_session_dir() {
        let (_home, dir) = temp_session_with_two_events();
        let s = load(&dir, 1.0).unwrap();
        assert_eq!(s.events().len(), 2);
        assert!(!s.at_end());
    }
}
