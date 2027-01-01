//! Periodic SMART health monitor.
//!
//! Every [`SMART_MONITOR_INTERVAL`] each reachable physical disk is probed
//! with `smartctl -j -n standby -a` (standby disks are never woken). Health
//! problems derived from the SMART data (failed overall health, prefail
//! attributes at/below threshold, NVMe critical warnings, failed self-tests,
//! unreadable SMART data) are pushed through the normal notification channel
//! ([`crate::router::notifications::notify`]) to every admin account, with a
//! link to the disk's SMART subpage. The last signature per disk is stored in
//! the settings table so a problem is reported once when it appears and again
//! only if it changes; recovery also produces an info notification.

use crate::router::notifications::{NotificationLevel, notify};
use crate::state::AppState;
use nastra_core::db::Role;
use nastra_platform::{
    SmartDetail, SmartHealth, SystemRunner, list_physical_disks, smart_detail_for,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// Settings key holding the last notified signature per disk.
pub const SMART_ALERT_STATE_KEY: &str = "storage.smart_alert_state";
/// Delay before the first check after startup.
pub const SMART_MONITOR_INITIAL_DELAY: Duration = Duration::from_secs(20);
/// Time between two health checks.
pub const SMART_MONITOR_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Default, Serialize, Deserialize)]
struct SmartAlertState {
    /// disk name -> last alert signature (`"ok"` or issue fingerprint).
    #[serde(default)]
    signatures: HashMap<String, String>,
}

/// One notification to deliver after a monitor tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartAlert {
    pub disk: String,
    pub signature: String,
    pub level: NotificationLevel,
    pub title: String,
    pub body: String,
    pub link: String,
}

fn storage_link(disk: &str) -> String {
    format!("/app/settings/storage?disk={disk}")
}

/// Compare freshly probed disks against the previously stored signatures and
/// produce alerts for new/worsened problems and recoveries. Disks in standby
/// (`alert_signature() == None`) keep their previous stored signature.
pub fn diff_smart_alerts(
    previous: &HashMap<String, String>,
    current: &[(String, String, SmartDetail)],
) -> (Vec<SmartAlert>, HashMap<String, String>) {
    let mut alerts = Vec::new();
    let mut updated = previous.clone();
    for (name, model, detail) in current {
        let Some(signature) = detail.alert_signature() else {
            // Standby/sleep: keep whatever we knew before.
            continue;
        };
        let prior = previous.get(name).map(String::as_str);
        if signature == "ok" {
            if let Some(prior) = prior
                && prior != "ok"
            {
                alerts.push(SmartAlert {
                    disk: name.clone(),
                    signature: signature.clone(),
                    level: NotificationLevel::Info,
                    title: format!("硬盘已恢复：{name}"),
                    body: format!("{model} 的 SMART 检查已恢复正常。"),
                    link: storage_link(name),
                });
            }
        } else if prior != Some(signature.as_str()) {
            let is_error = detail.health == SmartHealth::Failed
                || detail.issues.iter().any(|issue| issue.severity == "error");
            let mut details: Vec<String> = detail
                .issues
                .iter()
                .map(|issue| format!("{}（{}）", issue.message, issue.code))
                .collect();
            if details.is_empty() {
                details.push("SMART 健康状态异常".into());
            }
            alerts.push(SmartAlert {
                disk: name.clone(),
                signature: signature.clone(),
                level: if is_error {
                    NotificationLevel::Error
                } else {
                    NotificationLevel::Warning
                },
                title: format!("硬盘健康告警：{name}"),
                body: format!("{model}：{}", details.join("；")),
                link: storage_link(name),
            });
        }
        updated.insert(name.clone(), signature);
    }
    (alerts, updated)
}

async fn load_alert_state(state: &AppState) -> SmartAlertState {
    match state.db.get_setting(SMART_ALERT_STATE_KEY).await {
        Ok(Some(raw)) => serde_json::from_str(&raw).unwrap_or_default(),
        Ok(None) => SmartAlertState::default(),
        Err(error) => {
            tracing::warn!(%error, "cannot read SMART alert state");
            SmartAlertState::default()
        }
    }
}

