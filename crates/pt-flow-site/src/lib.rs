use std::{collections::HashSet, sync::LazyLock, time::Duration};

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use reqwest::{
    Client, Response, StatusCode,
    header::{COOKIE, REFRESH},
    redirect::Policy,
};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use url::Url;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PromoKind {
    Free,
    TwoXFree,
    Other,
}

impl PromoKind {
    pub const fn is_free(self) -> bool {
        matches!(self, Self::Free | Self::TwoXFree)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NormalizedTorrent {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub size_bytes: Option<u64>,
    pub published_at: Option<i64>,
    pub promo: PromoKind,
    pub promo_ends_at: Option<i64>,
    pub hit_and_run: Option<bool>,
    pub seeders: Option<u64>,
    pub leechers: Option<u64>,
    pub completed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchPage {
    pub page: u32,
    pub total: Option<u64>,
    pub has_more: bool,
    pub torrents: Vec<NormalizedTorrent>,
}

#[derive(Debug, Error)]
pub enum SiteError {
    #[error("站点类型 {0} 尚未实现")]
    Unsupported(String),
    #[error("站点凭据缺失: {0}")]
    MissingCredential(&'static str),
    #[error("站点登录凭据已失效，请更新 Cookie")]
    CredentialsInvalid,
    #[error("站点请求失败: {0}")]
    Request(#[from] reqwest::Error),
    #[error("站点返回 HTTP {status}: {message}")]
    Http {
        status: reqwest::StatusCode,
        message: String,
    },
    #[error("站点 API 返回错误: {0}")]
    Api(String),
    #[error("站点返回的数据格式无法识别: {0}")]
    InvalidResponse(String),
}

#[async_trait]
pub trait SitePlugin: Send + Sync {
    async fn test_connection(&self) -> Result<(), SiteError>;
    async fn search_page(
        &self,
        keyword: Option<&str>,
        page: u32,
        page_size: u32,
    ) -> Result<SearchPage, SiteError>;
    async fn fetch_torrent(&self, id: &str) -> Result<Bytes, SiteError>;
}

pub struct MTeamPlugin {
    client: Client,
    base_url: Url,
    token: String,
    request_interval: Duration,
}

impl MTeamPlugin {
    pub fn new(
        base_url: Url,
        token: String,
        request_interval: Duration,
    ) -> Result<Self, SiteError> {
        if token.trim().is_empty() {
            return Err(SiteError::MissingCredential("API Token"));
        }
        Ok(Self {
            client: Client::builder()
                .http1_only()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(45))
                .user_agent("pt-flow/0.1")
                .build()?,
            base_url,
            token,
            request_interval,
        })
    }

    fn endpoint(&self, path: &str) -> Result<Url, SiteError> {
        let base = self.base_url.as_str().trim_end_matches('/');
        let api = if base.ends_with("/api") {
            base.to_owned()
        } else {
            format!("{base}/api")
        };
        Url::parse(&format!("{api}/{}", path.trim_start_matches('/')))
            .map_err(|error| SiteError::InvalidResponse(error.to_string()))
    }

    async fn api_response(&self, request: reqwest::RequestBuilder) -> Result<Value, SiteError> {
        let response = request.header("x-api-key", &self.token).send().await?;
        let status = response.status();
        if !status.is_success() {
            let message = response.text().await.unwrap_or_default();
            return Err(SiteError::Http {
                status,
                message: message.chars().take(300).collect(),
            });
        }
        let body: Value = response.json().await?;
        let code = body.get("code").and_then(Value::as_str).unwrap_or_default();
        if code != "0" {
            let message = body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("未知错误");
            return Err(SiteError::Api(message.to_owned()));
        }
        body.get("data")
            .cloned()
            .ok_or_else(|| SiteError::InvalidResponse("缺少 data 字段".to_owned()))
    }

    async fn search_discount(
        &self,
        keyword: Option<&str>,
        page: u32,
        page_size: u32,
        discount: &str,
    ) -> Result<SearchPage, SiteError> {
        let mut payload = json!({
            "pageNumber": page,
            "pageSize": page_size,
            "mode": "normal",
            "sortField": "CREATED_DATE",
            "sortDirection": "DESC",
            "discount": discount,
        });
        if let Some(keyword) = keyword.filter(|value| !value.trim().is_empty()) {
            payload["keyword"] = Value::String(keyword.trim().to_owned());
        }
        let data = self
            .api_response(
                self.client
                    .post(self.endpoint("torrent/search")?)
                    .header(reqwest::header::ACCEPT, "application/json")
                    .body(payload.to_string()),
            )
            .await?;
        let rows = data
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| SiteError::InvalidResponse("搜索结果缺少 data.data 数组".to_owned()))?;
        let torrents = rows.iter().filter_map(normalize_mteam_torrent).collect();
        let total = value_u64(data.get("total"))
            .or_else(|| value_u64(data.get("totalCount")))
            .or_else(|| value_u64(data.get("totalElements")));
        let has_more = total
            .map(|total| u64::from(page) * u64::from(page_size) < total)
            .unwrap_or(rows.len() == page_size as usize);
        Ok(SearchPage {
            page,
            total,
            has_more,
            torrents,
        })
    }
}

#[async_trait]
impl SitePlugin for MTeamPlugin {
    async fn test_connection(&self) -> Result<(), SiteError> {
        self.search_page(None, 1, 1).await.map(|_| ())
    }

    async fn search_page(
        &self,
        keyword: Option<&str>,
        page: u32,
        page_size: u32,
    ) -> Result<SearchPage, SiteError> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let free = self
            .search_discount(keyword, page, page_size, "FREE")
            .await?;
        if !self.request_interval.is_zero() {
            tokio::time::sleep(self.request_interval).await;
        }
        let two_x_free = self
            .search_discount(keyword, page, page_size, "_2X_FREE")
            .await?;
        let mut seen = HashSet::new();
        let torrents = free
            .torrents
            .into_iter()
            .chain(two_x_free.torrents)
            .filter(|torrent| seen.insert(torrent.id.clone()))
            .collect();
        let total = free
            .total
            .zip(two_x_free.total)
            .map(|(left, right)| left + right);
        let has_more = free.has_more || two_x_free.has_more;
        Ok(SearchPage {
            page,
            total,
            has_more,
            torrents,
        })
    }

    async fn fetch_torrent(&self, id: &str) -> Result<Bytes, SiteError> {
        let data = self
            .api_response(
                self.client
                    .post(self.endpoint("torrent/genDlToken")?)
                    .form(&[("id", id)]),
            )
            .await?;
        let download_url = data
            .as_str()
            .or_else(|| data.get("url").and_then(Value::as_str))
            .ok_or_else(|| SiteError::InvalidResponse("下载 Token 响应中没有 URL".to_owned()))?;
        let response = self.client.get(download_url).send().await?;
        if !response.status().is_success() {
            let status = response.status();
            let message = response.text().await.unwrap_or_default();
            return Err(SiteError::Http {
                status,
                message: message.chars().take(300).collect(),
            });
        }
        let bytes = response.bytes().await?;
        if bytes.first() != Some(&b'd') {
            return Err(SiteError::InvalidResponse(
                "下载内容不是有效的种子文件".to_owned(),
            ));
        }
        Ok(bytes)
    }
}

pub struct CarptPlugin {
    client: Client,
    base_url: Url,
    cookie: String,
    request_interval: Duration,
}

impl CarptPlugin {
    pub fn new(
        base_url: Url,
        cookie: String,
        request_interval_secs: u64,
    ) -> Result<Self, SiteError> {
        if cookie.trim().is_empty() {
            return Err(SiteError::MissingCredential("Cookie"));
        }
        if cookie.contains(['\r', '\n']) {
            return Err(SiteError::InvalidResponse(
                "Cookie 不能包含换行符".to_owned(),
            ));
        }
        Ok(Self {
            client: Client::builder()
                .redirect(Policy::limited(10))
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(45))
                .user_agent(
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                     (KHTML, like Gecko) Chrome/138.0 Safari/537.36 pt-flow/0.1",
                )
                .build()?,
            base_url,
            cookie,
            request_interval: Duration::from_secs(request_interval_secs),
        })
    }

    fn endpoint(&self, path: &str) -> Result<Url, SiteError> {
        self.base_url
            .join(path.trim_start_matches('/'))
            .map_err(|error| SiteError::InvalidResponse(error.to_string()))
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Response, SiteError> {
        let response = request.header(COOKIE, &self.cookie).send().await?;
        if matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) || looks_like_login_url(response.url().as_str())
            || response
                .headers()
                .get(REFRESH)
                .and_then(|value| value.to_str().ok())
                .is_some_and(looks_like_login_url)
        {
            return Err(SiteError::CredentialsInvalid);
        }
        if !response.status().is_success() {
            let status = response.status();
            let message = response.text().await.unwrap_or_default();
            return Err(SiteError::Http {
                status,
                message: message.chars().take(300).collect(),
            });
        }
        Ok(response)
    }

    async fn get_html(&self, request: reqwest::RequestBuilder) -> Result<String, SiteError> {
        let html = self.send(request).await?.text().await?;
        let lower = html.to_ascii_lowercase();
        if (lower.contains("login.php") || lower.contains("dologin.php"))
            && (lower.contains("type=\"password\"") || lower.contains("name=\"password\""))
        {
            return Err(SiteError::CredentialsInvalid);
        }
        Ok(html)
    }

    async fn search_promo(
        &self,
        keyword: Option<&str>,
        zero_based_page: u32,
        promo: PromoKind,
    ) -> Result<ParsedCarptPage, SiteError> {
        let spstate = match promo {
            PromoKind::Free => "2",
            PromoKind::TwoXFree => "4",
            PromoKind::Other => unreachable!("CarPT searches only free promotions"),
        };
        let mut query = vec![
            ("notnewword", "1".to_owned()),
            ("spstate", spstate.to_owned()),
            ("page", zero_based_page.to_string()),
        ];
        if let Some(keyword) = keyword.filter(|value| !value.trim().is_empty()) {
            query.push(("search", keyword.trim().to_owned()));
        }
        let html = self
            .get_html(
                self.client
                    .get(self.endpoint("torrents.php")?)
                    .query(&query),
            )
            .await?;
        parse_carpt_page(&html, promo, zero_based_page)
    }
}

#[async_trait]
impl SitePlugin for CarptPlugin {
    async fn test_connection(&self) -> Result<(), SiteError> {
        self.search_promo(None, 0, PromoKind::Free)
            .await
            .map(|_| ())
    }

