use crate::game_session::GameProcess;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, OnceLock,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{async_runtime::Mutex as AsyncMutex, AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

use crate::{
    launcher_updater_pubkey,
    settings::{self, LauncherSettings},
    steam, support,
};

const LIBRARY_MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DOWNLOAD_ATTEMPTS: usize = 3;
const RETRY_DELAYS_MS: [u64; 2] = [250, 750];
const CONNECT_TIMEOUT_SECS: u64 = 8;
const REQUEST_TIMEOUT_SECS: u64 = 30;
const GITHUB_RELEASES_PAGE_SIZE: usize = 100;
const CLIENT_DOWNLOAD_PROGRESS_EVENT: &str = "client-download-progress";
const LAUNCHER_UPDATE_PROGRESS_EVENT: &str = "launcher-update-progress";

static DOWNLOAD_LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();

fn download_lock() -> &'static AsyncMutex<()> {
    DOWNLOAD_LOCK.get_or_init(|| AsyncMutex::new(()))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadLibraryArgs {
    pub repo: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchGameArgs {
    pub game_dir: String,
    pub executable_name: String,
    pub inject_library_path: Option<String>,
    #[serde(default)]
    pub environment_variables: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoArgs {
    pub repo: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoReleaseArgs {
    pub repo: String,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoDiagnosticsArgs {
    pub repo: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    draft: bool,
    tag_name: String,
    name: String,
    published_at: Option<String>,
    body: Option<String>,
    assets: Vec<GitHubReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseVersion {
    pub value: String,
    pub published_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseDetails {
    pub tag_name: String,
    pub value: String,
    pub published_at: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherUpdateState {
    pub enabled: bool,
    pub current_version: String,
    pub available: bool,
    pub version: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferProgressPayload {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub done: bool,
}

#[tauri::command]
pub fn load_settings(app: AppHandle) -> Result<LauncherSettings, String> {
    settings::load_settings(&app)
}

#[tauri::command]
pub fn save_settings(app: AppHandle, settings: LauncherSettings) -> Result<(), String> {
    settings::save_settings(&app, &settings)
}

#[tauri::command]
pub fn detect_subrosa() -> steam::DetectionResult {
    steam::detect_subrosa()
}

#[tauri::command]
pub fn append_launcher_log(app: AppHandle, message: String) -> Result<(), String> {
    support::append_launcher_log(&app, &message)
}

#[tauri::command]
pub fn open_launcher_logs(app: AppHandle) -> Result<String, String> {
    support::open_launcher_logs(&app)
}

#[tauri::command]
pub fn open_client_crashlogs_folder() -> Result<String, String> {
    support::open_client_crashlogs_folder()
}

#[tauri::command]
pub fn open_client_config_folder() -> Result<String, String> {
    support::open_client_config_folder()
}

#[tauri::command]
pub fn open_cache_folder(app: AppHandle) -> Result<String, String> {
    support::open_cache_folder(&app)
}

#[tauri::command]
pub fn force_redownload(app: AppHandle, args: RepoArgs) -> Result<String, String> {
    let repo = normalize_repo(&args.repo)?;
    support::force_redownload(&app, &repo)
}

#[tauri::command]
pub fn clear_cache(app: AppHandle) -> Result<String, String> {
    support::clear_cache(&app)
}

#[tauri::command]
pub fn clear_synced_assets() -> Result<String, String> {
    support::clear_synced_assets()
}

#[tauri::command]
pub fn collect_launcher_diagnostics(
    app: AppHandle,
    args: RepoDiagnosticsArgs,
) -> Result<String, String> {
    let repo = args.repo.as_deref().map(normalize_repo).transpose()?;
    support::collect_launcher_diagnostics(&app, repo.as_deref())
}

#[tauri::command]
pub fn collect_client_diagnostics() -> Result<String, String> {
    support::collect_client_diagnostics()
}

#[tauri::command]
pub fn copy_text_to_clipboard(text: String) -> Result<(), String> {
    support::copy_text_to_clipboard(&text)
}

#[tauri::command]
pub async fn get_launcher_update_state(app: AppHandle) -> Result<LauncherUpdateState, String> {
    let current_version = env!("CARGO_PKG_VERSION").to_string();

    if launcher_updater_pubkey().is_none() {
        return Ok(LauncherUpdateState {
            enabled: false,
            current_version,
            available: false,
            version: None,
            notes: None,
        });
    }

    let updater = app
        .updater()
        .map_err(|e| format!("launcher_updater_init_failed: {e}"))?;
    let update = updater
        .check()
        .await
        .map_err(|e| format!("launcher_update_check_failed: {e}"))?;

    Ok(match update {
        Some(update) => LauncherUpdateState {
            enabled: true,
            current_version,
            available: true,
            version: Some(update.version.to_string()),
            notes: update.body,
        },
        None => LauncherUpdateState {
            enabled: true,
            current_version,
            available: false,
            version: None,
            notes: None,
        },
    })
}

#[tauri::command]
pub async fn install_launcher_update(
    app: AppHandle,
    resume_discord_join: bool,
) -> Result<(), String> {
    if launcher_updater_pubkey().is_none() {
        return Err("launcher_updater_not_configured".into());
    }

    let updater = app
        .updater()
        .map_err(|e| format!("launcher_updater_init_failed: {e}"))?;
    let update = updater
        .check()
        .await
        .map_err(|e| format!("launcher_update_check_failed: {e}"))?
        .ok_or_else(|| "launcher_update_not_available".to_string())?;

    let pending_join = if resume_discord_join {
        Some(crate::discord::save_update_join(&app, &update.version)?)
    } else {
        None
    };
    let downloaded = Arc::new(AtomicU64::new(0));
    let on_chunk_downloaded = Arc::clone(&downloaded);
    let on_finish_downloaded = Arc::clone(&downloaded);
    let result = update
        .download_and_install(
            |chunk_length, content_length| {
                let current = on_chunk_downloaded.fetch_add(chunk_length as u64, Ordering::Relaxed)
                    + chunk_length as u64;
                emit_transfer_progress(
                    &app,
                    LAUNCHER_UPDATE_PROGRESS_EVENT,
                    current,
                    content_length,
                    false,
                );
            },
            || {
                let final_size = on_finish_downloaded.load(Ordering::Relaxed);
                emit_transfer_progress(
                    &app,
                    LAUNCHER_UPDATE_PROGRESS_EVENT,
                    final_size,
                    Some(final_size),
                    true,
                );
            },
        )
        .await;
    if let Err(error) = result {
        if let Some(path) = pending_join {
            fs::remove_file(path)
                .map_err(|cleanup| format!("launcher_update_install_failed: {error}; cannot clear pending Discord join: {cleanup}"))?;
        }
        return Err(format!("launcher_update_install_failed: {error}"));
    }

    app.restart();
}

#[tauri::command]
pub async fn get_release_version(app: AppHandle, args: RepoArgs) -> Result<ReleaseVersion, String> {
    let repo = normalize_repo(&args.repo)?;
    let client = build_http_client()?;
    let include_prereleases = settings::load_settings(&app)?.include_client_prereleases;
    let release = fetch_client_release(&client, &repo, include_prereleases).await?;
    let value = release_display_value(&repo, &release)?;
    Ok(ReleaseVersion {
        value,
        published_at: release.published_at,
    })
}

#[tauri::command]
pub async fn get_release_details(args: RepoReleaseArgs) -> Result<ReleaseDetails, String> {
    let repo = normalize_repo(&args.repo)?;
    let client = build_http_client()?;
    let release = match args.tags {
        Some(tags) if !tags.is_empty() => {
            fetch_github_release_by_tags(&client, &repo, &tags).await?
        }
        _ => fetch_github_latest_release(&client, &repo).await?,
    };
    let value = release_display_value(&repo, &release)?;

    Ok(ReleaseDetails {
        tag_name: release.tag_name,
        value,
        published_at: release.published_at,
        notes: release.body,
    })
}

#[tauri::command]
pub async fn get_release_history(args: RepoArgs) -> Result<Vec<ReleaseDetails>, String> {
    let repo = normalize_repo(&args.repo)?;
    let client = build_http_client()?;
    let releases = fetch_github_release_history(&client, &repo).await?;

    releases
        .into_iter()
        .map(|release| {
            let value = release_display_value(&repo, &release)?;
            Ok(ReleaseDetails {
                tag_name: release.tag_name,
                value,
                published_at: release.published_at,
                notes: release.body,
            })
        })
        .collect()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedClientRelease {
    pub library_path: String,
    pub tag_name: String,
}

#[tauri::command]
pub async fn download_injection_library(
    app: AppHandle,
    args: DownloadLibraryArgs,
) -> Result<CachedClientRelease, String> {
    ensure_supported_platform()?;

    let _guard = download_lock().lock().await;

    let repo = normalize_repo(&args.repo)?;

    let client = build_http_client()?;

    let library_name = platform_library_name();
    let include_prereleases = settings::load_settings(&app)?.include_client_prereleases;
    let release = fetch_client_release(&client, &repo, include_prereleases).await?;
    let artifact_url = release
        .assets
        .iter()
        .find(|asset| asset.name == library_name)
        .map(|asset| asset.browser_download_url.clone())
        .ok_or_else(|| {
            format!(
                "release_asset_missing: repo={repo} release={} asset={library_name}",
                release.tag_name
            )
        })?;

    let cache_dir =
        support::repo_cache_dir(&app, &repo)?.join(support::sanitize_path_part(&release.tag_name));
    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("io_error: cannot create release cache dir: {e}"))?;
    // Older client releases carry their SDK internally. New releases publish
    // the SDK as a separate asset in the same versioned cache directory.
    if let Some(asset) = release
        .assets
        .iter()
        .find(|asset| asset.name == platform_discord_sdk_name())
    {
        let sdk_path = cache_dir.join(&asset.name);
        if !sdk_path.is_file() {
            download_file_with_retry(
                &client,
                &asset.browser_download_url,
                &sdk_path,
                LIBRARY_MAX_BYTES,
                |_, _, _| {},
            )
            .await?;
        }
    }
    let cached_artifact_path = cache_dir.join(library_name);
    let cached_release = CachedClientRelease {
        library_path: cached_artifact_path.to_string_lossy().into_owned(),
        tag_name: release.tag_name,
    };
    if cached_artifact_path.exists() {
        return Ok(cached_release);
    }

    download_file_with_retry(
        &client,
        &artifact_url,
        &cached_artifact_path,
        LIBRARY_MAX_BYTES,
        |downloaded, total, done| {
            emit_transfer_progress(
                &app,
                CLIENT_DOWNLOAD_PROGRESS_EVENT,
                downloaded,
                total,
                done,
            );
        },
    )
    .await?;

    Ok(cached_release)
}

#[tauri::command]
pub fn launch_game(app: tauri::AppHandle, args: LaunchGameArgs) -> Result<(), String> {
    ensure_supported_platform()?;
    let executable_path = resolve_executable_path(&args);
    ensure_executable_exists(&executable_path)?;
    let working_dir = resolve_working_dir(&args.game_dir, &executable_path)?;
    let inject_library_path =
        validate_injection_library_path(args.inject_library_path.as_deref())?.map(str::to_owned);

    let environment = parse_game_environment(&args.environment_variables)?;

    crate::discord::export_launcher_path();
    crate::game_session::start(app, || {
        launch_game_for_platform(
            &executable_path,
            &working_dir,
            inject_library_path.as_deref(),
            &environment,
        )
    })
}

fn resolve_executable_path(args: &LaunchGameArgs) -> PathBuf {
    let executable_name = args.executable_name.trim();
    let executable_path = PathBuf::from(executable_name);
    if executable_path.is_absolute() {
        return executable_path;
    }

    let exe = PathBuf::from(args.game_dir.trim()).join(executable_name);
    #[cfg(target_os = "windows")]
    {
        if exe.exists() {
            return exe;
        }
        if args.executable_name.to_ascii_lowercase().ends_with(".exe") {
            return exe;
        }
        let alt = PathBuf::from(&args.game_dir).join(format!("{}.exe", args.executable_name));
        if alt.exists() {
            return alt;
        }
        exe
    }
    #[cfg(not(target_os = "windows"))]
    {
        exe
    }
}

fn resolve_working_dir(game_dir: &str, executable_path: &Path) -> Result<PathBuf, String> {
    let game_dir = game_dir.trim();
    if !game_dir.is_empty() {
        return Ok(PathBuf::from(game_dir));
    }

    executable_path
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "game path is missing".to_string())
}

fn build_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("srclauncher")
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|e| format!("http_client_build_failed: {e}"))
}

async fn download_file_with_retry(
    client: &reqwest::Client,
    url: &str,
    target: &Path,
    max_bytes: u64,
    mut on_progress: impl FnMut(u64, Option<u64>, bool),
) -> Result<(), String> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match download_file(client, url, target, max_bytes, &mut on_progress).await {
            Ok(result) => return Ok(result),
            Err(err) => {
                if attempt >= MAX_DOWNLOAD_ATTEMPTS || !is_retryable_error(&err) {
                    return Err(err);
                }
                let delay = RETRY_DELAYS_MS[(attempt - 1).min(RETRY_DELAYS_MS.len() - 1)];
                thread::sleep(Duration::from_millis(delay));
            }
        }
    }
}

async fn download_file(
    client: &reqwest::Client,
    url: &str,
    target: &Path,
    max_bytes: u64,
    mut on_progress: impl FnMut(u64, Option<u64>, bool),
) -> Result<(), String> {
    let tmp = unique_tmp_path(target)?;

    let mut res = client
        .get(url)
        .send()
        .await
        .map_err(classify_request_error)?;

    classify_status(res.status())?;

    let total = res.content_length();
    if let Some(len) = total {
        if len > max_bytes {
            return Err(format!("download_too_large: {len} > {max_bytes}"));
        }
    }

    let mut file =
        fs::File::create(&tmp).map_err(|e| format!("io_error: cannot create file: {e}"))?;
    let mut size = 0_u64;
    on_progress(0, total, false);

    while let Some(chunk) = res.chunk().await.map_err(classify_request_error)? {
        size += chunk.len() as u64;
        if size > max_bytes {
            let _ = fs::remove_file(&tmp);
            return Err(format!("download_too_large: {size} > {max_bytes}"));
        }
        file.write_all(&chunk)
            .map_err(|e| format!("io_error: cannot write file chunk: {e}"))?;
        on_progress(size, total, false);
    }

    file.flush()
        .map_err(|e| format!("io_error: cannot flush file: {e}"))?;

    move_tmp_into_place(&tmp, target)?;
    on_progress(size, total.or(Some(size)), true);

    Ok(())
}

fn emit_transfer_progress(
    app: &AppHandle,
    event_name: &str,
    downloaded: u64,
    total: Option<u64>,
    done: bool,
) {
    let _ = app.emit(
        event_name,
        TransferProgressPayload {
            downloaded,
            total,
            done,
        },
    );
}

fn ensure_executable_exists(executable_path: &Path) -> Result<(), String> {
    if executable_path.exists() {
        return Ok(());
    }

    Err(format!(
        "executable not found: {}",
        executable_path.to_string_lossy()
    ))
}

fn validate_injection_library_path(
    inject_library_path: Option<&str>,
) -> Result<Option<&str>, String> {
    if let Some(inject_library_path) = inject_library_path {
        if !Path::new(inject_library_path).exists() {
            return Err(format!("inject library not found: {inject_library_path}"));
        }
    }

    Ok(inject_library_path)
}

fn move_tmp_into_place(tmp: &Path, target: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if target.exists() {
            fs::remove_file(target)
                .map_err(|e| format!("io_error: cannot replace existing artifact: {e}"))?;
        }
    }

    fs::rename(tmp, target).map_err(|e| format!("io_error: cannot move artifact into cache: {e}"))
}

fn unique_tmp_path(target: &Path) -> Result<PathBuf, String> {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("clock_error: {e}"))?
        .as_nanos();
    Ok(target.with_extension(format!("tmp.{n}")))
}

fn platform_library_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "srcustom.dll"
    }
    #[cfg(target_os = "linux")]
    {
        "libsrcustom.so"
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        "unsupported"
    }
}

