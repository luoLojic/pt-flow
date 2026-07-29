PRAGMA foreign_keys = ON;

CREATE TABLE admin (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    username TEXT NOT NULL UNIQUE CHECK (username = 'admin'),
    password_hash TEXT NOT NULL,
    uses_default_password INTEGER NOT NULL DEFAULT 1 CHECK (uses_default_password IN (0, 1)),
    updated_at INTEGER NOT NULL
);

CREATE TABLE session (
    id TEXT PRIMARY KEY,
    admin_id INTEGER NOT NULL REFERENCES admin(id) ON DELETE CASCADE,
    data_json TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX session_expires_at_idx ON session(expires_at);

CREATE TABLE managed_torrent (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    downloader_id TEXT NOT NULL,
    infohash TEXT NOT NULL,
    site_plugin_id TEXT NOT NULL,
    site_torrent_id TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    added_at INTEGER NOT NULL,
    first_seen_complete_at INTEGER,
    state TEXT NOT NULL,
    add_attempts INTEGER NOT NULL DEFAULT 0 CHECK (add_attempts BETWEEN 0 AND 3),
    add_final_failed INTEGER NOT NULL DEFAULT 0 CHECK (add_final_failed IN (0, 1)),
    UNIQUE (downloader_id, infohash)
);

CREATE TABLE site_download_history (
    site_plugin_id TEXT NOT NULL,
    site_torrent_id TEXT NOT NULL,
    first_success_at INTEGER NOT NULL,
    PRIMARY KEY (site_plugin_id, site_torrent_id)
);

CREATE TABLE delete_failure (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    downloader_id TEXT NOT NULL,
    infohash TEXT NOT NULL,
    failed_at INTEGER NOT NULL,
    reason TEXT NOT NULL
);
CREATE INDEX delete_failure_window_idx ON delete_failure(failed_at);

CREATE TABLE audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts INTEGER NOT NULL,
    level TEXT NOT NULL,
    module TEXT NOT NULL,
    downloader_id TEXT,
    site_id TEXT,
    infohash TEXT,
    message TEXT NOT NULL,
    detail_json TEXT
);
CREATE INDEX audit_log_filter_idx ON audit_log(ts, level, module);

CREATE TABLE system_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

INSERT INTO system_state(key, value) VALUES ('global_pause', 'false');

