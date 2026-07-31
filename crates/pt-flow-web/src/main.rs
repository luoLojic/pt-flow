use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{Response, StatusCode, header},
    response::{IntoResponse, Redirect},
    routing::{get, post},
};
use pt_flow_config::{AppConfig, ConfigError, load_or_initialize, write_atomic};
use pt_flow_db::{AdminAccount, Database};
use pt_flow_engine::{
    DeletionPreview, DownloaderRuntimeStatus, ScanReport, SearchResult, SubmissionResult,
};
use pt_flow_site::NormalizedTorrent;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    sync::{Mutex, OwnedMutexGuard, RwLock},
    time::Instant,
};
use tower_sessions::{Expiry, Session, SessionManagerLayer, cookie::SameSite};
use tracing::{error, info, warn};

const SESSION_ADMIN_ID: &str = "admin_id";
const SESSION_AUTH_VERSION: &str = "auth_version";
const SEARCH_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

#[derive(Clone)]
struct AppState {
    config: Arc<RwLock<AppConfig>>,
    config_path: PathBuf,
    config_revision: Arc<AtomicU64>,
    database: Database,
    downloader_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    site_gates: Arc<Mutex<HashMap<String, Arc<Mutex<Instant>>>>>,
    scheduled_jobs: Arc<Mutex<HashSet<String>>>,
    search_cache: Arc<Mutex<HashMap<(String, String), CachedTorrent>>>,
}

#[derive(Clone)]
struct CachedTorrent {
    torrent: NormalizedTorrent,
    expires_at: Instant,
}

impl AppState {
    async fn downloader_lock(&self, downloader_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.downloader_locks.lock().await;
        locks
            .entry(downloader_id.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn acquire_site_gate(&self, site_id: &str) -> OwnedMutexGuard<Instant> {
        let gate = {
            let mut gates = self.site_gates.lock().await;
            gates
                .entry(site_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(Instant::now())))
                .clone()
        };
        let guard = gate.lock_owned().await;
        let delay = guard.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        guard
    }

    async fn start_scheduled_job(&self, key: &str) -> bool {
        self.scheduled_jobs.lock().await.insert(key.to_owned())
    }

    async fn finish_scheduled_job(&self, key: &str) {
        self.scheduled_jobs.lock().await.remove(key);
    }

    async fn cache_search_result(&self, site_id: &str, torrent: NormalizedTorrent) {
        let now = Instant::now();
        let mut cache = self.search_cache.lock().await;
        cache.retain(|_, item| item.expires_at > now);
        cache.insert(
            (site_id.to_owned(), torrent.id.clone()),
            CachedTorrent {
                torrent,
                expires_at: now + SEARCH_CACHE_TTL,
            },
        );
    }

    async fn cached_torrent(&self, site_id: &str, torrent_id: &str) -> Option<NormalizedTorrent> {
        let now = Instant::now();
        let mut cache = self.search_cache.lock().await;
        cache.retain(|_, item| item.expires_at > now);
        cache
            .get(&(site_id.to_owned(), torrent_id.to_owned()))
            .map(|item| item.torrent.clone())
    }
}

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
struct FrontendAssets;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChangeRequest {
    current_password: String,
    new_password: String,
}

#[derive(Debug, Serialize)]
struct ConfigResponse {
    revision: u64,
    config: AppConfig,
    saved_secrets: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigUpdateRequest {
    revision: u64,
    config: AppConfig,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TorrentSearchRequest {
    site_id: String,
    rule_id: Option<String>,
    keyword: Option<String>,
    page: Option<u32>,
    page_size: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TorrentSubmitRequest {
    rule_id: String,
    torrent_id: String,
}

#[derive(Debug, Serialize)]
struct ApiErrorBody {
    error: &'static str,
    message: String,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn unauthorized() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: "unauthorized",
            message: "登录状态已失效".to_owned(),
        }
    }

    fn internal(error: impl std::fmt::Display) -> Self {
        error!(%error, "request failed");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            message: "服务暂时无法处理请求".to_owned(),
        }
    }

