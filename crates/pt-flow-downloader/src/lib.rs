use async_trait::async_trait;
use bytes::Bytes;
use reqwest::{Client, StatusCode, multipart};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use thiserror::Error;
use url::Url;

pub const MANAGED_CATEGORY: &str = "pt-flow";

#[derive(Debug, Clone)]
pub struct AddTorrentRequest {
    pub torrent: Bytes,
    pub file_name: String,
    pub save_path: String,
    pub upload_limit: Option<u64>,
    pub download_limit: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TorrentView {
    pub hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub downloaded: u64,
    #[serde(default)]
    pub progress: Option<f64>,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub completion_on: Option<i64>,
    #[serde(default)]
    pub seeding_time: Option<i64>,
    #[serde(default)]
    pub ratio: Option<f64>,
    #[serde(default)]
    pub upspeed: Option<i64>,
    #[serde(default)]
    pub uploaded: Option<i64>,
    #[serde(default)]
    pub added_on: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DownloaderInfo {
    pub version: String,
    pub free_space_bytes: u64,
    pub uploaded_bytes: Option<u64>,
}

impl TorrentView {
    pub fn is_complete(&self) -> bool {
        self.progress
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map_or(self.size > 0 && self.downloaded >= self.size, |value| {
                value >= 1.0
            })
    }

    pub fn completed_at(&self) -> Option<i64> {
        self.completion_on.filter(|value| *value > 0)
    }

    pub fn seeding_time_secs(&self) -> Option<u64> {
        self.seeding_time
            .filter(|value| *value >= 0)
            .and_then(|value| u64::try_from(value).ok())
    }

    /// qBittorrent uses -1 for an infinite ratio.
    pub fn normalized_ratio(&self) -> Option<f64> {
        self.ratio.and_then(|value| {
            if value == -1.0 {
                Some(f64::INFINITY)
            } else if value.is_finite() && value >= 0.0 {
                Some(value)
            } else {
                None
            }
        })
    }

    pub fn upload_speed_bytes_per_sec(&self) -> Option<u64> {
        self.upspeed
            .filter(|value| *value >= 0)
            .and_then(|value| u64::try_from(value).ok())
    }

    pub fn uploaded_bytes(&self) -> Option<u64> {
        self.uploaded
            .filter(|value| *value >= 0)
            .and_then(|value| u64::try_from(value).ok())
    }

    pub fn added_at(&self) -> Option<i64> {
        self.added_on.filter(|value| *value > 0)
    }
}

#[derive(Debug, Error)]
pub enum DownloaderError {
    #[error("下载器类型 {0} 尚未实现")]
    Unsupported(String),
    #[error("下载器请求失败: {0}")]
    Request(#[from] reqwest::Error),
    #[error("下载器返回 HTTP {0}")]
    Http(StatusCode),
    #[error("qBittorrent 登录失败，请检查地址、用户名和密码")]
    Authentication,
    #[error("下载器返回错误: {0}")]
    Api(String),
    #[error("下载器没有返回磁盘剩余空间")]
    SpaceUnavailable,
    #[error("种子文件无效: {0}")]
    InvalidTorrent(String),
}

impl DownloaderError {
    pub fn is_connectivity_failure(&self) -> bool {
        match self {
            Self::Request(_) | Self::Authentication => true,
            Self::Http(status) => {
                status.is_server_error()
                    || matches!(
                        *status,
                        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
                    )
            }
            Self::Unsupported(_)
            | Self::Api(_)
            | Self::SpaceUnavailable
            | Self::InvalidTorrent(_) => false,
        }
    }
}

#[async_trait]
pub trait Downloader: Send + Sync {
    async fn test_connection(&self) -> Result<DownloaderInfo, DownloaderError>;
    async fn free_space(&self) -> Result<u64, DownloaderError>;
    async fn add_torrent(&self, request: AddTorrentRequest) -> Result<String, DownloaderError>;
    async fn list_managed(&self) -> Result<Vec<TorrentView>, DownloaderError>;
    async fn find_by_infohash(
        &self,
        infohash: &str,
    ) -> Result<Option<TorrentView>, DownloaderError>;
    async fn delete_with_data(&self, infohash: &str) -> Result<(), DownloaderError>;
    async fn apply_global_limits(
        &self,
        upload_limit: Option<u64>,
        download_limit: Option<u64>,
    ) -> Result<(), DownloaderError>;
}

pub struct QbittorrentAdapter {
    client: Client,
    base_url: Url,
    username: String,
    password: String,
}

impl QbittorrentAdapter {
    pub fn new(base_url: Url, username: String, password: String) -> Result<Self, DownloaderError> {
        Ok(Self {
            client: Client::builder()
                .cookie_store(true)
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(45))
                .build()?,
            base_url,
            username,
            password,
        })
    }

    fn endpoint(&self, path: &str) -> Result<Url, DownloaderError> {
        Url::parse(&format!(
            "{}/api/v2/{}",
            self.base_url.as_str().trim_end_matches('/'),
            path.trim_start_matches('/')
        ))
        .map_err(|error| DownloaderError::Api(error.to_string()))
    }

    async fn login(&self) -> Result<(), DownloaderError> {
        let response = self
            .client
            .post(self.endpoint("auth/login")?)
            .form(&[("username", &self.username), ("password", &self.password)])
            .send()
            .await?;
        if response.status() == StatusCode::FORBIDDEN {
            return Err(DownloaderError::Authentication);
        }
        if !response.status().is_success() {
            return Err(DownloaderError::Http(response.status()));
        }
        let body = response.text().await?;
        if !body.trim().eq_ignore_ascii_case("ok.") {
            return Err(DownloaderError::Authentication);
        }
        Ok(())
    }

    async fn authenticated_get(&self, path: &str) -> Result<reqwest::Response, DownloaderError> {
        self.login().await?;
        let response = self.client.get(self.endpoint(path)?).send().await?;
        if !response.status().is_success() {
            return Err(DownloaderError::Http(response.status()));
        }
        Ok(response)
    }
}

#[derive(Deserialize)]
struct MainData {
    server_state: ServerState,
}

#[derive(Deserialize)]
struct ServerState {
    free_space_on_disk: Option<i64>,
    alltime_ul: Option<i64>,
}

#[async_trait]
impl Downloader for QbittorrentAdapter {
    async fn test_connection(&self) -> Result<DownloaderInfo, DownloaderError> {
        self.login().await?;
        let version_response = self
            .client
            .get(self.endpoint("app/version")?)
            .send()
            .await?;
        if !version_response.status().is_success() {
            return Err(DownloaderError::Http(version_response.status()));
        }
        let version = version_response.text().await?;
        let state_response = self
            .client
            .get(self.endpoint("sync/maindata")?)
            .send()
            .await?;
        if !state_response.status().is_success() {
            return Err(DownloaderError::Http(state_response.status()));
        }
        let data: MainData = state_response.json().await?;
        let free_space_bytes = data
            .server_state
            .free_space_on_disk
            .filter(|value| *value >= 0)
            .and_then(|value| u64::try_from(value).ok())
            .ok_or(DownloaderError::SpaceUnavailable)?;
        let uploaded_bytes = data
            .server_state
            .alltime_ul
            .filter(|value| *value >= 0)
            .and_then(|value| u64::try_from(value).ok());
        Ok(DownloaderInfo {
            version: version.trim().to_owned(),
            free_space_bytes,
            uploaded_bytes,
        })
    }

    async fn free_space(&self) -> Result<u64, DownloaderError> {
        let data: MainData = self
            .authenticated_get("sync/maindata")
            .await?
            .json()
            .await?;
        let value = data
            .server_state
            .free_space_on_disk
            .filter(|value| *value >= 0)
            .ok_or(DownloaderError::SpaceUnavailable)?;
        u64::try_from(value).map_err(|_| DownloaderError::SpaceUnavailable)
    }

    async fn add_torrent(&self, request: AddTorrentRequest) -> Result<String, DownloaderError> {
        let infohash = torrent_infohash(&request.torrent)?;
        self.login().await?;
        let torrent_part = multipart::Part::bytes(request.torrent.to_vec())
            .file_name(request.file_name)
            .mime_str("application/x-bittorrent")?;
        let mut form = multipart::Form::new()
            .part("torrents", torrent_part)
            .text("savepath", request.save_path)
            .text("category", MANAGED_CATEGORY);
        if let Some(limit) = request.upload_limit {
            form = form.text("upLimit", limit.min(i64::MAX as u64).to_string());
        }
        if let Some(limit) = request.download_limit {
            form = form.text("dlLimit", limit.min(i64::MAX as u64).to_string());
        }
        let response = self
            .client
            .post(self.endpoint("torrents/add")?)
            .multipart(form)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(DownloaderError::Http(response.status()));
        }
        let body = response.text().await?;
        if !body.trim().is_empty() && !body.trim().eq_ignore_ascii_case("ok.") {
            return Err(DownloaderError::Api(body.trim().to_owned()));
        }
        Ok(infohash)
    }

    async fn list_managed(&self) -> Result<Vec<TorrentView>, DownloaderError> {
        self.login().await?;
        let response = self
            .client
            .get(self.endpoint("torrents/info")?)
            .query(&[("category", MANAGED_CATEGORY)])
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(DownloaderError::Http(response.status()));
        }
        Ok(response.json().await?)
    }

