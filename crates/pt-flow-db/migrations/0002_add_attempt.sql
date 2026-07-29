CREATE TABLE add_attempt (
    site_plugin_id TEXT NOT NULL,
    site_torrent_id TEXT NOT NULL,
    downloader_id TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    infohash TEXT,
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 3),
    final_failed INTEGER NOT NULL DEFAULT 0 CHECK (final_failed IN (0, 1)),
    last_error TEXT,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (site_plugin_id, site_torrent_id)
);