    fn unprocessable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "invalid_config",
            message: message.into(),
        }
    }

    fn conflict() -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code: "config_conflict",
            message: "配置已被其他页面更新，请刷新后重试".to_owned(),
        }
    }

    fn operation(error: impl std::fmt::Display) -> Self {
        warn!(%error, "operation failed");
        Self {
            status: StatusCode::BAD_GATEWAY,
            code: "operation_failed",
            message: error.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: self.code,
                message: self.message,
            }),
        )
            .into_response()
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pt_flow=info,pt_flow_web=info".into()),
        )
        .init();

    let args = std::env::args().collect::<Vec<_>>();
    if args.get(1).map(String::as_str) == Some("--check-config") {
        let path = args
            .get(2)
            .context("usage: pt-flow-web --check-config <path>")?;
        pt_flow_config::load(path).context("configuration is invalid")?;
        println!("configuration is valid: {path}");
        return Ok(());
    }

    let data_dir = if args.get(1).map(String::as_str) == Some("--data-dir") {
        args.get(2)
            .map(PathBuf::from)
            .context("usage: pt-flow-web --data-dir <path>")?
    } else {
        std::env::var_os("PT_FLOW_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data"))
    };
    let config_path = data_dir.join("config.json");

    // Configuration is intentionally loaded before binding the listener.
    let config = load_or_initialize(&config_path)
        .with_context(|| format!("failed to load {}", config_path.display()))?;
    let database = Database::connect(data_dir.join("pt-flow.db")).await?;
    if database.admin_account().await?.is_none() {
        let initial_password =
            std::env::var("PT_FLOW_ADMIN_PASSWORD").unwrap_or_else(|_| "adminadmin".to_owned());
        validate_initial_password(&initial_password)?;
        database.ensure_admin(&initial_password).await?;
    }

    let address = format!("{}:{}", config.system.web_bind, config.system.web_port);
    let state = AppState {
        config: Arc::new(RwLock::new(config)),
        config_path,
        config_revision: Arc::new(AtomicU64::new(1)),
        database,
        downloader_locks: Arc::new(Mutex::new(HashMap::new())),
        site_gates: Arc::new(Mutex::new(HashMap::new())),
        scheduled_jobs: Arc::new(Mutex::new(HashSet::new())),
        search_cache: Arc::new(Mutex::new(HashMap::new())),
    };
    tokio::spawn(run_scheduler(state.clone()));
    let app = router(state);
    let listener = tokio::net::TcpListener::bind(&address)
        .await
        .with_context(|| format!("failed to bind {address}"))?;
    info!(%address, data_dir = %data_dir.display(), "pt-flow started");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

fn router(state: AppState) -> Router {
    let session_layer = SessionManagerLayer::new(state.database.session_store())
        .with_name("pt-flow-session")
        .with_http_only(true)
        .with_same_site(SameSite::Strict)
        .with_secure(false)
        .with_expiry(Expiry::OnInactivity(time::Duration::days(7)));

    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
        .route("/api/v1/auth/password", post(change_password))
        .route("/api/v1/system/status", get(system_status))
        .route("/api/v1/system/resume", post(resume_automatic_tasks))
        .route("/api/v1/config", get(get_config).put(update_config))
        .route("/api/v1/downloaders/status", get(downloader_statuses))
        .route("/api/v1/downloaders/{id}/test", post(test_downloader))
        .route("/api/v1/sites/{id}/test", post(test_site))
        .route("/api/v1/torrents/search", post(search_torrents))
        .route("/api/v1/torrents/submit", post(submit_torrent))
        .route("/api/v1/rules/{id}/scan", post(scan_rule_now))
        .route(
            "/api/v1/deletion-policies/{id}/preview",
            get(preview_deletion_policy),
        )
        .fallback(static_asset)
        .with_state(state)
        .layer(session_layer)
}

