use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

#[derive(Default)]
pub struct Report(Mutex<Option<PathBuf>>);

/// The client starts the launcher as `srclauncher --crash-report <report.txt>` after a fatal fault.
pub fn path_from_args(mut args: impl Iterator<Item = std::ffi::OsString>) -> Option<PathBuf> {
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--crash-report")) {
        return None;
    }
    Some(args.next().map(PathBuf::from).unwrap_or_default())
}

/// The newest client report written since `since`. The client creates its report at startup and
/// removes it on a clean exit, so any report from this session belongs to an abnormal one.
pub fn latest_report_since(folder: &Path, since: SystemTime) -> Option<PathBuf> {
    std::fs::read_dir(folder)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let is_report = name.starts_with("crash_")
                && name.ends_with(".txt")
                && !name.ends_with(".recovery.txt");
            let modified = entry.metadata().ok()?.modified().ok()?;
            (is_report && modified >= since).then(|| (modified, entry.path()))
        })
        .max()
        .map(|(_, path)| path)
}

/// Opens the crash window from a thread that is not the main thread. On Windows, building a
/// WebView2 window on the main thread deadlocks and leaves a blank page; the main thread must
/// stay free to create the webview.
pub fn show_in_background(app: &AppHandle, path: PathBuf) {
    let handle = app.clone();
    std::thread::spawn(move || {
        if let Err(error) = show(&handle, path) {
            eprintln!("Could not open the crash report: {error}");
        }
    });
}

static WINDOW_CREATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn show(app: &AppHandle, path: PathBuf) -> tauri::Result<()> {
    // One window per process, even when the exit watcher and a forwarded request arrive together.
    let _creating = WINDOW_CREATION.lock().unwrap();
    let report = app.state::<Report>();
    let mut current = report.0.lock().unwrap();
    *current = Some(path);
    drop(current);
    if let Some(window) = app.get_webview_window("crash-report") {
        window.show()?;
        return window.set_focus();
    }
    WebviewWindowBuilder::new(app, "crash-report", WebviewUrl::default())
        .title("Sub Rosa: Custom Crash Report")
        .inner_size(400.0, 460.0)
        .resizable(false)
        .center()
        .build()?;
    Ok(())
}