fn platform_discord_sdk_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "discord_partner_sdk.dll"
    } else {
        "libdiscord_partner_sdk.so"
    }
}

fn github_latest_release_api_url(repo: &str) -> String {
    format!("https://api.github.com/repos/{repo}/releases/latest")
}

fn github_release_history_api_url(repo: &str, page: usize) -> String {
    format!(
        "https://api.github.com/repos/{repo}/releases?per_page={GITHUB_RELEASES_PAGE_SIZE}&page={page}"
    )
}

fn github_release_by_tag_api_url(repo: &str, tag: &str) -> String {
    format!("https://api.github.com/repos/{repo}/releases/tags/{tag}")
}

async fn fetch_client_release(
    client: &reqwest::Client,
    repo: &str,
    include_prereleases: bool,
) -> Result<GitHubRelease, String> {
    if !include_prereleases {
        return fetch_github_latest_release(client, repo).await;
    }
    fetch_github_release_history(client, repo)
        .await?
        .into_iter()
        .filter(|release| !release.draft && release.published_at.is_some())
        .max_by(|left, right| left.published_at.cmp(&right.published_at))
        .ok_or_else(|| "release_tag_not_found".to_string())
}

async fn fetch_github_latest_release(
    client: &reqwest::Client,
    repo: &str,
) -> Result<GitHubRelease, String> {
    let release_url = github_latest_release_api_url(repo);
    fetch_github_release(client, &release_url).await
}