    async fn find_by_infohash(
        &self,
        infohash: &str,
    ) -> Result<Option<TorrentView>, DownloaderError> {
        if !valid_infohash(infohash) {
            return Err(DownloaderError::Api("infohash 格式无效".to_owned()));
        }
        self.login().await?;
        let response = self
            .client
            .get(self.endpoint("torrents/info")?)
            .query(&[("hashes", infohash)])
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(DownloaderError::Http(response.status()));
        }
        Ok(response
            .json::<Vec<TorrentView>>()
            .await?
            .into_iter()
            .find(|torrent| torrent.hash.eq_ignore_ascii_case(infohash)))
    }

    async fn delete_with_data(&self, infohash: &str) -> Result<(), DownloaderError> {
        if !valid_infohash(infohash) {
            return Err(DownloaderError::Api("infohash 格式无效".to_owned()));
        }
        self.login().await?;
        let response = self
            .client
            .post(self.endpoint("torrents/delete")?)
            .form(&[("hashes", infohash), ("deleteFiles", "true")])
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(DownloaderError::Http(response.status()));
        }
        let body = response.text().await?;
        if !body.trim().is_empty() && !body.trim().eq_ignore_ascii_case("ok.") {
            return Err(DownloaderError::Api(body.trim().to_owned()));
        }
        Ok(())
    }

    async fn apply_global_limits(
        &self,
        upload_limit: Option<u64>,
        download_limit: Option<u64>,
    ) -> Result<(), DownloaderError> {
        for (path, limit) in [
            ("transfer/setUploadLimit", upload_limit),
            ("transfer/setDownloadLimit", download_limit),
        ] {
            let Some(limit) = limit else {
                continue;
            };
            self.login().await?;
            let response = self
                .client
                .post(self.endpoint(path)?)
                .form(&[("limit", limit.min(i64::MAX as u64).to_string())])
                .send()
                .await?;
            if !response.status().is_success() {
                return Err(DownloaderError::Http(response.status()));
            }
            let body = response.text().await?;
            if !body.trim().is_empty() && !body.trim().eq_ignore_ascii_case("ok.") {
                return Err(DownloaderError::Api(body.trim().to_owned()));
            }
        }
        Ok(())
    }
}

