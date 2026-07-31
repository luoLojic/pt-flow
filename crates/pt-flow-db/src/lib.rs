use std::{path::Path, time::Duration};

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use async_trait::async_trait;
use pt_flow_core::utc_now_seconds;
use rand_core::OsRng;
use serde::Serialize;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use thiserror::Error;
use time::OffsetDateTime;
use tower_sessions::{
    SessionStore,
    session::{Id, Record},
    session_store,
};

const MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

#[derive(Clone, Debug)]
pub struct Database {
    pool: SqlitePool,
}

#[derive(Clone, Debug)]
pub struct SqliteSessionStore {
    pool: SqlitePool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AdminAccount {
    pub id: i64,
    pub username: String,
    pub uses_default_password: bool,
    #[serde(skip)]
    pub auth_version: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddAttemptStatus {
    pub attempts: u8,
    pub final_failed: bool,
    pub pending_confirmation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddAttemptRecord {
    pub site_plugin_id: String,
    pub site_torrent_id: String,
    pub downloader_id: String,
    pub rule_id: String,
    pub infohash: Option<String>,
    pub attempts: u8,
    pub final_failed: bool,
    pub state: String,
    pub lease_expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ManagedTorrentRecord {
    pub downloader_id: String,
    pub infohash: String,
    pub site_plugin_id: String,
    pub site_torrent_id: String,
    pub rule_id: String,
    pub added_at: i64,
    pub first_seen_complete_at: Option<i64>,
    pub state: String,
}

#[derive(Debug, Error)]
pub enum DatabaseError {
    #[error("database filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("database migration failed: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("password hashing failed: {0}")]
    Password(String),
    #[error("managed torrent ownership conflicts with an existing active record")]
    OwnershipConflict,
}

impl Database {
    pub async fn connect(path: impl AsRef<Path>) -> Result<Self, DatabaseError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn session_store(&self) -> SqliteSessionStore {
        SqliteSessionStore {
            pool: self.pool.clone(),
        }
    }

    pub async fn ensure_admin(
        &self,
        initial_password: &str,
    ) -> Result<AdminAccount, DatabaseError> {
        if let Some(account) = self.admin_account().await? {
            return Ok(account);
        }

        let password_hash = hash_password(initial_password)?;
        let uses_default_password = initial_password == "adminadmin";
        sqlx::query(
            "INSERT OR IGNORE INTO admin (id, username, password_hash, uses_default_password, updated_at) VALUES (1, 'admin', ?, ?, ?)",
        )
        .bind(password_hash)
        .bind(uses_default_password)
        .bind(utc_now_seconds())
        .execute(&self.pool)
        .await?;

        self.admin_account()
            .await?
            .ok_or_else(|| DatabaseError::Sqlx(sqlx::Error::RowNotFound))
    }

    pub async fn verify_admin_password(
        &self,
        password: &str,
    ) -> Result<Option<AdminAccount>, DatabaseError> {
        let row = sqlx::query(
            "SELECT id, username, password_hash, uses_default_password, auth_version FROM admin WHERE id = 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let encoded: String = row.try_get("password_hash")?;
        let parsed = PasswordHash::new(&encoded)
            .map_err(|error| DatabaseError::Password(error.to_string()))?;
        if Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_err()
        {
            return Ok(None);
        }
        Ok(Some(AdminAccount {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            uses_default_password: row.try_get("uses_default_password")?,
            auth_version: row.try_get("auth_version")?,
        }))
    }

    pub async fn change_admin_password(
        &self,
        current: &str,
        replacement: &str,
    ) -> Result<bool, DatabaseError> {
        let mut transaction = self.pool.begin().await?;
        let row = sqlx::query("SELECT password_hash FROM admin WHERE id = 1")
            .fetch_optional(&mut *transaction)
            .await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let encoded: String = row.try_get("password_hash")?;
        let parsed = PasswordHash::new(&encoded)
            .map_err(|error| DatabaseError::Password(error.to_string()))?;
        if Argon2::default()
            .verify_password(current.as_bytes(), &parsed)
            .is_err()
        {
            return Ok(false);
        }
        let password_hash = hash_password(replacement)?;
        sqlx::query(
            "UPDATE admin SET password_hash = ?, uses_default_password = 0, auth_version = auth_version + 1, updated_at = ? WHERE id = 1",
        )
        .bind(password_hash)
        .bind(utc_now_seconds())
        .execute(&mut *transaction)
        .await?;
        sqlx::query("DELETE FROM session WHERE admin_id = 1")
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(true)
    }

    pub async fn admin_account(&self) -> Result<Option<AdminAccount>, DatabaseError> {
        let row = sqlx::query(
            "SELECT id, username, uses_default_password, auth_version FROM admin WHERE id = 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(AdminAccount {
                id: row.try_get("id")?,
                username: row.try_get("username")?,
                uses_default_password: row.try_get("uses_default_password")?,
                auth_version: row.try_get("auth_version")?,
            })
        })
        .transpose()
    }

    pub async fn was_site_torrent_downloaded(
        &self,
        site_plugin_id: &str,
        site_torrent_id: &str,
    ) -> Result<bool, DatabaseError> {
        let found: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM site_download_history WHERE site_plugin_id = ? AND site_torrent_id = ?)",
        )
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(found != 0)
    }