async fn fetch_github_release_by_tags(
    client: &reqwest::Client,
    repo: &str,
    tags: &[String],
) -> Result<GitHubRelease, String> {
    for raw_tag in tags {
        let tag = raw_tag.trim();
        if tag.is_empty() {
            continue;
        }

        let release_url = github_release_by_tag_api_url(repo, tag);
        match fetch_github_release(client, &release_url).await {
            Ok(release) => return Ok(release),
            Err(err) if err == "release_tag_not_found" => continue,
            Err(err) => return Err(err),
        }
    }

    Err("release_tag_not_found".into())
}

async fn fetch_github_release(
    client: &reqwest::Client,
    release_url: &str,
) -> Result<GitHubRelease, String> {
    let response = client
        .get(release_url)
        .send()
        .await
        .map_err(classify_request_error)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err("release_tag_not_found".into());
    }
    classify_status(response.status())?;
    let release_bytes = response
        .bytes()
        .await
        .map_err(classify_request_error)?
        .to_vec();
    serde_json::from_slice(&release_bytes)
        .map_err(|e| format!("release_metadata_invalid_json: {e}"))
}

async fn fetch_github_release_history(
    client: &reqwest::Client,
    repo: &str,
) -> Result<Vec<GitHubRelease>, String> {
    let mut page = 1usize;
    let mut releases = Vec::new();

    loop {
        let release_url = github_release_history_api_url(repo, page);
        let response = client
            .get(&release_url)
            .send()
            .await
            .map_err(classify_request_error)?;
        classify_status(response.status())?;
        let release_bytes = response
            .bytes()
            .await
            .map_err(classify_request_error)?
            .to_vec();
        let mut page_releases: Vec<GitHubRelease> = serde_json::from_slice(&release_bytes)
            .map_err(|e| format!("release_metadata_invalid_json: {e}"))?;
        if page_releases.is_empty() {
            break;
        }

        let fetched_count = page_releases.len();
        releases.append(&mut page_releases);
        if fetched_count < GITHUB_RELEASES_PAGE_SIZE {
            break;
        }

        page += 1;
    }

    Ok(releases)
}

