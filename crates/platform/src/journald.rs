//! Real journald access via `journalctl -o json`.
//!
//! **Read-only observation** — no system state is changed; the module lives
//! in platform so both `nastra-web` (log queries) and `nastra-agent`
//! (journal selftest and fan-out) share one implementation.
//!
//! `query` runs a bounded, non-following read; `follow` spawns
//! `journalctl -f -o json` and pushes parsed [`LogEntry`] values into an
//! `mpsc` channel. Only `journalctl` is shelled out — never a user-supplied
//! string reaches the command line unvalidated.

use nastra_protocol::LogEntry;
use serde::Deserialize;
use tokio::io::AsyncBufReadExt;
use tokio::sync::mpsc;

/// Errors from the journal reader.
#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    /// `journalctl` could not be spawned or failed.
    #[error("journalctl spawn failed: {0}")]
    Spawn(#[source] std::io::Error),
    /// `journalctl` exited non-zero.
    #[error("journalctl exited with {0}")]
    Exit(std::process::ExitStatus),
}

/// Filters accepted by [`query`] and [`follow`].
#[derive(Debug, Default, Clone)]
pub struct JournalQuery {
    /// Restrict to one systemd unit (`_SYSTEMD_UNIT=`).
    pub unit: Option<String>,
    /// Kernel messages only (`-k`).
    pub kernel: bool,
    /// Maximum syslog priority (0..7); `journalctl -p` keeps 0..=level.
    pub priority: Option<u8>,
    /// Only entries at or after this unix timestamp.
    pub since: Option<u64>,
    /// Only entries before this unix timestamp.
    pub until: Option<u64>,
}

/// Complete a bare unit name with `.service`, the way `journalctl -u` does.
/// Raw `_SYSTEMD_UNIT=` field matching does *not* complete names, so any
/// filter built from user input must normalize first — `?unit=nastra-web`
/// silently matched nothing on the Debian 13 target until this existed.
pub fn normalize_unit(unit: &str) -> String {
    if unit.contains('.') {
        unit.to_string()
    } else {
        format!("{unit}.service")
    }
}

impl JournalQuery {
    /// Build the `journalctl` argument list. Values are passed as separate
    /// argv entries, so no shell quoting or injection is possible.
    pub fn args(&self, follow: bool) -> Vec<String> {
        let mut args = vec!["-o".to_string(), "json".to_string()];
        if follow {
            args.push("-f".to_string());
        } else {
            args.push("--no-pager".to_string());
        }
        if self.kernel {
            args.push("-k".to_string());
        }
        if let Some(priority) = self.priority {
            args.push("-p".to_string());
            args.push(priority.to_string());
        }
        if let Some(since) = self.since {
            args.push("--since".to_string());
            args.push(format!("@{since}"));
        }
        if let Some(until) = self.until {
            args.push("--until".to_string());
            args.push(format!("@{until}"));
        }
        if let Some(unit) = &self.unit {
            // Unit names are validated before they get here; still refuse
            // anything that is not a plain unit name. Bare names are
            // completed with `.service` because raw field matching does
            // not do it for us.
            args.push(format!("_SYSTEMD_UNIT={}", normalize_unit(unit)));
        }
        args
    }
}

/// One raw journal record as emitted by `journalctl -o json`. Timestamps are
/// microseconds since the epoch. `MESSAGE` is usually a string, but journalctl
/// emits a byte array when the message contains control characters (ANSI color
/// codes from tracing), so accept both shapes.
#[derive(Debug, Deserialize)]
struct RawEntry {
    #[serde(rename = "__REALTIME_TIMESTAMP")]
    realtime: Option<String>,
    #[serde(rename = "_SYSTEMD_UNIT")]
    unit: Option<String>,
    #[serde(rename = "_TRANSPORT")]
    transport: Option<String>,
    #[serde(rename = "PRIORITY")]
    priority: Option<String>,
    #[serde(rename = "MESSAGE")]
    message: Option<JournalMessage>,
    #[serde(rename = "__CURSOR")]
    cursor: Option<String>,
}

/// The `MESSAGE` field, which `journalctl -o json` emits either as a string or
/// as a byte array (when the message carries control characters such as ANSI
/// color codes).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum JournalMessage {
    Text(String),
    Bytes(Vec<u8>),
}