    async fn search_page(
        &self,
        keyword: Option<&str>,
        page: u32,
        _page_size: u32,
    ) -> Result<SearchPage, SiteError> {
        let page = page.max(1);
        let zero_based_page = page - 1;
        let free = self
            .search_promo(keyword, zero_based_page, PromoKind::Free)
            .await?;
        if !self.request_interval.is_zero() {
            tokio::time::sleep(self.request_interval).await;
        }
        let two_x_free = self
            .search_promo(keyword, zero_based_page, PromoKind::TwoXFree)
            .await?;
        let mut seen = HashSet::new();
        let torrents = free
            .torrents
            .into_iter()
            .chain(two_x_free.torrents)
            .filter(|torrent| seen.insert(torrent.id.clone()))
            .collect();
        Ok(SearchPage {
            page,
            total: None,
            has_more: free.has_more || two_x_free.has_more,
            torrents,
        })
    }

    async fn fetch_torrent(&self, id: &str) -> Result<Bytes, SiteError> {
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(SiteError::InvalidResponse("种子 ID 无效".to_owned()));
        }
        let details_url = self.endpoint(&format!("details.php?id={id}"))?;
        let details = self.get_html(self.client.get(details_url)).await?;
        let download_url = {
            let document = Html::parse_document(&details);
            let selector = selector("a[href*='download.php']")?;
            document
                .select(&selector)
                .filter_map(|anchor| anchor.value().attr("href"))
                .find(|href| query_id(href, &self.base_url).as_deref() == Some(id))
                .map(|href| self.endpoint(href))
                .transpose()?
                .unwrap_or(self.endpoint(&format!("download.php?id={id}"))?)
        };
        if !self.request_interval.is_zero() {
            tokio::time::sleep(self.request_interval).await;
        }
        let bytes = self
            .send(self.client.get(download_url))
            .await?
            .bytes()
            .await?;
        if bytes.first() != Some(&b'd') {
            return Err(SiteError::InvalidResponse(
                "CarPT 下载响应不是种子文件，Cookie 可能已失效".to_owned(),
            ));
        }
        Ok(bytes)
    }
}

