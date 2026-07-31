use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use pt_flow_config::{
    AppConfig, ConditionField, ConditionOperator, ConditionValue, DeletionPolicyConfig,
    DownloadRuleConfig, DownloaderConfig, DownloaderKind, ExpressionConfig, GroupOperator,
    SiteAccountConfig, SortConfig, SortField,
};
use pt_flow_core::{InstanceState, Tri, utc_now_seconds};
use pt_flow_db::{AddAttemptRecord, Database, ManagedTorrentRecord};
use pt_flow_downloader::{
    AddTorrentRequest, Downloader, DownloaderError, MANAGED_CATEGORY, QbittorrentAdapter,
    TorrentView, torrent_infohash,
};
use pt_flow_site::{CarptPlugin, MTeamPlugin, NormalizedTorrent, SearchPage, SitePlugin};
use serde::Serialize;
use tracing::{info, warn};

const MANUAL_CATEGORY_SITE_PLUGIN_ID: &str = "manual-qb-category";
const MANUAL_CATEGORY_RULE_ID: &str = "manual-category";
const ADD_CONFIRM_ATTEMPTS: usize = 5;
const ADD_CONFIRM_INTERVAL: Duration = Duration::from_millis(300);
const ADD_CLAIM_LEASE_SECS: i64 = 120;
const ADD_PENDING_RETRY_SECS: i64 = 30;

pub type FlowGuard = Arc<dyn Fn() -> bool + Send + Sync>;

fn always_continue() -> FlowGuard {
    Arc::new(|| true)
}