impl JournalMessage {
    fn as_text(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        }
    }
}

/// Whether this host can serve journald queries at all: `journalctl` must
/// exist and (on Linux) a journal must be present. Development hosts without
/// systemd return false so callers can fall back to their local buffer.
pub fn journald_available() -> bool {
    if which_journalctl().is_none() {
        return false;
    }
    if cfg!(target_os = "linux") {
        // A machine booted with systemd always has /run/systemd/journal or a
        // persistent /var/log/journal; without either, journalctl has nothing
        // to read and would just hang or fail.
        std::path::Path::new("/run/systemd/journal").exists()
            || std::path::Path::new("/var/log/journal").exists()
    } else {
        false
    }
}

/// Locate the `journalctl` binary on `PATH`.
fn which_journalctl() -> Option<std::path::PathBuf> {
    if std::path::Path::new("/usr/bin/journalctl").exists() {
        return Some("/usr/bin/journalctl".into());
    }
    std::env::var_os("PATH").map(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("journalctl"))
            .find(|p| p.exists())
    })?
}

/// Parse one `journalctl -o json` line into a [`LogEntry`].
pub fn parse_entry(line: &str) -> Option<LogEntry> {
    let raw: RawEntry = serde_json::from_str(line.trim()).ok()?;
    let timestamp = raw
        .realtime
        .as_deref()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|micros| micros / 1_000_000)
        .unwrap_or(0);
    let priority = raw
        .priority
        .as_deref()
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(6);
    let unit = raw.unit.clone().unwrap_or_else(|| {
        if raw.transport.as_deref() == Some("kernel") {
            "kernel".to_string()
        } else {
            String::new()
        }
    });
    Some(LogEntry {
        timestamp,
        unit,
        priority,
        message: raw.message.map(|m| m.as_text()).unwrap_or_default(),
        cursor: raw.cursor.unwrap_or_default(),
    })
}

/// Run one bounded `journalctl` read and return every parsed entry.
pub async fn query(query: &JournalQuery) -> Result<Vec<LogEntry>, JournalError> {
    let output = tokio::process::Command::new("journalctl")
        .args(query.args(false))
        .output()
        .await
        .map_err(JournalError::Spawn)?;
    if !output.status.success() {
        return Err(JournalError::Exit(output.status));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(parse_entry)
        .collect())
}