async fn downloader_statuses(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<Vec<DownloaderRuntimeStatus>>, ApiError> {
    require_admin(&state, &session).await?;
    let config = state.config.read().await.clone();
    let mut statuses = Vec::with_capacity(config.downloaders.len());
    statuses.resize_with(config.downloaders.len(), || None);
    let mut jobs = tokio::task::JoinSet::new();
    for (index, configured) in config.downloaders.iter().enumerate() {
        if !configured.enabled {
            statuses[index] = Some(DownloaderRuntimeStatus {
                id: configured.id.clone(),
                connected: false,
                version: None,
                uploaded_bytes: None,
                free_space_bytes: None,
                error: Some("下载器已停用".to_owned()),
            });
            continue;
        }
        let task_config = config.clone();
        let downloader_id = configured.id.clone();
        jobs.spawn(async move {
            let status = match tokio::time::timeout(
                std::time::Duration::from_secs(45),
                pt_flow_engine::downloader_status(&task_config, &downloader_id),
            )
            .await
            {
                Ok(Ok(status)) => status,
                Ok(Err(error)) => DownloaderRuntimeStatus {
                    id: downloader_id.clone(),
                    connected: false,
                    version: None,
                    uploaded_bytes: None,
                    free_space_bytes: None,
                    error: Some(format!("{error:#}")),
                },
                Err(_) => DownloaderRuntimeStatus {
                    id: downloader_id.clone(),
                    connected: false,
                    version: None,
                    uploaded_bytes: None,
                    free_space_bytes: None,
                    error: Some("连接测试超过 45 秒".to_owned()),
                },
            };
            (index, status)
        });
    }
    while let Some(result) = jobs.join_next().await {
        if let Ok((index, status)) = result {
            statuses[index] = Some(status);
        }
    }
    Ok(Json(statuses.into_iter().flatten().collect()))
}

async fn test_downloader(
    State(state): State<AppState>,
    session: Session,
    Path(downloader_id): Path<String>,
) -> Result<Json<DownloaderRuntimeStatus>, ApiError> {
    require_admin(&state, &session).await?;
    let config = state.config.read().await.clone();
    pt_flow_engine::downloader_status(&config, &downloader_id)
        .await
        .map(Json)
        .map_err(ApiError::operation)
}

async fn test_site(
    State(state): State<AppState>,
    session: Session,
    Path(site_id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &session).await?;
    let config = state.config.read().await.clone();
    let interval = config
        .sites
        .iter()
        .find(|site| site.id == site_id)
        .map(|site| site.request_interval_secs)
        .unwrap_or(0);
    let mut site_gate = state.acquire_site_gate(&site_id).await;
    let result = pt_flow_engine::test_site_connection(&config, &site_id).await;
    defer_site_gate(&mut site_gate, interval);
    result
        .map(|()| Json(json!({ "connected": true })))
        .map_err(ApiError::operation)
}

async fn search_torrents(
    State(state): State<AppState>,
    session: Session,
    Json(input): Json<TorrentSearchRequest>,
) -> Result<Json<SearchResult>, ApiError> {
    require_admin(&state, &session).await?;
    let config = state.config.read().await.clone();
    let interval = config
        .sites
        .iter()
        .find(|site| site.id == input.site_id)
        .map(|site| site.request_interval_secs)
        .unwrap_or(0);
    let mut site_gate = state.acquire_site_gate(&input.site_id).await;
    let result = pt_flow_engine::search_torrents(
        &config,
        &state.database,
        &input.site_id,
        input.rule_id.as_deref(),
        input.keyword.as_deref(),
        input.page.unwrap_or(1).max(1),
        input.page_size.unwrap_or(50).clamp(1, 100),
    )
    .await;
    defer_site_gate(&mut site_gate, interval);
    let result = result.map_err(ApiError::operation)?;
    for evaluated in &result.torrents {
        state
            .cache_search_result(&input.site_id, evaluated.torrent.clone())
            .await;
    }
    Ok(Json(result))
}

async fn submit_torrent(
    State(state): State<AppState>,
    session: Session,
    Json(input): Json<TorrentSubmitRequest>,
) -> Result<Json<SubmissionResult>, ApiError> {
    require_admin(&state, &session).await?;
    let expected_revision = state.config_revision.load(Ordering::Acquire);
    let config = state.config.read().await.clone();
    let downloader_id = config
        .download_rules
        .iter()
        .find(|rule| rule.id == input.rule_id)
        .map(|rule| rule.downloader_id.clone())
        .ok_or_else(|| ApiError::operation("自动下载规则不存在"))?;
    let site_id = config
        .download_rules
        .iter()
        .find(|rule| rule.id == input.rule_id)
        .map(|rule| rule.site_account_id.clone())
        .ok_or_else(|| ApiError::operation("自动下载规则不存在"))?;
    let torrent = state
        .cached_torrent(&site_id, &input.torrent_id)
        .await
        .ok_or_else(|| ApiError::unprocessable("检索结果已过期，请重新检索后提交"))?;
    let interval = config
        .sites
        .iter()
        .find(|site| site.id == site_id)
        .map(|site| site.request_interval_secs)
        .unwrap_or(0);
    let _flow = state
        .downloader_lock(&downloader_id)
        .await
        .lock_owned()
        .await;
    let mut site_gate = state.acquire_site_gate(&site_id).await;
    let revision = state.config_revision.clone();
    let guard: pt_flow_engine::FlowGuard =
        Arc::new(move || revision.load(Ordering::Acquire) == expected_revision);
    let result = pt_flow_engine::submit_torrent_guarded(
        &config,
        &state.database,
        &input.rule_id,
        torrent,
        &guard,
    )
    .await;
    defer_site_gate(&mut site_gate, interval);
    result.map(Json).map_err(ApiError::operation)
}

async fn scan_rule_now(
    State(state): State<AppState>,
    session: Session,
    Path(rule_id): Path<String>,
) -> Result<Json<ScanReport>, ApiError> {
    require_admin(&state, &session).await?;
    let expected_revision = state.config_revision.load(Ordering::Acquire);
    let config = state.config.read().await.clone();
    let downloader_id = config
        .download_rules
        .iter()
        .find(|rule| rule.id == rule_id)
        .map(|rule| rule.downloader_id.clone())
        .ok_or_else(|| ApiError::operation("自动下载规则不存在"))?;
    let site_id = config
        .download_rules
        .iter()
        .find(|rule| rule.id == rule_id)
        .map(|rule| rule.site_account_id.clone())
        .ok_or_else(|| ApiError::operation("自动下载规则不存在"))?;
    let interval = config
        .sites
        .iter()
        .find(|site| site.id == site_id)
        .map(|site| site.request_interval_secs)
        .unwrap_or(0);
    let _flow = state
        .downloader_lock(&downloader_id)
        .await
        .lock_owned()
        .await;
    let mut site_gate = state.acquire_site_gate(&site_id).await;
    let revision = state.config_revision.clone();
    let guard: pt_flow_engine::FlowGuard =
        Arc::new(move || revision.load(Ordering::Acquire) == expected_revision);
    let result =
        pt_flow_engine::scan_rule_guarded(&config, &state.database, &rule_id, &guard).await;
    defer_site_gate(&mut site_gate, interval);
    result.map(Json).map_err(ApiError::operation)
}

async fn preview_deletion_policy(
    State(state): State<AppState>,
    session: Session,
    Path(policy_id): Path<String>,
) -> Result<Json<DeletionPreview>, ApiError> {
    require_admin(&state, &session).await?;
    let config = state.config.read().await.clone();
    let downloader_id = config
        .deletion_policies
        .iter()
        .find(|policy| policy.id == policy_id)
        .map(|policy| policy.downloader_id.clone())
        .ok_or_else(|| ApiError::operation("删除策略不存在"))?;
    let _flow = state
        .downloader_lock(&downloader_id)
        .await
        .lock_owned()
        .await;
    pt_flow_engine::preview_deletion(&config, &state.database, &policy_id)
        .await
        .map(Json)
        .map_err(ApiError::operation)
}

async fn run_scheduler(state: AppState) {
    let mut scan_due = HashMap::<String, Instant>::new();
    let mut reclaim_due = HashMap::<String, Instant>::new();
    let mut sync_due = HashMap::<String, Instant>::new();
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(10));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let config = state.config.read().await.clone();
        if !config.system.auto_tasks_enabled {
            continue;
        }
        let global_paused = match state.database.global_paused().await {
            Ok(paused) => paused,
            Err(error) => {
                error!(%error, "failed to read global pause state");
                continue;
            }
        };
        let now = Instant::now();
        sync_due.retain(|id, _| {
            config
                .downloaders
                .iter()
                .any(|downloader| downloader.id == *id && downloader.enabled)
        });
        for downloader in config
            .downloaders
            .iter()
            .filter(|downloader| downloader.enabled)
        {
            if !scheduler_deadline_reached(
                &mut sync_due,
                &downloader.id,
                now,
                std::time::Duration::from_secs(config.system.reconnect_interval_secs.max(1)),
            ) {
                continue;
            }
            let key = format!("sync:{}", downloader.id);
            if !state.start_scheduled_job(&key).await {
                continue;
            }
            let task_state = state.clone();
            let downloader_id = downloader.id.clone();
            tokio::spawn(async move {
                run_scheduled_sync(task_state.clone(), downloader_id).await;
                task_state.finish_scheduled_job(&key).await;
            });
        }
        if global_paused {
            continue;
        }
        reclaim_due.retain(|id, _| {
            config
                .deletion_policies
                .iter()
                .any(|policy| policy.downloader_id == *id && policy.enabled)
        });
        for policy in config
            .deletion_policies
            .iter()
            .filter(|policy| policy.enabled)
        {
            if !scheduler_deadline_reached(
                &mut reclaim_due,
                &policy.downloader_id,
                now,
                std::time::Duration::from_secs(config.system.deletion_retry_interval_secs.max(1)),
            ) {
                continue;
            }
            let task_state = state.clone();
            let downloader_id = policy.downloader_id.clone();
            let key = format!("reclaim:{downloader_id}");
            if !state.start_scheduled_job(&key).await {
                continue;
            }
            tokio::spawn(async move {
                run_scheduled_reclaim(task_state.clone(), downloader_id).await;
                task_state.finish_scheduled_job(&key).await;
            });
        }

        if state.database.global_paused().await.unwrap_or(true) {
            continue;
        }
        scan_due.retain(|id, _| {
            config
                .download_rules
                .iter()
                .any(|rule| rule.id == *id && rule.enabled)
        });
        for rule in config.download_rules.iter().filter(|rule| rule.enabled) {
            if state.database.global_paused().await.unwrap_or(true) {
                break;
            }
            if !scheduler_deadline_reached(
                &mut scan_due,
                &rule.id,
                now,
                std::time::Duration::from_secs(rule.scan_interval_secs.max(1)),
            ) {
                continue;
            }
            let task_state = state.clone();
            let rule_id = rule.id.clone();
            let key = format!("scan:{rule_id}");
            if !state.start_scheduled_job(&key).await {
                continue;
            }
            tokio::spawn(async move {
                run_scheduled_scan(task_state.clone(), rule_id).await;
                task_state.finish_scheduled_job(&key).await;
            });
        }
    }
}

