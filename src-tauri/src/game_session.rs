use std::{
    io,
    process::{Child, ExitStatus},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};

const TRAY_ID: &str = "game-monitor";
const CLOSE_WINDOW: &str = "Close window";
const QUIT_LAUNCHER: &str = "Quit launcher";

#[derive(Default)]
pub struct GameSession {
    running: AtomicBool,
    prompting: AtomicBool,
    tray_available: AtomicBool,
}

pub fn start(
    app: AppHandle,
    launch: impl FnOnce() -> Result<GameProcess, String>,
) -> Result<(), String> {
    let session = app.state::<GameSession>();
    if session.running.swap(true, Ordering::AcqRel) {
        return Err("A game session is already running.".into());
    }
    // Reports older than this launch belong to earlier sessions.
    let started = SystemTime::now();
    let game = match launch() {
        Ok(game) => game,
        Err(error) => {
            session.running.store(false, Ordering::Release);
            return Err(error);
        }
    };
    match show_tray(&app) {
        Ok(()) => session.tray_available.store(true, Ordering::Release),
        Err(error) => eprintln!("Could not show the game monitor tray icon: {error}"),
    }

    std::thread::spawn(move || {
        let status = game.wait();
        let session = app.state::<GameSession>();
        session.tray_available.store(false, Ordering::Release);
        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || {
            handle.remove_tray_by_id(TRAY_ID);
        }) {
            eprintln!("Could not remove the game monitor tray icon: {error}");
        }
        if !matches!(&status, Ok(exit) if exit.success()) {
            match crate::support::ensure_client_crashlog_dir() {
                Ok(folder) => {
                    if let Err(error) =
                        crate::crash_report::show_exit_report(&app, folder, started, status)
                    {
                        eprintln!("Could not show the game exit report: {error}");
                    }
                }
                Err(error) => eprintln!("Could not locate the client crash reports: {error}"),
            }
        }

        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || {
            handle
                .state::<GameSession>()
                .running
                .store(false, Ordering::Release);
            if let Err(error) = handle.emit("game-exited", ()) {
                eprintln!("Could not notify launcher of game exit: {error}");
            }
            let main_hidden = handle
                .get_webview_window("main")
                .is_some_and(|window| matches!(window.is_visible(), Ok(false)));
            if main_hidden && handle.get_webview_window("crash-report").is_none() {
                handle.exit(0);
            }
        }) {
            eprintln!("Could not finish the game session: {error}");
        }
    });
    Ok(())
}

pub fn show_launcher(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn show_tray(app: &AppHandle) -> tauri::Result<()> {
    let status = MenuItem::with_id(
        app,
        "monitor-status",
        "Crash monitoring active",
        false,
        None::<&str>,
    )?;
    let open = MenuItem::with_id(app, "open-launcher", "Open launcher", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit-launcher", QUIT_LAUNCHER, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status, &open, &quit])?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("SRC Launcher - Crash monitoring active")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open-launcher" => show_launcher(app),
            "quit-launcher" => prompt(app, false),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

pub fn close_requested(window: &tauri::Window, api: &tauri::CloseRequestApi) {
    let app = window.app_handle();
    if window.label() == "main" && app.state::<GameSession>().running.load(Ordering::Acquire) {
        api.prevent_close();
        prompt(app, true);
    } else if window.label() == "crash-report" {
        let main_hidden = app
            .get_webview_window("main")
            .is_some_and(|main| matches!(main.is_visible(), Ok(false)));
        if main_hidden && !app.state::<GameSession>().running.load(Ordering::Acquire) {
            app.exit(0);
        }
    }
}

fn prompt(app: &AppHandle, allow_hide: bool) {
    let session = app.state::<GameSession>();
    if session.prompting.swap(true, Ordering::AcqRel) {
        return;
    }

    let dialog = app.dialog().message(if allow_hide {
        "SRC Launcher will keep running in the background to save a crash report if Sub Rosa closes unexpectedly. You can reopen the window from the tray or the launcher shortcut."
    } else {
        "Quit SRC Launcher? It will stop monitoring this session. The SRC client can still save and show its own reports."
    }).title("SRC crash monitoring");
    let dialog = if allow_hide {
        dialog.buttons(MessageDialogButtons::YesNoCancelCustom(
            CLOSE_WINDOW.into(),
            QUIT_LAUNCHER.into(),
            "Cancel".into(),
        ))
    } else {
        dialog.buttons(MessageDialogButtons::OkCancelCustom(
            QUIT_LAUNCHER.into(),
            "Cancel".into(),
        ))
    };

    let app = app.clone();
    dialog.show_with_result(move |result| {
        app.state::<GameSession>()
            .prompting
            .store(false, Ordering::Release);
        match result {
            MessageDialogResult::Custom(choice) if choice == QUIT_LAUNCHER => app.exit(0),
            MessageDialogResult::Custom(choice) if choice == CLOSE_WINDOW => {
                if let Some(window) = app.get_webview_window("main") {
                    if app.state::<GameSession>().running.load(Ordering::Acquire) {
                        let _ = window.hide();
                    } else {
                        let _ = window.close();
                    }
                }
            }
            _ => {}
        }
    });
}

#[tauri::command]
pub fn game_session_running(session: tauri::State<'_, GameSession>) -> bool {
    session.running.load(Ordering::Acquire)
}

pub enum GameProcess {
    Child(Child),
    #[cfg(windows)]
    Windows(std::os::windows::io::OwnedHandle),
}

impl GameProcess {
    pub fn wait(self) -> io::Result<ExitStatus> {
        match self {
            Self::Child(mut child) => child.wait(),
            #[cfg(windows)]
            Self::Windows(process) => {
                use std::os::windows::{io::AsRawHandle, process::ExitStatusExt};
                use windows_sys::Win32::{
                    Foundation::WAIT_OBJECT_0,
                    System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE},
                };
                let handle = process.as_raw_handle();
                let mut code = 0;
                // The handle is owned by this session until the wait is complete.
                if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0
                    || unsafe { GetExitCodeProcess(handle, &mut code) } == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(ExitStatus::from_raw(code))
            }
        }
    }
}

#[tauri::command]
pub fn hide_launcher_for_game(
    window: tauri::WebviewWindow,
    session: tauri::State<'_, GameSession>,
) -> Result<(), String> {
    if session.running.load(Ordering::Acquire) && session.tray_available.load(Ordering::Acquire) {
        window.hide().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::GameProcess;
    use std::process::Command;

    #[test]
    fn waiting_preserves_the_game_exit_status() {
        let child = Command::new("sh").args(["-c", "exit 37"]).spawn().unwrap();
        let status = GameProcess::Child(child).wait().unwrap();
        assert_eq!(status.code(), Some(37));
    }
}
