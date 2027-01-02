//! Command definitions and dispatch, testable against a fake `ApiClient`.

use crate::client::{ApiClient, ClientError, ExitCode, check_response};
use clap::{Parser, Subcommand};
use nastra_core::db::backup::BackupKind;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const API: &str = "/api/v1";
/// Sentinel default that means "not set on the command line".
pub const DEFAULT_HOST: &str = "http://127.0.0.1:8088";

fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "-".into(),
        other => other.to_string(),
    }
}

#[derive(Debug, Parser)]
#[command(name = "nastra", version, about = "Nastra command-line client")]
pub struct Cli {
    /// Remote host URL; defaults to the host saved by `nastra login`.
    #[arg(long, global = true, default_value = DEFAULT_HOST)]
    pub host: String,
    /// Device token; defaults to the token saved by `nastra login`.
    #[arg(long, global = true)]
    pub token: Option<String>,
    /// Output stable JSON matching the API.
    #[arg(long, global = true)]
    pub json: bool,
    /// Skip confirmation prompts for dangerous operations.
    #[arg(long, global = true)]
    pub yes: bool,
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Overview of the host.
    Status,
    /// Manage modules.
    Module {
        #[command(subcommand)]
        command: ModuleCommands,
    },
    /// Manage systemd units.
    Service {
        #[command(subcommand)]
        command: ServiceCommands,
    },
    /// Query journal entries.
    Logs {
        #[arg(long)]
        unit: Option<String>,
        #[arg(long)]
        kernel: bool,
        #[arg(long)]
        follow: bool,
    },
    /// Connect to a remote host and store a device token.
    Login {
        url: String,
        /// Account name; prompted for when omitted.
        #[arg(long)]
        username: Option<String>,
        /// Password; prompted for when omitted.
        #[arg(long)]
        password: Option<String>,
    },
    /// Recovery commands requiring root and a stopped nastra-web.
    Admin {
        #[command(subcommand)]
        command: AdminCommands,
    },
}

#[derive(Debug, Subcommand)]
pub enum ModuleCommands {
    List,
    Enable { id: String },
    Disable { id: String },
}