/// Run one SMART monitor pass. Skips disks whose device node is absent (for
/// example a container that only sees host sysfs) and reports nothing when
/// smartctl is not installed (`smart_detail_for` returns `None`).
pub async fn smart_monitor_tick(state: &AppState) {
    let disks: Vec<_> = list_physical_disks(Path::new("/sys"))
        .into_iter()
        .filter(|disk| Path::new("/dev").join(&disk.name).exists())
        .collect();
    if disks.is_empty() {
        return;
    }
    let probed = tokio::task::spawn_blocking(move || {
        let runner = SystemRunner;
        disks
            .into_iter()
            .filter_map(|disk| {
                let device = format!("/dev/{}", disk.name);
                let detail = smart_detail_for(&runner, &device)?;
                Some((disk.name, disk.model, detail))
            })
            .collect::<Vec<_>>()
    })
    .await;
    let probed = match probed {
        Ok(probed) if !probed.is_empty() => probed,
        Ok(_) => return,
        Err(error) => {
            tracing::warn!(%error, "SMART monitor probe task failed");
            return;
        }
    };

    let previous = load_alert_state(state).await;
    let (alerts, signatures) = diff_smart_alerts(&previous.signatures, &probed);
    if alerts.is_empty() && signatures == previous.signatures {
        return;
    }
    let stored = SmartAlertState { signatures };
    match serde_json::to_string(&stored) {
        Ok(raw) => {
            if let Err(error) = state.db.set_setting(SMART_ALERT_STATE_KEY, &raw).await {
                tracing::warn!(%error, "cannot store SMART alert state");
                return;
            }
        }
        Err(error) => {
            tracing::warn!(%error, "cannot encode SMART alert state");
            return;
        }
    }
    if alerts.is_empty() {
        return;
    }
    let admins: Vec<String> = match state.db.list_users().await {
        Ok(users) => users
            .into_iter()
            .filter(|user| user.role == Role::Admin)
            .map(|user| user.username)
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "cannot list users for SMART notifications");
            return;
        }
    };
    for alert in &alerts {
        tracing::info!(
            disk = %alert.disk,
            level = alert.level.as_str(),
            signature = %alert.signature,
            "SMART health alert"
        );
        for admin in &admins {
            if let Err(error) = notify(
                state,
                admin,
                alert.level,
                &alert.title,
                &alert.body,
                Some(&alert.link),
            )
            .await
            {
                tracing::warn!(%error, admin = %admin, "cannot store SMART notification");
            }
        }
    }
}

/// Spawn the periodic SMART health monitor (called from `main`).
pub fn spawn_smart_monitor(state: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(SMART_MONITOR_INITIAL_DELAY).await;
        loop {
            smart_monitor_tick(&state).await;
            tokio::time::sleep(SMART_MONITOR_INTERVAL).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nastra_platform::{DiskPowerState, SmartIssue};

    fn detail(issues: &[(&str, &str)], health: SmartHealth) -> SmartDetail {
        SmartDetail {
            health,
            power_state: DiskPowerState::Active,
            issues: issues
                .iter()
                .map(|(code, severity)| SmartIssue {
                    code: code.to_string(),
                    severity: severity.to_string(),
                    message: format!("message for {code}"),
                })
                .collect(),
            ..SmartDetail::default()
        }
    }

    #[test]
    fn first_healthy_probe_stores_ok_without_alert() {
        let current = vec![(
            "sda".to_string(),
            "ST4000".to_string(),
            detail(&[], SmartHealth::Passed),
        )];
        let (alerts, updated) = diff_smart_alerts(&HashMap::new(), &current);
        assert!(alerts.is_empty());
        assert_eq!(updated.get("sda").map(String::as_str), Some("ok"));
    }

    #[test]
    fn new_problem_alerts_once_and_dedupes_until_changed() {
        let bad = detail(&[("attribute_failing", "error")], SmartHealth::Passed);
        let current = vec![("sda".to_string(), "ST4000".to_string(), bad.clone())];
        let (alerts, updated) = diff_smart_alerts(&HashMap::new(), &current);
        assert_eq!(alerts.len(), 1);
        let alert = &alerts[0];
        assert_eq!(alert.level, NotificationLevel::Error);
        assert_eq!(alert.disk, "sda");
        assert_eq!(alert.link, "/app/settings/storage?disk=sda");
        assert!(alert.title.contains("sda"));
        assert!(alert.body.contains("attribute_failing"));

        // Same signature again: no duplicate notification.
        let (again, _) = diff_smart_alerts(&updated, &current);
        assert!(again.is_empty());

        // A different problem triggers another alert.
        let worse = detail(
            &[
                ("attribute_failing", "error"),
                ("self_test_failed", "warning"),
            ],
            SmartHealth::Failed,
        );
        let current = vec![("sda".to_string(), "ST4000".to_string(), worse)];
        let (changed, updated2) = diff_smart_alerts(&updated, &current);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].level, NotificationLevel::Error);

        // Back to healthy: info recovery notification.
        let healthy = detail(&[], SmartHealth::Passed);
        let current = vec![("sda".to_string(), "ST4000".to_string(), healthy)];
        let (recovered, updated3) = diff_smart_alerts(&updated2, &current);
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].level, NotificationLevel::Info);
        assert!(recovered[0].title.contains("恢复"));
        assert_eq!(updated3.get("sda").map(String::as_str), Some("ok"));
    }

    #[test]
    fn warning_only_issue_uses_warning_level_and_standby_is_ignored() {
        let warning = detail(&[("nvme_media_errors", "warning")], SmartHealth::Passed);
        let current = vec![("nvme0n1".to_string(), "SSD".to_string(), warning)];
        let (alerts, updated) = diff_smart_alerts(&HashMap::new(), &current);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].level, NotificationLevel::Warning);
        let signature = updated.get("nvme0n1").unwrap();
        assert_ne!(signature, "ok");
        assert!(signature.contains("nvme_media_errors"));

        let standby = SmartDetail {
            power_state: DiskPowerState::Standby,
            ..SmartDetail::default()
        };
        let current = vec![("sda".to_string(), "ST4000".to_string(), standby)];
        let (alerts, preserved) = diff_smart_alerts(&updated, &current);
        assert!(alerts.is_empty());
        assert_eq!(preserved, updated);
    }
}