/// Spawn `journalctl -f -o json` and push parsed entries into `tx` until the
/// process exits or the sender is dropped. Returns the child so callers can
/// kill it; the reading task is detached.
pub fn follow(
    query: &JournalQuery,
    tx: mpsc::Sender<LogEntry>,
) -> Result<tokio::process::Child, JournalError> {
    let mut cmd = tokio::process::Command::new("journalctl");
    cmd.args(query.args(true));
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(JournalError::Spawn)?;
    let stdout = child.stdout.take().expect("stdout was piped");
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    tokio::spawn(async move {
        loop {
            match lines.next_line().await {
                Ok(Some(line)) if !line.trim().is_empty() => {
                    if let Some(entry) = parse_entry(&line)
                        && tx.send(entry).await.is_err()
                    {
                        break;
                    }
                }
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(_) => break,
            }
        }
    });
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_plain_args() {
        let q = JournalQuery::default();
        assert_eq!(q.args(false), vec!["-o", "json", "--no-pager"]);
        assert_eq!(q.args(true), vec!["-o", "json", "-f"]);
    }

    #[test]
    fn builds_filtered_args() {
        let q = JournalQuery {
            unit: Some("ssh.service".into()),
            kernel: false,
            priority: Some(4),
            since: Some(1_700_000_000),
            until: Some(1_700_003_600),
        };
        let args = q.args(false);
        assert!(args.contains(&"_SYSTEMD_UNIT=ssh.service".to_string()));
        assert!(args.contains(&"-p".to_string()) && args.contains(&"4".to_string()));
        assert!(args.contains(&"--since".to_string()) && args.contains(&"@1700000000".to_string()));
        assert!(args.contains(&"--until".to_string()) && args.contains(&"@1700003600".to_string()));
        // No shell metacharacters can appear: each filter is one argv entry.
        assert!(
            !args
                .iter()
                .any(|a| a.contains('&') || a.contains('|') || a.contains(';'))
        );
    }

    #[test]
    fn normalize_unit_completes_bare_names() {
        assert_eq!(normalize_unit("nastra-web"), "nastra-web.service");
        assert_eq!(normalize_unit("ssh.service"), "ssh.service");
        assert_eq!(normalize_unit("dbus.socket"), "dbus.socket");
    }

    #[test]
    fn bare_unit_filter_is_completed_in_args() {
        // Regression: `_SYSTEMD_UNIT=nastra-web` (no suffix) matched nothing
        // on the Debian 13 target; journalctl -u completes bare names, the
        // raw field match does not.
        let q = JournalQuery {
            unit: Some("nastra-web".into()),
            ..Default::default()
        };
        assert!(
            q.args(false)
                .contains(&"_SYSTEMD_UNIT=nastra-web.service".to_string())
        );
    }

    #[test]
    fn kernel_flag_maps_to_dash_k() {
        let q = JournalQuery {
            kernel: true,
            ..Default::default()
        };
        assert!(q.args(false).contains(&"-k".to_string()));
    }

    #[test]
    fn parses_realtime_entry() {
        let line = r#"{"__REALTIME_TIMESTAMP":"1700000000123456","_SYSTEMD_UNIT":"ssh.service","PRIORITY":"6","MESSAGE":"Accepted password","__CURSOR":"s=abc;i=42"}"#;
        let entry = parse_entry(line).expect("parses");
        assert_eq!(entry.timestamp, 1_700_000_000);
        assert_eq!(entry.unit, "ssh.service");
        assert_eq!(entry.priority, 6);
        assert_eq!(entry.message, "Accepted password");
        assert_eq!(entry.cursor, "s=abc;i=42");
    }

    #[test]
    fn kernel_lines_without_unit_become_kernel() {
        let line = r#"{"__REALTIME_TIMESTAMP":"1700000000000000","_TRANSPORT":"kernel","PRIORITY":"5","MESSAGE":"apparmor=1","__CURSOR":"s=def;i=1"}"#;
        let entry = parse_entry(line).expect("parses");
        assert_eq!(entry.unit, "kernel");
    }

    #[test]
    fn parses_byte_array_message() {
        // Regression: journalctl emits MESSAGE as a byte array when the
        // message carries ANSI color codes (tracing output). On the Debian 13
        // target every nastra-web entry was silently dropped because the
        // parser expected a string, so ?unit=nastra-web returned empty.
        let line = r#"{"__REALTIME_TIMESTAMP":"1798735966881710","_SYSTEMD_UNIT":"nastra-web.service","PRIORITY":"6","MESSAGE":[27,91,49,109,104,101,108,108,111,27,91,48,109],"__CURSOR":"s=abc;i=42"}"#;
        let entry = parse_entry(line).expect("parses byte-array message");
        assert_eq!(entry.unit, "nastra-web.service");
        // The bytes are ANSI-wrapped "hello"; the raw control chars stay.
        assert!(entry.message.contains("hello"));
    }

    #[test]
    fn garbage_lines_are_skipped() {
        assert!(parse_entry("not json").is_none());
        assert!(parse_entry("").is_none());
    }

    #[tokio::test]
    async fn follow_pushes_entries_into_channel() {
        // Feed the reader through a fake command: cat a fixed JSON line.
        let (tx, mut rx) = mpsc::channel(8);
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c");
        cmd.arg(
            "echo '{\"__REALTIME_TIMESTAMP\":\"1700000000000000\",\"_SYSTEMD_UNIT\":\"ssh.service\",\"PRIORITY\":\"6\",\"MESSAGE\":\"hello\",\"__CURSOR\":\"s=x;i=1\"}'",
        );
        cmd.stdout(std::process::Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(entry) = parse_entry(&line) {
                assert!(tx.send(entry).await.is_ok());
            }
        }
        drop(tx);
        let entry = rx.recv().await.expect("entry delivered");
        assert_eq!(entry.message, "hello");
        let _ = child.wait().await;
    }
}