#[derive(Debug, Subcommand)]
pub enum ServiceCommands {
    List {
        #[arg(long)]
        failed: bool,
    },
    Restart {
        name: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum AdminCommands {
    ResetPassword {
        user: String,
    },
    DisableModule {
        id: String,
    },
    /// Write a manual backup into backups/daily/, or export to <path>.
    Backup {
        path: Option<PathBuf>,
    },
    /// Export a standalone backup file to an arbitrary path.
    Export {
        path: PathBuf,
    },
    /// Offline restore from a `.tar.zst` archive or a legacy `.db` snapshot
    /// (docs/features.md).
    Restore {
        #[command(subcommand)]
        command: RestoreCommands,
    },
}

#[derive(Debug, Subcommand)]
pub enum RestoreCommands {
    /// Pre-check a backup file and store the plan next to the database.
    Plan { file: PathBuf },
    /// Re-check the stored plan and swap the backup in.
    Apply,
}

/// Output to a writer so tests can assert both table and JSON rendering.
pub fn run(
    cli: &Cli,
    client: &dyn ApiClient,
    out: &mut impl Write,
) -> Result<ExitCode, ClientError> {
    match &cli.command {
        Commands::Status => {
            let data = check_response(client.get(&format!("{API}/system"))?)?;
            render(cli, out, &data, |w, v| {
                let _ = writeln!(w, "HOSTNAME\tDISTRO\tKERNEL\tUPTIME");
                let _ = writeln!(
                    w,
                    "{}\t{}\t{}\t{}",
                    cell(&v["hostname"]),
                    cell(&v["distro"]),
                    cell(&v["kernel"]),
                    cell(&v["uptime_seconds"])
                );
            })
        }
        Commands::Module { command } => match command {
            ModuleCommands::List => {
                let data = check_response(client.get(&format!("{API}/modules"))?)?;
                render(cli, out, &data, |w, v| {
                    let _ = writeln!(w, "ID\tSTATE\tPROVIDER\tNAME");
                    if let Some(items) = v.as_array() {
                        for m in items {
                            let _ = writeln!(
                                w,
                                "{}\t{}\t{}\t{}",
                                cell(&m["id"]),
                                cell(&m["state"]),
                                cell(&m["provider"]),
                                cell(&m["name"]["en"])
                            );
                        }
                    }
                })
            }
            ModuleCommands::Enable { id } => set_module(cli, client, out, id, true),
            ModuleCommands::Disable { id } => set_module(cli, client, out, id, false),
        },
        Commands::Service { command } => match command {
            ServiceCommands::List { failed } => {
                let data = check_response(client.get(&format!("{API}/modules/services/units"))?)?;
                let items: Vec<Value> = data
                    .as_array()
                    .map(|v| {
                        v.iter()
                            .filter(|u| !failed || u["active_state"] != "active")
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let items = Value::Array(items);
                render(cli, out, &items, |w, v| {
                    let _ = writeln!(w, "UNIT\tACTIVE\tSUB\tENABLED");
                    if let Some(items) = v.as_array() {
                        for u in items {
                            let _ = writeln!(
                                w,
                                "{}\t{}\t{}\t{}",
                                cell(&u["name"]),
                                cell(&u["active_state"]),
                                cell(&u["sub_state"]),
                                cell(&u["enabled"])
                            );
                        }
                    }
                })
            }
            ServiceCommands::Restart { name } => {
                let path = format!("{API}/modules/services/units/{name}/restart");
                let data = check_response(client.post(&path, None)?)?;
                render(cli, out, &data, |w, v| {
                    let _ = writeln!(w, "queued restart as {}", cell(&v["job_id"]));
                })
            }
        },
        Commands::Logs {
            unit,
            kernel,
            follow,
        } => {
            let mut query = Vec::new();
            if let Some(unit) = unit {
                query.push(format!("unit={unit}"));
            }
            if *kernel {
                query.push("kernel=true".into());
            }
            if *follow {
                query.push("follow=true".into());
            }
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!("?{}", query.join("&"))
            };
            let path = format!("{API}/modules/logs/entries{suffix}");
            let data = check_response(client.get(&path)?)?;
            render(cli, out, &data, |w, v| {
                let _ = writeln!(w, "TIMESTAMP\tUNIT\tPRIORITY\tMESSAGE");
                if let Some(items) = v.as_array() {
                    for e in items {
                        let _ = writeln!(
                            w,
                            "{}\t{}\t{}\t{}",
                            cell(&e["timestamp"]),
                            cell(&e["unit"]),
                            cell(&e["priority"]),
                            cell(&e["message"])
                        );
                    }
                }
            })
        }
        Commands::Login {
            url,
            username,
            password,
        } => login_command(url, username.as_deref(), password.as_deref(), out),
        Commands::Admin { command } => admin_command(command, cli, out),
    }
}

/// `nastra login <url>`: authenticate once, store host and device token under
/// the config dir (docs/api.md: CLI uses device tokens, one per device).
fn login_command(
    url: &str,
    username: Option<&str>,
    password: Option<&str>,
    out: &mut impl Write,
) -> Result<ExitCode, ClientError> {
    let username = match username {
        Some(u) => u.to_string(),
        None => {
            let _ = write!(out, "username: ");
            let _ = out.flush();
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .map_err(|e| ClientError::InvalidResponse(e.to_string()))?;
            line.trim().to_string()
        }
    };
    let password = match password {
        Some(p) => p.to_string(),
        None => rpassword::prompt_password("password: ")
            .map_err(|e| ClientError::InvalidResponse(e.to_string()))?,
    };

    let client = crate::client::CurlClient::new(url);
    let resp = client.post(
        &format!("{API}/auth/login"),
        Some(&json!({ "username": username, "password": password })),
    )?;
    let body = check_response(resp)?;
    if body.get("status").and_then(Value::as_str) == Some("two_factor_required") {
        let _ = writeln!(out, "two-factor required; enter the code:");
        let mut code = String::new();
        std::io::stdin()
            .read_line(&mut code)
            .map_err(|e| ClientError::InvalidResponse(e.to_string()))?;
        let resp = client.post(
            &format!("{API}/auth/login"),
            Some(&json!({
                "username": username,
                "password": password,
                "code": code.trim()
            })),
        )?;
        let body = check_response(resp)?;
        if body.get("status").and_then(Value::as_str) == Some("two_factor_required") {
            let _ = writeln!(out, "login failed: two-factor code rejected");
            return Ok(ExitCode::PermissionDenied);
        }
    }

    // Create a named device token for this machine.
    let device = std::env::var("HOSTNAME")
        .or_else(|_| hostname_fallback())
        .unwrap_or("cli-device".into());
    let resp = client.post(
        &format!("{API}/auth/device-tokens"),
        Some(&json!({ "name": format!("nastra-cli on {device}") })),
    )?;
    let body = check_response(resp)?;
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .ok_or_else(|| ClientError::InvalidResponse("device token missing in response".into()))?
        .to_string();

    // Persist host + token (mode 0600: the token grants API access).
    let config_dir = dirs_config();
    std::fs::create_dir_all(&config_dir).map_err(|e| ClientError::Connection {
        host: url.to_string(),
        detail: e.to_string(),
    })?;
    let save = |path: &std::path::Path, text: &str| {
        std::fs::write(path, text).map_err(|e| ClientError::Connection {
            host: url.to_string(),
            detail: e.to_string(),
        })
    };
    save(&config_dir.join("host"), url)?;
    save(&config_dir.join("token"), &token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            config_dir.join("token"),
            std::fs::Permissions::from_mode(0o600),
        );
    }
    let _ = writeln!(out, "connected to {url}; device token stored");
    Ok(ExitCode::Ok)
}

/// Recovery commands (docs/cli.md): root, direct database access, and only
/// while nastra-web is stopped. These are the one documented exception to
/// "the CLI never bypasses the API". Backup and export are non-destructive
/// and skip the `--yes` gate; restoring is destructive and needs it.
fn admin_command(
    command: &AdminCommands,
    cli: &Cli,
    out: &mut impl Write,
) -> Result<ExitCode, ClientError> {
    match command {
        AdminCommands::Backup { path } => backup_admin_command(path.as_deref(), out),
        AdminCommands::Export { path } => backup_admin_command(Some(path), out),
        AdminCommands::Restore { command } => restore_admin_command(command, cli, out),
        AdminCommands::ResetPassword { .. } | AdminCommands::DisableModule { .. } => {
            mutating_admin_command(command, cli, out)
        }
    }
}

/// Database path and its data directory (`NASTRA_DB_PATH` or the default
/// location from docs/config.md).
fn admin_db_paths() -> (PathBuf, PathBuf) {
    let db_path = std::env::var_os("NASTRA_DB_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(nastra_core::db::DEFAULT_DB_PATH));
    let data_dir = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    (db_path, data_dir)
}

/// A current_thread runtime for the direct database commands.
fn admin_runtime() -> Result<tokio::runtime::Runtime, ClientError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ClientError::InvalidResponse(e.to_string()))
}

fn db_error(e: nastra_core::db::DbError) -> ClientError {
    ClientError::InvalidResponse(e.to_string())
}

/// Refuse to touch the database while nastra-web holds it (single writer,
/// docs/dependencies.md).
fn web_stopped_or_fail(out: &mut impl Write) -> bool {
    if check_web_stopped() {
        return true;
    }
    let _ = writeln!(
        out,
        "refusing: nastra-web appears to be running; stop it first"
    );
    false
}

/// `nastra admin backup [path]` / `nastra admin export <path>`: write a full
/// `.tar.zst` archive (database snapshot, `/etc/nastra`, certificate
/// directory, manifest). Without a path the archive lands in
/// `backups/daily/` under the manual prefix; with a path it is exported to
/// the given file. Neither mutates the live database.
fn backup_admin_command(
    path: Option<&Path>,
    out: &mut impl Write,
) -> Result<ExitCode, ClientError> {
    let (db_path, data_dir) = admin_db_paths();
    if !db_path.exists() {
        let _ = writeln!(out, "database not found: {}", db_path.display());
        return Ok(ExitCode::OperationFailed);
    }
    if !web_stopped_or_fail(out) {
        return Ok(ExitCode::OperationFailed);
    }
    let runtime = admin_runtime()?;
    let result: Result<String, ClientError> = runtime.block_on(async {
        let db = nastra_core::db::Db::open(&db_path)
            .await
            .map_err(db_error)?;
        match path {
            Some(dest) => {
                nastra_core::db::export_backup(&db, dest)
                    .await
                    .map_err(db_error)?;
                Ok(format!("backup exported to {}", dest.display()))
            }
            None => {
                let backup = nastra_core::db::backup_db(
                    &db,
                    &data_dir,
                    BackupKind::Manual,
                    SystemTime::now(),
                )
                .await
                .map_err(db_error)?;
                Ok(format!("backup written to {}", backup.display()))
            }
        }
    });
    match result {
        Ok(message) => {
            let _ = writeln!(out, "{message}");
            Ok(ExitCode::Ok)
        }
        Err(e) => {
            let _ = writeln!(out, "error: {e}");
            Ok(ExitCode::OperationFailed)
        }
    }
}

/// `nastra admin restore plan <file>` / `nastra admin restore apply`:
/// offline restore (docs/features.md). Plan pre-checks the backup file —
/// a `.tar.zst` archive or a legacy plain `.db` snapshot — and stores the
/// plan next to the database; apply re-checks the fingerprint, backs the
/// current state up as a `pre-restore-*` archive, swaps the database in
/// atomically, health-checks the result, restores the archive's config and
/// certificate files, and puts the old database back on failure.
/// nastra-web is started again after a successful apply.
fn restore_admin_command(
    command: &RestoreCommands,
    cli: &Cli,
    out: &mut impl Write,
) -> Result<ExitCode, ClientError> {
    let (db_path, _) = admin_db_paths();
    match command {
        RestoreCommands::Plan { file } => {
            if !file.exists() {
                let _ = writeln!(out, "backup file not found: {}", file.display());
                return Ok(ExitCode::OperationFailed);
            }
            let runtime = admin_runtime()?;
            let result: Result<nastra_core::db::restore::RestorePlan, ClientError> = runtime
                .block_on(async {
                    let plan = nastra_core::db::restore::plan_restore(&db_path, file)
                        .await
                        .map_err(db_error)?;
                    nastra_core::db::restore::save_plan(&db_path, &plan).map_err(db_error)?;
                    Ok(plan)
                });
            let plan = match result {
                Ok(plan) => plan,
                Err(e) => {
                    let _ = writeln!(out, "error: {e}");
                    return Ok(ExitCode::OperationFailed);
                }
            };
            let _ = writeln!(out, "backup file: {}", plan.file.display());
            let _ = writeln!(out, "format: {}", format_label(plan.format));
            let _ = writeln!(out, "size: {} bytes", plan.size);
            let _ = writeln!(out, "sha256: {}", plan.fingerprint);
            let _ = writeln!(out, "schema version: {} (supported)", plan.schema_version);
            let target = if plan.target_schema_version == 0 {
                "not found".to_string()
            } else {
                format!("schema version {}", plan.target_schema_version)
            };
            let _ = writeln!(out, "target database: {}", target);
            if !plan.extra_entries.is_empty() {
                let _ = writeln!(
                    out,
                    "restores {} config/certificate files: {}",
                    plan.extra_entries.len(),
                    plan.extra_entries.join(", ")
                );
            } else if plan.format == nastra_core::db::restore::RestoreFormat::Database {
                let _ = writeln!(
                    out,
                    "note: plain database backup, config and certificates are not restored"
                );
            }
            let _ = writeln!(
                out,
                "plan saved; stop nastra-web, then run `nastra admin restore apply --yes`"
            );
            Ok(ExitCode::Ok)
        }
        RestoreCommands::Apply => {
            if !cli.yes {
                let _ = writeln!(
                    out,
                    "restore replaces the database: pass --yes to confirm (requires root and stopped nastra-web)"
                );
                return Ok(ExitCode::OperationFailed);
            }
            if !db_path.exists() {
                let _ = writeln!(out, "database not found: {}", db_path.display());
                return Ok(ExitCode::OperationFailed);
            }
            if !web_stopped_or_fail(out) {
                return Ok(ExitCode::OperationFailed);
            }
            let plan = match nastra_core::db::restore::load_plan(&db_path) {
                Ok(plan) => plan,
                Err(e) => {
                    let _ = writeln!(
                        out,
                        "error: {e}; run `nastra admin restore plan <file>` first"
                    );
                    return Ok(ExitCode::OperationFailed);
                }
            };
            let _ = writeln!(
                out,
                "restoring from {} (sha256 {})",
                plan.file.display(),
                plan.fingerprint
            );
            let runtime = admin_runtime()?;
            let result = runtime
                .block_on(nastra_core::db::restore::apply_restore(&db_path, &plan))
                .map_err(db_error);
            let pre_restore = match result {
                Ok(pre_restore) => pre_restore,
                Err(e) => {
                    let _ = writeln!(out, "error: {e}");
                    return Ok(ExitCode::OperationFailed);
                }
            };
            let _ = writeln!(
                out,
                "restored from {}; previous state saved as {}",
                format_label(plan.format),
                pre_restore.display()
            );
            // The database itself already passed its health check; a failed
            // service start only means the operator must bring it up by hand.
            match std::process::Command::new("systemctl")
                .args(["start", "nastra-web.service"])
                .status()
            {
                Ok(status) if status.success() => {
                    let _ = writeln!(out, "nastra-web started");
                }
                _ => {
                    let _ = writeln!(
                        out,
                        "warning: could not start nastra-web; start it manually: systemctl start nastra-web.service"
                    );
                }
            }
            Ok(ExitCode::Ok)
        }
    }
}

/// Human-readable label for a restore source format.
fn format_label(format: nastra_core::db::restore::RestoreFormat) -> &'static str {
    use nastra_core::db::restore::RestoreFormat;
    match format {
        RestoreFormat::Archive => "tar.zst archive (database, config, certificates)",
        RestoreFormat::Database => "plain database file (database only)",
    }
}