struct ParsedCarptPage {
    torrents: Vec<NormalizedTorrent>,
    has_more: bool,
}

#[derive(Default)]
struct CarptColumns {
    size: Option<usize>,
    time: Option<usize>,
    seeders: Option<usize>,
    leechers: Option<usize>,
    completed: Option<usize>,
}

fn parse_carpt_page(
    html: &str,
    requested_promo: PromoKind,
    zero_based_page: u32,
) -> Result<ParsedCarptPage, SiteError> {
    let document = Html::parse_document(html);
    let table_selector = selector("table.torrents")?;
    let table = document
        .select(&table_selector)
        .next_back()
        .ok_or_else(|| SiteError::InvalidResponse("页面缺少 table.torrents".to_owned()))?;
    let thead_row_selector = selector(":scope > thead > tr")?;
    let body_row_selector = selector(":scope > tbody > tr")?;
    let cell_selector = selector(":scope > th, :scope > td")?;
    let thead_row = table.select(&thead_row_selector).next();
    let mut body_rows = table.select(&body_row_selector).collect::<Vec<_>>();
    let header = match thead_row {
        Some(row) => row,
        None => {
            if body_rows.is_empty() {
                return Ok(ParsedCarptPage {
                    torrents: Vec::new(),
                    has_more: false,
                });
            }
            body_rows.remove(0)
        }
    };
    let header_cells = header.select(&cell_selector).collect::<Vec<_>>();
    let columns = infer_carpt_columns(&header_cells);
    let size_index = columns
        .size
        .ok_or_else(|| SiteError::InvalidResponse("无法定位体积列 img.size".to_owned()))?;
    let time_index = columns
        .time
        .ok_or_else(|| SiteError::InvalidResponse("无法定位发布时间列 img.time".to_owned()))?;
    let mut torrents = Vec::new();
    for row in body_rows {
        let cells = row.select(&cell_selector).collect::<Vec<_>>();
        if cells.len() <= size_index || cells.len() <= time_index {
            continue;
        }
        if let Some(torrent) = parse_carpt_row(&row, &cells, &columns, requested_promo) {
            torrents.push(torrent);
        }
    }
    let pager_selector = selector("a[href*='page=']")?;
    let has_more = document.select(&pager_selector).any(|link| {
        link.value()
            .attr("href")
            .and_then(|href| Url::parse(&format!("https://carpt.invalid/{href}")).ok())
            .and_then(|url| {
                url.query_pairs()
                    .find(|(key, _)| key == "page")
                    .and_then(|(_, value)| value.parse::<u32>().ok())
            })
            .is_some_and(|page| page > zero_based_page)
    });
    Ok(ParsedCarptPage { torrents, has_more })
}

