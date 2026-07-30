use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

pub const CONFIG_VERSION: u32 = 1;
pub const CONFIG_SCHEMA: &str = include_str!("../schema/config.schema.json");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    pub version: u32,
    pub system: SystemConfig,
    pub sites: Vec<SiteAccountConfig>,
    pub downloaders: Vec<DownloaderConfig>,
    pub download_rules: Vec<DownloadRuleConfig>,
    pub deletion_policies: Vec<DeletionPolicyConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            system: SystemConfig::default(),
            sites: Vec::new(),
            downloaders: Vec::new(),
            download_rules: Vec::new(),
            deletion_policies: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SystemConfig {
    pub timezone: String,
    pub auto_tasks_enabled: bool,
    pub web_bind: String,
    pub web_port: u16,
    pub reconnect_interval_secs: u64,
    pub deletion_retry_interval_secs: u64,
    pub deletion_attempt_interval_secs: u64,
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            timezone: "Asia/Shanghai".to_owned(),
            auto_tasks_enabled: false,
            web_bind: "0.0.0.0".to_owned(),
            web_port: 8087,
            reconnect_interval_secs: 180,
            deletion_retry_interval_secs: 180,
            deletion_attempt_interval_secs: 5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SiteAccountConfig {
    pub id: String,
    pub name: String,
    pub plugin_id: String,
    pub base_url: Url,
    pub enabled: bool,
    pub credentials: BTreeMap<String, String>,
    pub max_pages: u32,
    pub request_interval_secs: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DownloaderKind {
    Qbittorrent,
    Transmission,
    Rutorrent,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DownloaderConfig {
    pub id: String,
    pub name: String,
    pub kind: DownloaderKind,
    pub base_url: Url,
    pub username: String,
    pub password: String,
    pub default_path: String,
    pub free_space_threshold_bytes: u64,
    pub global_upload_limit_bytes_per_sec: Option<u64>,
    pub global_download_limit_bytes_per_sec: Option<u64>,
    pub default_torrent_upload_limit_bytes_per_sec: Option<u64>,
    pub default_torrent_download_limit_bytes_per_sec: Option<u64>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DownloadRuleConfig {
    pub id: String,
    pub name: String,
    pub downloader_id: String,
    pub site_account_id: String,
    pub enabled: bool,
    pub scan_interval_secs: u64,
    pub max_publish_age_secs: u64,
    pub min_promo_remaining_secs: u64,
    pub min_size_bytes: Option<u64>,
    pub max_size_bytes: Option<u64>,
    pub exclude_hit_and_run: bool,
    pub max_concurrent_downloads: u32,
    pub save_path: Option<String>,
    pub upload_limit_bytes_per_sec: Option<u64>,
    pub download_limit_bytes_per_sec: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DeletionPolicyConfig {
    pub id: String,
    pub downloader_id: String,
    pub enabled: bool,
    pub expression: Option<ExpressionConfig>,
    pub sort: Vec<SortConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "node", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExpressionConfig {
    Group {
        operator: GroupOperator,
        children: Vec<ExpressionConfig>,
    },
    Condition {
        field: ConditionField,
        operator: ConditionOperator,
        value: ConditionValue,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GroupOperator {
    And,
    Or,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionField {
    SeedingTime,
    Size,
    Ratio,
    IsComplete,
    UploadSpeed,
    UploadedBytes,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOperator {
    GreaterThan,
    GreaterThanOrEqual,
    LessThan,
    LessThanOrEqual,
    InsideClosedRange,
    OutsideClosedRange,
    Is,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConditionValue {
    Number { value: f64 },
    Range { min: f64, max: f64 },
    Boolean { value: bool },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    SeedingTime,
    Size,
    Ratio,
    UploadSpeed,
    UploadedBytes,
    CompletedAt,
    AddedAt,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SortConfig {
    pub field: SortField,
    pub direction: SortDirection,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("config is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("config schema validation failed:\n{0}")]
    Schema(String),
    #[error("config semantic validation failed:\n{0}")]
    Semantic(String),
    #[error("failed to write config {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

pub fn load(path: impl AsRef<Path>) -> Result<AppConfig, ConfigError> {
    let path = path.as_ref();
    let bytes = fs::read(path).map_err(|source| ConfigError::Read {
        path: path.to_owned(),
        source,
    })?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    validate_schema(&value)?;
    let config: AppConfig = serde_json::from_value(value)?;
    validate_semantics(&config)?;
    Ok(config)
}

pub fn load_or_initialize(path: impl AsRef<Path>) -> Result<AppConfig, ConfigError> {
    let path = path.as_ref();
    if path.exists() {
        load(path)
    } else {
        let config = AppConfig::default();
        write_atomic(path, &config)?;
        Ok(config)
    }
}

pub fn write_atomic(path: impl AsRef<Path>, config: &AppConfig) -> Result<(), ConfigError> {
    let value = serde_json::to_value(config)?;
    validate_schema(&value)?;
    validate_semantics(config)?;
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Write {
            path: parent.to_owned(),
            source,
        })?;
    }

    let temp_path = temporary_path(path);
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        serde_json::to_writer_pretty(&mut file, config).map_err(std::io::Error::other)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        replace_file(&temp_path, path)?;
        sync_parent(path)?;
        Ok::<_, std::io::Error>(())
    })();

    if let Err(source) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(ConfigError::Write {
            path: path.to_owned(),
            source,
        });
    }
    Ok(())
}

fn validate_schema(value: &serde_json::Value) -> Result<(), ConfigError> {
    let schema: serde_json::Value =
        serde_json::from_str(CONFIG_SCHEMA).expect("the embedded config schema must be valid JSON");
    let validator =
        jsonschema::validator_for(&schema).expect("the embedded config schema must compile");
    let errors = validator
        .iter_errors(value)
        .map(|error| {
            let path = error.instance_path().as_str();
            format!("{}: {error}", if path.is_empty() { "$" } else { path })
        })
        .collect::<Vec<_>>();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ConfigError::Schema(errors.join("\n")))
    }
}

fn validate_semantics(config: &AppConfig) -> Result<(), ConfigError> {
    let mut errors = Vec::new();
    if config.version != CONFIG_VERSION {
        errors.push(format!(
            "/version: unsupported version {}, expected {CONFIG_VERSION}",
            config.version
        ));
    }
    if !looks_like_iana_timezone(&config.system.timezone) {
        errors.push("/system/timezone: expected an IANA timezone such as Asia/Shanghai".to_owned());
    }

    let site_ids = collect_unique_ids(
        config.sites.iter().map(|site| site.id.as_str()),
        "/sites",
        &mut errors,
    );
    let downloader_ids = collect_unique_ids(
        config.downloaders.iter().map(|item| item.id.as_str()),
        "/downloaders",
        &mut errors,
    );
    collect_unique_ids(
        config.download_rules.iter().map(|rule| rule.id.as_str()),
        "/download_rules",
        &mut errors,
    );
    collect_unique_ids(
        config
            .deletion_policies
            .iter()
            .map(|policy| policy.id.as_str()),
        "/deletion_policies",
        &mut errors,
    );

    for (index, site) in config.sites.iter().enumerate() {
        validate_http_url(
            &site.base_url,
            &format!("/sites/{index}/base_url"),
            &mut errors,
        );
        if site.name.trim().is_empty() {
            errors.push(format!("/sites/{index}/name: must not be empty"));
        }
        if site.plugin_id.trim().is_empty() {
            errors.push(format!("/sites/{index}/plugin_id: must not be empty"));
        }
        if site.enabled
            && site
                .credentials
                .values()
                .all(|value| value.trim().is_empty())
        {
            errors.push(format!(
                "/sites/{index}/credentials: enabled site requires credentials"
            ));
        }
    }

    for (index, downloader) in config.downloaders.iter().enumerate() {
        validate_http_url(
            &downloader.base_url,
            &format!("/downloaders/{index}/base_url"),
            &mut errors,
        );
        if downloader.default_path.trim().is_empty() {
            errors.push(format!(
                "/downloaders/{index}/default_path: must not be empty"
            ));
        }
        if downloader.free_space_threshold_bytes == 0 {
            errors.push(format!(
                "/downloaders/{index}/free_space_threshold_bytes: must be greater than zero"
            ));
        }
    }

    for (index, rule) in config.download_rules.iter().enumerate() {
        if !downloader_ids.contains(rule.downloader_id.as_str()) {
            errors.push(format!(
                "/download_rules/{index}/downloader_id: unknown downloader id {:?}",
                rule.downloader_id
            ));
        }
        if !site_ids.contains(rule.site_account_id.as_str()) {
            errors.push(format!(
                "/download_rules/{index}/site_account_id: unknown site id {:?}",
                rule.site_account_id
            ));
        }
        if let (Some(min), Some(max)) = (rule.min_size_bytes, rule.max_size_bytes)
            && min > max
        {
            errors.push(format!(
                "/download_rules/{index}: min_size_bytes must not exceed max_size_bytes"
            ));
        }
    }

    let mut policy_downloaders = HashSet::new();
    for (index, policy) in config.deletion_policies.iter().enumerate() {
        if !downloader_ids.contains(policy.downloader_id.as_str()) {
            errors.push(format!(
                "/deletion_policies/{index}/downloader_id: unknown downloader id {:?}",
                policy.downloader_id
            ));
        }
        if policy.enabled && !policy_downloaders.insert(policy.downloader_id.as_str()) {
            errors.push(format!(
                "/deletion_policies/{index}/downloader_id: only one enabled policy is allowed per downloader"
            ));
        }
        if let Some(expression) = &policy.expression {
            validate_expression(
                expression,
                &format!("/deletion_policies/{index}/expression"),
                &mut errors,
            );
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(ConfigError::Semantic(errors.join("\n")))
    }
}

fn collect_unique_ids<'a>(
    values: impl Iterator<Item = &'a str>,
    path: &str,
    errors: &mut Vec<String>,
) -> HashSet<&'a str> {
    let mut ids = HashSet::new();
    for (index, id) in values.enumerate() {
        if id.trim().is_empty() {
            errors.push(format!("{path}/{index}/id: must not be empty"));
        } else if !ids.insert(id) {
            errors.push(format!("{path}/{index}/id: duplicate id {id:?}"));
        }
    }
    ids
}

fn validate_http_url(url: &Url, path: &str, errors: &mut Vec<String>) {
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        errors.push(format!("{path}: expected an absolute http or https URL"));
    }
}

fn validate_expression(expression: &ExpressionConfig, path: &str, errors: &mut Vec<String>) {
    match expression {
        ExpressionConfig::Group { children, .. } => {
            if children.is_empty() {
                errors.push(format!(
                    "{path}/children: group must contain at least one expression"
                ));
            }
            for (index, child) in children.iter().enumerate() {
                validate_expression(child, &format!("{path}/children/{index}"), errors);
            }
        }
        ExpressionConfig::Condition {
            field,
            operator,
            value,
        } => {
            let valid = match (field, operator, value) {
                (
                    ConditionField::IsComplete,
                    ConditionOperator::Is,
                    ConditionValue::Boolean { .. },
                ) => true,
                (ConditionField::IsComplete, _, _) => false,
                (
                    _,
                    ConditionOperator::InsideClosedRange | ConditionOperator::OutsideClosedRange,
                    ConditionValue::Range { min, max },
                ) => min.is_finite() && max.is_finite() && *min >= 0.0 && min <= max,
                (
                    _,
                    ConditionOperator::GreaterThan
                    | ConditionOperator::GreaterThanOrEqual
                    | ConditionOperator::LessThan
                    | ConditionOperator::LessThanOrEqual,
                    ConditionValue::Number { value },
                ) => value.is_finite() && *value >= 0.0,
                _ => false,
            };
            if !valid {
                errors.push(format!(
                    "{path}: condition field, operator and value are incompatible"
                ));
            }
        }
    }
}

fn looks_like_iana_timezone(value: &str) -> bool {
    let mut segments = value.split('/');
    matches!((segments.next(), segments.next(), segments.next()), (Some(a), Some(b), None) if !a.is_empty() && !b.is_empty())
}

fn temporary_path(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.json");
    path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        sequence
    ))
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let source = source
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let success = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if success == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn sync_parent(path: &Path) -> std::io::Result<()> {
    use std::fs::File;

    if let Some(parent) = path.parent() {
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

#[cfg(windows)]
fn sync_parent(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pt_flow_core::SECONDS_PER_DAY;

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("pt-flow-config-{}-{name}", std::process::id()))
    }

    #[test]
    fn default_config_round_trips_through_strict_schema() {
        let path = test_path("round-trip.json");
        write_atomic(&path, &AppConfig::default()).unwrap();
        assert_eq!(load(&path).unwrap(), AppConfig::default());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn atomic_write_replaces_an_existing_config() {
        let path = test_path("replace.json");
        write_atomic(&path, &AppConfig::default()).unwrap();
        let mut updated = AppConfig::default();
        updated.system.auto_tasks_enabled = false;
        write_atomic(&path, &updated).unwrap();
        assert_eq!(load(&path).unwrap(), updated);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn invalid_config_reports_the_exact_json_path() {
        let value = serde_json::json!({
            "version": 1,
            "system": {
                "timezone": "Asia/Shanghai",
                "auto_tasks_enabled": true,
                "web_bind": "0.0.0.0",
                "web_port": "8087",
                "reconnect_interval_secs": 180,
                "deletion_retry_interval_secs": 180,
                "deletion_attempt_interval_secs": 5
            },
            "sites": [], "downloaders": [], "download_rules": [], "deletion_policies": []
        });
        let error = validate_schema(&value).unwrap_err().to_string();
        assert!(error.contains("/system/web_port"), "{error}");
    }

    #[test]
    fn unknown_references_fail_semantic_validation() {
        let mut config = AppConfig::default();
        config.download_rules.push(DownloadRuleConfig {
            id: "rule".to_owned(),
            name: "rule".to_owned(),
            downloader_id: "missing".to_owned(),
            site_account_id: "missing".to_owned(),
            enabled: true,
            scan_interval_secs: 180,
            max_publish_age_secs: 6 * SECONDS_PER_DAY,
            min_promo_remaining_secs: SECONDS_PER_DAY,
            min_size_bytes: None,
            max_size_bytes: None,
            exclude_hit_and_run: true,
            max_concurrent_downloads: 1,
            save_path: None,
            upload_limit_bytes_per_sec: None,
            download_limit_bytes_per_sec: None,
        });
        let error = validate_semantics(&config).unwrap_err().to_string();
        assert!(error.contains("/download_rules/0/downloader_id"));
        assert!(error.contains("/download_rules/0/site_account_id"));
    }

    #[test]
    fn deletion_ranges_reject_negative_values() {
        let expression = ExpressionConfig::Condition {
            field: ConditionField::Ratio,
            operator: ConditionOperator::InsideClosedRange,
            value: ConditionValue::Range {
                min: -1.0,
                max: 1.0,
            },
        };
        let mut errors = Vec::new();
        validate_expression(&expression, "/expression", &mut errors);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn atomic_write_rejects_values_outside_schema_ranges() {
        let path = test_path("invalid-write.json");
        let mut config = AppConfig::default();
        config.system.web_port = 0;
        let error = write_atomic(&path, &config).unwrap_err().to_string();
        assert!(error.contains("/system/web_port"), "{error}");
        assert!(!path.exists());
    }
}