#[derive(Debug, Clone, Serialize)]
pub struct EvaluatedTorrent {
    #[serde(flatten)]
    pub torrent: NormalizedTorrent,
    pub eligible: bool,
    pub rejection_reasons: Vec<String>,
    pub downloaded: bool,
    pub final_failed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub page: u32,
    pub total: Option<u64>,
    pub has_more: bool,
    pub torrents: Vec<EvaluatedTorrent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubmissionResult {
    pub added: bool,
    pub message: String,
    pub infohash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanReport {
    pub inspected: usize,
    pub eligible: usize,
    pub added: usize,
    pub skipped: usize,
    pub failed: usize,
    pub skip_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloaderRuntimeStatus {
    pub id: String,
    pub connected: bool,
    pub version: Option<String>,
    pub uploaded_bytes: Option<u64>,
    pub free_space_bytes: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConditionPreview {
    pub field: ConditionField,
    pub result: Tri,
    pub actual: String,
    pub missing: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeletionTorrentPreview {
    pub infohash: String,
    pub name: String,
    pub category_adopted: bool,
    pub size_bytes: Option<u64>,
    pub is_complete: Option<bool>,
    pub completed_at: Option<i64>,
    pub seeding_time_secs: Option<u64>,
    pub ratio: Option<String>,
    pub upload_speed_bytes_per_sec: Option<u64>,
    pub uploaded_bytes: Option<u64>,
    pub added_at: i64,
    pub expression_result: Tri,
    pub eligible: bool,
    pub conditions: Vec<ConditionPreview>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeletionPreview {
    pub downloader_id: String,
    pub state: InstanceState,
    pub global_paused: bool,
    pub free_space_bytes: u64,
    pub threshold_bytes: u64,
    pub managed_count: usize,
    pub candidate_count: usize,
    pub torrents: Vec<DeletionTorrentPreview>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReclaimReport {
    pub downloader_id: String,
    pub state: InstanceState,
    pub global_paused: bool,
    pub free_space_bytes: u64,
    pub threshold_bytes: u64,
    pub candidate_count: usize,
    pub deleted: usize,
    pub failed: usize,
}

#[derive(Debug)]
enum DeleteAttemptOutcome {
    Deleted,
    DefiniteFailure(String),
    ConnectivityFailure(String),
    Unknown(String),
}

#[derive(Debug, Clone)]
struct DeletionMetrics {
    size_bytes: Option<u64>,
    is_complete: Option<bool>,
    completed_at: Option<i64>,
    seeding_time_secs: Option<u64>,
    ratio: Option<f64>,
    upload_speed_bytes_per_sec: Option<u64>,
    uploaded_bytes: Option<u64>,
    added_at: i64,
}

#[derive(Debug, Clone)]
struct EvaluatedManagedTorrent {
    torrent: TorrentView,
    record: ManagedTorrentRecord,
    category_adopted: bool,
    metrics: DeletionMetrics,
    result: Tri,
    conditions: Vec<ConditionPreview>,
}

pub async fn downloader_status(
    config: &AppConfig,
    downloader_id: &str,
) -> Result<DownloaderRuntimeStatus> {
    let configured = configured_downloader(config, downloader_id)?;
    let adapter = downloader(configured)?;
    let info = adapter
        .test_connection()
        .await
        .context("下载器连接测试失败")?;
    Ok(DownloaderRuntimeStatus {
        id: configured.id.clone(),
        connected: true,
        version: Some(info.version),
        uploaded_bytes: info.uploaded_bytes,
        free_space_bytes: Some(info.free_space_bytes),
        error: None,
    })
}

pub async fn sync_downloader_state(
    config: &AppConfig,
    database: &Database,
    downloader_id: &str,
) -> Result<usize> {
    let configured = enabled_downloader(config, downloader_id)?;
    let adapter = downloader(configured)?;
    let evaluated = load_evaluated_managed(
        database,
        configured,
        adapter.as_ref(),
        None,
        utc_now_seconds(),
        true,
    )
    .await
    .context("同步 pt-flow 分类任务状态失败")?;
    Ok(evaluated.len())
}

pub async fn test_site_connection(config: &AppConfig, site_id: &str) -> Result<()> {
    let site = configured_site(config, site_id)?;
    site_plugin(site)?
        .test_connection()
        .await
        .context("站点连接测试失败")
}

pub async fn search_torrents(
    config: &AppConfig,
    database: &Database,
    site_id: &str,
    rule_id: Option<&str>,
    keyword: Option<&str>,
    page: u32,
    page_size: u32,
) -> Result<SearchResult> {
    let site = enabled_site(config, site_id)?;
    let rule = rule_id.map(|id| enabled_rule(config, id)).transpose()?;
    if let Some(rule) = rule
        && rule.site_account_id != site.id
    {
        bail!("所选规则不属于这个站点");
    }
    let plugin = site_plugin(site)?;
    let SearchPage {
        page,
        total,
        has_more,
        torrents,
    } = plugin
        .search_page(keyword, page, page_size)
        .await
        .context("站点检索失败")?;
    let mut evaluated = Vec::with_capacity(torrents.len());
    for torrent in torrents {
        evaluated.push(evaluate_with_history(database, site, rule, torrent).await?);
    }
    Ok(SearchResult {
        page,
        total,
        has_more,
        torrents: evaluated,
    })
}

pub async fn submit_torrent(
    config: &AppConfig,
    database: &Database,
    rule_id: &str,
    torrent: NormalizedTorrent,
) -> Result<SubmissionResult> {
    submit_torrent_guarded(config, database, rule_id, torrent, &always_continue()).await
}

pub async fn submit_torrent_guarded(
    config: &AppConfig,
    database: &Database,
    rule_id: &str,
    torrent: NormalizedTorrent,
    guard: &FlowGuard,
) -> Result<SubmissionResult> {
    if !guard() {
        return Ok(skipped("配置已更新，本次提交已取消"));
    }
    if database.global_paused().await? {
        return Ok(skipped(
            "自动任务已因删除失败进入全局暂停，请先检查并手工恢复",
        ));
    }
    let rule = enabled_rule(config, rule_id)?;
    let site = enabled_site(config, &rule.site_account_id)?;
    let downloader_config = enabled_downloader(config, &rule.downloader_id)?;
    let downloader = downloader(downloader_config)?;
    reconcile_add_attempt(
        database,
        site,
        rule,
        downloader_config,
        downloader.as_ref(),
        &torrent.id,
    )
    .await?;
    let evaluated = evaluate_with_history(database, site, Some(rule), torrent.clone()).await?;
    if !evaluated.eligible {
        return Ok(SubmissionResult {
            added: false,
            message: evaluated.rejection_reasons.join("；"),
            infohash: None,
        });
    }

    downloader
        .apply_global_limits(
            downloader_config.global_upload_limit_bytes_per_sec,
            downloader_config.global_download_limit_bytes_per_sec,
        )
        .await
        .context("无法应用下载器全局限速")?;
    let free = downloader
        .free_space()
        .await
        .context("无法读取下载器磁盘空间")?;
    if free <= downloader_config.free_space_threshold_bytes {
        return Ok(skipped("下载器剩余空间已达到阈值，已停止添加"));
    }
    let active = downloader
        .list_managed()
        .await
        .context("无法读取下载器任务")?
        .into_iter()
        .filter(|item| !item.is_complete())
        .count();
    if active >= rule.max_concurrent_downloads as usize {
        return Ok(skipped("未完成任务数已达到规则并发上限"));
    }

    let plugin = site_plugin(site)?;
    if !guard() {
        return Ok(skipped("配置已更新，本次提交已取消"));
    }
    let bytes = plugin
        .fetch_torrent(&torrent.id)
        .await
        .context("下载种子文件失败")?;
    let infohash = torrent_infohash(&bytes).context("种子文件解析失败")?;
    if downloader
        .find_by_infohash(&infohash)
        .await
        .context("提交前检查重复任务失败")?
        .is_some()
    {
        return Ok(skipped(
            "下载器中已存在相同 infohash；没有匹配的待确认记录，不会改写原任务归属",
        ));
    }
    let free = downloader
        .free_space()
        .await
        .context("提交前无法读取下载器磁盘空间")?;
    if free <= downloader_config.free_space_threshold_bytes {
        return Ok(skipped("提交前磁盘空间已达到阈值"));
    }
    if !database
        .try_claim_add(
            &site.plugin_id,
            &torrent.id,
            &downloader_config.id,
            &rule.id,
            &infohash,
            ADD_CLAIM_LEASE_SECS,
        )
        .await?
    {
        return Ok(skipped("该站点种子正在由其他流程提交或等待结果确认"));
    }
    if !guard() {
        database
            .release_add_claim(&site.plugin_id, &torrent.id)
            .await?;
        return Ok(skipped("配置已更新，本次提交已取消"));
    }

    let request = AddTorrentRequest {
        torrent: bytes,
        file_name: format!("{}-{}.torrent", site.plugin_id, torrent.id),
        save_path: rule
            .save_path
            .as_deref()
            .filter(|path| !path.trim().is_empty())
            .unwrap_or(&downloader_config.default_path)
            .to_owned(),
        upload_limit: rule
            .upload_limit_bytes_per_sec
            .or(downloader_config.default_torrent_upload_limit_bytes_per_sec),
        download_limit: rule
            .download_limit_bytes_per_sec
            .or(downloader_config.default_torrent_download_limit_bytes_per_sec),
    };
    let add_result = downloader.add_torrent(request).await;
    let (confirmed, pending_reason) = match add_result {
        Ok(returned_hash) => match confirm_managed_torrent(
            downloader.as_ref(),
            &returned_hash,
            ADD_CONFIRM_ATTEMPTS,
            ADD_CONFIRM_INTERVAL,
        )
        .await
        {
            Ok(found) => (
                found,
                "qBittorrent 接受了请求，但任务尚未在 pt-flow 分类中可见".to_owned(),
            ),
            Err(error) => (false, format!("提交后无法确认任务状态: {error}")),
        },
        Err(error) => match confirm_managed_torrent(
            downloader.as_ref(),
            &infohash,
            ADD_CONFIRM_ATTEMPTS,
            ADD_CONFIRM_INTERVAL,
        )
        .await
        {
            Ok(found) => (found, format!("提交请求返回错误且任务尚不可见: {error}")),
            Err(confirm_error) => (
                false,
                format!("提交请求和结果确认均失败: {error}; {confirm_error}"),
            ),
        },
    };
    if !confirmed {
        database
            .mark_add_pending(
                &site.plugin_id,
                &torrent.id,
                &pending_reason,
                ADD_PENDING_RETRY_SECS,
            )
            .await?;
        database
            .audit(
                "warning",
                "scan",
                Some(&downloader_config.id),
                Some(&site.id),
                Some(&infohash),
                "种子提交结果待确认",
                Some(&serde_json::json!({ "reason": pending_reason }).to_string()),
            )
            .await?;
        return Ok(SubmissionResult {
            added: false,
            message: "提交结果尚未确认，系统会在后续扫描中自动对账，不会立即重复添加".to_owned(),
            infohash: Some(infohash),
        });
    }

    let previous_attempts = database
        .add_attempt_status(&site.plugin_id, &torrent.id)
        .await?
        .attempts;
    database
        .record_successful_add(
            &downloader_config.id,
            &infohash,
            &site.plugin_id,
            &torrent.id,
            &rule.id,
            previous_attempts.saturating_add(1),
        )
        .await
        .context("下载器已添加任务，但写入管理记录失败")?;
    database
        .audit(
            "info",
            "scan",
            Some(&downloader_config.id),
            Some(&site.id),
            Some(&infohash),
            "种子已提交到下载器",
            None,
        )
        .await?;
    info!(rule_id = %rule.id, site_id = %site.id, downloader_id = %downloader_config.id, %infohash, "torrent added");
    Ok(SubmissionResult {
        added: true,
        message: "已提交到下载器，并写入永久去重记录".to_owned(),
        infohash: Some(infohash),
    })
}

async fn reconcile_add_attempt(
    database: &Database,
    site: &SiteAccountConfig,
    rule: &DownloadRuleConfig,
    downloader_config: &DownloaderConfig,
    downloader: &dyn Downloader,
    site_torrent_id: &str,
) -> Result<()> {
    let Some(attempt) = database
        .add_attempt_record(&site.plugin_id, site_torrent_id)
        .await?
    else {
        return Ok(());
    };
    if attempt.downloader_id != downloader_config.id || attempt.rule_id != rule.id {
        return Ok(());
    }
    let Some(infohash) = attempt.infohash.as_deref() else {
        return Ok(());
    };
    match downloader.find_by_infohash(infohash).await {
        Ok(Some(existing)) if existing.category == MANAGED_CATEGORY => {
            database
                .record_successful_add(
                    &attempt.downloader_id,
                    infohash,
                    &attempt.site_plugin_id,
                    &attempt.site_torrent_id,
                    &attempt.rule_id,
                    attempt.attempts.saturating_add(1),
                )
                .await
                .context("待确认任务已出现，但管理记录对账失败")?;
        }
        Ok(_) if add_attempt_expired(&attempt) && attempt.state != "failed" => {
            database
                .record_add_failure(
                    &attempt.site_plugin_id,
                    &attempt.site_torrent_id,
                    &attempt.downloader_id,
                    &attempt.rule_id,
                    Some(infohash),
                    "待确认窗口结束后仍未在 pt-flow 分类中找到任务",
                )
                .await?;
        }
        Ok(_) => {}
        Err(error) => {
            warn!(downloader_id = %attempt.downloader_id, %infohash, %error, "pending add reconciliation could not query downloader");
        }
    }
    Ok(())
}

fn add_attempt_expired(attempt: &AddAttemptRecord) -> bool {
    attempt
        .lease_expires_at
        .is_some_and(|deadline| deadline <= utc_now_seconds())
}

async fn confirm_managed_torrent(
    downloader: &dyn Downloader,
    infohash: &str,
    attempts: usize,
    interval: Duration,
) -> Result<bool, DownloaderError> {
    for attempt in 0..attempts.max(1) {
        if downloader
            .find_by_infohash(infohash)
            .await?
            .is_some_and(|item| item.category == MANAGED_CATEGORY)
        {
            return Ok(true);
        }
        if attempt + 1 < attempts && !interval.is_zero() {
            tokio::time::sleep(interval).await;
        }
    }
    Ok(false)
}

pub async fn scan_rule(
    config: &AppConfig,
    database: &Database,
    rule_id: &str,
) -> Result<ScanReport> {
    scan_rule_guarded(config, database, rule_id, &always_continue()).await
}

pub async fn scan_rule_guarded(
    config: &AppConfig,
    database: &Database,
    rule_id: &str,
    guard: &FlowGuard,
) -> Result<ScanReport> {
    if !guard() {
        return Ok(skipped_scan("配置已更新，本次扫描已取消"));
    }
    if database.global_paused().await? {
        return Ok(skipped_scan(
            "自动任务已因删除失败进入全局暂停，请先检查并手工恢复",
        ));
    }
    let rule = enabled_rule(config, rule_id)?;
    let site = enabled_site(config, &rule.site_account_id)?;
    let downloader_config = enabled_downloader(config, &rule.downloader_id)?;
    let downloader = downloader(downloader_config)?;
    let free = downloader
        .free_space()
        .await
        .context("自动扫描前无法读取下载器磁盘空间")?;
    if free <= downloader_config.free_space_threshold_bytes {
        let reclaim =
            reclaim_downloader_guarded(config, database, &downloader_config.id, guard).await?;
        if reclaim.global_paused
            || reclaim.free_space_bytes <= downloader_config.free_space_threshold_bytes
        {
            return Ok(skipped_scan(if reclaim.global_paused {
                "磁盘回收触发全局暂停，本次扫描未继续"
            } else {
                "下载器剩余空间仍未恢复到阈值以上，本次扫描未继续"
            }));
        }
    }
    let active = downloader
        .list_managed()
        .await
        .context("自动扫描前无法读取下载器任务")?
        .into_iter()
        .filter(|item| !item.is_complete())
        .count();
    let available_slots = (rule.max_concurrent_downloads as usize).saturating_sub(active);
    if available_slots == 0 {
        return Ok(skipped_scan("未完成任务数已达到规则并发上限"));
    }
    let plugin = site_plugin(site)?;
    let mut report = ScanReport::default();
    let mut candidates = Vec::new();
    let mut seen_candidates = HashSet::new();
    for page in 1..=site.max_pages.max(1) {
        if !guard() {
            break;
        }
        let result = plugin
            .search_page(None, page, 100)
            .await
            .context("自动检索失败")?;
        report.inspected += result.torrents.len();
        candidates.extend(
            result
                .torrents
                .into_iter()
                .filter(|torrent| seen_candidates.insert(torrent.id.clone())),
        );
        if !result.has_more {
            break;
        }
        if site.request_interval_secs > 0 {
            tokio::time::sleep(Duration::from_secs(site.request_interval_secs)).await;
        }
    }
    candidates.sort_by_key(|torrent| std::cmp::Reverse(torrent.published_at.unwrap_or(i64::MIN)));
    for torrent in candidates {
        if !guard() {
            break;
        }
        reconcile_add_attempt(
            database,
            site,
            rule,
            downloader_config,
            downloader.as_ref(),
            &torrent.id,
        )
        .await?;
        let evaluated = evaluate_with_history(database, site, Some(rule), torrent.clone()).await?;
        if !evaluated.eligible {
            report.skipped += 1;
            continue;
        }
        report.eligible += 1;
        if site.request_interval_secs > 0 {
            tokio::time::sleep(Duration::from_secs(site.request_interval_secs)).await;
        }
        let torrent_id = torrent.id.clone();
        match submit_torrent_guarded(config, database, rule_id, torrent, guard).await {
            Ok(result) if result.added => {
                report.added += 1;
                if report.added >= available_slots {
                    break;
                }
            }
            Ok(_) => report.skipped += 1,
            Err(error) => {
                report.failed += 1;
                warn!(rule_id, %error, "automatic torrent submission failed");
                let detail = serde_json::json!({
                    "rule_id": rule.id,
                    "site_torrent_id": torrent_id,
                    "error": format!("{error:#}"),
                })
                .to_string();
                let _ = database
                    .audit(
                        "error",
                        "scan",
                        Some(&rule.downloader_id),
                        Some(&site.id),
                        None,
                        "候选种子提交失败",
                        Some(&detail),
                    )
                    .await;
            }
        }
    }
    Ok(report)
}

pub async fn preview_deletion(
    config: &AppConfig,
    database: &Database,
    policy_id: &str,
) -> Result<DeletionPreview> {
    let policy = config
        .deletion_policies
        .iter()
        .find(|policy| policy.id == policy_id)
        .ok_or_else(|| anyhow!("删除策略不存在"))?;
    let downloader_config = enabled_downloader(config, &policy.downloader_id)?;
    let downloader = downloader(downloader_config)?;
    let free_space_bytes = downloader
        .free_space()
        .await
        .context("无法读取下载器磁盘空间")?;
    let mut evaluated = load_evaluated_managed(
        database,
        downloader_config,
        downloader.as_ref(),
        policy.expression.as_ref(),
        utc_now_seconds(),
        false,
    )
    .await?;
    sort_evaluated(&mut evaluated, &policy.sort);
    let candidate_count = evaluated
        .iter()
        .filter(|item| item.result.allows_delete())
        .count();
    let state = if free_space_bytes > downloader_config.free_space_threshold_bytes {
        InstanceState::Normal
    } else if candidate_count > 0 {
        InstanceState::Reclaiming
    } else {
        InstanceState::WaitingNoCandidate
    };
    let managed_count = evaluated.len();
    let torrents = evaluated
        .into_iter()
        .map(deletion_torrent_preview)
        .collect();
    Ok(DeletionPreview {
        downloader_id: downloader_config.id.clone(),
        state,
        global_paused: database.global_paused().await?,
        free_space_bytes,
        threshold_bytes: downloader_config.free_space_threshold_bytes,
        managed_count,
        candidate_count,
        torrents,
    })
}

pub async fn reclaim_downloader(
    config: &AppConfig,
    database: &Database,
    downloader_id: &str,
) -> Result<ReclaimReport> {
    reclaim_downloader_guarded(config, database, downloader_id, &always_continue()).await
}

pub async fn reclaim_downloader_guarded(
    config: &AppConfig,
    database: &Database,
    downloader_id: &str,
    guard: &FlowGuard,
) -> Result<ReclaimReport> {
    let downloader_config = enabled_downloader(config, downloader_id)?;
    if database.global_paused().await? {
        return Ok(ReclaimReport {
            downloader_id: downloader_config.id.clone(),
            state: InstanceState::WaitingNoCandidate,
            global_paused: true,
            free_space_bytes: 0,
            threshold_bytes: downloader_config.free_space_threshold_bytes,
            candidate_count: 0,
            deleted: 0,
            failed: 0,
        });
    }
    let policy = config.deletion_policies.iter().find(|policy| {
        policy.downloader_id == downloader_id && policy.enabled && policy.expression.is_some()
    });
    let downloader = downloader(downloader_config)?;
    reclaim_with_downloader_guarded(
        config,
        database,
        downloader_config,
        policy,
        downloader.as_ref(),
        guard,
    )
    .await
}

#[cfg(test)]
async fn reclaim_with_downloader(
    config: &AppConfig,
    database: &Database,
    downloader_config: &DownloaderConfig,
    policy: Option<&DeletionPolicyConfig>,
    downloader: &dyn Downloader,
) -> Result<ReclaimReport> {
    reclaim_with_downloader_guarded(
        config,
        database,
        downloader_config,
        policy,
        downloader,
        &always_continue(),
    )
    .await
}

async fn reclaim_with_downloader_guarded(
    config: &AppConfig,
    database: &Database,
    downloader_config: &DownloaderConfig,
    policy: Option<&DeletionPolicyConfig>,
    downloader: &dyn Downloader,
    guard: &FlowGuard,
) -> Result<ReclaimReport> {
    if let Err(error) = downloader
        .apply_global_limits(
            downloader_config.global_upload_limit_bytes_per_sec,
            downloader_config.global_download_limit_bytes_per_sec,
        )
        .await
    {
        warn!(downloader_id = %downloader_config.id, %error, "failed to apply global limits during reclaim check");
    }
    let mut free_space_bytes = downloader
        .free_space()
        .await
        .context("磁盘回收前无法读取下载器空间")?;
    let mut report = ReclaimReport {
        downloader_id: downloader_config.id.clone(),
        state: InstanceState::Normal,
        global_paused: false,
        free_space_bytes,
        threshold_bytes: downloader_config.free_space_threshold_bytes,
        candidate_count: 0,
        deleted: 0,
        failed: 0,
    };
    if free_space_bytes > downloader_config.free_space_threshold_bytes {
        return Ok(report);
    }

    let Some(policy) = policy else {
        report.state = InstanceState::WaitingNoCandidate;
        return Ok(report);
    };
    let Some(expression) = policy.expression.as_ref() else {
        report.state = InstanceState::WaitingNoCandidate;
        return Ok(report);
    };

    let mut evaluated = load_evaluated_managed(
        database,
        downloader_config,
        downloader,
        Some(expression),
        utc_now_seconds(),
        true,
    )
    .await?;
    evaluated.retain(|item| item.result.allows_delete());
    sort_evaluated(&mut evaluated, &policy.sort);
    report.candidate_count = evaluated.len();
    if evaluated.is_empty() {
        report.state = InstanceState::WaitingNoCandidate;
        return Ok(report);
    }
    report.state = InstanceState::Reclaiming;

    for (candidate_index, candidate) in evaluated.into_iter().enumerate() {
        let candidate_position = candidate_index + 1;
        if !guard() {
            report.state = InstanceState::RuleSuspended;
            database
                .audit(
                    "info",
                    "reclaim",
                    Some(&downloader_config.id),
                    None,
                    None,
                    "配置已更新，本轮磁盘回收停止",
                    None,
                )
                .await?;
            break;
        }
        if database.global_paused().await? {
            report.global_paused = true;
            break;
        }
        let Some(record) = database
            .active_managed_torrent(&downloader_config.id, &candidate.torrent.hash)
            .await?
        else {
            continue;
        };
        let Some(current) = downloader
            .find_by_infohash(&candidate.torrent.hash)
            .await
            .context("删除前重新读取候选失败")?
        else {
            continue;
        };
        if current.category != MANAGED_CATEGORY {
            continue;
        }
        let metrics = deletion_metrics(&current, &record);
        let mut conditions = Vec::new();
        if !evaluate_expression(expression, &metrics, utc_now_seconds(), &mut conditions)
            .allows_delete()
        {
            continue;
        }

        let candidate_detail = serde_json::json!({
            "candidate_position": candidate_position,
            "sort": &policy.sort,
            "name": current.name,
            "seeding_time_secs": metrics.seeding_time_secs,
            "size_bytes": metrics.size_bytes,
            "ratio": metrics.ratio.map(|value| if value.is_infinite() { "infinite".to_owned() } else { value.to_string() }),
            "upload_speed_bytes_per_sec": metrics.upload_speed_bytes_per_sec,
            "uploaded_bytes": metrics.uploaded_bytes,
            "completed_at": metrics.completed_at,
            "added_at": metrics.added_at,
        });
        let candidate_detail_json = candidate_detail.to_string();

        let delete_result = downloader.delete_with_data(&current.hash).await;
        let confirmation = downloader.find_by_infohash(&current.hash).await;
        let outcome = classify_delete_outcome(delete_result, confirmation);

        match outcome {
            DeleteAttemptOutcome::Deleted => {
                database
                    .mark_managed_deleted(&downloader_config.id, &current.hash)
                    .await?;
                database
                    .audit(
                        "info",
                        "reclaim",
                        Some(&downloader_config.id),
                        None,
                        Some(&current.hash),
                        "已删除下载任务和数据",
                        Some(&candidate_detail_json),
                    )
                    .await?;
                report.deleted += 1;
                info!(downloader_id = %downloader_config.id, infohash = %current.hash, candidate_position, seeding_time_secs = ?metrics.seeding_time_secs, "torrent and data deleted");
            }
            DeleteAttemptOutcome::ConnectivityFailure(reason) => {
                report.state = InstanceState::Offline;
                let detail = serde_json::json!({
                    "reason": reason,
                    "candidate": &candidate_detail,
                })
                .to_string();
                database
                    .audit(
                        "warning",
                        "reclaim",
                        Some(&downloader_config.id),
                        None,
                        Some(&current.hash),
                        "下载器连接中断，本轮停止回收且不计入删除熔断",
                        Some(&detail),
                    )
                    .await?;
                warn!(downloader_id = %downloader_config.id, infohash = %current.hash, %reason, "reclaim stopped because downloader became unavailable");
                break;
            }
            DeleteAttemptOutcome::Unknown(reason) => {
                report.state = InstanceState::SpaceUnknown;
                let detail = serde_json::json!({
                    "reason": reason,
                    "candidate": &candidate_detail,
                })
                .to_string();
                database
                    .audit(
                        "warning",
                        "reclaim",
                        Some(&downloader_config.id),
                        None,
                        Some(&current.hash),
                        "删除结果无法确认，本轮停止回收且不计入删除熔断",
                        Some(&detail),
                    )
                    .await?;
                warn!(downloader_id = %downloader_config.id, infohash = %current.hash, %reason, "reclaim stopped because delete result is unknown");
                break;
            }
            DeleteAttemptOutcome::DefiniteFailure(reason) => {
                report.failed += 1;
                let failure_count = database
                    .record_delete_failure(&downloader_config.id, &current.hash, &reason)
                    .await?;
                let detail = serde_json::json!({
                    "reason": reason,
                    "rolling_24h_failures": failure_count,
                    "candidate": &candidate_detail,
                })
                .to_string();
                database
                    .audit(
                        "error",
                        "reclaim",
                        Some(&downloader_config.id),
                        None,
                        Some(&current.hash),
                        "删除下载任务和数据失败",
                        Some(&detail),
                    )
                    .await?;
                warn!(downloader_id = %downloader_config.id, infohash = %current.hash, failure_count, "torrent deletion failed");
                if failure_count >= 3 {
                    database.set_global_paused(true).await?;
                    database
                        .audit(
                            "error",
                            "reclaim",
                            Some(&downloader_config.id),
                            None,
                            Some(&current.hash),
                            "删除失败达到 3 次，所有自动任务已全局暂停",
                            Some(&detail),
                        )
                        .await?;
                    report.global_paused = true;
                    break;
                }
            }
        }

        if config.system.deletion_attempt_interval_secs > 0 {
            tokio::time::sleep(Duration::from_secs(
                config.system.deletion_attempt_interval_secs,
            ))
            .await;
        }
        free_space_bytes = downloader
            .free_space()
            .await
            .context("删除候选后无法重新读取下载器空间")?;
        report.free_space_bytes = free_space_bytes;
        if free_space_bytes > downloader_config.free_space_threshold_bytes {
            report.state = InstanceState::Normal;
            return Ok(report);
        }
    }

    if !report.global_paused
        && report.state != InstanceState::Offline
        && report.state != InstanceState::RuleSuspended
        && report.state != InstanceState::SpaceUnknown
    {
        report.state = InstanceState::WaitingNoCandidate;
    }
    Ok(report)
}

fn classify_delete_outcome(
    delete_result: Result<(), DownloaderError>,
    confirmation: Result<Option<TorrentView>, DownloaderError>,
) -> DeleteAttemptOutcome {
    match (delete_result, confirmation) {
        (_, Ok(None)) => DeleteAttemptOutcome::Deleted,
        (Ok(()), Ok(Some(_))) => {
            DeleteAttemptOutcome::DefiniteFailure("下载器接受了删除请求，但任务仍然存在".to_owned())
        }
        (Err(error), Ok(Some(_))) if error.is_connectivity_failure() => {
            DeleteAttemptOutcome::ConnectivityFailure(error.to_string())
        }
        (Err(error), Ok(Some(_))) => DeleteAttemptOutcome::DefiniteFailure(error.to_string()),
        (Ok(()), Err(error)) if error.is_connectivity_failure() => {
            DeleteAttemptOutcome::ConnectivityFailure(format!("删除结果无法确认: {error}"))
        }
        (Ok(()), Err(error)) => DeleteAttemptOutcome::Unknown(format!("删除结果无法确认: {error}")),
        (Err(delete_error), Err(confirm_error))
            if delete_error.is_connectivity_failure()
                || confirm_error.is_connectivity_failure() =>
        {
            DeleteAttemptOutcome::ConnectivityFailure(format!(
                "删除请求失败且结果无法确认: {delete_error}; {confirm_error}"
            ))
        }
        (Err(delete_error), Err(confirm_error)) => DeleteAttemptOutcome::Unknown(format!(
            "删除请求失败且结果无法确认: {delete_error}; {confirm_error}"
        )),
    }
}

async fn load_evaluated_managed(
    database: &Database,
    downloader_config: &DownloaderConfig,
    downloader: &dyn Downloader,
    expression: Option<&ExpressionConfig>,
    now: i64,
    adopt_missing: bool,
) -> Result<Vec<EvaluatedManagedTorrent>> {
    let records = database
        .active_managed_torrents(&downloader_config.id)
        .await?
        .into_iter()
        .map(|record| (record.infohash.to_ascii_lowercase(), record))
        .collect::<HashMap<_, _>>();
    let torrents = downloader
        .list_managed()
        .await
        .context("无法读取 pt-flow 分类任务")?;
    let mut evaluated = Vec::new();
    let mut seen = HashSet::new();
    for mut torrent in torrents {
        if torrent.category != MANAGED_CATEGORY {
            continue;
        }
        let Some(normalized_hash) = normalized_infohash(&torrent.hash) else {
            continue;
        };
        if !seen.insert(normalized_hash.clone()) {
            continue;
        }
        torrent.hash = normalized_hash.clone();
        let mut record = if let Some(record) = records.get(&normalized_hash).cloned() {
            record
        } else if adopt_missing {
            database
                .adopt_category_torrent(
                    &downloader_config.id,
                    &normalized_hash,
                    MANUAL_CATEGORY_SITE_PLUGIN_ID,
                    &format!("qb:{normalized_hash}"),
                    MANUAL_CATEGORY_RULE_ID,
                    torrent.added_at().unwrap_or(now),
                )
                .await?
        } else {
            ManagedTorrentRecord {
                downloader_id: downloader_config.id.clone(),
                infohash: normalized_hash.clone(),
                site_plugin_id: MANUAL_CATEGORY_SITE_PLUGIN_ID.to_owned(),
                site_torrent_id: format!("qb:{normalized_hash}"),
                rule_id: MANUAL_CATEGORY_RULE_ID.to_owned(),
                added_at: torrent.added_at().unwrap_or(now),
                first_seen_complete_at: None,
                state: "active".to_owned(),
            }
        };
        if adopt_missing && torrent.is_complete() && record.first_seen_complete_at.is_none() {
            let completed_at = torrent.completed_at().unwrap_or(now);
            database
                .mark_managed_complete(&downloader_config.id, &normalized_hash, Some(completed_at))
                .await?;
            record.first_seen_complete_at = Some(completed_at);
        }
        let category_adopted = record.site_plugin_id == MANUAL_CATEGORY_SITE_PLUGIN_ID;
        let metrics = deletion_metrics(&torrent, &record);
        let mut conditions = Vec::new();
        let result = expression.map_or(Tri::Unknown, |expression| {
            evaluate_expression(expression, &metrics, now, &mut conditions)
        });
        evaluated.push(EvaluatedManagedTorrent {
            torrent,
            record,
            category_adopted,
            metrics,
            result,
            conditions,
        });
    }
    Ok(evaluated)
}

fn normalized_infohash(value: &str) -> Option<String> {
    (value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn deletion_metrics(torrent: &TorrentView, record: &ManagedTorrentRecord) -> DeletionMetrics {
    DeletionMetrics {
        size_bytes: (torrent.size > 0).then_some(torrent.size),
        is_complete: (torrent.size > 0).then(|| torrent.is_complete()),
        completed_at: torrent.completed_at().or(record.first_seen_complete_at),
        seeding_time_secs: torrent.seeding_time_secs(),
        ratio: torrent.normalized_ratio(),
        upload_speed_bytes_per_sec: torrent.upload_speed_bytes_per_sec(),
        uploaded_bytes: torrent.uploaded_bytes(),
        added_at: record.added_at,
    }
}

fn evaluate_expression(
    expression: &ExpressionConfig,
    metrics: &DeletionMetrics,
    now: i64,
    conditions: &mut Vec<ConditionPreview>,
) -> Tri {
    match expression {
        ExpressionConfig::Group { operator, children } => {
            if children.is_empty() {
                return Tri::Unknown;
            }
            let results = children
                .iter()
                .map(|child| evaluate_expression(child, metrics, now, conditions));
            match operator {
                GroupOperator::And => Tri::all(results),
                GroupOperator::Or => Tri::any(results),
            }
        }
        ExpressionConfig::Condition {
            field,
            operator,
            value,
        } => {
            let (result, actual, missing) =
                evaluate_condition(*field, *operator, value, metrics, now);
            conditions.push(ConditionPreview {
                field: *field,
                result,
                actual,
                missing,
            });
            result
        }
    }
}

fn evaluate_condition(
    field: ConditionField,
    operator: ConditionOperator,
    value: &ConditionValue,
    metrics: &DeletionMetrics,
    now: i64,
) -> (Tri, String, bool) {
    if field == ConditionField::IsComplete {
        let Some(actual) = metrics.is_complete else {
            return (Tri::Unknown, "数据不可用".to_owned(), true);
        };
        let result = match (operator, value) {
            (ConditionOperator::Is, ConditionValue::Boolean { value }) => {
                Tri::from(actual == *value)
            }
            _ => Tri::Unknown,
        };
        return (result, if actual { "是" } else { "否" }.to_owned(), false);
    }

    if field == ConditionField::SeedingTime {
        let natural = metrics.completed_at.and_then(|completed| {
            now.checked_sub(completed)
                .filter(|elapsed| *elapsed >= 0)
                .and_then(|elapsed| u64::try_from(elapsed).ok())
        });
        let actual = metrics.seeding_time_secs;
        let display = format!(
            "自然经过: {}; 实际做种: {}",
            natural.map_or_else(|| "不可用".to_owned(), |value| format!("{value} 秒")),
            actual.map_or_else(|| "不可用".to_owned(), |value| format!("{value} 秒"))
        );
        let (Some(natural), Some(actual)) = (natural, actual) else {
            return (Tri::Unknown, display, true);
        };
        return (
            compare_number(natural as f64, operator, value).and(compare_number(
                actual as f64,
                operator,
                value,
            )),
            display,
            false,
        );
    }

    let actual = match field {
        ConditionField::Size => metrics.size_bytes.map(|value| value as f64),
        ConditionField::Ratio => metrics.ratio,
        ConditionField::UploadSpeed => metrics.upload_speed_bytes_per_sec.map(|value| value as f64),
        ConditionField::UploadedBytes => metrics.uploaded_bytes.map(|value| value as f64),
        ConditionField::SeedingTime | ConditionField::IsComplete => unreachable!(),
    };
    let Some(actual) = actual else {
        return (Tri::Unknown, "数据不可用".to_owned(), true);
    };
    let display = if field == ConditionField::Ratio && actual.is_infinite() {
        "∞".to_owned()
    } else {
        actual.to_string()
    };
    (compare_number(actual, operator, value), display, false)
}

fn compare_number(actual: f64, operator: ConditionOperator, value: &ConditionValue) -> Tri {
    let matched = match (operator, value) {
        (ConditionOperator::GreaterThan, ConditionValue::Number { value }) => actual > *value,
        (ConditionOperator::GreaterThanOrEqual, ConditionValue::Number { value }) => {
            actual >= *value
        }
        (ConditionOperator::LessThan, ConditionValue::Number { value }) => actual < *value,
        (ConditionOperator::LessThanOrEqual, ConditionValue::Number { value }) => actual <= *value,
        (ConditionOperator::InsideClosedRange, ConditionValue::Range { min, max }) => {
            actual >= *min && actual <= *max
        }
        (ConditionOperator::OutsideClosedRange, ConditionValue::Range { min, max }) => {
            actual < *min || actual > *max
        }
        _ => return Tri::Unknown,
    };
    Tri::from(matched)
}

fn sort_evaluated(items: &mut [EvaluatedManagedTorrent], sort: &[SortConfig]) {
    items.sort_by(|left, right| {
        right
            .result
            .allows_delete()
            .cmp(&left.result.allows_delete())
            .then_with(|| {
                sort.iter()
                    .map(|level| compare_sort_level(left, right, level))
                    .find(|ordering| *ordering != Ordering::Equal)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                left.torrent
                    .hash
                    .to_ascii_lowercase()
                    .cmp(&right.torrent.hash.to_ascii_lowercase())
            })
    });
}

fn compare_sort_level(
    left: &EvaluatedManagedTorrent,
    right: &EvaluatedManagedTorrent,
    sort: &SortConfig,
) -> Ordering {
    let value = |item: &EvaluatedManagedTorrent| match sort.field {
        SortField::SeedingTime => item.metrics.seeding_time_secs.map(|value| value as f64),
        SortField::Size => item.metrics.size_bytes.map(|value| value as f64),
        SortField::Ratio => item.metrics.ratio,
        SortField::UploadSpeed => item
            .metrics
            .upload_speed_bytes_per_sec
            .map(|value| value as f64),
        SortField::UploadedBytes => item.metrics.uploaded_bytes.map(|value| value as f64),
        SortField::CompletedAt => item.metrics.completed_at.map(|value| value as f64),
        SortField::AddedAt => Some(item.metrics.added_at as f64),
    };
    match (value(left), value(right)) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => {
            let ordering = left.partial_cmp(&right).unwrap_or(Ordering::Equal);
            match sort.direction {
                pt_flow_config::SortDirection::Asc => ordering,
                pt_flow_config::SortDirection::Desc => ordering.reverse(),
            }
        }
    }
}

fn deletion_torrent_preview(item: EvaluatedManagedTorrent) -> DeletionTorrentPreview {
    DeletionTorrentPreview {
        infohash: item.torrent.hash,
        name: item.torrent.name,
        category_adopted: item.category_adopted,
        size_bytes: item.metrics.size_bytes,
        is_complete: item.metrics.is_complete,
        completed_at: item.metrics.completed_at,
        seeding_time_secs: item.metrics.seeding_time_secs,
        ratio: item.metrics.ratio.map(|value| {
            if value.is_infinite() {
                "∞".to_owned()
            } else {
                value.to_string()
            }
        }),
        upload_speed_bytes_per_sec: item.metrics.upload_speed_bytes_per_sec,
        uploaded_bytes: item.metrics.uploaded_bytes,
        added_at: item.record.added_at,
        expression_result: item.result,
        eligible: item.result.allows_delete(),
        conditions: item.conditions,
    }
}

async fn evaluate_with_history(
    database: &Database,
    site: &SiteAccountConfig,
    rule: Option<&DownloadRuleConfig>,
    torrent: NormalizedTorrent,
) -> Result<EvaluatedTorrent> {
    let downloaded = database
        .was_site_torrent_downloaded(&site.plugin_id, &torrent.id)
        .await?;
    let attempt = database
        .add_attempt_status(&site.plugin_id, &torrent.id)
        .await?;
    let mut rejection_reasons = evaluate(rule, &torrent, utc_now_seconds());
    if downloaded {
        rejection_reasons.push("已成功下载过（永久去重）".to_owned());
    }
    if attempt.final_failed {
        rejection_reasons.push("提交已失败 3 次，自动重试已停止".to_owned());
    } else if attempt.pending_confirmation {
        rejection_reasons.push("上一次提交结果仍在等待确认".to_owned());
    }
    Ok(EvaluatedTorrent {
        eligible: rejection_reasons.is_empty(),
        rejection_reasons,
        downloaded,
        final_failed: attempt.final_failed,
        torrent,
    })
}

pub fn evaluate(
    rule: Option<&DownloadRuleConfig>,
    torrent: &NormalizedTorrent,
    now: i64,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if !torrent.promo.is_free() {
        reasons.push("不是 Free 或 2xFree".to_owned());
    }
    let Some(rule) = rule else {
        return reasons;
    };
    let promo_ok = torrent
        .promo_ends_at
        .and_then(|end| end.checked_sub(now))
        .is_some_and(|remaining| remaining >= rule.min_promo_remaining_secs as i64);
    let age_ok = torrent
        .published_at
        .and_then(|published| now.checked_sub(published))
        .is_some_and(|age| age >= -300 && age <= rule.max_publish_age_secs as i64);
    if !promo_ok && !age_ok {
        reasons.push("免费剩余时间和发布时间均未达到规则要求".to_owned());
    }
    match torrent.size_bytes {
        Some(size) => {
            if rule.min_size_bytes.is_some_and(|min| size < min) {
                reasons.push("体积小于规则下限".to_owned());
            }
            if rule.max_size_bytes.is_some_and(|max| size > max) {
                reasons.push("体积大于规则上限".to_owned());
            }
        }
        None if rule.min_size_bytes.is_some() || rule.max_size_bytes.is_some() => {
            reasons.push("种子体积数据不可用".to_owned());
        }
        None => {}
    }
    if rule.exclude_hit_and_run {
        match torrent.hit_and_run {
            Some(true) => reasons.push("规则排除 H&R 种子".to_owned()),
            None => reasons.push("H&R 状态数据不可用".to_owned()),
            Some(false) => {}
        }
    }
    reasons
}

fn enabled_site<'a>(config: &'a AppConfig, id: &str) -> Result<&'a SiteAccountConfig> {
    configured_site(config, id).and_then(|site| {
        if site.enabled {
            Ok(site)
        } else {
            Err(anyhow!("站点账号未启用"))
        }
    })
}

fn configured_site<'a>(config: &'a AppConfig, id: &str) -> Result<&'a SiteAccountConfig> {
    config
        .sites
        .iter()
        .find(|site| site.id == id)
        .ok_or_else(|| anyhow!("站点账号不存在"))
}

fn enabled_downloader<'a>(config: &'a AppConfig, id: &str) -> Result<&'a DownloaderConfig> {
    configured_downloader(config, id).and_then(|item| {
        if item.enabled {
            Ok(item)
        } else {
            Err(anyhow!("下载器未启用"))
        }
    })
}

fn configured_downloader<'a>(config: &'a AppConfig, id: &str) -> Result<&'a DownloaderConfig> {
    config
        .downloaders
        .iter()
        .find(|item| item.id == id)
        .ok_or_else(|| anyhow!("下载器不存在"))
}