fn infer_carpt_columns(cells: &[ElementRef<'_>]) -> CarptColumns {
    let mut columns = CarptColumns::default();
    for (index, cell) in cells.iter().enumerate() {
        let classes = cell
            .select(&Selector::parse("img").expect("static selector"))
            .flat_map(|image| image.value().classes())
            .collect::<HashSet<_>>();
        if classes.contains("size") {
            columns.size = Some(index);
        }
        if classes.contains("time") {
            columns.time = Some(index);
        }
        if classes.contains("seeders") {
            columns.seeders = Some(index);
        }
        if classes.contains("leechers") {
            columns.leechers = Some(index);
        }
        if classes.contains("snatched") {
            columns.completed = Some(index);
        }
    }
    columns
}

fn parse_carpt_row(
    row: &ElementRef<'_>,
    cells: &[ElementRef<'_>],
    columns: &CarptColumns,
    _requested_promo: PromoKind,
) -> Option<NormalizedTorrent> {
    let title_selector = Selector::parse("a[href*='details.php?id=']").ok()?;
    let (anchor, id) = row.select(&title_selector).find_map(|anchor| {
        let href = anchor.value().attr("href")?;
        let id = query_id(href, &Url::parse("https://carpt.invalid/").ok()?)?;
        Some((anchor, id))
    })?;
    let title = anchor
        .value()
        .attr("title")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| normalized_text(&anchor));
    if title.is_empty() {
        return None;
    }
    let title_table_selector = Selector::parse("table.torrentname").ok()?;
    let subtitle = row
        .select(&title_table_selector)
        .next()
        .map(|element| normalized_text(&element))
        .and_then(|text| {
            let value = text.strip_prefix(&title).unwrap_or(&text).trim();
            (!value.is_empty()).then(|| value.to_owned())
        });
    let promo = row_promo(row).unwrap_or(PromoKind::Other);
    let promo_ends_at = promo_remaining_seconds(row).map(|remaining| {
        Utc::now()
            .timestamp()
            .saturating_add(i64::try_from(remaining).unwrap_or(i64::MAX))
    });
    Some(NormalizedTorrent {
        id,
        title,
        subtitle,
        size_bytes: Some(parse_size_bytes(&normalized_text(
            cells.get(columns.size?)?,
        ))?),
        published_at: parse_carpt_time(cells.get(columns.time?)?),
        promo,
        promo_ends_at,
        hit_and_run: Some(has_class_token(row, "hitandrun")),
        seeders: column_number(cells, columns.seeders),
        leechers: column_number(cells, columns.leechers),
        completed: column_number(cells, columns.completed),
    })
}

fn column_number(cells: &[ElementRef<'_>], index: Option<usize>) -> Option<u64> {
    index
        .and_then(|index| cells.get(index))
        .and_then(|cell| normalized_text(cell).replace(',', "").parse().ok())
}

fn row_promo(row: &ElementRef<'_>) -> Option<PromoKind> {
    if has_class_token(row, "pro_free2up") {
        Some(PromoKind::TwoXFree)
    } else if has_class_token(row, "pro_free") {
        Some(PromoKind::Free)
    } else {
        None
    }
}

fn has_class_token(row: &ElementRef<'_>, token: &str) -> bool {
    row.select(&Selector::parse("img").expect("static selector"))
        .any(|image| image.value().classes().any(|class| class == token))
}

fn promo_remaining_seconds(row: &ElementRef<'_>) -> Option<u64> {
    let image_selector = Selector::parse("img").ok()?;
    let title_selector = Selector::parse("table.torrentname").ok()?;
    let image_texts = row
        .select(&image_selector)
        .filter(|image| {
            image
                .value()
                .classes()
                .any(|class| matches!(class, "pro_free" | "pro_free2up"))
        })
        .flat_map(|image| {
            [
                image.value().attr("onmouseover"),
                image.value().attr("title"),
            ]
            .into_iter()
            .flatten()
        })
        .map(str::to_owned);
    let title_texts = row
        .select(&title_selector)
        .map(|element| normalized_text(&element));
    image_texts
        .chain(title_texts)
        .find_map(|text| parse_chinese_duration(&text))
}

fn parse_chinese_duration(text: &str) -> Option<u64> {
    static DURATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:(\d+)\s*天)?\s*(?:(\d+)\s*(?:小时|時|时))?\s*(?:(\d+)\s*(?:分钟|分鐘|分))?\s*(?:(\d+)\s*秒)?")
            .expect("duration regex")
    });
    let marker_index = ["剩余", "剩餘", "将在", "將在"]
        .iter()
        .filter_map(|marker| text.find(marker))
        .min()?;
    let window = text[marker_index..].chars().take(48).collect::<String>();
    DURATION.captures_iter(&window).find_map(|captures| {
        let matched = captures.get(0)?;
        if window[matched.end()..].trim_start().starts_with('前') {
            return None;
        }
        let values = (1..=4)
            .map(|index| {
                captures
                    .get(index)
                    .and_then(|value| value.as_str().parse::<u64>().ok())
            })
            .collect::<Vec<_>>();
        values.iter().any(Option::is_some).then(|| {
            values[0].unwrap_or(0) * 86_400
                + values[1].unwrap_or(0) * 3_600
                + values[2].unwrap_or(0) * 60
                + values[3].unwrap_or(0)
        })
    })
}