fn release_display_value(repo: &str, release: &GitHubRelease) -> Result<String, String> {
    let raw_value = if release.name.trim().is_empty() {
        release.tag_name.trim().to_string()
    } else {
        release.name.trim().to_string()
    };
    let value = if repo == "SubRosaCustom/launcher" {
        raw_value.replace("SRC Launcher", "").trim().to_string()
    } else {
        raw_value
    };
    if value.is_empty() {
        return Err("release_metadata_missing_version".into());
    }

    Ok(value)
}

fn normalize_repo(repo: &str) -> Result<String, String> {
    let trimmed = repo.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Err("config_invalid_repo_empty".into());
    }

    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.len() != 2 {
        return Err("config_invalid_repo_format".into());
    }
    if !is_repo_segment(parts[0]) || !is_repo_segment(parts[1]) {
        return Err("config_invalid_repo_chars".into());
    }

    Ok(format!("{}/{}", parts[0], parts[1]))
}

fn is_repo_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn classify_request_error(err: reqwest::Error) -> String {
    if err.is_timeout() {
        "download_timeout".to_string()
    } else if err.is_connect() || err.is_request() || err.is_body() {
        format!("download_transport_error: {err}")
    } else {
        format!("download_request_error: {err}")
    }
}

fn classify_status(status: StatusCode) -> Result<(), String> {
    if status.is_success() {
        return Ok(());
    }

    if status == StatusCode::TOO_MANY_REQUESTS {
        return Err("download_rate_limited".into());
    }
    if status.is_server_error() {
        return Err(format!("download_server_error: {status}"));
    }

    Err(format!("download_http_status: {status}"))
}