async fn run_scheduled_reclaim(state: AppState, downloader_id: String) {
    let lock = state.downloader_lock(&downloader_id).await;
    let _flow = lock.lock_owned().await;
    let expected_revision = state.config_revision.load(Ordering::Acquire);
    let current_config = state.config.read().await.clone();
    if !automatic_reclaim_enabled(&current_config, &downloader_id) {
        return;
    }
    let revision = state.config_revision.clone();
    let guard: pt_flow_engine::FlowGuard =
        Arc::new(move || revision.load(Ordering::Acquire) == expected_revision);
    match pt_flow_engine::reclaim_downloader_guarded(
        &current_config,
        &state.database,
        &downloader_id,
        &guard,
    )
    .await
    {
        Ok(report) => {
            info!(downloader_id = %report.downloader_id, state = ?report.state, free_space_bytes = report.free_space_bytes, threshold_bytes = report.threshold_bytes, candidates = report.candidate_count, deleted = report.deleted, failed = report.failed, "space reclaim check completed");
        }
        Err(error) => {
            error!(%downloader_id, %error, "space reclaim check failed");
            let detail = json!({ "error": format!("{error:#}") }).to_string();
            let _ = state
                .database
                .audit(
                    "error",
                    "reclaim",
                    Some(&downloader_id),
                    None,
                    None,
                    "磁盘空间回收检查失败",
                    Some(&detail),
                )
                .await;
        }
    }
}

