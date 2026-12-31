//! Desktop wallpaper storage: the Bing daily image cache and user uploads.
//!
//! Files live under `/var/lib/nastra/wallpapers` (override with
//! `NASTRA_WALLPAPER_DIR` for development and tests):
//!
//! - `bing-<date>.jpg` — Bing daily image at 1920x1080 (default resolution)
//! - `bing-<date>-uhd.jpg` — Bing daily image at 3840x2160 (on request)
//! - `bing-<date>.json` — copyright metadata and the cached file names
//! - `user-<uuid>.<ext>` — uploaded images and videos
//! - `user-<uuid>.poster.jpg` — poster frame for uploaded videos (ffmpeg)
//!
//! See `docs/design.md`「壁纸与桌面装饰」and `docs/api.md`「壁纸」.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};

/// Default cache directory (`docs/config.md`).
pub const DEFAULT_DIR: &str = "/var/lib/nastra/wallpapers";
/// Environment override for the wallpaper directory (development and tests).
pub const DIR_ENV: &str = "NASTRA_WALLPAPER_DIR";
/// Bing daily image API (`docs/design.md`).
pub const BING_API: &str = "https://cn.bing.com/HPImageArchive.aspx?format=js&idx=0&n=1";
/// Host the Bing image URLs are relative to.
pub const BING_HOST: &str = "https://cn.bing.com";
/// Days a cached Bing image is kept before the daily task prunes it.
pub const CACHE_RETENTION_DAYS: i64 = 7;
/// Upload limit for still images (jpg/png/webp/avif).
pub const IMAGE_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// Upload limit for videos (mp4/webm/ogv).
pub const VIDEO_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// Local hour (0–23) at which the Bing cache refreshes every day.
pub const REFRESH_HOUR: u32 = 4;
/// URL prefix under which cached and uploaded files are served.
pub const FILE_ROUTE_PREFIX: &str = "/api/v1/system/wallpaper/file/";

/// Resolve the wallpaper directory: `NASTRA_WALLPAPER_DIR`, else the default.
pub fn default_dir() -> PathBuf {
    std::env::var_os(DIR_ENV)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DIR))
}

/// Bing image resolutions Nastra knows how to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// 1920x1080 — the default daily cache.
    Fhd,
    /// 3840x2160 — fetched on request, cached alongside the default.
    Uhd,
}

impl Resolution {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fhd => "1920x1080",
            Self::Uhd => "3840x2160",
        }
    }

    /// Parse the `resolution` query parameter; absent means the default.
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("1920x1080") => Ok(Self::Fhd),
            Some("3840x2160") => Ok(Self::Uhd),
            Some(other) => Err(format!(
                "unsupported resolution {other} (use 1920x1080 or 3840x2160)"
            )),
        }
    }

    /// Suffix Bing uses in its image URLs.
    fn url_suffix(self) -> &'static str {
        match self {
            Self::Fhd => "1920x1080",
            Self::Uhd => "UHD",
        }
    }

    /// Filename tag distinguishing cached resolutions.
    fn file_tag(self) -> &'static str {
        match self {
            Self::Fhd => "",
            Self::Uhd => "-uhd",
        }
    }
}

/// `GET /api/v1/system/wallpaper/bing` response body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BingWallpaper {
    /// Local date the image belongs to, `YYYY-MM-DD`.
    pub date: String,
    pub resolution: String,
    /// API path of the cached file; `null` when nothing is cached yet.
    pub url: Option<String>,
    pub title: String,
    pub copyright: String,
    pub copyright_link: String,
    /// Remote Bing image URL the cache was fetched from, if known.
    pub source_url: Option<String>,
    pub cached: bool,
    /// Unix epoch seconds of the cached copy; 0 when unknown.
    pub cached_at: u64,
}

/// Wallpaper kinds accepted by the upload endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
}

impl MediaKind {
    pub fn max_bytes(self, image_limit: u64, video_limit: u64) -> u64 {
        match self {
            Self::Image => image_limit,
            Self::Video => video_limit,
        }
    }
}

/// `POST /api/v1/settings/desktop/wallpaper` response body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadedWallpaper {
    pub id: String,
    pub kind: MediaKind,
    /// Original filename for display (never used to build the stored path).
    pub name: String,
    pub size_bytes: u64,
    pub url: String,
    pub poster_url: Option<String>,
}

