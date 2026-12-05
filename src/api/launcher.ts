import { invoke } from '@tauri-apps/api/core';
import type {
  DetectionResult,
  LauncherUpdateState,
  LibraryDownloadRequest,
  LauncherSettings,
  ReleaseDetails,
  ReleaseVersion,
} from '../types/launcher';

export function gameSessionRunning() {
  return invoke<boolean>('game_session_running');
}

export function hideLauncherForGame() {
  return invoke<void>('hide_launcher_for_game');
}

export function crashReportMode() {
  return invoke<boolean>('crash_report_mode');
}

export function copyCrashReport() {
  return invoke<void>('copy_crash_report');
}

export function exportCrashBundle() {
  return invoke<string>('export_crash_bundle');
}

export function openCrashReportFolder() {
  return invoke<void>('open_crash_report_folder');
}

export function discordLaunchRequested() {
  return invoke<boolean>('discord_launch_requested');
}

export function loadSettings() {
  return invoke<LauncherSettings>('load_settings');
}

export function saveSettings(settings: LauncherSettings) {
  return invoke<void>('save_settings', { settings });
}

export function detectSubrosa() {
  return invoke<DetectionResult>('detect_subrosa');
}

export function appendLauncherLog(message: string) {
  return invoke<void>('append_launcher_log', { message });
}

export function openLauncherLogs() {
  return invoke<string>('open_launcher_logs');
}

export function openClientCrashlogsFolder() {
  return invoke<string>('open_client_crashlogs_folder');
}

export function openClientConfigFolder() {
  return invoke<string>('open_client_config_folder');
}

export function openCacheFolder() {
  return invoke<string>('open_cache_folder');
}

export function forceRedownload(repo: string) {
  return invoke<string>('force_redownload', { args: { repo } });
}

export function clearCache() {
  return invoke<string>('clear_cache');
}

export function clearSyncedAssets() {
  return invoke<string>('clear_synced_assets');
}

export function collectLauncherDiagnostics(repo?: string) {
  return invoke<string>('collect_launcher_diagnostics', { args: { repo } });
}

export function collectClientDiagnostics() {
  return invoke<string>('collect_client_diagnostics');
}

export function copyTextToClipboard(text: string) {
  return invoke<void>('copy_text_to_clipboard', { text });
}

export function getLauncherUpdateState() {
  return invoke<LauncherUpdateState>('get_launcher_update_state');
}

export function installLauncherUpdate(resumeDiscordJoin: boolean) {
  return invoke<void>('install_launcher_update', { resumeDiscordJoin });
}

export function getReleaseVersion(repo: string) {
  return invoke<ReleaseVersion>('get_release_version', { args: { repo } });
}

export function getReleaseDetails(repo: string, tags?: string[]) {
  return invoke<ReleaseDetails>('get_release_details', {
    args: { repo, tags: tags?.length ? tags : null },
  });
}

export function getReleaseHistory(repo: string) {
  return invoke<ReleaseDetails[]>('get_release_history', {
    args: { repo },
  });
}

export function downloadInjectionLibrary(request: LibraryDownloadRequest) {
  return invoke<{ libraryPath: string; tagName: string }>('download_injection_library', {
    args: request,
  });
}

export function launchGame(gameDir: string, executableName: string, injectLibraryPath: string, environmentVariables: string) {
  return invoke<void>('launch_game', {
    args: { gameDir, executableName, injectLibraryPath, environmentVariables },
  });
}