fn is_retryable_error(err: &str) -> bool {
    err.starts_with("download_timeout")
        || err.starts_with("download_transport_error")
        || err.starts_with("download_server_error")
        || err.starts_with("download_rate_limited")
}

fn ensure_supported_platform() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        Err("macOS is not supported".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(())
    }
}

fn parse_game_environment(input: &str) -> Result<Vec<(String, String)>, String> {
    let mut variables = Vec::new();
    for (index, line) in input.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once('=')
            .ok_or_else(|| format!("environment line {} must be NAME=value", index + 1))?;
        let name = name.trim();
        if name.is_empty() || name.contains('\0') || value.contains('\0') || name.contains('=') {
            return Err(format!(
                "invalid environment variable on line {}",
                index + 1
            ));
        }
        if name.eq_ignore_ascii_case("LD_PRELOAD") {
            return Err("LD_PRELOAD is reserved for client injection".into());
        }
        variables.push((name.to_owned(), value.to_owned()));
    }
    Ok(variables)
}

#[cfg(target_os = "windows")]
fn launch_game_for_platform(
    executable_path: &Path,
    game_dir: &Path,
    inject_library_path: Option<&str>,
    environment: &[(String, String)],
) -> Result<GameProcess, String> {
    if let Some(inject_library_path) = inject_library_path {
        return launch_game_windows(executable_path, game_dir, inject_library_path, environment);
    }

    launch_game_process(executable_path, game_dir, None, environment)
}

