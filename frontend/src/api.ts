export type AdminAccount = {
  id: number
  username: string
  uses_default_password: boolean
}

export type SystemStatus = {
  global_pause: boolean
  delete_failures_24h: number
  auto_tasks_enabled: boolean
  timezone: string
  site_count: number
  downloader_count: number
  rule_count: number
}

export type SystemConfig = {
  timezone: string
  auto_tasks_enabled: boolean
  web_bind: string
  web_port: number
  reconnect_interval_secs: number
  deletion_retry_interval_secs: number
  deletion_attempt_interval_secs: number
}

export type SiteAccountConfig = {
  id: string
  name: string
  plugin_id: 'mteam' | 'carpt'
  base_url: string
  enabled: boolean
  credentials: Record<string, string>
  max_pages: number
  request_interval_secs: number
}

export type DownloaderKind = 'qbittorrent' | 'transmission' | 'rutorrent'

export type DownloaderConfig = {
  id: string
  name: string
  kind: DownloaderKind
  base_url: string
  username: string
  password: string
  default_path: string
  free_space_threshold_bytes: number
  global_upload_limit_bytes_per_sec: number | null
  global_download_limit_bytes_per_sec: number | null
  default_torrent_upload_limit_bytes_per_sec: number | null
  default_torrent_download_limit_bytes_per_sec: number | null
  enabled: boolean
}

export type DownloaderRuntimeStatus = {
  id: string
  connected: boolean
  version: string | null
  uploaded_bytes: number | null
  free_space_bytes: number | null
  error: string | null
}

export type DownloadRuleConfig = {
  id: string
  name: string
  downloader_id: string
  site_account_id: string
  enabled: boolean
  scan_interval_secs: number
  max_publish_age_secs: number
  min_promo_remaining_secs: number
  min_size_bytes: number | null
  max_size_bytes: number | null
  exclude_hit_and_run: boolean
  max_concurrent_downloads: number
  save_path: string | null
  upload_limit_bytes_per_sec: number | null
  download_limit_bytes_per_sec: number | null
}

export type ConditionField = 'seeding_time' | 'size' | 'ratio' | 'is_complete' | 'upload_speed' | 'uploaded_bytes'
export type ConditionOperator = 'greater_than' | 'greater_than_or_equal' | 'less_than' | 'less_than_or_equal' | 'inside_closed_range' | 'outside_closed_range' | 'is'
export type ConditionValue =
  | { kind: 'number'; value: number }
  | { kind: 'range'; min: number; max: number }
  | { kind: 'boolean'; value: boolean }

export type ExpressionConfig =
  | { node: 'group'; operator: 'and' | 'or'; children: ExpressionConfig[] }
  | { node: 'condition'; field: ConditionField; operator: ConditionOperator; value: ConditionValue }

export type SortField = 'seeding_time' | 'size' | 'ratio' | 'upload_speed' | 'uploaded_bytes' | 'completed_at' | 'added_at'
export type SortConfig = { field: SortField; direction: 'asc' | 'desc' }

export type DeletionPolicyConfig = {
  id: string
  downloader_id: string
  enabled: boolean
  expression: ExpressionConfig | null
  sort: SortConfig[]
}

export type AppConfig = {
  version: number
  system: SystemConfig
  sites: SiteAccountConfig[]
  downloaders: DownloaderConfig[]
  download_rules: DownloadRuleConfig[]
  deletion_policies: DeletionPolicyConfig[]
}

export type ConfigResponse = {
  revision: number
  config: AppConfig
  saved_secrets: string[]
}

export type PromoKind = 'free' | 'two_x_free' | 'other'

export type NormalizedTorrent = {
  id: string
  title: string
  subtitle: string | null
  size_bytes: number | null
  published_at: number | null
  promo: PromoKind
  promo_ends_at: number | null
  hit_and_run: boolean | null
  seeders: number | null
  leechers: number | null
  completed: number | null
}

export type EvaluatedTorrent = NormalizedTorrent & {
  eligible: boolean
  rejection_reasons: string[]
  downloaded: boolean
  final_failed: boolean
}