fn valid_infohash(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn torrent_infohash(bytes: &[u8]) -> Result<String, DownloaderError> {
    if bytes.first() != Some(&b'd') {
        return Err(DownloaderError::InvalidTorrent("顶层必须是字典".to_owned()));
    }
    let mut cursor = 1;
    while cursor < bytes.len() && bytes[cursor] != b'e' {
        let key = parse_bytes(bytes, &mut cursor)?;
        let value_start = cursor;
        skip_value(bytes, &mut cursor, 0)?;
        if key == b"info" {
            return Ok(hex::encode(Sha1::digest(&bytes[value_start..cursor])));
        }
    }
    Err(DownloaderError::InvalidTorrent("缺少 info 字典".to_owned()))
}

fn parse_bytes<'a>(bytes: &'a [u8], cursor: &mut usize) -> Result<&'a [u8], DownloaderError> {
    let start = *cursor;
    while bytes.get(*cursor).is_some_and(u8::is_ascii_digit) {
        *cursor += 1;
    }
    if *cursor == start || bytes.get(*cursor) != Some(&b':') {
        return Err(DownloaderError::InvalidTorrent("字符串长度无效".to_owned()));
    }
    let length = std::str::from_utf8(&bytes[start..*cursor])
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or_else(|| DownloaderError::InvalidTorrent("字符串长度溢出".to_owned()))?;
    *cursor += 1;
    let end = cursor
        .checked_add(length)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| DownloaderError::InvalidTorrent("字符串越界".to_owned()))?;
    let value = &bytes[*cursor..end];
    *cursor = end;
    Ok(value)
}