pub fn show_exit_report(
    app: &AppHandle,
    folder: PathBuf,
    since: SystemTime,
    status: std::io::Result<std::process::ExitStatus>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(report) = latest_report_since(&folder, since) {
        show_in_background(app, report);
        return Ok(());
    }
    let folder = app.path().app_local_data_dir()?.join("crashlogs");
    std::fs::create_dir_all(&folder)?;
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ");
    let path = folder.join(format!("game-exit-{timestamp}.txt"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    writeln!(
        file,
        "Sub Rosa ended without a client crash report.\nTime (UTC): {timestamp}"
    )?;
    match status {
        Ok(exit) => writeln!(file, "Game process status: {exit}")?,
        Err(error) => writeln!(file, "Failed to wait for game process: {error}")?,
    }
    writeln!(
        file,
        "\nEnd of unexpected termination report. Native crash capture may be unavailable."
    )?;
    file.sync_all()?;
    show_in_background(app, path);
    Ok(())
}

#[tauri::command]
pub fn crash_report_mode(window: tauri::WebviewWindow) -> bool {
    window.label() == "crash-report"
}

#[tauri::command]
pub fn copy_crash_report(report: State<'_, Report>) -> Result<(), String> {
    let path = report_path(&report)?;
    let mut file =
        File::open(&path).map_err(|error| format!("Could not read the report: {error}"))?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    // Keep the most recent diagnostic sections if the original report is unusually large.
    const LIMIT: u64 = 8 * 1024 * 1024;
    let skip = size.saturating_sub(LIMIT);
    file.seek(SeekFrom::Start(skip))
        .map_err(|error| error.to_string())?;
    let mut text = Vec::new();
    file.take(LIMIT)
        .read_to_end(&mut text)
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8_lossy(&text);
    if skip > 0 {
        crate::support::copy_text_to_clipboard(&format!(
            "Earlier text omitted. See the saved file.\n{text}"
        ))
    } else {
        crate::support::copy_text_to_clipboard(&text)
    }
}

#[tauri::command]
pub fn open_crash_report_folder(report: State<'_, Report>) -> Result<(), String> {
    let path = report_path(&report)?;
    let folder = path.parent().ok_or("Report folder is unavailable.")?;
    crate::support::open_path_in_file_manager(folder)
}

fn report_path(report: &Report) -> Result<PathBuf, String> {
    report
        .0
        .lock()
        .unwrap()
        .clone()
        .filter(|path| path.is_absolute() && path.extension().is_some_and(|ext| ext == "txt"))
        .ok_or_else(|| "The crash report path is unavailable.".into())
}

/// Every file the client wrote for this report (`<stem>.txt`, `<stem>.dmp`, ...), by exact stem.
fn report_files(report: &Path) -> std::io::Result<Vec<PathBuf>> {
    let folder = report.parent().ok_or(std::io::ErrorKind::NotFound)?;
    let stem = report
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let belongs = name
            .to_str()
            .and_then(|name| name.strip_prefix(stem))
            .is_some_and(|rest| rest.starts_with('.'));
        if belongs && entry.file_type()?.is_file() && entry.path().extension() != Some("zip".as_ref())
        {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

fn write_bundle(report: &Path) -> std::io::Result<PathBuf> {
    let files = report_files(report)?;
    let destination = report.with_extension("zip");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut archive = zip::ZipWriter::new(options.open(&destination)?);
    let entry_options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    for path in files {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(std::io::ErrorKind::InvalidInput)?;
        archive.start_file(name, entry_options).map_err(std::io::Error::other)?;
        std::io::copy(&mut File::open(&path)?, &mut archive)?;
    }
    archive.finish().map_err(std::io::Error::other)?.sync_all()?;
    Ok(destination)
}

/// Bundles the report, minidump, and recovery files into one zip beside them and opens the folder.
#[tauri::command]
pub async fn export_crash_bundle(report: State<'_, Report>) -> Result<String, String> {
    let path = report_path(&report)?;
    let bundle = tauri::async_runtime::spawn_blocking(move || write_bundle(&path))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Could not create the crash bundle: {error}"))?;
    crate::support::open_path_in_file_manager(bundle.parent().ok_or("Bundle folder is unavailable.")?)?;
    Ok(bundle.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};

    fn touch(folder: &Path, name: &str, contents: &str) -> PathBuf {
        let path = folder.join(name);
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn crash_report_argument_carries_the_report_path() {
        let args = |values: &[&str]| values.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(
            path_from_args(args(&["--crash-report", "/tmp/crash_a.txt"]).into_iter()),
            Some(PathBuf::from("/tmp/crash_a.txt"))
        );
        assert_eq!(path_from_args(args(&["discord-1://join"]).into_iter()), None);
        assert_eq!(path_from_args(args(&[]).into_iter()), None);
    }

    #[test]
    fn latest_report_ignores_old_and_recovery_files() {
        let folder = tempfile::tempdir().unwrap();
        let old = touch(folder.path(), "crash_old.txt", "old");
        let since = SystemTime::now() + Duration::from_secs(1);
        assert_eq!(latest_report_since(folder.path(), since), None);
        std::thread::sleep(Duration::from_millis(1100));
        touch(folder.path(), "crash_new.recovery.txt", "recovery");
        touch(folder.path(), "notes.txt", "other");
        let fresh = touch(folder.path(), "crash_new.txt", "new");
        assert_eq!(latest_report_since(folder.path(), since), Some(fresh));
        assert!(old.exists());
    }

    #[test]
    fn bundle_contains_exactly_the_matching_session_files() {
        let folder = tempfile::tempdir().unwrap();
        let report = touch(folder.path(), "crash_a.txt", "report");
        touch(folder.path(), "crash_a.dmp", "MDMP");
        touch(folder.path(), "crash_a.recovery.txt", "recovery");
        touch(folder.path(), "crash_a_1.txt", "other session");
        touch(folder.path(), "crash_a_1.dmp", "other dump");
        let bundle = write_bundle(&report).unwrap();
        assert_eq!(bundle.file_name().unwrap(), "crash_a.zip");
        let mut archive = zip::ZipArchive::new(File::open(&bundle).unwrap()).unwrap();
        let mut names: Vec<_> = archive.file_names().map(str::to_owned).collect();
        names.sort();
        assert_eq!(names, ["crash_a.dmp", "crash_a.recovery.txt", "crash_a.txt"]);
        let mut text = String::new();
        archive.by_name("crash_a.txt").unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "report");
        // A second export must not replace the first bundle.
        assert!(write_bundle(&report).is_err());
    }
}