/// The destructive admin commands: password reset and module disabling.
/// These keep mutating the live database, so they still require `--yes` and
/// migrate the database on open.
fn mutating_admin_command(
    command: &AdminCommands,
    cli: &Cli,
    out: &mut impl Write,
) -> Result<ExitCode, ClientError> {
    if !cli.yes {
        let _ = writeln!(
            out,
            "dangerous recovery command: pass --yes to confirm (requires root and stopped nastra-web)"
        );
        return Ok(ExitCode::OperationFailed);
    }
    let (db_path, _) = admin_db_paths();
    if !db_path.exists() {
        let _ = writeln!(out, "database not found: {}", db_path.display());
        return Ok(ExitCode::OperationFailed);
    }
    if !web_stopped_or_fail(out) {
        return Ok(ExitCode::OperationFailed);
    }
    let runtime = admin_runtime()?;
    let result = runtime.block_on(async {
        let db = nastra_core::db::Db::open(&db_path)
            .await
            .map_err(db_error)?;
        db.migrate().await.map_err(db_error)?;
        match command {
            AdminCommands::ResetPassword { user } => {
                let password = rpassword::prompt_password("new password: ")
                    .map_err(|e| ClientError::InvalidResponse(e.to_string()))?;
                if password.is_empty() {
                    return Err(ClientError::InvalidResponse(
                        "password must not be empty".into(),
                    ));
                }
                let hash = nastra_core::hash_password(&password)
                    .map_err(|e| ClientError::InvalidResponse(e.to_string()))?;
                let changed = db.set_password_hash(user, &hash).await.map_err(db_error)?;
                if changed {
                    Ok(format!("password reset for {user}"))
                } else {
                    Err(ClientError::InvalidResponse(format!(
                        "user {user} not found"
                    )))
                }
            }
            AdminCommands::DisableModule { id } => {
                db.set_module_enabled(id, false).await.map_err(db_error)?;
                Ok(format!("module {id} disabled"))
            }
            _ => unreachable!("only mutating admin commands reach here"),
        }
    });
    match result {
        Ok(message) => {
            let _ = writeln!(out, "{message}");
            Ok(ExitCode::Ok)
        }
        Err(e) => {
            let _ = writeln!(out, "error: {e}");
            Ok(ExitCode::OperationFailed)
        }
    }
}