fn parse_size_bytes(text: &str) -> Option<u64> {
    static SIZE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)([0-9]+(?:\.[0-9]+)?)\s*([KMGTPE]?I?B)").expect("size regex")
    });
    let captures = SIZE.captures(text)?;
    let value = captures.get(1)?.as_str().parse::<f64>().ok()?;
    let unit = captures.get(2)?.as_str().to_ascii_uppercase();
    let power = match unit.as_str() {
        "B" => 0,
        "KB" | "KIB" => 1,
        "MB" | "MIB" => 2,
        "GB" | "GIB" => 3,
        "TB" | "TIB" => 4,
        "PB" | "PIB" => 5,
        "EB" | "EIB" => 6,
        _ => return None,
    };
    let bytes = value * 1024_f64.powi(power);
    (bytes.is_finite() && bytes >= 0.0 && bytes <= u64::MAX as f64).then(|| bytes.round() as u64)
}

fn parse_carpt_time(cell: &ElementRef<'_>) -> Option<i64> {
    let titled = Selector::parse("span[title], time[title]").ok()?;
    if let Some(value) = cell
        .select(&titled)
        .find_map(|element| element.value().attr("title"))
        .and_then(parse_china_datetime)
    {
        return Some(value);
    }
    let text = normalized_text(cell);
    parse_china_datetime(&text).or_else(|| parse_relative_time(&text))
}