fn skip_value(bytes: &[u8], cursor: &mut usize, depth: u8) -> Result<(), DownloaderError> {
    if depth > 100 {
        return Err(DownloaderError::InvalidTorrent("嵌套层级过深".to_owned()));
    }
    match bytes.get(*cursor).copied() {
        Some(b'i') => {
            *cursor += 1;
            let end = bytes[*cursor..]
                .iter()
                .position(|byte| *byte == b'e')
                .map(|offset| *cursor + offset)
                .ok_or_else(|| DownloaderError::InvalidTorrent("整数未结束".to_owned()))?;
            if end == *cursor {
                return Err(DownloaderError::InvalidTorrent("空整数".to_owned()));
            }
            *cursor = end + 1;
        }
        Some(b'l' | b'd') => {
            *cursor += 1;
            while bytes.get(*cursor) != Some(&b'e') {
                if *cursor >= bytes.len() {
                    return Err(DownloaderError::InvalidTorrent("容器未结束".to_owned()));
                }
                skip_value(bytes, cursor, depth + 1)?;
            }
            *cursor += 1;
        }
        Some(byte) if byte.is_ascii_digit() => {
            parse_bytes(bytes, cursor)?;
        }
        _ => {
            return Err(DownloaderError::InvalidTorrent(
                "未知的 bencode 类型".to_owned(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_exact_encoded_info_dictionary() {
        let torrent = b"d8:announce3:url4:infod4:name4:test6:lengthi12eee";
        assert_eq!(
            torrent_infohash(torrent).unwrap(),
            hex::encode(Sha1::digest(b"d4:name4:test6:lengthi12ee"))
        );
    }

    #[test]
    fn incomplete_and_complete_use_downloaded_bytes() {
        let mut view = TorrentView {
            hash: String::new(),
            name: String::new(),
            size: 10,
            downloaded: 9,
            progress: None,
            category: MANAGED_CATEGORY.to_owned(),
            ..TorrentView::default()
        };
        assert!(!view.is_complete());
        view.downloaded = 10;
        assert!(view.is_complete());
        view.progress = Some(0.5);
        view.downloaded = 20;
        assert!(!view.is_complete());
    }

    #[test]
    fn main_data_deserializes_qbittorrent_upload_total() {
        let data: MainData = serde_json::from_str(
            r#"{"server_state":{"free_space_on_disk":5368709120,"alltime_ul":123456789}}"#,
        )
        .unwrap();
        assert_eq!(data.server_state.free_space_on_disk, Some(5_368_709_120));
        assert_eq!(data.server_state.alltime_ul, Some(123_456_789));
    }

    #[test]
    fn qbittorrent_metrics_preserve_missing_values_and_normalize_infinite_ratio() {
        let view: TorrentView = serde_json::from_str(
            r#"{"hash":"0123456789012345678901234567890123456789","size":10,"downloaded":10,"category":"pt-flow","completion_on":100,"seeding_time":20,"ratio":-1,"upspeed":30,"uploaded":40,"added_on":50}"#,
        )
        .unwrap();
        assert!(view.is_complete());
        assert_eq!(view.completed_at(), Some(100));
        assert_eq!(view.seeding_time_secs(), Some(20));
        assert_eq!(view.normalized_ratio(), Some(f64::INFINITY));
        assert_eq!(view.upload_speed_bytes_per_sec(), Some(30));
        assert_eq!(view.uploaded_bytes(), Some(40));
        assert_eq!(view.added_at(), Some(50));

        let missing: TorrentView =
            serde_json::from_str(r#"{"hash":"0123456789012345678901234567890123456789"}"#).unwrap();
        assert_eq!(missing.seeding_time_secs(), None);
        assert_eq!(missing.normalized_ratio(), None);
    }

    #[test]
    fn deletion_accepts_only_a_sha1_infohash() {
        assert!(valid_infohash("0123456789012345678901234567890123456789"));
        assert!(!valid_infohash("../all"));
        assert!(!valid_infohash("0123"));
    }

    #[test]
    fn connectivity_failures_are_distinct_from_definite_api_rejections() {
        assert!(DownloaderError::Authentication.is_connectivity_failure());
        assert!(DownloaderError::Http(StatusCode::SERVICE_UNAVAILABLE).is_connectivity_failure());
        assert!(DownloaderError::Http(StatusCode::TOO_MANY_REQUESTS).is_connectivity_failure());
        assert!(!DownloaderError::Http(StatusCode::BAD_REQUEST).is_connectivity_failure());
        assert!(!DownloaderError::Api("Fails.".to_owned()).is_connectivity_failure());
    }
}