fn enabled_rule<'a>(config: &'a AppConfig, id: &str) -> Result<&'a DownloadRuleConfig> {
    config
        .download_rules
        .iter()
        .find(|rule| rule.id == id)
        .ok_or_else(|| anyhow!("自动下载规则不存在"))
        .and_then(|rule| {
            if rule.enabled {
                Ok(rule)
            } else {
                Err(anyhow!("自动下载规则未启用"))
            }
        })
}

fn site_plugin(site: &SiteAccountConfig) -> Result<Box<dyn SitePlugin>> {
    match site.plugin_id.as_str() {
        "mteam" => Ok(Box::new(MTeamPlugin::new(
            site.base_url.clone(),
            site.credentials.get("token").cloned().unwrap_or_default(),
            Duration::from_secs(site.request_interval_secs),
        )?)),
        "carpt" => Ok(Box::new(CarptPlugin::new(
            site.base_url.clone(),
            site.credentials.get("cookie").cloned().unwrap_or_default(),
            site.request_interval_secs,
        )?)),
        other => bail!("站点类型 {other} 尚未实现，当前不会执行自动下载"),
    }
}

fn downloader(config: &DownloaderConfig) -> Result<Box<dyn Downloader>> {
    match config.kind {
        DownloaderKind::Qbittorrent => Ok(Box::new(QbittorrentAdapter::new(
            config.base_url.clone(),
            config.username.clone(),
            config.password.clone(),
        )?)),
        DownloaderKind::Transmission => bail!("Transmission 适配器尚未实现，当前不会提交种子"),
        DownloaderKind::Rutorrent => bail!("ruTorrent 适配器尚未实现，当前不会提交种子"),
    }
}