/// Stored Bing metadata for one day (`bing-<date>.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct BingMeta {
    #[serde(default)]
    title: String,
    #[serde(default)]
    copyright: String,
    #[serde(default)]
    copyright_link: String,
    #[serde(default)]
    source_url: String,
    /// Cached file names keyed by resolution (`1920x1080`, `3840x2160`).
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    cached_at: u64,
}

#[derive(Debug, Deserialize)]
struct BingResponse {
    #[serde(default)]
    images: Vec<BingImage>,
}

#[derive(Debug, Deserialize)]
struct BingImage {
    #[serde(default)]
    url: String,
    #[serde(default)]
    urlbase: String,
    #[serde(default)]
    copyright: String,
    #[serde(default)]
    copyrightlink: String,
    #[serde(default)]
    title: String,
}

/// Failure while streaming an upload body to disk.
#[derive(Debug)]
pub enum UploadError {
    /// The body exceeded the limit for its media kind.
    TooLarge(u64),
    /// The body did not start with an accepted image or video signature.
    UnsupportedType,
    Io(std::io::Error),
}

/// An in-progress upload: chunks stream to a temp file, nothing is kept
/// under a final name until `finish_upload` validates it.
pub struct Upload {
    temp: PathBuf,
    file: Option<tokio::fs::File>,
    size: u64,
    head: Vec<u8>,
    kind: Option<(String, MediaKind)>,
}

impl Upload {
    /// Append a chunk. The first 64 bytes decide the media kind; files that
    /// do not match an accepted signature are rejected before the rest is
    /// read, and the kind's size limit is enforced while streaming.
    pub async fn push(
        &mut self,
        chunk: &[u8],
        image_limit: u64,
        video_limit: u64,
    ) -> Result<(), UploadError> {
        if chunk.is_empty() {
            return Ok(());
        }
        if self.kind.is_none() {
            let need = 64usize.saturating_sub(self.head.len());
            self.head.extend_from_slice(&chunk[..chunk.len().min(need)]);
            if self.head.len() >= 64 {
                match sniff_media(&self.head) {
                    Some((ext, kind)) => self.kind = Some((ext.to_string(), kind)),
                    None => return Err(UploadError::UnsupportedType),
                }
            }
        }
        let limit = match &self.kind {
            Some((_, kind)) => kind.max_bytes(image_limit, video_limit),
            // Kind unknown until 64 bytes arrive; the larger limit is the
            // hard ceiling, the kind check follows as soon as it is known.
            None => video_limit,
        };
        if self.size + chunk.len() as u64 > limit {
            return Err(UploadError::TooLarge(limit));
        }
        let file = self.file.as_mut().expect("upload file is open");
        file.write_all(chunk).await.map_err(UploadError::Io)?;
        self.size += chunk.len() as u64;
        Ok(())
    }

    /// Append a chunk while enforcing the service's limits.
    pub async fn push_chunk(
        &mut self,
        chunk: &[u8],
        service: &WallpaperService,
    ) -> Result<(), UploadError> {
        self.push(chunk, service.image_limit, service.video_limit)
            .await
    }

    /// Discard the partial upload and remove its temp file.
    pub async fn abort(mut self) {
        self.file.take();
        let _ = tokio::fs::remove_file(&self.temp).await;
    }
}

/// Wallpaper storage rooted at one directory.
#[derive(Clone)]
pub struct WallpaperService {
    dir: Arc<PathBuf>,
    image_limit: u64,
    video_limit: u64,
}