fn parse_china_datetime(text: &str) -> Option<i64> {
    if let Ok(value) = DateTime::parse_from_rfc3339(text.trim()) {
        return Some(value.timestamp());
    }
    let offset = FixedOffset::east_opt(8 * 3_600)?;
    ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text.trim(), format).ok())
        .or_else(|| {
            NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
                .ok()
                .and_then(|value| value.and_hms_opt(0, 0, 0))
        })
        .and_then(|value| offset.from_local_datetime(&value).single())
        .map(|value| value.timestamp())
}

fn parse_relative_time(text: &str) -> Option<i64> {
    static RELATIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(\d+)\s*(分钟|分鐘|分|小时|小時|时|時|天|个月|個月|月|年)前")
            .expect("relative time regex")
    });
    let captures = RELATIVE.captures(text)?;
    let value = captures.get(1)?.as_str().parse::<i64>().ok()?;
    let seconds = match captures.get(2)?.as_str() {
        "分钟" | "分鐘" | "分" => value * 60,
        "小时" | "小時" | "时" | "時" => value * 3_600,
        "天" => value * 86_400,
        "个月" | "個月" | "月" => value * 30 * 86_400,
        "年" => value * 365 * 86_400,
        _ => return None,
    };
    Some(Utc::now().timestamp().saturating_sub(seconds))
}

fn normalized_text(element: &ElementRef<'_>) -> String {
    element
        .text()
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

fn query_id(href: &str, base: &Url) -> Option<String> {
    base.join(href)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == "id")
        .map(|(_, value)| value.into_owned())
}

fn looks_like_login_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    ["dologin", "login", "verify", "checkpoint", "returnto"]
        .iter()
        .any(|marker| lower.contains(marker))
}

fn selector(value: &str) -> Result<Selector, SiteError> {
    Selector::parse(value).map_err(|error| SiteError::InvalidResponse(error.to_string()))
}