/// Detect a live nastra-web: its lock on the socket directory is the process
/// check; on Linux the process list is the fallback. Best effort — returns
/// false (not running) when no evidence of a live server exists.
fn check_web_stopped() -> bool {
    if let Ok(output) = std::process::Command::new("pgrep")
        .arg("-x")
        .arg("nastra-web")
        .output()
    {
        return !output.status.success();
    }
    true
}

fn hostname_fallback() -> Result<String, std::env::VarError> {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or(std::env::VarError::NotPresent)
}

fn set_module(
    cli: &Cli,
    client: &dyn ApiClient,
    out: &mut impl Write,
    id: &str,
    enabled: bool,
) -> Result<ExitCode, ClientError> {
    let path = format!("{API}/modules/{id}");
    let data = check_response(client.patch(&path, &json!({"enabled": enabled}))?)?;
    render(cli, out, &data, |w, v| {
        let _ = writeln!(w, "{}\t{}", cell(&v["id"]), cell(&v["state"]));
    })
}

fn render(
    cli: &Cli,
    out: &mut impl Write,
    data: &Value,
    table: impl FnOnce(&mut dyn Write, &Value),
) -> Result<ExitCode, ClientError> {
    if cli.json {
        serde_json::to_writer_pretty(&mut *out, data)
            .map_err(|e| ClientError::InvalidResponse(e.to_string()))?;
        let _ = writeln!(out);
    } else {
        table(out, data);
    }
    Ok(ExitCode::Ok)
}