#[cfg(target_os = "linux")]
fn launch_game_for_platform(
    executable_path: &Path,
    game_dir: &Path,
    inject_library_path: Option<&str>,
    environment: &[(String, String)],
) -> Result<GameProcess, String> {
    launch_game_process(executable_path, game_dir, inject_library_path, environment)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn launch_game_for_platform(
    executable_path: &Path,
    game_dir: &Path,
    _inject_library_path: Option<&str>,
    environment: &[(String, String)],
) -> Result<GameProcess, String> {
    launch_game_process(executable_path, game_dir, None, environment)
}

fn launch_game_process(
    executable_path: &Path,
    game_dir: &Path,
    preload_library_path: Option<&str>,
    environment: &[(String, String)],
) -> Result<GameProcess, String> {
    let mut game_process = Command::new(executable_path);
    game_process.current_dir(game_dir);
    game_process.envs(environment.iter().map(|(name, value)| (name, value)));
    #[cfg(not(target_os = "linux"))]
    let _ = preload_library_path;
    #[cfg(target_os = "linux")]
    if let Some(preload_library_path) = preload_library_path {
        game_process.env("LD_PRELOAD", preload_library_path);
    }

    game_process
        .spawn()
        .map(GameProcess::Child)
        .map_err(|e| format!("failed to launch game process: {e}"))
}

#[cfg(target_os = "windows")]
fn launch_game_windows(
    exe: &Path,
    game_dir: &Path,
    lib: &str,
    environment: &[(String, String)],
) -> Result<GameProcess, String> {
    use std::{mem::zeroed, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CreateProcessW, ResumeThread, TerminateProcess, CREATE_SUSPENDED,
            CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTUPINFOW,
        },
    };

    let exe_w = to_wide(exe.as_os_str().to_string_lossy().as_ref());
    let dir_w = to_wide(game_dir.as_os_str().to_string_lossy().as_ref());
    use std::os::windows::ffi::OsStrExt;
    let mut inherited: Vec<(std::ffi::OsString, std::ffi::OsString)> =
        std::env::vars_os().collect();
    for (name, value) in environment {
        inherited.retain(|(key, _)| !key.to_string_lossy().eq_ignore_ascii_case(name));
        inherited.push((name.into(), value.into()));
    }
    inherited.sort_by_key(|(key, _)| key.to_string_lossy().to_uppercase());
    let mut environment_block: Vec<u16> = Vec::new();
    for (key, value) in inherited {
        environment_block.extend(key.encode_wide());
        environment_block.push('=' as u16);
        environment_block.extend(value.encode_wide());
        environment_block.push(0);
    }
    environment_block.push(0);
    let mut si: STARTUPINFOW = unsafe { zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };

    let ok = unsafe {
        CreateProcessW(
            exe_w.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
            0,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            environment_block.as_ptr().cast(),
            dir_w.as_ptr(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(format!(
            "failed to launch game process: {}",
            std::io::Error::last_os_error()
        ));
    }

    if let Err(e) = inject_dll(pi.dwProcessId, lib) {
        unsafe {
            TerminateProcess(pi.hProcess, 1);
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        }
        return Err(e);
    }

    let n = unsafe { ResumeThread(pi.hThread) };
    if n == u32::MAX {
        unsafe {
            TerminateProcess(pi.hProcess, 1);
            CloseHandle(pi.hThread);
            CloseHandle(pi.hProcess);
        }
        return Err(format!(
            "failed to resume game thread: {}",
            std::io::Error::last_os_error()
        ));
    }

    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    unsafe {
        CloseHandle(pi.hThread);
        Ok(GameProcess::Windows(OwnedHandle::from_raw_handle(
            pi.hProcess,
        )))
    }
}

#[cfg(target_os = "windows")]
fn inject_dll(pid: u32, lib: &str) -> Result<(), String> {
    use dll_syringe::{process::OwnedProcess, Syringe};

    let proc = OwnedProcess::from_pid(pid).map_err(|e| format!("cannot target process: {e}"))?;
    let syringe = Syringe::for_process(proc);
    syringe
        .inject(lib)
        .map_err(|e| format!("dll injection failed: {e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use wiremock::{
        matchers::{method, path},
        Mock, MockServer, ResponseTemplate,
    };

    #[test]
    fn game_environment_parses_values_and_rejects_invalid_lines() {
        assert_eq!(
            parse_game_environment("A=1\nB=a=b\nEMPTY=\n").unwrap(),
            vec![
                ("A".into(), "1".into()),
                ("B".into(), "a=b".into()),
                ("EMPTY".into(), "".into())
            ]
        );
        assert!(parse_game_environment("missing separator").is_err());
        assert!(parse_game_environment("=value").is_err());
        assert!(parse_game_environment("LD_PRELOAD=other.so").is_err());
    }

    #[test]
    fn repo_validation_rules_are_enforced() {
        assert!(normalize_repo("owner/repo").is_ok());
        assert!(normalize_repo("owner/repo-extra").is_ok());
        assert!(normalize_repo("owner").is_err());
        assert!(normalize_repo("owner/repo/path").is_err());
        assert!(normalize_repo("owner/rep o").is_err());
    }

    #[test]
    fn platform_library_name_matches_current_target() {
        #[cfg(target_os = "windows")]
        assert_eq!(platform_library_name(), "srcustom.dll");
        #[cfg(target_os = "linux")]
        assert_eq!(platform_library_name(), "libsrcustom.so");
    }

    #[test]
    fn absolute_executable_path_is_used_directly() {
        let executable_path = absolute_test_path("custom-subrosa", "subrosa.x64");
        let args = LaunchGameArgs {
            game_dir: "/steam/Sub Rosa".into(),
            executable_name: executable_path.to_string_lossy().into_owned(),
            inject_library_path: None,
            environment_variables: String::new(),
        };

        assert_eq!(resolve_executable_path(&args), executable_path);
    }

    #[test]
    fn empty_game_dir_uses_absolute_executable_parent_as_working_dir() {
        let executable_path = absolute_test_path("custom-subrosa", "subrosa.x64");

        assert_eq!(
            resolve_working_dir("", &executable_path).expect("parent should be usable"),
            executable_path
                .parent()
                .expect("test path should have parent")
        );
    }

    #[tokio::test]
    async fn download_file_writes_expected_content() {
        let server = MockServer::start().await;
        let body = b"test".to_vec();
        Mock::given(method("GET"))
            .and(path("/artifact"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(body.clone(), "application/octet-stream"),
            )
            .mount(&server)
            .await;

        let client = build_http_client().expect("client should build");
        let dir = tempdir().expect("tmp dir should exist");
        let target = dir.path().join("artifact.bin");
        let url = format!("{}/artifact", server.uri());

        download_file_with_retry(&client, &url, &target, 1024, |_, _, _| {})
            .await
            .expect("download should succeed");

        assert_eq!(fs::read(target).expect("artifact should exist"), body);
    }

    #[test]
    fn capability_scope_is_least_privilege() {
        let caps = include_str!("../capabilities/default.json");
        assert!(!caps.contains("opener:default"));
        assert!(caps.contains(
            "https://github.com/SubRosaCustom/launcher/blob/master/legal/RISK-NOTICE.md"
        ));
        assert!(!caps.contains("process:default"));
        assert!(!caps.contains("updater:default"));
    }

    fn absolute_test_path(dir: &str, file_name: &str) -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            PathBuf::from(format!(r"C:\{dir}\{file_name}"))
        }
        #[cfg(not(target_os = "windows"))]
        {
            PathBuf::from(format!("/{dir}/{file_name}"))
        }
    }
}