export type TorrentSearchResult = {
  page: number
  total: number | null
  has_more: boolean
  torrents: EvaluatedTorrent[]
}

export type SubmissionResult = {
  added: boolean
  message: string
  infohash: string | null
}

export type ScanReport = {
  inspected: number
  eligible: number
  added: number
  skipped: number
  failed: number
  skip_reason: string | null
}

export type Tri = 'true' | 'false' | 'unknown'
export type InstanceState = 'normal' | 'reclaiming' | 'waiting_no_candidate' | 'offline' | 'space_unknown' | 'rule_suspended'

export type ConditionPreview = {
  field: ConditionField
  result: Tri
  actual: string
  missing: boolean
}

export type DeletionTorrentPreview = {
  infohash: string
  name: string
  category_adopted: boolean
  size_bytes: number | null
  is_complete: boolean | null
  completed_at: number | null
  seeding_time_secs: number | null
  ratio: string | null
  upload_speed_bytes_per_sec: number | null
  uploaded_bytes: number | null
  added_at: number
  expression_result: Tri
  eligible: boolean
  conditions: ConditionPreview[]
}

export type DeletionPreview = {
  downloader_id: string
  state: InstanceState
  global_paused: boolean
  free_space_bytes: number
  threshold_bytes: number
  managed_count: number
  candidate_count: number
  torrents: DeletionTorrentPreview[]
}

export class ApiError extends Error {
  constructor(public status: number, public code: string, message: string) {
    super(message)
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, {
    credentials: 'same-origin',
    headers: { 'Content-Type': 'application/json', ...init?.headers },
    ...init,
  })
  if (!response.ok) {
    const payload = await response.json().catch(() => ({ error: 'request_failed', message: '请求失败' }))
    throw new ApiError(response.status, payload.error ?? 'request_failed', payload.message ?? '请求失败')
  }
  if (response.status === 204) return undefined as T
  return response.json() as Promise<T>
}

export const api = {
  me: () => request<AdminAccount>('/api/v1/auth/me'),
  login: (username: string, password: string) =>
    request<AdminAccount>('/api/v1/auth/login', {
      method: 'POST',
      body: JSON.stringify({ username, password }),
    }),
  logout: () => request<void>('/api/v1/auth/logout', { method: 'POST' }),
  changePassword: (currentPassword: string, newPassword: string) =>
    request<void>('/api/v1/auth/password', {
      method: 'POST',
      body: JSON.stringify({ current_password: currentPassword, new_password: newPassword }),
    }),
  systemStatus: () => request<SystemStatus>('/api/v1/system/status'),
  resumeAutomaticTasks: () => request<void>('/api/v1/system/resume', { method: 'POST' }),
  config: () => request<ConfigResponse>('/api/v1/config'),
  saveConfig: (revision: number, config: AppConfig) =>
    request<ConfigResponse>('/api/v1/config', {
      method: 'PUT',
      body: JSON.stringify({ revision, config }),
    }),
  downloaderStatuses: () => request<DownloaderRuntimeStatus[]>('/api/v1/downloaders/status'),
  testDownloader: (id: string) =>
    request<DownloaderRuntimeStatus>(`/api/v1/downloaders/${encodeURIComponent(id)}/test`, { method: 'POST' }),
  testSite: (id: string) =>
    request<{ connected: boolean }>(`/api/v1/sites/${encodeURIComponent(id)}/test`, { method: 'POST' }),
  searchTorrents: (input: { site_id: string; rule_id?: string; keyword?: string; page: number; page_size: number }) =>
    request<TorrentSearchResult>('/api/v1/torrents/search', {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  submitTorrent: (ruleId: string, torrentId: string) =>
    request<SubmissionResult>('/api/v1/torrents/submit', {
      method: 'POST',
      body: JSON.stringify({ rule_id: ruleId, torrent_id: torrentId }),
    }),
  scanRule: (ruleId: string) =>
    request<ScanReport>(`/api/v1/rules/${encodeURIComponent(ruleId)}/scan`, { method: 'POST' }),
  previewDeletionPolicy: (policyId: string) =>
    request<DeletionPreview>(`/api/v1/deletion-policies/${encodeURIComponent(policyId)}/preview`),
}