impl WallpaperService {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Arc::new(dir.into()),
            image_limit: IMAGE_MAX_BYTES,
            video_limit: VIDEO_MAX_BYTES,
        }
    }

    /// Smaller limits for tests; production uses the constants.
    pub fn with_limits(mut self, image_limit: u64, video_limit: u64) -> Self {
        self.image_limit = image_limit;
        self.video_limit = video_limit;
        self
    }

    pub fn image_limit(&self) -> u64 {
        self.image_limit
    }

    pub fn video_limit(&self) -> u64 {
        self.video_limit
    }

    pub fn dir(&self) -> &Path {
        self.dir.as_path()
    }

    /// Public API path a stored file is served under.
    pub fn url_for(name: &str) -> String {
        format!("{FILE_ROUTE_PREFIX}{name}")
    }

    async fn ensure_dir(&self) -> std::io::Result<()> {
        tokio::fs::create_dir_all(self.dir.as_ref()).await
    }

    /// Resolve a request path segment to a file inside the wallpaper dir.
    /// Anything outside the naming scheme returns `None`.
    pub fn resolve_file(&self, name: &str) -> Option<PathBuf> {
        if !is_valid_file_name(name) {
            return None;
        }
        Some(self.dir.join(name))
    }

    /* ── Bing daily image ─────────────────────────────────────────────── */

    fn meta_path(&self, date: &str) -> PathBuf {
        self.dir.join(format!("bing-{date}.json"))
    }

    fn load_meta(&self, date: &str) -> Option<BingMeta> {
        let text = std::fs::read_to_string(self.meta_path(date)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Current Bing cache state for today at the requested resolution.
    pub fn bing_info(&self, resolution: Resolution) -> BingWallpaper {
        self.bing_info_for(&today_local(), resolution)
    }

    fn bing_info_for(&self, date: &str, resolution: Resolution) -> BingWallpaper {
        let meta = self.load_meta(date);
        let file = meta
            .as_ref()
            .and_then(|m| m.files.get(resolution.as_str()))
            .cloned();
        let cached = file
            .as_deref()
            .map(|name| self.dir.join(name).is_file())
            .unwrap_or(false);
        BingWallpaper {
            date: date.to_string(),
            resolution: resolution.as_str().to_string(),
            url: if cached {
                file.map(|name| Self::url_for(&name))
            } else {
                None
            },
            title: meta.as_ref().map(|m| m.title.clone()).unwrap_or_default(),
            copyright: meta
                .as_ref()
                .map(|m| m.copyright.clone())
                .unwrap_or_default(),
            copyright_link: meta
                .as_ref()
                .map(|m| m.copyright_link.clone())
                .unwrap_or_default(),
            source_url: meta
                .as_ref()
                .map(|m| m.source_url.clone())
                .filter(|s| !s.is_empty()),
            cached,
            cached_at: meta.as_ref().map(|m| m.cached_at).unwrap_or(0),
        }
    }

    /// Fetch today's Bing image now and update the cache. Network and parsing
    /// failures leave any existing cache untouched.
    pub async fn refresh_bing(&self, resolution: Resolution) -> Result<BingWallpaper, String> {
        self.ensure_dir()
            .await
            .map_err(|e| format!("cannot create wallpaper dir: {e}"))?;
        let image = self.fetch_bing_image().await?;
        let source = bing_image_url(&image, resolution)
            .ok_or_else(|| "Bing response has no image url".to_string())?;
        let date = today_local();
        let file_name = bing_file_name(&date, resolution);
        let tmp = self
            .dir
            .join(format!(".download-{}.part", uuid::Uuid::new_v4().simple()));
        if let Err(e) = download_to(&source, &tmp).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        let dest = self.dir.join(&file_name);
        tokio::fs::rename(&tmp, &dest)
            .await
            .map_err(|e| format!("cannot store Bing image: {e}"))?;
        let mut meta = self.load_meta(&date).unwrap_or_default();
        meta.title = image.title;
        meta.copyright = image.copyright;
        meta.copyright_link = image.copyrightlink;
        meta.source_url = source;
        meta.files
            .insert(resolution.as_str().to_string(), file_name.clone());
        meta.cached_at = now_seconds();
        let meta_tmp = self
            .dir
            .join(format!(".meta-{}.part", uuid::Uuid::new_v4().simple()));
        let encoded =
            serde_json::to_vec_pretty(&meta).map_err(|e| format!("cannot encode metadata: {e}"))?;
        tokio::fs::write(&meta_tmp, encoded)
            .await
            .map_err(|e| format!("cannot write metadata: {e}"))?;
        tokio::fs::rename(&meta_tmp, self.meta_path(&date))
            .await
            .map_err(|e| format!("cannot store metadata: {e}"))?;
        let removed = self.prune_bing();
        info!(
            date = %date,
            resolution = resolution.as_str(),
            file = %file_name,
            pruned = removed,
            "Bing wallpaper cached"
        );
        Ok(self.bing_info_for(&date, resolution))
    }

    /// Fetch only when today's cache for this resolution is missing.
    pub async fn refresh_bing_if_missing(
        &self,
        resolution: Resolution,
    ) -> Result<BingWallpaper, String> {
        let info = self.bing_info(resolution);
        if info.cached {
            return Ok(info);
        }
        self.refresh_bing(resolution).await
    }

    /// Delete Bing cache files older than `CACHE_RETENTION_DAYS`.
    pub fn prune_bing(&self) -> usize {
        let Some(today) = parse_date_days(&today_local()) else {
            return 0;
        };
        let cutoff = today - CACHE_RETENTION_DAYS;
        let Ok(entries) = std::fs::read_dir(self.dir.as_ref()) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(rest) = name.strip_prefix("bing-") else {
                continue;
            };
            let Some(date) = rest.get(..10) else {
                continue;
            };
            let Some(day) = parse_date_days(date) else {
                continue;
            };
            if day < cutoff && std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    async fn fetch_bing_image(&self) -> Result<BingImage, String> {
        let body = run_curl(&[BING_API]).await?;
        parse_bing_response(&body)
    }

    /* ── User uploads ─────────────────────────────────────────────────── */

    /// Start a streaming upload: creates the temp file in the wallpaper dir.
    pub async fn begin_upload(&self) -> Result<Upload, UploadError> {
        self.ensure_dir().await.map_err(UploadError::Io)?;
        let temp = self
            .dir
            .join(format!(".upload-{}.part", uuid::Uuid::new_v4().simple()));
        let file = tokio::fs::File::create(&temp)
            .await
            .map_err(UploadError::Io)?;
        Ok(Upload {
            temp,
            file: Some(file),
            size: 0,
            head: Vec::new(),
            kind: None,
        })
    }

    /// Validate and move a finished upload into place. Videos get a poster
    /// frame when `ffmpeg` is available.
    pub async fn finish_upload(
        &self,
        mut upload: Upload,
        original_name: Option<&str>,
    ) -> Result<UploadedWallpaper, UploadError> {
        let (ext, kind) = match upload.kind.clone() {
            Some(found) => found,
            None => match sniff_media(&upload.head) {
                Some((ext, kind)) => (ext.to_string(), kind),
                None => {
                    upload.abort().await;
                    return Err(UploadError::UnsupportedType);
                }
            },
        };
        if upload.size == 0 {
            upload.abort().await;
            return Err(UploadError::UnsupportedType);
        }
        let limit = kind.max_bytes(self.image_limit, self.video_limit);
        if upload.size > limit {
            upload.abort().await;
            return Err(UploadError::TooLarge(limit));
        }
        if let Some(mut file) = upload.file.take() {
            file.flush().await.map_err(UploadError::Io)?;
            file.sync_all().await.map_err(UploadError::Io)?;
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        let file_name = format!("user-{id}.{ext}");
        let dest = self.dir.join(&file_name);
        tokio::fs::rename(&upload.temp, &dest)
            .await
            .map_err(UploadError::Io)?;

        let mut poster_url = None;
        if kind == MediaKind::Video {
            let poster_name = format!("user-{id}.poster.jpg");
            let poster_path = self.dir.join(&poster_name);
            if generate_poster(&dest, &poster_path).await {
                poster_url = Some(Self::url_for(&poster_name));
            } else {
                warn!(
                    file = %file_name,
                    "poster frame not generated (is ffmpeg installed?)"
                );
            }
        }

        let name = sanitize_display_name(original_name.unwrap_or(&file_name), &file_name);
        Ok(UploadedWallpaper {
            id,
            kind,
            name,
            size_bytes: upload.size,
            url: Self::url_for(&file_name),
            poster_url,
        })
    }
}

/// Start the daily Bing refresh task: warms the cache at startup and then
/// refreshes every day at `REFRESH_HOUR` local time, pruning stale files.
pub fn spawn_daily_refresh(service: WallpaperService) {
    tokio::spawn(async move {
        if let Err(e) = service.refresh_bing_if_missing(Resolution::Fhd).await {
            warn!(error = %e, "Bing wallpaper fetch failed; desktop falls back to a solid colour");
        }
        loop {
            let delay = seconds_until_hour(now_seconds() as i64, REFRESH_HOUR);
            tokio::time::sleep(Duration::from_secs(delay)).await;
            match service.refresh_bing(Resolution::Fhd).await {
                Ok(info) => info!("Bing wallpaper refreshed for {}", info.date),
                Err(e) => warn!(error = %e, "daily Bing wallpaper refresh failed"),
            }
        }
    });
}

/* ── Pure helpers ─────────────────────────────────────────────────────── */

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn local_tm(epoch: i64) -> libc::tm {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let time = epoch as libc::time_t;
    // SAFETY: localtime_r writes into the caller-provided struct and is
    // thread-safe, unlike localtime.
    unsafe {
        libc::localtime_r(&time, &mut tm);
    }
    tm
}

/// Local date as `YYYY-MM-DD`.
pub fn today_local() -> String {
    let tm = local_tm(now_seconds() as i64);
    format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    )
}

/// Seconds from `now_epoch` until the next local `hour:00:00`.
pub fn seconds_until_hour(now_epoch: i64, hour: u32) -> u64 {
    let tm = local_tm(now_epoch);
    let elapsed = (tm.tm_hour as i64) * 3600 + (tm.tm_min as i64) * 60 + tm.tm_sec as i64;
    let target = hour as i64 * 3600;
    if elapsed < target {
        (target - elapsed) as u64
    } else {
        (86_400 - elapsed + target) as u64
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_date_days(date: &str) -> Option<i64> {
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

fn bing_file_name(date: &str, resolution: Resolution) -> String {
    format!("bing-{date}{}.jpg", resolution.file_tag())
}

fn parse_bing_response(body: &[u8]) -> Result<BingImage, String> {
    let response: BingResponse =
        serde_json::from_slice(body).map_err(|e| format!("invalid Bing response: {e}"))?;
    response
        .images
        .into_iter()
        .next()
        .ok_or_else(|| "Bing response has no images".to_string())
}

/// Build the absolute image URL for a Bing API entry at the given resolution.
fn bing_image_url(image: &BingImage, resolution: Resolution) -> Option<String> {
    if !image.urlbase.is_empty() {
        let base = if image.urlbase.starts_with("http") {
            image.urlbase.clone()
        } else {
            format!("{BING_HOST}{}", image.urlbase)
        };
        return Some(format!("{base}_{}.jpg", resolution.url_suffix()));
    }
    if image.url.is_empty() {
        return None;
    }
    if image.url.starts_with("http") {
        Some(image.url.clone())
    } else {
        Some(format!("{BING_HOST}{}", image.url))
    }
}

/// Identify the media kind from the file signature. Returns the extension to
/// store the upload under.
pub fn sniff_media(head: &[u8]) -> Option<(&'static str, MediaKind)> {
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", MediaKind::Image));
    }
    if head.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("png", MediaKind::Image));
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return Some(("webp", MediaKind::Image));
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        // AVIF shares the ISO-BMFF `ftyp` box with MP4; the brand (and the
        // compatible brands that follow it) tells them apart.
        let brand = &head[8..12];
        if brand == b"avif" || brand == b"avis" {
            return Some(("avif", MediaKind::Image));
        }
        if head
            .get(8..head.len().min(64))
            .map(|brands| brands.windows(4).any(|w| w == b"avif" || w == b"avis"))
            .unwrap_or(false)
        {
            return Some(("avif", MediaKind::Image));
        }
        return Some(("mp4", MediaKind::Video));
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(("webm", MediaKind::Video));
    }
    if head.starts_with(b"OggS") {
        return Some(("ogv", MediaKind::Video));
    }
    None
}

/// Content type for a stored file, by extension.
pub fn content_type_for(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        _ => "application/octet-stream",
    }
}

/// Filenames Nastra generates and is therefore willing to serve: lowercase
/// alphanumerics plus `-`, `_`, `.`; must not start with a dot and must end
/// in a known media extension.
pub fn is_valid_file_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 || name.starts_with('.') || name.contains("..") {
        return false;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
    {
        return false;
    }
    matches!(
        name.rsplit('.').next().unwrap_or(""),
        "jpg" | "jpeg" | "png" | "webp" | "avif" | "mp4" | "webm" | "ogv"
    )
}

fn sanitize_display_name(original: &str, fallback: &str) -> String {
    let base = original
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(original)
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect::<String>();
    let trimmed = base.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

async fn run_curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let output = tokio::process::Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "8", "--max-time", "20"])
        .args(args)
        .output()
        .await
        .map_err(|e| format!("cannot run curl: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "curl exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

async fn download_to(url: &str, dest: &Path) -> Result<(), String> {
    let status = tokio::process::Command::new("curl")
        .args(["-fsSL", "--connect-timeout", "8", "--max-time", "120", "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .await
        .map_err(|e| format!("cannot run curl: {e}"))?;
    if !status.success() {
        return Err(format!("curl failed downloading {url}: {status}"));
    }
    let size = tokio::fs::metadata(dest)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if size < 512 {
        return Err(format!("downloaded image too small ({size} bytes)"));
    }
    Ok(())
}

/// Extract one frame from an uploaded video with ffmpeg for use as poster.
async fn generate_poster(video: &Path, poster: &Path) -> bool {
    for seek in ["1", "0"] {
        let status = tokio::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-ss", seek, "-i"])
            .arg(video)
            .args(["-frames:v", "1", "-vf", "scale=-2:720", "-q:v", "5"])
            .arg(poster)
            .status()
            .await;
        let ok = matches!(status, Ok(s) if s.success())
            && tokio::fs::metadata(poster)
                .await
                .map(|m| m.len() > 0)
                .unwrap_or(false);
        if ok {
            return true;
        }
        let _ = tokio::fs::remove_file(poster).await;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bing_response_and_builds_urls() {
        let body = r#"{
            "images": [{
                "startdate": "20261231",
                "url": "/th?id=OHR.Test_1920x1080.jpg&rf=LaDigue",
                "urlbase": "/th?id=OHR.Test",
                "copyright": "© Someone",
                "copyrightlink": "https://www.bing.com/search?q=test",
                "title": "A lovely day"
            }]
        }"#
        .as_bytes();
        let image = parse_bing_response(body).unwrap();
        assert_eq!(image.title, "A lovely day");
        assert_eq!(image.copyright, "© Someone");
        assert_eq!(
            bing_image_url(&image, Resolution::Fhd).unwrap(),
            "https://cn.bing.com/th?id=OHR.Test_1920x1080.jpg"
        );
        assert_eq!(
            bing_image_url(&image, Resolution::Uhd).unwrap(),
            "https://cn.bing.com/th?id=OHR.Test_UHD.jpg"
        );
        assert!(parse_bing_response(br#"{"images":[]}"#).is_err());
        assert!(parse_bing_response(b"not json").is_err());
    }

    #[test]
    fn resolution_parsing_and_file_names() {
        assert_eq!(Resolution::parse(None).unwrap(), Resolution::Fhd);
        assert_eq!(
            Resolution::parse(Some("3840x2160")).unwrap(),
            Resolution::Uhd
        );
        assert!(Resolution::parse(Some("800x600")).is_err());
        assert_eq!(
            bing_file_name("2026-12-31", Resolution::Fhd),
            "bing-2026-12-31.jpg"
        );
        assert_eq!(
            bing_file_name("2026-12-31", Resolution::Uhd),
            "bing-2026-12-31-uhd.jpg"
        );
    }

    #[test]
    fn delay_until_refresh_hour_is_within_one_day() {
        // seconds_until_hour reads the local clock through libc; check the
        // boundary shapes through the same arithmetic it uses.
        fn delay(elapsed: i64, target: i64) -> i64 {
            if elapsed < target {
                target - elapsed
            } else {
                86_400 - elapsed + target
            }
        }
        assert_eq!(delay(3 * 3600, 4 * 3600), 3600);
        assert_eq!(delay(5 * 3600, 4 * 3600), 23 * 3600);
        assert_eq!(delay(4 * 3600, 4 * 3600), 86_400);
        let now = now_seconds() as i64;
        let delay_now = seconds_until_hour(now, REFRESH_HOUR);
        assert!(delay_now > 0 && delay_now <= 86_400);
        // The delay lands exactly on REFRESH_HOUR:00 when added to now.
        let target = local_tm(now + delay_now as i64);
        assert_eq!(target.tm_hour, REFRESH_HOUR as i32);
        assert_eq!(target.tm_min, 0);
    }

    #[test]
    fn date_math_round_trip() {
        let d = parse_date_days("2026-12-31").unwrap();
        assert_eq!(parse_date_days("2027-01-01"), Some(d + 1));
        assert!(parse_date_days("2026-13-01").is_none());
        assert!(parse_date_days("bad").is_none());
        assert!(today_local().len() == 10);
    }

    #[test]
    fn sniffs_supported_media_and_rejects_others() {
        assert_eq!(
            sniff_media(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0]),
            Some(("jpg", MediaKind::Image))
        );
        assert_eq!(
            sniff_media(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]),
            Some(("png", MediaKind::Image))
        );
        let mut webp = b"RIFF\x00\x00\x00\x00WEBPVP8 ".to_vec();
        assert_eq!(sniff_media(&webp), Some(("webp", MediaKind::Image)));
        webp[0] = b'X';
        assert_eq!(sniff_media(&webp), None);
        let mut mp4 = vec![
            0, 0, 0, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm',
        ];
        assert_eq!(sniff_media(&mp4), Some(("mp4", MediaKind::Video)));
        let avif = b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00mif1avif";
        assert_eq!(sniff_media(avif), Some(("avif", MediaKind::Image)));
        assert_eq!(
            sniff_media(&[0x1A, 0x45, 0xDF, 0xA3, 1, 2, 3, 4]),
            Some(("webm", MediaKind::Video))
        );
        assert_eq!(
            sniff_media(b"OggS\x00\x02"),
            Some(("ogv", MediaKind::Video))
        );
        assert_eq!(sniff_media(b"<html>hello"), None);
        mp4.clear();
        assert_eq!(sniff_media(&mp4), None);
    }

    #[test]
    fn file_names_are_strictly_validated() {
        assert!(is_valid_file_name("bing-2026-12-31.jpg"));
        assert!(is_valid_file_name("user-abc123.webm"));
        assert!(is_valid_file_name("user-abc123.poster.jpg"));
        assert!(!is_valid_file_name("../secret.jpg"));
        assert!(!is_valid_file_name("a/b.jpg"));
        assert!(!is_valid_file_name(".hidden.jpg"));
        assert!(!is_valid_file_name("user-abc.sh"));
        assert!(!is_valid_file_name("user-abc.JSON"));
        assert!(!is_valid_file_name(""));
    }

    #[test]
    fn display_name_is_a_basename() {
        assert_eq!(
            sanitize_display_name("C:\\pics\\猫猫.jpg", "fallback"),
            "猫猫.jpg"
        );
        assert_eq!(sanitize_display_name("  ", "fallback"), "fallback");
        assert_eq!(sanitize_display_name("/etc/pa\x00ss", "fallback"), "pass");
    }

    #[test]
    fn prune_removes_only_old_bing_files() {
        let dir = tempfile::tempdir().unwrap();
        let service = WallpaperService::new(dir.path());
        let today = today_local();
        // An old cache file (named with a fixed ancient date) and today's.
        std::fs::write(dir.path().join("bing-2000-01-01.jpg"), b"x").unwrap();
        std::fs::write(dir.path().join(format!("bing-{today}.jpg")), b"x").unwrap();
        std::fs::write(dir.path().join("user-abc.jpg"), b"x").unwrap();
        assert_eq!(service.prune_bing(), 1);
        assert!(!dir.path().join("bing-2000-01-01.jpg").exists());
        assert!(dir.path().join(format!("bing-{today}.jpg")).exists());
        assert!(dir.path().join("user-abc.jpg").exists());
    }

    #[test]
    fn bing_info_without_cache_reports_uncached() {
        let dir = tempfile::tempdir().unwrap();
        let service = WallpaperService::new(dir.path());
        let info = service.bing_info(Resolution::Fhd);
        assert!(!info.cached);
        assert!(info.url.is_none());
        assert_eq!(info.resolution, "1920x1080");
        assert_eq!(info.date, today_local());
    }
}
