//! Session identity, metadata, and on-disk layout helpers.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionId(pub Uuid);

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
    pub fn short(&self) -> String {
        self.0.as_simple().to_string()[..8].to_string()
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.as_simple())
    }
}

impl std::str::FromStr for SessionId {
    type Err = uuid::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s).map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type")]
pub enum SessionKind {
    /// Daemon's long-running session — receives all PID-less events
    /// (system probes) and serves as fallback for PIDs without a
    /// scoped session.
    #[default]
    Ambient,
    /// One-shot session opened by `smeltr record` for a specific child
    /// process. Captures every event tagged with this PID for the
    /// child's lifetime.
    Scoped { pid: u32, argv: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMetadata {
    pub session_id: SessionId,
    pub started_rfc3339: String,
    pub ended_rfc3339: Option<String>,
    pub host: String,
    pub mlx_version: Option<String>,
    pub exit_code: Option<i32>,
    pub argv: Vec<String>,
    #[serde(default)]
    pub kind: SessionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_token: Option<String>,
    /// Why the session ended when not finalized by its own writer
    /// (e.g. "recovered-after-crash" set by daemon boot recovery).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
    /// Signal that killed the recorded child, when it died by one (#203).
    ///
    /// `exit_code` collapses every signal death to `-1`, which cannot tell a
    /// SIGKILL — what jetsam does — from the SIGINT of a user pressing
    /// Ctrl-C. Diagnostics that key on "died abnormally" need the
    /// difference, so the raw number is kept here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term_signal: Option<i32>,
    /// Path of the captured `.gputrace`, when `--gputrace` asked for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gputrace_path: Option<String>,
    /// What triggered a post-mortem session (#267); `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_mortem: Option<PostMortemTrigger>,
    /// Events the writer accepted but had to drop because the disk refused
    /// writes for longer than its in-memory backlog could absorb (#268).
    /// Readers report it as damage: the event file alone cannot show a gap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_events: Option<u64>,
    /// Events written to the event file, set at finalize (#268). A reader
    /// that decodes fewer knows the file lost data — even when it was cut
    /// exactly at a frame or chunk boundary, which looks like a clean end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_count: Option<u64>,
    /// Version of the smeltr that recorded the session (#270): measurements
    /// changed across versions (Metal GPU times ~35 % low before 0.28.9), so
    /// comparisons need to know. Absent on sessions recorded before 0.28.14.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smeltr_version: Option<String>,
    /// Facts about the machine the session was recorded on. Absent on
    /// sessions recorded before 0.32. (`host` above is the hostname.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineInfo>,
}

/// What a viewer needs to know about the recording machine to draw its
/// memory to scale. Read once at session start by
/// `smeltr_probes_vm::machine_info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    /// Installed physical memory (`hw.memsize`).
    pub ram_bytes: u64,
    /// CPU brand string, e.g. "Apple M2 Pro".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chip: Option<String>,
    /// Logical performance cores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p_cores: Option<u8>,
    /// Logical efficiency cores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_cores: Option<u8>,
}

/// The event a post-mortem session was flushed for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostMortemTrigger {
    /// Trigger class: `crash-report`, `mach-exception`, `metal-error`,
    /// `daemon-panic`.
    pub reason: String,
    /// The crash report that triggered it, for `crash-report`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash_report: Option<String>,
    /// The process concerned, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

const SESSION_NAME_MAX_LEN: usize = 200;

/// Validate and normalize a session name candidate, from
/// SMELTR_SESSION_NAME or `record --name` (#267: the flag bypassed this).
///
/// - Trims surrounding whitespace.
/// - Drops if empty after trim.
/// - Drops (with `warn`) if it contains NUL, other control chars, or `/`.
/// - Truncates to 200 bytes, on a character boundary (with `warn`).
pub fn validate_session_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().any(|c| c == '\0') {
        tracing::warn!("session name contains NUL — ignoring");
        return None;
    }
    if trimmed.chars().any(|c| c.is_control()) {
        tracing::warn!("session name contains control characters — ignoring");
        return None;
    }
    if trimmed.contains('/') {
        tracing::warn!("session name contains '/' — ignoring");
        return None;
    }
    if trimmed.len() > SESSION_NAME_MAX_LEN {
        tracing::warn!("session name longer than {SESSION_NAME_MAX_LEN} bytes — truncating");
        let mut end = SESSION_NAME_MAX_LEN;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        return Some(trimmed[..end].to_string());
    }
    Some(trimmed.to_string())
}