async fn run_scheduled_scan(state: AppState, rule_id: String) {
    let current_config = state.config.read().await.clone();
    let Some(rule) = current_config
        .download_rules
        .iter()
        .find(|rule| rule.id == rule_id)
        .cloned()
    else {
        return;
    };
    let lock = state.downloader_lock(&rule.downloader_id).await;
    let _flow = lock.lock_owned().await;
    let expected_revision = state.config_revision.load(Ordering::Acquire);
    let current_config = state.config.read().await.clone();
    if !automatic_scan_enabled(&current_config, &rule_id)
        || state.database.global_paused().await.unwrap_or(true)
    {
        return;
    }
    let interval = current_config
        .sites
        .iter()
        .find(|site| site.id == rule.site_account_id)
        .map(|site| site.request_interval_secs)
        .unwrap_or(0);
    let mut site_gate = state.acquire_site_gate(&rule.site_account_id).await;
    let revision = state.config_revision.clone();
    let guard: pt_flow_engine::FlowGuard =
        Arc::new(move || revision.load(Ordering::Acquire) == expected_revision);
    let result =
        pt_flow_engine::scan_rule_guarded(&current_config, &state.database, &rule_id, &guard).await;
    defer_site_gate(&mut site_gate, interval);
    match result {
        Ok(report) => {
            info!(%rule_id, inspected = report.inspected, eligible = report.eligible, added = report.added, skipped = report.skipped, failed = report.failed, skip_reason = ?report.skip_reason, "automatic scan completed");
            let detail = json!({
                "rule_id": rule_id,
                "inspected": report.inspected,
                "eligible": report.eligible,
                "added": report.added,
                "skipped": report.skipped,
                "failed": report.failed,
                "skip_reason": report.skip_reason,
            })
            .to_string();
            let _ = state
                .database
                .audit(
                    "info",
                    "scheduler",
                    Some(&rule.downloader_id),
                    Some(&rule.site_account_id),
                    None,
                    "自动扫描完成",
                    Some(&detail),
                )
                .await;
        }
        Err(error) => {
            error!(%rule_id, %error, "automatic scan failed");
            let detail = json!({ "rule_id": rule_id, "error": format!("{error:#}") }).to_string();
            let _ = state
                .database
                .audit(
                    "error",
                    "scheduler",
                    Some(&rule.downloader_id),
                    Some(&rule.site_account_id),
                    None,
                    "自动扫描失败",
                    Some(&detail),
                )
                .await;
        }
    }
}

async fn run_scheduled_sync(state: AppState, downloader_id: String) {
    let lock = state.downloader_lock(&downloader_id).await;
    let _flow = lock.lock_owned().await;
    let config = state.config.read().await.clone();
    match pt_flow_engine::sync_downloader_state(&config, &state.database, &downloader_id).await {
        Ok(count) => info!(%downloader_id, managed_count = count, "downloader state synchronized"),
        Err(error) => warn!(%downloader_id, %error, "downloader state synchronization failed"),
    }
}

fn scheduler_deadline_reached(
    due: &mut HashMap<String, Instant>,
    id: &str,
    now: Instant,
    interval: std::time::Duration,
) -> bool {
    match due.get(id) {
        None => {
            due.insert(id.to_owned(), now + interval);
            false
        }
        Some(deadline) if *deadline > now => false,
        Some(_) => {
            due.insert(id.to_owned(), now + interval);
            true
        }
    }
}

fn defer_site_gate(gate: &mut OwnedMutexGuard<Instant>, interval_secs: u64) {
    **gate = Instant::now() + std::time::Duration::from_secs(interval_secs);
}

fn automatic_scan_enabled(config: &AppConfig, rule_id: &str) -> bool {
    config.system.auto_tasks_enabled
        && config
            .download_rules
            .iter()
            .any(|rule| rule.id == rule_id && rule.enabled)
}

fn automatic_reclaim_enabled(config: &AppConfig, downloader_id: &str) -> bool {
    config.system.auto_tasks_enabled
        && config
            .deletion_policies
            .iter()
            .any(|policy| policy.downloader_id == downloader_id && policy.enabled)
}

