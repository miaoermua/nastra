//! Schema migrations. Each entry is applied once, in version order, and
//! recorded in `schema_migrations`.

/// One schema migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// Ordered migration list. Never edit an entry that has shipped; append a new
/// one instead.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_schema",
        sql: r#"
CREATE TABLE users (
    username TEXT PRIMARY KEY,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    linux_user TEXT,
    linux_uid INTEGER,
    totp_secret TEXT,
    created_at INTEGER NOT NULL
);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL REFERENCES users(username) ON DELETE CASCADE,
    csrf_token TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE INDEX idx_sessions_username ON sessions(username);
CREATE INDEX idx_sessions_expires ON sessions(expires_at);

CREATE TABLE device_tokens (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL REFERENCES users(username) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_device_tokens_username ON device_tokens(username);

CREATE TABLE jobs (
    id TEXT PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    action TEXT NOT NULL,
    target TEXT NOT NULL,
    progress INTEGER,
    result TEXT,
    error_code TEXT,
    error TEXT,
    created_at INTEGER NOT NULL,
    started_at INTEGER,
    finished_at INTEGER
);

CREATE INDEX idx_jobs_status ON jobs(status);
CREATE INDEX idx_jobs_created ON jobs(created_at);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#,
    },
    Migration {
        version: 2,
        name: "sync_rules",
        sql: r#"
CREATE TABLE sync_rules (
    id TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    destination TEXT NOT NULL,
    direction TEXT NOT NULL DEFAULT 'one-way' CHECK (direction IN ('one-way')),
    enabled INTEGER NOT NULL DEFAULT 0,
    last_success_at INTEGER,
    last_result TEXT,
    created_at INTEGER NOT NULL
);
"#,
    },
    Migration {
        version: 3,
        name: "plans",
        sql: r#"
CREATE TABLE plans (
    id TEXT PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN (
        'draft', 'ready', 'expired', 'invalidated',
        'confirmed', 'executing', 'completed', 'failed'
    )),
    target_kind TEXT NOT NULL CHECK (target_kind IN (
        'disk', 'partition', 'raid_array', 'service', 'container'
    )),
    target_id TEXT NOT NULL,
    resource_fingerprint TEXT NOT NULL,
    preconditions_json TEXT NOT NULL,
    actions_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    started_at INTEGER,
    finished_at INTEGER,
    result_json TEXT
);

CREATE INDEX idx_plans_status ON plans(status);
CREATE INDEX idx_plans_expires ON plans(expires_at);
"#,
    },
    Migration {
        version: 4,
        name: "notifications_and_sync_rules",
        sql: r#"
CREATE TABLE notifications (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    level TEXT NOT NULL DEFAULT 'info' CHECK (level IN ('info', 'warning', 'error')),
    link TEXT,
    created_at INTEGER NOT NULL,
    read INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_notifications_username_created ON notifications(username, created_at);
CREATE INDEX idx_notifications_unread ON notifications(username, read);

ALTER TABLE sync_rules ADD COLUMN name TEXT;
ALTER TABLE sync_rules ADD COLUMN target_kind TEXT NOT NULL DEFAULT 'local';
ALTER TABLE sync_rules ADD COLUMN delete_extra INTEGER NOT NULL DEFAULT 0;
"#,
    },
    Migration {
        version: 5,
        name: "passkeys_and_backup_codes",
        sql: r#"
CREATE TABLE passkeys (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL REFERENCES users(username) ON DELETE CASCADE,
    credential_id TEXT NOT NULL UNIQUE,
    public_key TEXT NOT NULL,
    sign_count INTEGER NOT NULL DEFAULT 0,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
);

CREATE INDEX idx_passkeys_username ON passkeys(username);

CREATE TABLE totp_backup_codes (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL REFERENCES users(username) ON DELETE CASCADE,
    code_hash TEXT NOT NULL,
    used INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_totp_backup_codes_username ON totp_backup_codes(username);
"#,
    },
    Migration {
        version: 6,
        name: "rbac_and_session_metadata",
        sql: r#"
CREATE TABLE roles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    label TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    is_builtin INTEGER NOT NULL DEFAULT 0,
    permissions_json TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL
);

CREATE TABLE user_roles (
    username TEXT NOT NULL REFERENCES users(username) ON DELETE CASCADE,
    role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
    PRIMARY KEY (username, role_id)
);

CREATE INDEX idx_user_roles_role ON user_roles(role_id);

CREATE TABLE permission_audit (
    id TEXT PRIMARY KEY,
    at INTEGER NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    target TEXT NOT NULL,
    detail_json TEXT NOT NULL DEFAULT '{}',
    result TEXT NOT NULL CHECK (result IN ('ok', 'failed'))
);

CREATE INDEX idx_permission_audit_at ON permission_audit(at);

ALTER TABLE sessions ADD COLUMN user_agent TEXT;
ALTER TABLE sessions ADD COLUMN last_seen_at INTEGER;
"#,
    },
];