    pub async fn add_attempt_status(
        &self,
        site_plugin_id: &str,
        site_torrent_id: &str,
    ) -> Result<AddAttemptStatus, DatabaseError> {
        let row = sqlx::query(
            "SELECT attempts, final_failed, state FROM add_attempt WHERE site_plugin_id = ? AND site_torrent_id = ?",
        )
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map_or(
            AddAttemptStatus {
                attempts: 0,
                final_failed: false,
                pending_confirmation: false,
            },
            |row| AddAttemptStatus {
                attempts: row.get::<i64, _>("attempts") as u8,
                final_failed: row.get::<bool, _>("final_failed"),
                pending_confirmation: row.get::<String, _>("state") != "failed",
            },
        ))
    }

    pub async fn add_attempt_record(
        &self,
        site_plugin_id: &str,
        site_torrent_id: &str,
    ) -> Result<Option<AddAttemptRecord>, DatabaseError> {
        let row = sqlx::query(
            "SELECT site_plugin_id, site_torrent_id, downloader_id, rule_id, infohash, attempts, final_failed, state, lease_expires_at \
             FROM add_attempt WHERE site_plugin_id = ? AND site_torrent_id = ?",
        )
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| {
            Ok(AddAttemptRecord {
                site_plugin_id: row.try_get("site_plugin_id")?,
                site_torrent_id: row.try_get("site_torrent_id")?,
                downloader_id: row.try_get("downloader_id")?,
                rule_id: row.try_get("rule_id")?,
                infohash: row.try_get("infohash")?,
                attempts: row.get::<i64, _>("attempts") as u8,
                final_failed: row.try_get("final_failed")?,
                state: row.try_get("state")?,
                lease_expires_at: row.try_get("lease_expires_at")?,
            })
        })
        .transpose()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn try_claim_add(
        &self,
        site_plugin_id: &str,
        site_torrent_id: &str,
        downloader_id: &str,
        rule_id: &str,
        infohash: &str,
        lease_secs: i64,
    ) -> Result<bool, DatabaseError> {
        let now = utc_now_seconds();
        let result = sqlx::query(
            "INSERT INTO add_attempt (site_plugin_id, site_torrent_id, downloader_id, rule_id, infohash, attempts, final_failed, last_error, updated_at, state, lease_expires_at) \
             VALUES (?, ?, ?, ?, ?, 0, 0, NULL, ?, 'claimed', ?) \
             ON CONFLICT(site_plugin_id, site_torrent_id) DO UPDATE SET \
             downloader_id = excluded.downloader_id, rule_id = excluded.rule_id, infohash = excluded.infohash, \
             state = 'claimed', lease_expires_at = excluded.lease_expires_at, last_error = NULL, updated_at = excluded.updated_at \
             WHERE add_attempt.state = 'failed' AND add_attempt.final_failed = 0",
        )
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .bind(downloader_id)
        .bind(rule_id)
        .bind(infohash.to_ascii_lowercase())
        .bind(now)
        .bind(now.saturating_add(lease_secs.max(1)))
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn mark_add_pending(
        &self,
        site_plugin_id: &str,
        site_torrent_id: &str,
        reason: &str,
        retry_after_secs: i64,
    ) -> Result<(), DatabaseError> {
        let now = utc_now_seconds();
        sqlx::query(
            "UPDATE add_attempt SET state = 'pending_confirmation', last_error = ?, updated_at = ?, lease_expires_at = ? \
             WHERE site_plugin_id = ? AND site_torrent_id = ? AND state = 'claimed'",
        )
        .bind(reason)
        .bind(now)
        .bind(now.saturating_add(retry_after_secs.max(1)))
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn release_add_claim(
        &self,
        site_plugin_id: &str,
        site_torrent_id: &str,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE add_attempt SET state = 'failed', lease_expires_at = NULL, updated_at = ? \
             WHERE site_plugin_id = ? AND site_torrent_id = ? AND state = 'claimed'",
        )
        .bind(utc_now_seconds())
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn record_add_failure(
        &self,
        site_plugin_id: &str,
        site_torrent_id: &str,
        downloader_id: &str,
        rule_id: &str,
        infohash: Option<&str>,
        reason: &str,
    ) -> Result<AddAttemptStatus, DatabaseError> {
        sqlx::query(
            "INSERT INTO add_attempt (site_plugin_id, site_torrent_id, downloader_id, rule_id, infohash, attempts, final_failed, last_error, updated_at, state, lease_expires_at) \
             VALUES (?, ?, ?, ?, ?, 1, 0, ?, ?, 'failed', NULL) \
             ON CONFLICT(site_plugin_id, site_torrent_id) DO UPDATE SET \
             downloader_id = excluded.downloader_id, rule_id = excluded.rule_id, \
             infohash = COALESCE(excluded.infohash, add_attempt.infohash), \
             attempts = MIN(add_attempt.attempts + 1, 3), \
             final_failed = CASE WHEN add_attempt.attempts + 1 >= 3 THEN 1 ELSE 0 END, \
             last_error = excluded.last_error, updated_at = excluded.updated_at, state = 'failed', lease_expires_at = NULL",
        )
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .bind(downloader_id)
        .bind(rule_id)
        .bind(infohash)
        .bind(reason)
        .bind(utc_now_seconds())
        .execute(&self.pool)
        .await?;
        self.add_attempt_status(site_plugin_id, site_torrent_id)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn record_successful_add(
        &self,
        downloader_id: &str,
        infohash: &str,
        site_plugin_id: &str,
        site_torrent_id: &str,
        rule_id: &str,
        attempts: u8,
    ) -> Result<(), DatabaseError> {
        let now = utc_now_seconds();
        let mut transaction = self.pool.begin().await?;
        let result = sqlx::query(
            "INSERT INTO managed_torrent (downloader_id, infohash, site_plugin_id, site_torrent_id, rule_id, added_at, state, add_attempts, add_final_failed) \
             VALUES (?, ?, ?, ?, ?, ?, 'active', ?, 0) \
             ON CONFLICT(downloader_id, infohash) DO UPDATE SET \
             site_plugin_id = excluded.site_plugin_id, site_torrent_id = excluded.site_torrent_id, \
             rule_id = excluded.rule_id, \
             added_at = CASE WHEN managed_torrent.state = 'active' THEN managed_torrent.added_at ELSE excluded.added_at END, \
             first_seen_complete_at = CASE WHEN managed_torrent.state = 'active' THEN managed_torrent.first_seen_complete_at ELSE NULL END, \
             state = 'active', \
             add_attempts = excluded.add_attempts, add_final_failed = 0 \
             WHERE managed_torrent.state != 'active' OR (managed_torrent.site_plugin_id = excluded.site_plugin_id AND managed_torrent.site_torrent_id = excluded.site_torrent_id)",
        )
        .bind(downloader_id)
        .bind(infohash.to_ascii_lowercase())
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .bind(rule_id)
        .bind(now)
        .bind(i64::from(attempts.max(1)))
        .execute(&mut *transaction)
        .await?;
        if result.rows_affected() == 0 {
            transaction.rollback().await?;
            return Err(DatabaseError::OwnershipConflict);
        }
        sqlx::query(
            "INSERT INTO site_download_history (site_plugin_id, site_torrent_id, first_success_at) VALUES (?, ?, ?) \
             ON CONFLICT(site_plugin_id, site_torrent_id) DO NOTHING",
        )
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        sqlx::query("DELETE FROM add_attempt WHERE site_plugin_id = ? AND site_torrent_id = ?")
            .bind(site_plugin_id)
            .bind(site_torrent_id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn active_managed_torrents(
        &self,
        downloader_id: &str,
    ) -> Result<Vec<ManagedTorrentRecord>, DatabaseError> {
        let rows = sqlx::query(
            "SELECT downloader_id, infohash, site_plugin_id, site_torrent_id, rule_id, added_at, first_seen_complete_at, state \
             FROM managed_torrent WHERE downloader_id = ? AND state = 'active'",
        )
        .bind(downloader_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(managed_torrent_from_row).collect()
    }

    pub async fn active_managed_torrent(
        &self,
        downloader_id: &str,
        infohash: &str,
    ) -> Result<Option<ManagedTorrentRecord>, DatabaseError> {
        let row = sqlx::query(
            "SELECT downloader_id, infohash, site_plugin_id, site_torrent_id, rule_id, added_at, first_seen_complete_at, state \
             FROM managed_torrent WHERE downloader_id = ? AND lower(infohash) = lower(?) AND state = 'active'",
        )
        .bind(downloader_id)
        .bind(infohash)
        .fetch_optional(&self.pool)
        .await?;
        row.map(managed_torrent_from_row).transpose()
    }

    pub async fn adopt_category_torrent(
        &self,
        downloader_id: &str,
        infohash: &str,
        site_plugin_id: &str,
        site_torrent_id: &str,
        rule_id: &str,
        added_at: i64,
    ) -> Result<ManagedTorrentRecord, DatabaseError> {
        let normalized_hash = infohash.to_ascii_lowercase();
        sqlx::query(
            "INSERT INTO managed_torrent (downloader_id, infohash, site_plugin_id, site_torrent_id, rule_id, added_at, state, add_attempts, add_final_failed) \
             VALUES (?, ?, ?, ?, ?, ?, 'active', 0, 0) \
             ON CONFLICT(downloader_id, infohash) DO UPDATE SET \
             site_plugin_id = excluded.site_plugin_id, site_torrent_id = excluded.site_torrent_id, \
             rule_id = excluded.rule_id, added_at = excluded.added_at, \
             first_seen_complete_at = NULL, state = 'active', add_attempts = 0, add_final_failed = 0",
        )
        .bind(downloader_id)
        .bind(&normalized_hash)
        .bind(site_plugin_id)
        .bind(site_torrent_id)
        .bind(rule_id)
        .bind(added_at)
        .execute(&self.pool)
        .await?;

        self.active_managed_torrent(downloader_id, &normalized_hash)
            .await?
            .ok_or_else(|| DatabaseError::Sqlx(sqlx::Error::RowNotFound))
    }

    pub async fn mark_managed_complete(
        &self,
        downloader_id: &str,
        infohash: &str,
        completed_at: Option<i64>,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE managed_torrent SET first_seen_complete_at = COALESCE(first_seen_complete_at, ?) \
             WHERE downloader_id = ? AND lower(infohash) = lower(?) AND state = 'active'",
        )
        .bind(completed_at.unwrap_or_else(utc_now_seconds))
        .bind(downloader_id)
        .bind(infohash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_admin_sessions(&self, admin_id: i64) -> Result<(), DatabaseError> {
        sqlx::query("DELETE FROM session WHERE admin_id = ?")
            .bind(admin_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn mark_managed_deleted(
        &self,
        downloader_id: &str,
        infohash: &str,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE managed_torrent SET state = 'deleted' \
             WHERE downloader_id = ? AND lower(infohash) = lower(?) AND state = 'active'",
        )
        .bind(downloader_id)
        .bind(infohash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn record_delete_failure(
        &self,
        downloader_id: &str,
        infohash: &str,
        reason: &str,
    ) -> Result<u64, DatabaseError> {
        let now = utc_now_seconds();
        sqlx::query(
            "INSERT INTO delete_failure (downloader_id, infohash, failed_at, reason) VALUES (?, ?, ?, ?)",
        )
        .bind(downloader_id)
        .bind(infohash.to_ascii_lowercase())
        .bind(now)
        .bind(reason)
        .execute(&self.pool)
        .await?;
        self.delete_failure_count_since(now.saturating_sub(24 * 60 * 60))
            .await
    }

    pub async fn delete_failure_count_since(&self, since: i64) -> Result<u64, DatabaseError> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM delete_failure WHERE failed_at > ?")
                .bind(since)
                .fetch_one(&self.pool)
                .await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    pub async fn global_paused(&self) -> Result<bool, DatabaseError> {
        let value: Option<String> =
            sqlx::query_scalar("SELECT value FROM system_state WHERE key = 'global_pause'")
                .fetch_optional(&self.pool)
                .await?;
        Ok(value.as_deref() == Some("true"))
    }

    pub async fn set_global_paused(&self, paused: bool) -> Result<(), DatabaseError> {
        sqlx::query(
            "INSERT INTO system_state(key, value) VALUES ('global_pause', ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(if paused { "true" } else { "false" })
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn audit(
        &self,
        level: &str,
        module: &str,
        downloader_id: Option<&str>,
        site_id: Option<&str>,
        infohash: Option<&str>,
        message: &str,
        detail_json: Option<&str>,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "INSERT INTO audit_log (ts, level, module, downloader_id, site_id, infohash, message, detail_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(utc_now_seconds())
        .bind(level)
        .bind(module)
        .bind(downloader_id)
        .bind(site_id)
        .bind(infohash)
        .bind(message)
        .bind(detail_json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

fn managed_torrent_from_row(
    row: sqlx::sqlite::SqliteRow,
) -> Result<ManagedTorrentRecord, DatabaseError> {
    Ok(ManagedTorrentRecord {
        downloader_id: row.try_get("downloader_id")?,
        infohash: row.try_get("infohash")?,
        site_plugin_id: row.try_get("site_plugin_id")?,
        site_torrent_id: row.try_get("site_torrent_id")?,
        rule_id: row.try_get("rule_id")?,
        added_at: row.try_get("added_at")?,
        first_seen_complete_at: row.try_get("first_seen_complete_at")?,
        state: row.try_get("state")?,
    })
}

impl SqliteSessionStore {
    fn admin_id(record: &Record) -> session_store::Result<i64> {
        record
            .data
            .get("admin_id")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| session_store::Error::Encode("session has no admin_id".to_owned()))
    }

    fn encode(record: &Record) -> session_store::Result<String> {
        serde_json::to_string(&record.data)
            .map_err(|error| session_store::Error::Encode(error.to_string()))
    }

    fn backend(error: impl std::fmt::Display) -> session_store::Error {
        session_store::Error::Backend(error.to_string())
    }
}

#[async_trait]
impl SessionStore for SqliteSessionStore {
    async fn create(&self, record: &mut Record) -> session_store::Result<()> {
        let admin_id = Self::admin_id(record)?;
        let data = Self::encode(record)?;
        for _ in 0..10 {
            let result = sqlx::query(
                "INSERT OR IGNORE INTO session (id, admin_id, data_json, expires_at) VALUES (?, ?, ?, ?)",
            )
            .bind(record.id.to_string())
            .bind(admin_id)
            .bind(&data)
            .bind(record.expiry_date.unix_timestamp())
            .execute(&self.pool)
            .await
            .map_err(Self::backend)?;
            if result.rows_affected() == 1 {
                return Ok(());
            }
            record.id = Id::default();
        }
        Err(session_store::Error::Backend(
            "could not generate a unique session id".to_owned(),
        ))
    }

    async fn save(&self, record: &Record) -> session_store::Result<()> {
        let admin_id = Self::admin_id(record)?;
        let data = Self::encode(record)?;
        sqlx::query(
            "INSERT INTO session (id, admin_id, data_json, expires_at) VALUES (?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET admin_id = excluded.admin_id, data_json = excluded.data_json, expires_at = excluded.expires_at",
        )
        .bind(record.id.to_string())
        .bind(admin_id)
        .bind(data)
        .bind(record.expiry_date.unix_timestamp())
        .execute(&self.pool)
        .await
        .map_err(Self::backend)?;
        Ok(())
    }

    async fn load(&self, session_id: &Id) -> session_store::Result<Option<Record>> {
        let row = sqlx::query(
            "SELECT data_json, expires_at FROM session WHERE id = ? AND expires_at > ?",
        )
        .bind(session_id.to_string())
        .bind(OffsetDateTime::now_utc().unix_timestamp())
        .fetch_optional(&self.pool)
        .await
        .map_err(Self::backend)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let data_json: String = row.try_get("data_json").map_err(Self::backend)?;
        let expires_at: i64 = row.try_get("expires_at").map_err(Self::backend)?;
        let data = serde_json::from_str(&data_json)
            .map_err(|error| session_store::Error::Decode(error.to_string()))?;
        let expiry_date = OffsetDateTime::from_unix_timestamp(expires_at)
            .map_err(|error| session_store::Error::Decode(error.to_string()))?;
        Ok(Some(Record {
            id: *session_id,
            data,
            expiry_date,
        }))
    }

    async fn delete(&self, session_id: &Id) -> session_store::Result<()> {
        sqlx::query("DELETE FROM session WHERE id = ?")
            .bind(session_id.to_string())
            .execute(&self.pool)
            .await
            .map_err(Self::backend)?;
        Ok(())
    }
}

fn hash_password(password: &str) -> Result<String, DatabaseError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| DatabaseError::Password(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn admin_environment_value_only_applies_during_first_initialization() {
        let path = std::env::temp_dir().join(format!("pt-flow-db-{}.sqlite", std::process::id()));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();

        db.ensure_admin("first-password").await.unwrap();
        assert!(
            db.verify_admin_password("first-password")
                .await
                .unwrap()
                .is_some()
        );

        db.ensure_admin("replacement-must-not-apply").await.unwrap();
        assert!(
            db.verify_admin_password("first-password")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            db.verify_admin_password("replacement-must-not-apply")
                .await
                .unwrap()
                .is_none()
        );

        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn session_records_survive_store_recreation() {
        let path =
            std::env::temp_dir().join(format!("pt-flow-session-{}.sqlite", std::process::id()));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        db.ensure_admin("first-password").await.unwrap();
        let store = db.session_store();
        let session = tower_sessions::Session::new(None, std::sync::Arc::new(store), None);
        session.insert("admin_id", 1_i64).await.unwrap();
        session.save().await.unwrap();

        let id = session.id().unwrap();
        let recreated =
            tower_sessions::Session::new(Some(id), std::sync::Arc::new(db.session_store()), None);
        assert_eq!(recreated.get::<i64>("admin_id").await.unwrap(), Some(1));

        recreated.flush().await.unwrap();
        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn global_pause_survives_database_recreation() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-global-pause-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        assert!(!db.global_paused().await.unwrap());
        db.set_global_paused(true).await.unwrap();
        db.pool().close().await;

        let recreated = Database::connect(&path).await.unwrap();
        assert!(recreated.global_paused().await.unwrap());
        recreated.set_global_paused(false).await.unwrap();
        assert!(!recreated.global_paused().await.unwrap());
        recreated.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn category_adoption_is_active_and_does_not_create_site_history() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-category-adoption-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        let hash = "ABCDEFABCDEFABCDEFABCDEFABCDEFABCDEFABCD";

        let record = db
            .adopt_category_torrent(
                "downloader",
                hash,
                "manual-qb-category",
                "qb:abcdefabcdefabcdefabcdefabcdefabcdefabcd",
                "manual-category",
                123,
            )
            .await
            .unwrap();
        assert_eq!(record.infohash, hash.to_ascii_lowercase());
        assert_eq!(record.added_at, 123);
        assert_eq!(record.state, "active");

        let history_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM site_download_history")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(history_count, 0);

        db.mark_managed_deleted("downloader", hash).await.unwrap();
        let reactivated = db
            .adopt_category_torrent(
                "downloader",
                hash,
                "manual-qb-category",
                "qb:abcdefabcdefabcdefabcdefabcdefabcdefabcd",
                "manual-category",
                456,
            )
            .await
            .unwrap();
        assert_eq!(reactivated.added_at, 456);
        assert_eq!(reactivated.state, "active");

        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn successful_add_reactivates_existing_hash_and_keeps_history_idempotent() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-successful-add-upsert-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        let hash = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        db.record_successful_add("downloader", hash, "site", "torrent", "rule", 1)
            .await
            .unwrap();
        db.mark_managed_complete("downloader", hash, Some(123))
            .await
            .unwrap();
        let original = db
            .active_managed_torrent("downloader", hash)
            .await
            .unwrap()
            .unwrap();
        db.record_successful_add("downloader", hash, "site", "torrent", "rule-2", 2)
            .await
            .unwrap();
        let reconciled = db
            .active_managed_torrent("downloader", hash)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reconciled.added_at, original.added_at);
        assert_eq!(reconciled.first_seen_complete_at, Some(123));
        db.mark_managed_deleted("downloader", hash).await.unwrap();
        db.record_successful_add("downloader", hash, "site", "torrent", "rule-3", 3)
            .await
            .unwrap();

        let record = db
            .active_managed_torrent("downloader", hash)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.rule_id, "rule-3");
        assert_eq!(record.first_seen_complete_at, None);
        let history_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM site_download_history")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(history_count, 1);

        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn deleting_admin_sessions_invalidates_every_login() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-session-invalidation-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        db.ensure_admin("initial-password").await.unwrap();
        for id in ["session-a", "session-b"] {
            sqlx::query(
                "INSERT INTO session (id, admin_id, data_json, expires_at) VALUES (?, 1, '{}', ?)",
            )
            .bind(id)
            .bind(utc_now_seconds() + 3600)
            .execute(db.pool())
            .await
            .unwrap();
        }

        db.delete_admin_sessions(1).await.unwrap();

        let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(remaining, 0);

        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn site_torrent_submission_claim_is_atomic_across_downloaders() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-submission-claim-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        let first = db.clone();
        let second = db.clone();
        let (first, second) = tokio::join!(
            first.try_claim_add(
                "site",
                "torrent",
                "downloader-a",
                "rule-a",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                120
            ),
            second.try_claim_add(
                "site",
                "torrent",
                "downloader-b",
                "rule-b",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                120
            ),
        );
        assert_ne!(first.unwrap(), second.unwrap());
        let record = db
            .add_attempt_record("site", "torrent")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.state, "claimed");

        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn successful_add_does_not_overwrite_unrelated_active_ownership() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-ownership-guard-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        let hash = "dddddddddddddddddddddddddddddddddddddddd";
        db.record_successful_add("downloader", hash, "site-a", "torrent-a", "rule-a", 1)
            .await
            .unwrap();

        let error = db
            .record_successful_add("downloader", hash, "site-b", "torrent-b", "rule-b", 1)
            .await
            .unwrap_err();
        assert!(matches!(error, DatabaseError::OwnershipConflict));
        let record = db
            .active_managed_torrent("downloader", hash)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.site_plugin_id, "site-a");
        assert_eq!(record.site_torrent_id, "torrent-a");
        assert!(
            !db.was_site_torrent_downloaded("site-b", "torrent-b")
                .await
                .unwrap()
        );

        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn password_change_and_session_invalidation_are_atomic_and_versioned() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-password-transaction-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let db = Database::connect(&path).await.unwrap();
        let original = db.ensure_admin("initial-password").await.unwrap();
        sqlx::query(
            "INSERT INTO session (id, admin_id, data_json, expires_at) VALUES ('session', 1, '{}', ?)",
        )
        .bind(utc_now_seconds() + 3600)
        .execute(db.pool())
        .await
        .unwrap();

        assert!(
            db.change_admin_password("initial-password", "replacement-password")
                .await
                .unwrap()
        );

        let changed = db.admin_account().await.unwrap().unwrap();
        assert_eq!(changed.auth_version, original.auth_version + 1);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM session")
                .fetch_one(db.pool())
                .await
                .unwrap(),
            0
        );
        assert!(
            db.verify_admin_password("initial-password")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            db.verify_admin_password("replacement-password")
                .await
                .unwrap()
                .is_some()
        );

        db.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }
}