async fn get_config(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<ConfigResponse>, ApiError> {
    require_admin(&state, &session).await?;
    let config = state.config.read().await;
    let (config, saved_secrets) = redact_config(&config);
    Ok(Json(ConfigResponse {
        revision: state.config_revision.load(Ordering::Acquire),
        config,
        saved_secrets: saved_secrets.into_iter().collect(),
    }))
}

async fn update_config(
    State(state): State<AppState>,
    session: Session,
    Json(input): Json<ConfigUpdateRequest>,
) -> Result<Json<ConfigResponse>, ApiError> {
    require_admin(&state, &session).await?;
    let mut current = state.config.write().await;
    if input.revision != state.config_revision.load(Ordering::Acquire) {
        return Err(ApiError::conflict());
    }

    let merged = merge_saved_secrets(input.config, &current);
    write_atomic(&state.config_path, &merged).map_err(config_write_error)?;
    *current = merged;
    let revision = state.config_revision.fetch_add(1, Ordering::AcqRel) + 1;
    let (config, saved_secrets) = redact_config(&current);
    Ok(Json(ConfigResponse {
        revision,
        config,
        saved_secrets: saved_secrets.into_iter().collect(),
    }))
}

fn config_write_error(error: ConfigError) -> ApiError {
    match error {
        ConfigError::Schema(message) | ConfigError::Semantic(message) => {
            ApiError::unprocessable(message)
        }
        other => ApiError::internal(other),
    }
}

fn redact_config(config: &AppConfig) -> (AppConfig, BTreeSet<String>) {
    let mut redacted = config.clone();
    let mut saved = BTreeSet::new();
    for site in &mut redacted.sites {
        for (key, value) in &mut site.credentials {
            if !value.is_empty() {
                saved.insert(format!("/sites/{}/credentials/{key}", site.id));
                value.clear();
            }
        }
    }
    for downloader in &mut redacted.downloaders {
        if !downloader.password.is_empty() {
            saved.insert(format!("/downloaders/{}/password", downloader.id));
            downloader.password.clear();
        }
    }
    (redacted, saved)
}

fn merge_saved_secrets(mut incoming: AppConfig, current: &AppConfig) -> AppConfig {
    for site in &mut incoming.sites {
        let Some(saved_site) = current.sites.iter().find(|saved| saved.id == site.id) else {
            continue;
        };
        for (key, value) in &mut site.credentials {
            if value.is_empty()
                && let Some(saved) = saved_site.credentials.get(key)
            {
                value.clone_from(saved);
            }
        }
    }
    for downloader in &mut incoming.downloaders {
        if downloader.password.is_empty()
            && let Some(saved) = current
                .downloaders
                .iter()
                .find(|saved| saved.id == downloader.id)
        {
            downloader.password.clone_from(&saved.password);
        }
    }
    incoming
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

async fn login(
    State(state): State<AppState>,
    session: Session,
    Json(input): Json<LoginRequest>,
) -> Result<Json<AdminAccount>, ApiError> {
    if input.username != "admin" {
        return Err(ApiError::unauthorized());
    }
    let account = state
        .database
        .verify_admin_password(&input.password)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(ApiError::unauthorized)?;
    session.cycle_id().await.map_err(ApiError::internal)?;
    session
        .insert(SESSION_ADMIN_ID, account.id)
        .await
        .map_err(ApiError::internal)?;
    session
        .insert(SESSION_AUTH_VERSION, account.auth_version)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(account))
}

async fn logout(session: Session) -> Result<StatusCode, ApiError> {
    session.flush().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<AdminAccount>, ApiError> {
    require_admin(&state, &session).await?;
    state
        .database
        .admin_account()
        .await
        .map_err(ApiError::internal)?
        .map(Json)
        .ok_or_else(ApiError::unauthorized)
}

async fn change_password(
    State(state): State<AppState>,
    session: Session,
    Json(input): Json<PasswordChangeRequest>,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, &session).await?;
    if input.new_password.len() < 8 || input.new_password.len() > 256 {
        return Err(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "invalid_password",
            message: "新密码长度必须为 8 到 256 个字符".to_owned(),
        });
    }
    let changed = state
        .database
        .change_admin_password(&input.current_password, &input.new_password)
        .await
        .map_err(ApiError::internal)?;
    if !changed {
        return Err(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "current_password_invalid",
            message: "当前密码不正确".to_owned(),
        });
    }
    session.flush().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn system_status(
    State(state): State<AppState>,
    session: Session,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &session).await?;
    let config = state.config.read().await;
    let global_pause = state
        .database
        .global_paused()
        .await
        .map_err(ApiError::internal)?;
    let delete_failures_24h = state
        .database
        .delete_failure_count_since(pt_flow_core::utc_now_seconds() - 24 * 60 * 60)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "global_pause": global_pause,
        "delete_failures_24h": delete_failures_24h,
        "auto_tasks_enabled": config.system.auto_tasks_enabled,
        "timezone": config.system.timezone,
        "site_count": config.sites.len(),
        "downloader_count": config.downloaders.len(),
        "rule_count": config.download_rules.len()
    })))
}

async fn resume_automatic_tasks(
    State(state): State<AppState>,
    session: Session,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, &session).await?;
    state
        .database
        .set_global_paused(false)
        .await
        .map_err(ApiError::internal)?;
    state
        .database
        .audit(
            "info",
            "system",
            None,
            None,
            None,
            "管理员已手工恢复所有自动任务",
            None,
        )
        .await
        .map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn require_admin(state: &AppState, session: &Session) -> Result<i64, ApiError> {
    let admin_id = session
        .get::<i64>(SESSION_ADMIN_ID)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(ApiError::unauthorized)?;
    let auth_version = session
        .get::<i64>(SESSION_AUTH_VERSION)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(ApiError::unauthorized)?;
    let current = state
        .database
        .admin_account()
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(ApiError::unauthorized)?;
    if current.id != admin_id || current.auth_version != auth_version {
        return Err(ApiError::unauthorized());
    }
    Ok(admin_id)
}