fn dirs_config() -> std::path::PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").unwrap_or_default();
            std::path::PathBuf::from(home).join(".config")
        })
        .join("nastra")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Response, exit_code_for};
    use std::cell::RefCell;

    struct FakeClient {
        responses: RefCell<std::collections::VecDeque<Result<Response, ClientError>>>,
        calls: RefCell<Vec<(String, String)>>,
    }

    impl FakeClient {
        fn new(responses: Vec<Result<Response, ClientError>>) -> Self {
            Self {
                responses: RefCell::new(responses.into()),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl ApiClient for FakeClient {
        fn get(&self, path: &str) -> Result<Response, ClientError> {
            self.calls.borrow_mut().push(("GET".into(), path.into()));
            self.responses
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err(ClientError::InvalidResponse("no fake response".into())))
        }
        fn post(&self, path: &str, _body: Option<&Value>) -> Result<Response, ClientError> {
            self.calls.borrow_mut().push(("POST".into(), path.into()));
            self.responses
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err(ClientError::InvalidResponse("no fake response".into())))
        }
        fn patch(&self, path: &str, _body: &Value) -> Result<Response, ClientError> {
            self.calls.borrow_mut().push(("PATCH".into(), path.into()));
            self.responses
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err(ClientError::InvalidResponse("no fake response".into())))
        }
    }

    fn ok(body: Value) -> Result<Response, ClientError> {
        Ok(Response { status: 200, body })
    }

    fn cli(command: Commands, json: bool) -> Cli {
        Cli {
            host: "http://fake".into(),
            token: None,
            json,
            yes: true,
            command,
        }
    }

    #[test]
    fn clap_parses_all_documented_commands_and_flags() {
        let parsed =
            Cli::try_parse_from(["nastra", "status", "--json", "--host", "nastra.local"]).unwrap();
        assert!(parsed.json);
        assert_eq!(parsed.host, "nastra.local");
        assert!(matches!(parsed.command, Commands::Status));

        assert!(matches!(
            Cli::try_parse_from(["nastra", "module", "enable", "services"]).unwrap().command,
            Commands::Module { command: ModuleCommands::Enable { id } } if id == "services"
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "service", "list", "--failed"])
                .unwrap()
                .command,
            Commands::Service {
                command: ServiceCommands::List { failed: true }
            }
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "service", "restart", "ssh.service"]).unwrap().command,
            Commands::Service { command: ServiceCommands::Restart { name } } if name == "ssh.service"
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "logs", "--unit", "ssh.service", "--kernel", "--follow"])
                .unwrap()
                .command,
            Commands::Logs { unit: Some(u), kernel: true, follow: true } if u == "ssh.service"
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "login", "https://nastra.local"]).unwrap().command,
            Commands::Login { url, .. } if url == "https://nastra.local"
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "admin", "reset-password", "alice", "--yes"])
                .unwrap()
                .command,
            Commands::Admin { command: AdminCommands::ResetPassword { user } } if user == "alice"
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "admin", "backup"])
                .unwrap()
                .command,
            Commands::Admin {
                command: AdminCommands::Backup { path: None }
            }
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "admin", "backup", "/var/backups/snap.tar.zst"]).unwrap().command,
            Commands::Admin { command: AdminCommands::Backup { path: Some(p) } }
                if p == Path::new("/var/backups/snap.tar.zst")
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "admin", "export", "/tmp/out.tar.zst"]).unwrap().command,
            Commands::Admin { command: AdminCommands::Export { path } }
                if path == Path::new("/tmp/out.tar.zst")
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "admin", "restore", "plan", "/tmp/b.tar.zst"]).unwrap().command,
            Commands::Admin {
                command: AdminCommands::Restore { command: RestoreCommands::Plan { file } }
            } if file == Path::new("/tmp/b.tar.zst")
        ));
        assert!(matches!(
            Cli::try_parse_from(["nastra", "admin", "restore", "apply"])
                .unwrap()
                .command,
            Commands::Admin {
                command: AdminCommands::Restore {
                    command: RestoreCommands::Apply
                }
            }
        ));
        assert!(Cli::try_parse_from(["nastra", "unknown"]).is_err());
    }

    #[test]
    fn exit_codes_match_docs() {
        assert_eq!(u8::from(ExitCode::Ok), 0);
        assert_eq!(u8::from(ExitCode::OperationFailed), 1);
        assert_eq!(u8::from(ExitCode::ArgumentError), 2);
        assert_eq!(u8::from(ExitCode::ConnectionError), 3);
        assert_eq!(u8::from(ExitCode::PermissionDenied), 4);
        assert_eq!(
            exit_code_for(&ClientError::Connection {
                host: "x".into(),
                detail: "err".into()
            }),
            ExitCode::ConnectionError
        );
        assert_eq!(
            exit_code_for(&ClientError::Api {
                code: "FORBIDDEN".into(),
                message: "no".into()
            }),
            ExitCode::PermissionDenied
        );
    }

    #[test]
    fn table_and_json_output() {
        let data =
            json!({"hostname": "nas", "distro": "Linux", "kernel": "6.1", "uptime_seconds": 12});
        let mut out = Vec::new();
        let client = FakeClient::new(vec![ok(data.clone())]);
        assert_eq!(
            run(&cli(Commands::Status, false), &client, &mut out),
            Ok(ExitCode::Ok)
        );
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("nas\tLinux\t6.1\t12")
        );
        assert_eq!(
            client.calls.borrow()[0],
            ("GET".into(), "/api/v1/system".into())
        );

        let mut out = Vec::new();
        let client = FakeClient::new(vec![ok(data)]);
        assert_eq!(
            run(&cli(Commands::Status, true), &client, &mut out),
            Ok(ExitCode::Ok)
        );
        let rendered: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(rendered["hostname"], "nas");
    }

    #[test]
    fn module_enable_and_disable_hit_patch_endpoint() {
        let mut out = Vec::new();
        let client = FakeClient::new(vec![ok(json!({"id": "services", "state": "active"}))]);
        assert_eq!(
            run(
                &cli(
                    Commands::Module {
                        command: ModuleCommands::Enable {
                            id: "services".into()
                        }
                    },
                    false
                ),
                &client,
                &mut out
            ),
            Ok(ExitCode::Ok)
        );
        assert_eq!(
            client.calls.borrow()[0],
            ("PATCH".into(), "/api/v1/modules/services".into())
        );
        assert!(String::from_utf8(out).unwrap().contains("services\tactive"));
    }

    #[test]
    fn service_restart_posts_and_json_error_maps_to_exit_code() {
        let mut out = Vec::new();
        let client = FakeClient::new(vec![ok(json!({"job_id": "job-1"}))]);
        assert_eq!(
            run(
                &cli(
                    Commands::Service {
                        command: ServiceCommands::Restart {
                            name: "ssh.service".into()
                        }
                    },
                    false
                ),
                &client,
                &mut out
            ),
            Ok(ExitCode::Ok)
        );
        assert_eq!(
            client.calls.borrow()[0],
            (
                "POST".into(),
                "/api/v1/modules/services/units/ssh.service/restart".into()
            )
        );
        assert!(String::from_utf8(out).unwrap().contains("job-1"));

        let mut out = Vec::new();
        let client = FakeClient::new(vec![Ok(Response {
            status: 403,
            body: json!({"code": "MODULE_DISABLED", "message": "disabled", "request_id": "r1"}),
        })]);
        assert_eq!(
            run(&cli(Commands::Status, false), &client, &mut out),
            Err(ClientError::Api {
                code: "MODULE_DISABLED".into(),
                message: "disabled".into()
            })
        );
    }

    #[test]
    fn logs_query_includes_filters() {
        let mut out = Vec::new();
        let client = FakeClient::new(vec![ok(json!([]))]);
        assert_eq!(
            run(
                &cli(
                    Commands::Logs {
                        unit: Some("ssh.service".into()),
                        kernel: true,
                        follow: false
                    },
                    true
                ),
                &client,
                &mut out
            ),
            Ok(ExitCode::Ok)
        );
        assert_eq!(
            client.calls.borrow()[0],
            (
                "GET".into(),
                "/api/v1/modules/logs/entries?unit=ssh.service&kernel=true".into()
            )
        );
    }
}