fn normalize_mteam_torrent(row: &Value) -> Option<NormalizedTorrent> {
    let id = value_string(row.get("id"))?;
    let title = row.get("name")?.as_str()?.trim().to_owned();
    if title.is_empty() {
        return None;
    }
    let status = row.get("status").unwrap_or(&Value::Null);
    let own_discount = status
        .get("discount")
        .and_then(Value::as_str)
        .unwrap_or("NORMAL");
    let promotion = status.get("promotionRule").filter(|value| !value.is_null());
    let global_discount = promotion
        .and_then(|value| value.get("discount"))
        .and_then(Value::as_str);
    let (promo, promo_ends_at) = select_mteam_promo(
        own_discount,
        parse_timestamp(status.get("discountEndTime")),
        global_discount,
        promotion.and_then(|value| parse_timestamp(value.get("endTime"))),
    );
    let labels = row
        .get("labelsNew")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>();

    Some(NormalizedTorrent {
        id,
        title,
        subtitle: row
            .get("smallDescr")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        size_bytes: value_u64(row.get("size")),
        published_at: parse_timestamp(row.get("createdDate")),
        promo,
        promo_ends_at,
        hit_and_run: row.get("labelsNew").and_then(Value::as_array).map(|_| {
            labels.iter().any(|label| {
                let compact = label.replace(['&', '-', '_', ' '], "");
                compact == "hr" || label.contains("hitandrun")
            })
        }),
        seeders: value_u64(status.get("seeders")),
        leechers: value_u64(status.get("leechers")),
        completed: value_u64(status.get("timesCompleted")),
    })
}

fn select_mteam_promo(
    own_discount: &str,
    own_end: Option<i64>,
    global_discount: Option<&str>,
    global_end: Option<i64>,
) -> (PromoKind, Option<i64>) {
    let own = mteam_promo_kind(own_discount);
    let global = global_discount.map_or(PromoKind::Other, mteam_promo_kind);
    match mteam_promo_rank(own).cmp(&mteam_promo_rank(global)) {
        std::cmp::Ordering::Greater => (own, own_end),
        std::cmp::Ordering::Less => (global, global_end),
        std::cmp::Ordering::Equal if own == PromoKind::Other => (PromoKind::Other, None),
        std::cmp::Ordering::Equal => (own, later_known_time(own_end, global_end)),
    }
}

fn mteam_promo_kind(value: &str) -> PromoKind {
    match value {
        "FREE" => PromoKind::Free,
        "_2X_FREE" => PromoKind::TwoXFree,
        _ => PromoKind::Other,
    }
}

const fn mteam_promo_rank(value: PromoKind) -> u8 {
    match value {
        PromoKind::TwoXFree => 2,
        PromoKind::Free => 1,
        PromoKind::Other => 0,
    }
}

fn later_known_time(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

fn value_string(value: Option<&Value>) -> Option<String> {
    value.and_then(|value| match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    })
}

fn value_u64(value: Option<&Value>) -> Option<u64> {
    value.and_then(|value| match value {
        Value::Number(value) => value.as_u64(),
        Value::String(value) => value.parse().ok(),
        _ => None,
    })
}