async fn static_asset(uri: axum::http::Uri) -> impl IntoResponse {
    let requested = uri.path().trim_start_matches('/');
    if requested.starts_with("api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = if requested.is_empty() {
        "index.html"
    } else {
        requested
    };
    if let Some(asset) = FrontendAssets::get(path) {
        return embedded_response(path, asset.data.into_owned());
    }
    if let Some(index) = FrontendAssets::get("index.html") {
        return embedded_response("index.html", index.data.into_owned());
    }
    Redirect::temporary("/api/v1/health").into_response()
}

fn embedded_response(path: &str, bytes: Vec<u8>) -> axum::response::Response {
    let content_type = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(bytes))
        .expect("static response must be valid")
}

fn validate_initial_password(password: &str) -> Result<()> {
    anyhow::ensure!(
        (8..=256).contains(&password.len()),
        "PT_FLOW_ADMIN_PASSWORD must contain 8 to 256 characters"
    );
    Ok(())
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        error!(%error, "failed to listen for shutdown signal");
    }
    info!("shutdown requested");
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pt_flow_config::{DownloaderConfig, DownloaderKind, SiteAccountConfig};
    use pt_flow_site::PromoKind;
    use url::Url;

    use super::*;

    #[test]
    fn scheduler_waits_one_interval_before_first_automatic_run() {
        let mut due = HashMap::new();
        let now = Instant::now();
        let interval = std::time::Duration::from_secs(180);
        assert!(!scheduler_deadline_reached(&mut due, "rule", now, interval));
        assert!(!scheduler_deadline_reached(
            &mut due,
            "rule",
            now + std::time::Duration::from_secs(179),
            interval
        ));
        assert!(scheduler_deadline_reached(
            &mut due,
            "rule",
            now + interval,
            interval
        ));
    }

    #[test]
    fn automatic_scan_recheck_honors_latest_total_and_rule_switches() {
        let mut config = AppConfig::default();
        config
            .download_rules
            .push(pt_flow_config::DownloadRuleConfig {
                id: "rule".to_owned(),
                name: "rule".to_owned(),
                downloader_id: "downloader-1".to_owned(),
                site_account_id: "site-1".to_owned(),
                enabled: true,
                scan_interval_secs: 180,
                max_publish_age_secs: 24 * 60 * 60,
                min_promo_remaining_secs: 60 * 60,
                min_size_bytes: None,
                max_size_bytes: None,
                exclude_hit_and_run: true,
                max_concurrent_downloads: 1,
                save_path: None,
                upload_limit_bytes_per_sec: None,
                download_limit_bytes_per_sec: None,
            });
        assert!(!automatic_scan_enabled(&config, "rule"));
        config.system.auto_tasks_enabled = true;
        assert!(automatic_scan_enabled(&config, "rule"));
        config.download_rules[0].enabled = false;
        assert!(!automatic_scan_enabled(&config, "rule"));
    }

    #[test]
    fn automatic_reclaim_recheck_honors_latest_total_and_policy_switches() {
        let mut config = AppConfig::default();
        config
            .deletion_policies
            .push(pt_flow_config::DeletionPolicyConfig {
                id: "policy".to_owned(),
                downloader_id: "downloader-1".to_owned(),
                enabled: true,
                expression: None,
                sort: Vec::new(),
            });
        assert!(!automatic_reclaim_enabled(&config, "downloader-1"));
        config.system.auto_tasks_enabled = true;
        assert!(automatic_reclaim_enabled(&config, "downloader-1"));
        config.deletion_policies[0].enabled = false;
        assert!(!automatic_reclaim_enabled(&config, "downloader-1"));
    }

    #[test]
    fn config_response_redacts_all_saved_credentials() {
        let mut config = AppConfig::default();
        config.sites.push(site("secret-token"));
        config.downloaders.push(downloader("secret-password"));

        let (redacted, paths) = redact_config(&config);
        assert_eq!(redacted.sites[0].credentials["token"], "");
        assert_eq!(redacted.downloaders[0].password, "");
        assert!(paths.contains("/sites/site-1/credentials/token"));
        assert!(paths.contains("/downloaders/downloader-1/password"));
    }

    #[test]
    fn blank_incoming_credentials_preserve_saved_values() {
        let mut current = AppConfig::default();
        current.sites.push(site("secret-token"));
        current.downloaders.push(downloader("secret-password"));
        let (redacted, _) = redact_config(&current);

        let merged = merge_saved_secrets(redacted, &current);
        assert_eq!(merged.sites[0].credentials["token"], "secret-token");
        assert_eq!(merged.downloaders[0].password, "secret-password");
    }

    #[tokio::test]
    async fn downloader_locks_isolate_independent_instances() {
        let path =
            std::env::temp_dir().join(format!("pt-flow-web-locks-{}.sqlite", std::process::id()));
        let _ = tokio::fs::remove_file(&path).await;
        let database = Database::connect(&path).await.unwrap();
        let state = AppState {
            config: Arc::new(RwLock::new(AppConfig::default())),
            config_path: path.with_extension("json"),
            config_revision: Arc::new(AtomicU64::new(1)),
            database: database.clone(),
            downloader_locks: Arc::new(Mutex::new(HashMap::new())),
            site_gates: Arc::new(Mutex::new(HashMap::new())),
            scheduled_jobs: Arc::new(Mutex::new(HashSet::new())),
            search_cache: Arc::new(Mutex::new(HashMap::new())),
        };

        let first = state.downloader_lock("first").await;
        let _first_guard = first.clone().lock_owned().await;
        assert!(first.try_lock_owned().is_err());
        assert!(
            state
                .downloader_lock("second")
                .await
                .try_lock_owned()
                .is_ok()
        );

        database.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    #[tokio::test]
    async fn downloader_lock_contention_queues_instead_of_dropping_work() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-web-lock-queue-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let database = Database::connect(&path).await.unwrap();
        let state = test_state(&path, database.clone());
        let lock = state.downloader_lock("shared").await;
        let first = lock.clone().lock_owned().await;
        let queued = tokio::spawn(async move {
            let _second = lock.lock_owned().await;
            true
        });

        tokio::task::yield_now().await;
        assert!(!queued.is_finished());
        drop(first);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), queued)
                .await
                .unwrap()
                .unwrap()
        );

        close_test_state(database, path).await;
    }

    #[tokio::test]
    async fn site_gate_serializes_accounts_and_enforces_the_deferred_interval() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-web-site-gate-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let database = Database::connect(&path).await.unwrap();
        let state = test_state(&path, database.clone());
        let mut first = state.acquire_site_gate("site").await;
        defer_site_gate(&mut first, 1);
        drop(first);
        let started = Instant::now();

        let _second = state.acquire_site_gate("site").await;

        assert!(started.elapsed() >= std::time::Duration::from_millis(900));
        close_test_state(database, path).await;
    }

    #[tokio::test]
    async fn search_cache_returns_server_canonical_data_and_rejects_expired_entries() {
        let path = std::env::temp_dir().join(format!(
            "pt-flow-web-search-cache-{}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        let database = Database::connect(&path).await.unwrap();
        let state = test_state(&path, database.clone());
        let canonical = NormalizedTorrent {
            id: "torrent-1".to_owned(),
            title: "server title".to_owned(),
            subtitle: None,
            size_bytes: Some(123),
            published_at: Some(456),
            promo: PromoKind::Free,
            promo_ends_at: None,
            hit_and_run: Some(false),
            seeders: Some(1),
            leechers: Some(2),
            completed: Some(3),
        };
        state.cache_search_result("site", canonical.clone()).await;

        assert_eq!(
            state.cached_torrent("site", "torrent-1").await,
            Some(canonical)
        );
        state.search_cache.lock().await.insert(
            ("site".to_owned(), "expired".to_owned()),
            CachedTorrent {
                torrent: NormalizedTorrent {
                    id: "expired".to_owned(),
                    title: "expired".to_owned(),
                    subtitle: None,
                    size_bytes: None,
                    published_at: None,
                    promo: PromoKind::Other,
                    promo_ends_at: None,
                    hit_and_run: None,
                    seeders: None,
                    leechers: None,
                    completed: None,
                },
                expires_at: Instant::now() - std::time::Duration::from_secs(1),
            },
        );
        assert!(state.cached_torrent("site", "expired").await.is_none());

        close_test_state(database, path).await;
    }

    fn test_state(path: &std::path::Path, database: Database) -> AppState {
        AppState {
            config: Arc::new(RwLock::new(AppConfig::default())),
            config_path: path.with_extension("json"),
            config_revision: Arc::new(AtomicU64::new(1)),
            database,
            downloader_locks: Arc::new(Mutex::new(HashMap::new())),
            site_gates: Arc::new(Mutex::new(HashMap::new())),
            scheduled_jobs: Arc::new(Mutex::new(HashSet::new())),
            search_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn close_test_state(database: Database, path: PathBuf) {
        database.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    fn site(token: &str) -> SiteAccountConfig {
        SiteAccountConfig {
            id: "site-1".to_owned(),
            name: "M-Team".to_owned(),
            plugin_id: "mteam".to_owned(),
            base_url: Url::parse("https://api.m-team.cc").unwrap(),
            enabled: true,
            credentials: BTreeMap::from([("token".to_owned(), token.to_owned())]),
            max_pages: 5,
            request_interval_secs: 1,
        }
    }

    fn downloader(password: &str) -> DownloaderConfig {
        DownloaderConfig {
            id: "downloader-1".to_owned(),
            name: "qBittorrent".to_owned(),
            kind: DownloaderKind::Qbittorrent,
            base_url: Url::parse("http://127.0.0.1:8080").unwrap(),
            username: "admin".to_owned(),
            password: password.to_owned(),
            default_path: "/downloads".to_owned(),
            free_space_threshold_bytes: 280 * 1024 * 1024 * 1024,
            global_upload_limit_bytes_per_sec: None,
            global_download_limit_bytes_per_sec: None,
            default_torrent_upload_limit_bytes_per_sec: None,
            default_torrent_download_limit_bytes_per_sec: None,
            enabled: true,
        }
    }
}