fn skipped(message: &str) -> SubmissionResult {
    SubmissionResult {
        added: false,
        message: message.to_owned(),
        infohash: None,
    }
}

fn skipped_scan(reason: &str) -> ScanReport {
    ScanReport {
        skip_reason: Some(reason.to_owned()),
        ..ScanReport::default()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, VecDeque},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering as AtomicOrdering},
        },
    };

    use super::*;
    use async_trait::async_trait;
    use pt_flow_config::{
        ConditionOperator, ConditionValue, DeletionPolicyConfig, DownloaderKind, ExpressionConfig,
        SortDirection,
    };
    use pt_flow_downloader::{DownloaderError, DownloaderInfo};
    use pt_flow_site::PromoKind;
    use url::Url;

    #[derive(Clone)]
    struct MockDownloader {
        free: Arc<Mutex<VecDeque<u64>>>,
        torrents: Arc<Mutex<Vec<TorrentView>>>,
        deleted: Arc<Mutex<Vec<String>>>,
        delete_error_status: Option<reqwest::StatusCode>,
        confirmation_error_status: Option<reqwest::StatusCode>,
        hidden_find_attempts: Arc<AtomicUsize>,
    }

    impl MockDownloader {
        fn new(free: impl IntoIterator<Item = u64>, torrents: Vec<TorrentView>) -> Self {
            Self {
                free: Arc::new(Mutex::new(free.into_iter().collect())),
                torrents: Arc::new(Mutex::new(torrents)),
                deleted: Arc::new(Mutex::new(Vec::new())),
                delete_error_status: None,
                confirmation_error_status: None,
                hidden_find_attempts: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    #[async_trait]
    impl Downloader for MockDownloader {
        async fn test_connection(&self) -> Result<DownloaderInfo, DownloaderError> {
            Ok(DownloaderInfo {
                version: "test".to_owned(),
                free_space_bytes: self.free_space().await?,
                uploaded_bytes: None,
            })
        }

        async fn free_space(&self) -> Result<u64, DownloaderError> {
            let mut free = self.free.lock().unwrap();
            if free.len() > 1 {
                Ok(free.pop_front().unwrap())
            } else {
                free.front()
                    .copied()
                    .ok_or(DownloaderError::SpaceUnavailable)
            }
        }

        async fn add_torrent(
            &self,
            _request: AddTorrentRequest,
        ) -> Result<String, DownloaderError> {
            Err(DownloaderError::Api("not used".to_owned()))
        }

        async fn list_managed(&self) -> Result<Vec<TorrentView>, DownloaderError> {
            Ok(self.torrents.lock().unwrap().clone())
        }

        async fn find_by_infohash(
            &self,
            infohash: &str,
        ) -> Result<Option<TorrentView>, DownloaderError> {
            if self
                .hidden_find_attempts
                .fetch_update(
                    AtomicOrdering::AcqRel,
                    AtomicOrdering::Acquire,
                    |remaining| remaining.checked_sub(1),
                )
                .is_ok()
            {
                return Ok(None);
            }
            if let Some(status) = self.confirmation_error_status
                && self
                    .deleted
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|deleted| deleted.eq_ignore_ascii_case(infohash))
            {
                return Err(DownloaderError::Http(status));
            }
            Ok(self
                .torrents
                .lock()
                .unwrap()
                .iter()
                .find(|item| item.hash.eq_ignore_ascii_case(infohash))
                .cloned())
        }

        async fn delete_with_data(&self, infohash: &str) -> Result<(), DownloaderError> {
            self.deleted.lock().unwrap().push(infohash.to_owned());
            if let Some(status) = self.delete_error_status {
                return Err(DownloaderError::Http(status));
            }
            self.torrents
                .lock()
                .unwrap()
                .retain(|item| !item.hash.eq_ignore_ascii_case(infohash));
            Ok(())
        }

        async fn apply_global_limits(
            &self,
            _upload_limit: Option<u64>,
            _download_limit: Option<u64>,
        ) -> Result<(), DownloaderError> {
            Ok(())
        }
    }

    fn downloader_config() -> DownloaderConfig {
        DownloaderConfig {
            id: "d".to_owned(),
            name: "d".to_owned(),
            kind: DownloaderKind::Qbittorrent,
            base_url: Url::parse("http://127.0.0.1:1").unwrap(),
            username: String::new(),
            password: String::new(),
            default_path: "/downloads".to_owned(),
            free_space_threshold_bytes: 100,
            global_upload_limit_bytes_per_sec: None,
            global_download_limit_bytes_per_sec: None,
            default_torrent_upload_limit_bytes_per_sec: None,
            default_torrent_download_limit_bytes_per_sec: None,
            enabled: true,
        }
    }

    fn site_config() -> SiteAccountConfig {
        SiteAccountConfig {
            id: "s".to_owned(),
            name: "s".to_owned(),
            plugin_id: "carpt".to_owned(),
            base_url: Url::parse("http://127.0.0.1:1").unwrap(),
            enabled: true,
            credentials: BTreeMap::new(),
            max_pages: 1,
            request_interval_secs: 0,
        }
    }

    fn deletion_policy() -> DeletionPolicyConfig {
        DeletionPolicyConfig {
            id: "p".to_owned(),
            downloader_id: "d".to_owned(),
            enabled: true,
            expression: Some(ExpressionConfig::Condition {
                field: ConditionField::SeedingTime,
                operator: ConditionOperator::GreaterThan,
                value: ConditionValue::Number { value: 10.0 },
            }),
            sort: vec![SortConfig {
                field: SortField::SeedingTime,
                direction: SortDirection::Desc,
            }],
        }
    }

    fn managed_view(hash: &str) -> TorrentView {
        TorrentView {
            hash: hash.to_owned(),
            name: "managed".to_owned(),
            size: 10,
            downloaded: 10,
            progress: Some(1.0),
            category: MANAGED_CATEGORY.to_owned(),
            completion_on: Some(utc_now_seconds() - 100),
            seeding_time: Some(100),
            ratio: Some(-1.0),
            upspeed: Some(0),
            uploaded: Some(100),
            added_on: Some(utc_now_seconds() - 200),
        }
    }

    async fn test_database(label: &str) -> (Database, std::path::PathBuf) {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "pt-flow-engine-{label}-{}-{sequence}.sqlite",
            std::process::id()
        ));
        let _ = tokio::fs::remove_file(&path).await;
        (Database::connect(&path).await.unwrap(), path)
    }

    async fn close_test_database(database: Database, path: std::path::PathBuf) {
        database.pool().close().await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-wal")).await;
        let _ = tokio::fs::remove_file(path.with_extension("sqlite-shm")).await;
    }

    fn torrent() -> NormalizedTorrent {
        NormalizedTorrent {
            id: "1".to_owned(),
            title: "test".to_owned(),
            subtitle: None,
            size_bytes: Some(10),
            published_at: Some(900),
            promo: PromoKind::Free,
            promo_ends_at: None,
            hit_and_run: Some(false),
            seeders: None,
            leechers: None,
            completed: None,
        }
    }

    fn rule() -> DownloadRuleConfig {
        DownloadRuleConfig {
            id: "r".to_owned(),
            name: "r".to_owned(),
            downloader_id: "d".to_owned(),
            site_account_id: "s".to_owned(),
            enabled: true,
            scan_interval_secs: 180,
            max_publish_age_secs: 200,
            min_promo_remaining_secs: 500,
            min_size_bytes: None,
            max_size_bytes: None,
            exclude_hit_and_run: true,
            max_concurrent_downloads: 3,
            save_path: None,
            upload_limit_bytes_per_sec: None,
            download_limit_bytes_per_sec: None,
        }
    }

    #[test]
    fn age_or_promotion_remaining_can_pass() {
        assert!(evaluate(Some(&rule()), &torrent(), 1000).is_empty());
        let mut old = torrent();
        old.published_at = Some(100);
        old.promo_ends_at = Some(1600);
        assert!(evaluate(Some(&rule()), &old, 1000).is_empty());
    }

    #[test]
    fn both_unknown_rejects_automatic_download() {
        let mut item = torrent();
        item.published_at = None;
        assert_eq!(evaluate(Some(&rule()), &item, 1000).len(), 1);
    }

    #[test]
    fn seeding_time_requires_natural_and_actual_time() {
        let expression = deletion_policy().expression.unwrap();
        let mut conditions = Vec::new();
        let metrics = DeletionMetrics {
            size_bytes: Some(1),
            is_complete: Some(true),
            completed_at: Some(900),
            seeding_time_secs: Some(5),
            ratio: Some(f64::INFINITY),
            upload_speed_bytes_per_sec: Some(0),
            uploaded_bytes: Some(0),
            added_at: 800,
        };
        assert_eq!(
            evaluate_expression(&expression, &metrics, 1000, &mut conditions),
            Tri::False
        );
        assert_eq!(conditions.len(), 1);
    }

    #[test]
    fn missing_metric_never_becomes_a_delete_candidate() {
        let expression = deletion_policy().expression.unwrap();
        let mut conditions = Vec::new();
        let metrics = DeletionMetrics {
            size_bytes: Some(1),
            is_complete: Some(true),
            completed_at: Some(900),
            seeding_time_secs: None,
            ratio: None,
            upload_speed_bytes_per_sec: None,
            uploaded_bytes: None,
            added_at: 800,
        };
        assert_eq!(
            evaluate_expression(&expression, &metrics, 1000, &mut conditions),
            Tri::Unknown
        );
        assert!(conditions[0].missing);
    }

    #[tokio::test]
    async fn add_confirmation_tolerates_delayed_downloader_visibility() {
        let hash = "00112233445566778899aabbccddeeff00112233";
        let mock = MockDownloader::new([150], vec![managed_view(hash)]);
        mock.hidden_find_attempts.store(2, AtomicOrdering::Release);

        assert!(
            confirm_managed_torrent(&mock, hash, 5, Duration::ZERO)
                .await
                .unwrap()
        );
        assert_eq!(mock.hidden_find_attempts.load(AtomicOrdering::Acquire), 0);
    }

    #[tokio::test]
    async fn reclaim_deletes_existing_database_owned_torrent_and_stops_above_threshold() {
        let (database, path) = test_database("reclaim").await;
        let hash = "0123456789012345678901234567890123456789";
        database
            .record_successful_add("d", hash, "site", "torrent", "rule", 1)
            .await
            .unwrap();
        let mock = MockDownloader::new([50, 150], vec![managed_view(hash)]);
        let mut config = AppConfig::default();
        config.system.deletion_attempt_interval_secs = 0;
        let downloader_config = downloader_config();
        let policy = deletion_policy();
        let report =
            reclaim_with_downloader(&config, &database, &downloader_config, Some(&policy), &mock)
                .await
                .unwrap();
        assert_eq!(report.deleted, 1);
        assert_eq!(report.state, InstanceState::Normal);
        assert_eq!(mock.deleted.lock().unwrap().as_slice(), &[hash]);
        assert!(
            database
                .active_managed_torrent("d", hash)
                .await
                .unwrap()
                .is_none()
        );
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn reclaim_adopts_and_deletes_manually_categorized_torrent() {
        let (database, path) = test_database("manual-reclaim").await;
        let hash = "1234567890abcdef1234567890abcdef12345678";
        let mock = MockDownloader::new([50, 150], vec![managed_view(hash)]);
        let mut config = AppConfig::default();
        config.system.deletion_attempt_interval_secs = 0;

        let report = reclaim_with_downloader(
            &config,
            &database,
            &downloader_config(),
            Some(&deletion_policy()),
            &mock,
        )
        .await
        .unwrap();

        assert_eq!(report.candidate_count, 1);
        assert_eq!(report.deleted, 1);
        assert_eq!(mock.deleted.lock().unwrap().as_slice(), &[hash]);
        assert!(
            database
                .active_managed_torrent("d", hash)
                .await
                .unwrap()
                .is_none()
        );
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn reclaim_deletes_candidates_in_configured_seeding_time_descending_order() {
        let (database, path) = test_database("reclaim-sort-order").await;
        let oldest_hash = "1111111111111111111111111111111111111111";
        let middle_hash = "2222222222222222222222222222222222222222";
        let newest_hash = "3333333333333333333333333333333333333333";
        let mut oldest = managed_view(oldest_hash);
        oldest.seeding_time = Some(300);
        let mut middle = managed_view(middle_hash);
        middle.seeding_time = Some(100);
        let mut newest = managed_view(newest_hash);
        newest.seeding_time = Some(20);
        let mock = MockDownloader::new([50, 50, 50, 150], vec![newest, oldest, middle]);
        let mut config = AppConfig::default();
        config.system.deletion_attempt_interval_secs = 0;

        let report = reclaim_with_downloader(
            &config,
            &database,
            &downloader_config(),
            Some(&deletion_policy()),
            &mock,
        )
        .await
        .unwrap();

        assert_eq!(report.deleted, 3);
        assert_eq!(
            mock.deleted.lock().unwrap().as_slice(),
            &[oldest_hash, middle_hash, newest_hash]
        );
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn deletion_preview_includes_manual_category_without_adopting_it() {
        let (database, path) = test_database("manual-preview").await;
        let hash = "234567890abcdef1234567890abcdef123456789";
        let mock = MockDownloader::new([150], vec![managed_view(hash)]);
        let expression = deletion_policy().expression.unwrap();

        let evaluated = load_evaluated_managed(
            &database,
            &downloader_config(),
            &mock,
            Some(&expression),
            utc_now_seconds(),
            false,
        )
        .await
        .unwrap();

        assert_eq!(evaluated.len(), 1);
        assert!(evaluated[0].category_adopted);
        assert!(evaluated[0].result.allows_delete());
        assert!(
            database
                .active_managed_torrent("d", hash)
                .await
                .unwrap()
                .is_none()
        );
        assert!(mock.deleted.lock().unwrap().is_empty());
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn reclaim_never_adopts_or_deletes_torrent_outside_managed_category() {
        let (database, path) = test_database("outside-category").await;
        let hash = "34567890abcdef1234567890abcdef1234567890";
        let mut outside = managed_view(hash);
        outside.category = "other".to_owned();
        let mock = MockDownloader::new([50], vec![outside]);
        let mut config = AppConfig::default();
        config.system.deletion_attempt_interval_secs = 0;

        let report = reclaim_with_downloader(
            &config,
            &database,
            &downloader_config(),
            Some(&deletion_policy()),
            &mock,
        )
        .await
        .unwrap();

        assert_eq!(report.candidate_count, 0);
        assert_eq!(report.deleted, 0);
        assert!(mock.deleted.lock().unwrap().is_empty());
        assert!(
            database
                .active_managed_torrent("d", hash)
                .await
                .unwrap()
                .is_none()
        );
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn third_real_delete_failure_persists_global_pause() {
        let (database, path) = test_database("pause").await;
        let hash = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        database
            .record_successful_add("d", hash, "site", "torrent", "rule", 1)
            .await
            .unwrap();
        database
            .record_delete_failure("d", hash, "first")
            .await
            .unwrap();
        database
            .record_delete_failure("d", hash, "second")
            .await
            .unwrap();
        let mut mock = MockDownloader::new([50], vec![managed_view(hash)]);
        mock.delete_error_status = Some(reqwest::StatusCode::BAD_REQUEST);
        let mut config = AppConfig::default();
        config.system.deletion_attempt_interval_secs = 0;
        let report = reclaim_with_downloader(
            &config,
            &database,
            &downloader_config(),
            Some(&deletion_policy()),
            &mock,
        )
        .await
        .unwrap();
        assert_eq!(report.failed, 1);
        assert!(report.global_paused);
        assert!(database.global_paused().await.unwrap());
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn downloader_outage_during_delete_does_not_trip_breaker() {
        let (database, path) = test_database("delete-connectivity").await;
        let hash = "bcdefabcdefabcdefabcdefabcdefabcdefabcde";
        database
            .record_successful_add("d", hash, "site", "torrent", "rule", 1)
            .await
            .unwrap();
        database
            .record_delete_failure("d", hash, "first")
            .await
            .unwrap();
        database
            .record_delete_failure("d", hash, "second")
            .await
            .unwrap();
        let mut mock = MockDownloader::new([50], vec![managed_view(hash)]);
        mock.delete_error_status = Some(reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let mut config = AppConfig::default();
        config.system.deletion_attempt_interval_secs = 0;

        let report = reclaim_with_downloader(
            &config,
            &database,
            &downloader_config(),
            Some(&deletion_policy()),
            &mock,
        )
        .await
        .unwrap();

        assert_eq!(report.state, InstanceState::Offline);
        assert_eq!(report.failed, 0);
        assert!(!report.global_paused);
        assert!(!database.global_paused().await.unwrap());
        assert_eq!(
            database
                .delete_failure_count_since(utc_now_seconds() - 24 * 60 * 60)
                .await
                .unwrap(),
            2
        );
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn delete_confirmation_http_error_does_not_trip_breaker() {
        for status in [
            reqwest::StatusCode::BAD_REQUEST,
            reqwest::StatusCode::FORBIDDEN,
        ] {
            let (database, path) = test_database("delete-confirmation-unknown").await;
            let hash = "dcdefabcdefabcdefabcdefabcdefabcdefabcde";
            database
                .record_successful_add("d", hash, "site", "torrent", "rule", 1)
                .await
                .unwrap();
            database
                .record_delete_failure("d", hash, "first")
                .await
                .unwrap();
            database
                .record_delete_failure("d", hash, "second")
                .await
                .unwrap();
            let mut mock = MockDownloader::new([50], vec![managed_view(hash)]);
            mock.confirmation_error_status = Some(status);
            let mut config = AppConfig::default();
            config.system.deletion_attempt_interval_secs = 0;

            let report = reclaim_with_downloader(
                &config,
                &database,
                &downloader_config(),
                Some(&deletion_policy()),
                &mock,
            )
            .await
            .unwrap();

            assert_eq!(report.state, InstanceState::SpaceUnknown);
            assert_eq!(report.failed, 0);
            assert!(!report.global_paused);
            assert!(!database.global_paused().await.unwrap());
            assert_eq!(
                database
                    .delete_failure_count_since(utc_now_seconds() - 24 * 60 * 60)
                    .await
                    .unwrap(),
                2
            );
            close_test_database(database, path).await;
        }
    }

    #[tokio::test]
    async fn config_guard_stops_reclaim_before_the_next_candidate() {
        let (database, path) = test_database("reclaim-config-guard").await;
        let first_hash = "e111111111111111111111111111111111111111";
        let second_hash = "e222222222222222222222222222222222222222";
        let third_hash = "e333333333333333333333333333333333333333";
        let mock = MockDownloader::new(
            [50, 50],
            vec![
                managed_view(first_hash),
                managed_view(second_hash),
                managed_view(third_hash),
            ],
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let guard_calls = calls.clone();
        let guard: FlowGuard =
            Arc::new(move || guard_calls.fetch_add(1, AtomicOrdering::AcqRel) == 0);
        let mut config = AppConfig::default();
        config.system.deletion_attempt_interval_secs = 0;

        let report = reclaim_with_downloader_guarded(
            &config,
            &database,
            &downloader_config(),
            Some(&deletion_policy()),
            &mock,
            &guard,
        )
        .await
        .unwrap();

        assert_eq!(report.state, InstanceState::RuleSuspended);
        assert_eq!(report.deleted, 1);
        assert_eq!(mock.deleted.lock().unwrap().len(), 1);
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn pending_add_is_reconciled_when_the_task_becomes_visible_late() {
        let (database, path) = test_database("pending-add-reconcile").await;
        let hash = "f1234567890abcdef1234567890abcdef1234567";
        database
            .try_claim_add("carpt", "1", "d", "r", hash, 120)
            .await
            .unwrap();
        database
            .mark_add_pending("carpt", "1", "still indexing", 30)
            .await
            .unwrap();
        let mock = MockDownloader::new([150], vec![managed_view(hash)]);

        reconcile_add_attempt(
            &database,
            &site_config(),
            &rule(),
            &downloader_config(),
            &mock,
            "1",
        )
        .await
        .unwrap();

        assert!(
            database
                .was_site_torrent_downloaded("carpt", "1")
                .await
                .unwrap()
        );
        assert!(
            database
                .add_attempt_record("carpt", "1")
                .await
                .unwrap()
                .is_none()
        );
        let managed = database
            .active_managed_torrent("d", hash)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(managed.site_plugin_id, "carpt");
        assert_eq!(managed.site_torrent_id, "1");
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn manual_scan_explains_the_persisted_global_pause() {
        let (database, path) = test_database("scan-global-pause").await;
        database.set_global_paused(true).await.unwrap();

        let report = scan_rule(&AppConfig::default(), &database, "missing")
            .await
            .unwrap();

        assert_eq!(
            report.skip_reason.as_deref(),
            Some("自动任务已因删除失败进入全局暂停，请先检查并手工恢复")
        );
        close_test_database(database, path).await;
    }

    #[tokio::test]
    async fn reclaim_persists_first_observed_completion_time() {
        let (database, path) = test_database("completion-fallback").await;
        let hash = "cdefabcdefabcdefabcdefabcdefabcdefabcdef";
        database
            .record_successful_add("d", hash, "site", "torrent", "rule", 1)
            .await
            .unwrap();
        let mut completed = managed_view(hash);
        completed.completion_on = None;
        completed.seeding_time = None;
        let mock = MockDownloader::new([50], vec![completed]);

        let evaluated = load_evaluated_managed(
            &database,
            &downloader_config(),
            &mock,
            deletion_policy().expression.as_ref(),
            utc_now_seconds(),
            true,
        )
        .await
        .unwrap();

        assert_eq!(evaluated.len(), 1);
        assert!(evaluated[0].metrics.completed_at.is_some());
        assert!(
            database
                .active_managed_torrent("d", hash)
                .await
                .unwrap()
                .unwrap()
                .first_seen_complete_at
                .is_some()
        );
        close_test_database(database, path).await;
    }
}