fn parse_timestamp(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(number) = value.as_i64() {
        return Some(if number > 10_000_000_000 {
            number / 1000
        } else {
            number
        });
    }
    let text = value.as_str()?.trim();
    if let Ok(number) = text.parse::<i64>() {
        return Some(if number > 10_000_000_000 {
            number / 1000
        } else {
            number
        });
    }
    DateTime::parse_from_rfc3339(text)
        .map(|value| value.timestamp())
        .ok()
        .or_else(|| {
            ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"]
                .iter()
                .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
                .and_then(|value| {
                    FixedOffset::east_opt(8 * 3_600)?
                        .from_local_datetime(&value)
                        .single()
                        .map(|value| value.timestamp())
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mteam_global_free_and_string_numbers_are_normalized() {
        let row = json!({
            "id": "42", "name": "Example", "smallDescr": "sub", "size": "1234",
            "createdDate": "2026-07-27 12:00:00", "labelsNew": ["H&R"],
            "status": {"discount": "NORMAL", "seeders": "8", "promotionRule": {"discount": "FREE", "endTime": "1893456000000"}}
        });
        let torrent = normalize_mteam_torrent(&row).unwrap();
        assert_eq!(torrent.promo, PromoKind::Free);
        assert_eq!(torrent.size_bytes, Some(1234));
        assert_eq!(torrent.seeders, Some(8));
        assert_eq!(torrent.hit_and_run, Some(true));
        assert_eq!(
            torrent.published_at,
            FixedOffset::east_opt(8 * 3_600)
                .unwrap()
                .with_ymd_and_hms(2026, 7, 27, 12, 0, 0)
                .single()
                .map(|value| value.timestamp())
        );
        assert_eq!(torrent.promo_ends_at, Some(1_893_456_000));
    }

    #[test]
    fn carpt_fixture_uses_dynamic_columns_and_exact_promotion_classes() {
        let html = include_str!("../tests/fixtures/carpt_torrents.html");
        let page = parse_carpt_page(html, PromoKind::Free, 0).unwrap();
        assert!(page.has_more);
        assert_eq!(page.torrents.len(), 2);
        assert_eq!(page.torrents[0].id, "101");
        assert_eq!(page.torrents[0].title, "Free title");
        assert_eq!(page.torrents[0].subtitle.as_deref(), Some("Free subtitle"));
        assert_eq!(page.torrents[0].size_bytes, Some(1_610_612_736));
        assert_eq!(page.torrents[0].promo, PromoKind::Free);
        assert_eq!(page.torrents[0].seeders, Some(8));
        assert_eq!(page.torrents[0].leechers, Some(3));
        assert_eq!(page.torrents[0].completed, Some(12));
        assert_eq!(page.torrents[1].promo, PromoKind::TwoXFree);
        assert_eq!(page.torrents[1].hit_and_run, Some(true));
    }

    #[test]
    fn carpt_size_and_relative_time_parsers_are_strict() {
        assert_eq!(parse_size_bytes("700 MB"), Some(700 * 1024 * 1024));
        assert_eq!(parse_size_bytes("1.5 GB"), Some(3 * 1024 * 1024 * 1024 / 2));
        assert_eq!(parse_size_bytes("unknown"), None);
        assert_eq!(parse_chinese_duration("剩余 17时50分"), Some(64_200));
        assert_eq!(parse_chinese_duration("Free title 3天前"), None);
        assert_eq!(
            parse_chinese_duration("剩余说明很长，但发布时间是 3天前"),
            None
        );
        assert!(parse_relative_time("3天前").is_some());
        assert_eq!(
            parse_china_datetime("2026-07-28"),
            FixedOffset::east_opt(8 * 3_600)
                .unwrap()
                .with_ymd_and_hms(2026, 7, 28, 0, 0, 0)
                .single()
                .map(|value| value.timestamp())
        );
    }

    #[test]
    fn carpt_rows_without_explicit_promotion_fail_closed() {
        let html = include_str!("../tests/fixtures/carpt_torrents.html")
            .replace("pro_free\"", "pro_normal\"")
            .replace("pro_free2up\"", "pro_normal\"");
        let page = parse_carpt_page(&html, PromoKind::Free, 0).unwrap();
        assert!(
            page.torrents
                .iter()
                .all(|item| item.promo == PromoKind::Other)
        );
    }

    #[test]
    fn mteam_missing_size_and_labels_remain_unknown() {
        let row = json!({
            "id": "43", "name": "Unknown fields", "createdDate": "2026-07-27 12:00:00",
            "status": {"discount": "FREE"}
        });
        let torrent = normalize_mteam_torrent(&row).unwrap();
        assert_eq!(torrent.size_bytes, None);
        assert_eq!(torrent.hit_and_run, None);
    }

    #[test]
    fn mteam_overlapping_promotions_keep_stronger_kind_and_later_same_kind_end() {
        assert_eq!(
            select_mteam_promo("_2X_FREE", Some(100), Some("FREE"), Some(200)),
            (PromoKind::TwoXFree, Some(100))
        );
        assert_eq!(
            select_mteam_promo("FREE", Some(300), Some("FREE"), Some(200)),
            (PromoKind::Free, Some(300))
        );
    }
}