impl SessionMetadata {
    pub fn now_starting(session_id: SessionId) -> Self {
        let name = std::env::var("SMELTR_SESSION_NAME")
            .ok()
            .and_then(|raw| validate_session_name(&raw));
        Self {
            session_id,
            started_rfc3339: rfc3339_now(),
            ended_rfc3339: None,
            host: hostname_or_unknown(),
            mlx_version: None,
            exit_code: None,
            argv: std::env::args().collect(),
            kind: SessionKind::Ambient,
            name,
            scope_token: None,
            end_reason: None,
            term_signal: None,
            gputrace_path: None,
            post_mortem: None,
            smeltr_version: Some(env!("CARGO_PKG_VERSION").to_string()),
            dropped_events: None,
            event_count: None,
            machine: None,
        }
    }
}

fn hostname_or_unknown() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// smeltr's state directory: `$SMELTR_HOME`, else `$HOME/.smeltr` — the
/// one rule for every crate (the daemon's pid file, the CLI, sessions).
/// Without HOME (a stripped environment) it falls back to the temp dir
/// rather than panicking.
pub fn smeltr_home() -> PathBuf {
    // Empty counts as unset, as for the socket path (#245, #272).
    if let Some(p) = std::env::var_os("SMELTR_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".smeltr")
}

/// Where an export may write `path`: never inside the sessions store (a
/// symlink at the target is resolved first), only into an existing
/// directory, and over an existing file only when `overwrite` is set.
/// Exporting onto a session's own event file used to succeed and destroyed
/// a real session (#271 for the MCP tool, #287 for the CLI). Returns the
/// resolved target, or why it is refused.
pub fn checked_export_target(path: &Path, overwrite: bool) -> Result<PathBuf, String> {
    let Some(file_name) = path.file_name() else {
        return Err(format!("output path {} must name a file", path.display()));
    };
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let parent = parent.canonicalize().map_err(|_| {
        format!(
            "output directory {} does not exist; create it first",
            parent.display()
        )
    })?;
    // Writing follows a symlink at the target.
    let target = match std::fs::symlink_metadata(path) {
        Ok(_) => path.canonicalize().map_err(|_| {
            format!(
                "output path {} is a symlink whose target cannot be resolved",
                path.display()
            )
        })?,
        Err(_) => parent.join(file_name),
    };
    let store = sessions_root();
    let store = store.canonicalize().unwrap_or(store);
    if target.starts_with(&store) {
        return Err(format!(
            "output path {} is inside the smeltr sessions store {}; write the export somewhere else",
            path.display(),
            store.display()
        ));
    }
    if target.exists() && !overwrite {
        return Err(format!(
            "output path {} already exists; allow replacing it explicitly",
            path.display()
        ));
    }
    Ok(target)
}

/// Returns `smeltr_home()/sessions`.
pub fn sessions_root() -> PathBuf {
    smeltr_home().join("sessions")
}

/// Now as RFC 3339. Formatting a UTC `OffsetDateTime` cannot fail for any
/// year this code will see; the epoch stands in rather than a panic.
fn rfc3339_now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

/// Directory name for a session: `YYYY-MM-DD-HHMMSS-<8 hex>`. A start time
/// that does not parse (hand-edited metadata) names the directory after
/// the epoch rather than panicking.
pub fn session_dir_name(meta: &SessionMetadata) -> String {
    let t = OffsetDateTime::parse(&meta.started_rfc3339, &Rfc3339)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}-{:02}-{:02}-{:02}{:02}{:02}-{}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        meta.session_id.short(),
    )
}

pub fn session_dir(meta: &SessionMetadata) -> PathBuf {
    sessions_root().join(session_dir_name(meta))
}

pub fn metadata_path(dir: &Path) -> PathBuf {
    dir.join("metadata.toml")
}

pub fn write_metadata(dir: &Path, meta: &SessionMetadata) -> std::io::Result<()> {
    let text = toml::to_string(meta)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    // Write a sibling then rename over: a plain write truncates first, so a
    // full disk or a crash mid-write left an empty metadata.toml and a
    // session nothing could open (#268). The rename is atomic.
    let tmp = dir.join(format!(".metadata.toml.{}.tmp", std::process::id()));
    let res = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, metadata_path(dir)));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

pub fn events_path(dir: &Path) -> PathBuf {
    dir.join("events.cbor")
}

/// New format: zstd-compressed CBOR stream.
pub fn events_path_zst(dir: &Path) -> PathBuf {
    dir.join("events.cbor.zst")
}

/// Returns the path to use for reading events. Prefers `.zst`, falls back
/// to legacy uncompressed `.cbor` for sessions written before zstd support.
pub fn events_path_for_read(dir: &Path) -> PathBuf {
    let zst = events_path_zst(dir);
    if zst.exists() {
        zst
    } else {
        events_path(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_round_trips_through_string() {
        let id = SessionId::new();
        let s = id.to_string();
        let back: SessionId = s.parse().unwrap();
        assert_eq!(id, back);
    }

    #[test]
    fn short_is_eight_chars() {
        assert_eq!(SessionId::new().short().len(), 8);
    }

    #[test]
    fn dir_name_starts_with_year() {
        let m = SessionMetadata::now_starting(SessionId::new());
        let name = session_dir_name(&m);
        assert!(name.starts_with("20"), "got {name}");
        assert!(name.ends_with(&m.session_id.short()), "got {name}");
    }

    #[test]
    fn session_kind_default_is_ambient() {
        let m = SessionMetadata::now_starting(SessionId::new());
        assert!(matches!(m.kind, SessionKind::Ambient));
    }

    #[test]
    fn session_kind_scoped_round_trip_toml() {
        let mut m = SessionMetadata::now_starting(SessionId::new());
        m.kind = SessionKind::Scoped {
            pid: 4242,
            argv: vec!["python".into(), "script.py".into()],
        };
        let serialized = toml::to_string(&m).unwrap();
        let back: SessionMetadata = toml::from_str(&serialized).unwrap();
        assert_eq!(m, back);
        assert!(serialized.contains("Scoped"));
        assert!(serialized.contains("4242"));
    }

    #[test]
    fn session_metadata_decodes_legacy_toml_without_kind() {
        let legacy = r#"
session_id = "c7a641beb2754b58a010edcdbc114a05"
started_rfc3339 = "2026-05-15T17:35:05.55736Z"
host = "mac-1.home"
argv = ["smeltrd", "--foreground"]
"#;
        let m: SessionMetadata = toml::from_str(legacy).unwrap();
        assert!(matches!(m.kind, SessionKind::Ambient));
    }

    #[test]
    #[serial_test::serial]
    fn now_starting_reads_session_name_env() {
        std::env::set_var("SMELTR_SESSION_NAME", "ltx2-baseline");
        let m = SessionMetadata::now_starting(SessionId::new());
        std::env::remove_var("SMELTR_SESSION_NAME");
        assert_eq!(m.name.as_deref(), Some("ltx2-baseline"));
    }

    #[test]
    #[serial_test::serial]
    fn now_starting_no_env_yields_none() {
        std::env::remove_var("SMELTR_SESSION_NAME");
        let m = SessionMetadata::now_starting(SessionId::new());
        assert_eq!(m.name, None);
    }

    #[test]
    #[serial_test::serial]
    fn session_name_validator_trims_whitespace() {
        std::env::set_var("SMELTR_SESSION_NAME", "  foo  ");
        let m = SessionMetadata::now_starting(SessionId::new());
        std::env::remove_var("SMELTR_SESSION_NAME");
        assert_eq!(m.name.as_deref(), Some("foo"));
    }

    #[test]
    #[serial_test::serial]
    fn session_name_validator_drops_empty_after_trim() {
        std::env::set_var("SMELTR_SESSION_NAME", "   ");
        let m = SessionMetadata::now_starting(SessionId::new());
        std::env::remove_var("SMELTR_SESSION_NAME");
        assert_eq!(m.name, None);
    }

    #[test]
    #[serial_test::serial]
    fn session_name_validator_truncates_to_200() {
        let long = "x".repeat(300);
        std::env::set_var("SMELTR_SESSION_NAME", &long);
        let m = SessionMetadata::now_starting(SessionId::new());
        std::env::remove_var("SMELTR_SESSION_NAME");
        assert_eq!(m.name.as_deref().map(str::len), Some(200));
    }

    #[test]
    fn session_name_validator_drops_nul() {
        // `std::env::set_var` panics on NUL, so call the validator directly
        // to cover the defensive NUL check in `validate_session_name`.
        assert_eq!(validate_session_name("foo\0bar"), None);
    }

    #[test]
    #[serial_test::serial]
    fn session_name_validator_drops_control_chars() {
        std::env::set_var("SMELTR_SESSION_NAME", "foo\x07bar");
        let m = SessionMetadata::now_starting(SessionId::new());
        std::env::remove_var("SMELTR_SESSION_NAME");
        assert_eq!(m.name, None);
    }

    #[test]
    #[serial_test::serial]
    fn session_name_validator_drops_slash() {
        std::env::set_var("SMELTR_SESSION_NAME", "foo/bar");
        let m = SessionMetadata::now_starting(SessionId::new());
        std::env::remove_var("SMELTR_SESSION_NAME");
        assert_eq!(m.name, None);
    }

    #[test]
    fn session_name_round_trips_in_toml() {
        let mut m = SessionMetadata::now_starting(SessionId::new());
        m.name = Some("ltx2-experiment".into());
        let serialized = toml::to_string(&m).unwrap();
        assert!(serialized.contains("name = \"ltx2-experiment\""));
        let back: SessionMetadata = toml::from_str(&serialized).unwrap();
        assert_eq!(back.name.as_deref(), Some("ltx2-experiment"));
    }

    #[test]
    #[serial_test::serial]
    fn session_name_none_omitted_from_toml() {
        // Defensive: clear env so now_starting yields name=None even if a
        // sibling test or CI environment set SMELTR_SESSION_NAME.
        std::env::remove_var("SMELTR_SESSION_NAME");
        let m = SessionMetadata::now_starting(SessionId::new());
        let serialized = toml::to_string(&m).unwrap();
        assert!(
            !serialized.contains("\nname ="),
            "TOML must not contain a name key when None"
        );
    }

    #[test]
    fn legacy_toml_without_name_decodes_as_none() {
        let legacy = r#"
session_id = "00000000-0000-0000-0000-000000000001"
started_rfc3339 = "2024-01-01T00:00:00Z"
host = "h"
argv = []
"#;
        let m: SessionMetadata = toml::from_str(legacy).unwrap();
        assert_eq!(m.name, None);
    }

    #[test]
    fn scope_token_roundtrips_through_toml() {
        let mut m = SessionMetadata::now_starting(SessionId::new());
        m.scope_token = Some("11111111-2222-3333-4444-555555555555".into());
        let s = toml::to_string(&m).unwrap();
        let back: SessionMetadata = toml::from_str(&s).unwrap();
        assert_eq!(
            back.scope_token.as_deref(),
            Some("11111111-2222-3333-4444-555555555555"),
        );
    }

    #[test]
    fn scope_token_absent_decodes_as_none_from_legacy_toml() {
        let legacy = r#"
session_id = "00000000-0000-0000-0000-000000000000"
started_rfc3339 = "2026-05-19T12:00:00Z"
host = "h"
argv = []

[kind]
type = "Ambient"
"#;
        let m: SessionMetadata = toml::from_str(legacy).unwrap();
        assert!(m.scope_token.is_none());
    }

    #[test]
    fn metadata_without_end_reason_still_parses() {
        // Simulates a pre-existing session written before the field existed.
        let old = r#"
session_id = "00000000-0000-0000-0000-000000000000"
started_rfc3339 = "2026-07-13T00:00:00Z"
host = "mac"
argv = []
"#;
        let meta: SessionMetadata = toml::from_str(old).unwrap();
        assert_eq!(meta.end_reason, None);
    }

    #[test]
    fn write_metadata_roundtrips_end_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut meta = SessionMetadata::now_starting(SessionId::new());
        meta.end_reason = Some("recovered-after-crash".into());
        write_metadata(dir.path(), &meta).unwrap();
        let text = std::fs::read_to_string(metadata_path(dir.path())).unwrap();
        let back: SessionMetadata = toml::from_str(&text).unwrap();
        assert_eq!(back.end_reason.as_deref(), Some("recovered-after-crash"));
    }

    /// #245: four copies of this rule had drifted (`var` vs `var_os`) and
    /// all panicked without HOME — reachable from any library call.
    #[test]
    #[serial_test::serial]
    fn smeltr_home_honours_the_env_and_never_panics() {
        let (home, sm) = (std::env::var_os("HOME"), std::env::var_os("SMELTR_HOME"));
        std::env::set_var("SMELTR_HOME", "/x/y");
        assert_eq!(smeltr_home(), PathBuf::from("/x/y"));
        assert_eq!(sessions_root(), PathBuf::from("/x/y/sessions"));
        std::env::remove_var("SMELTR_HOME");
        std::env::set_var("HOME", "/h");
        assert_eq!(smeltr_home(), PathBuf::from("/h/.smeltr"));
        std::env::remove_var("HOME");
        let fallback = smeltr_home();
        match home {
            Some(h) => std::env::set_var("HOME", h),
            None => std::env::remove_var("HOME"),
        }
        if let Some(v) = sm {
            std::env::set_var("SMELTR_HOME", v);
        }
        assert!(fallback.ends_with(".smeltr"), "{fallback:?}");
    }

    /// #272: an empty SMELTR_HOME was taken as the path "", so sessions
    /// landed in `./sessions` of whatever directory the process ran in,
    /// while `socket_path` already treated empty values as unset (#245).
    #[test]
    #[serial_test::serial]
    fn an_empty_smeltr_home_is_unset() {
        let saved = std::env::var_os("SMELTR_HOME");
        std::env::set_var("SMELTR_HOME", "");
        let got = smeltr_home();
        match saved {
            Some(v) => std::env::set_var("SMELTR_HOME", v),
            None => std::env::remove_var("SMELTR_HOME"),
        }
        assert!(got.ends_with(".smeltr"), "got {got:?}");
    }

    #[test]
    fn metadata_without_machine_decodes_and_reencodes_without_the_key() {
        let meta = SessionMetadata::now_starting(SessionId::new());
        let serialized = toml::to_string(&meta).unwrap();
        // None is not serialized, so sessions written before the field
        // existed and sessions written without machine facts look alike.
        // (Matched as a table header: argv, also serialized, holds the test
        // filter and may contain the word.)
        assert!(!serialized.contains("[machine]"), "got:\n{serialized}");
        let back: SessionMetadata = toml::from_str(&serialized).unwrap();
        assert_eq!(back.machine, None);
    }

    #[test]
    fn machine_info_round_trips() {
        let mut meta = SessionMetadata::now_starting(SessionId::new());
        meta.machine = Some(MachineInfo {
            ram_bytes: 34_359_738_368,
            chip: Some("Apple M2 Pro".into()),
            p_cores: Some(8),
            e_cores: Some(4),
        });
        let serialized = toml::to_string(&meta).unwrap();
        let back: SessionMetadata = toml::from_str(&serialized).unwrap();
        assert_eq!(back.machine, meta.machine);
    }

    #[test]
    fn machine_info_with_only_ram_round_trips() {
        let mut meta = SessionMetadata::now_starting(SessionId::new());
        meta.machine = Some(MachineInfo {
            ram_bytes: 8 << 30,
            chip: None,
            p_cores: None,
            e_cores: None,
        });
        let serialized = toml::to_string(&meta).unwrap();
        assert!(!serialized.contains("chip ="), "got:\n{serialized}");
        let back: SessionMetadata = toml::from_str(&serialized).unwrap();
        assert_eq!(back.machine, meta.machine);
    }
}
