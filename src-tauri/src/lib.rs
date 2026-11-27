use tauri::Emitter;

mod commands;
mod crash_report;
mod discord;
mod game_session;
mod settings;
mod steam;
mod support;

pub(crate) fn launcher_updater_pubkey() -> Option<&'static str> {
    match option_env!("SRC_LAUNCHER_UPDATER_PUBKEY") {
        Some(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}

pub fn run() {
    let mut context = tauri::generate_context!();
    // A launcher started only to show a crash report keeps its main window hidden.
    let report_path = crash_report::path_from_args(std::env::args_os().skip(1));
    if report_path.is_some() {
        if let Some(window) = context.config_mut().app.windows.first_mut() {
            window.visible = false;
        }
    }

    tauri::Builder::default()
        .manage(crash_report::Report::default())
        .manage(game_session::GameSession::default())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                game_session::close_requested(window, api);
            }
        })
        // Send crash reports and Discord joins to the running launcher.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some(path) =
                crash_report::path_from_args(args.iter().skip(1).map(std::ffi::OsString::from))
            {
                let handle = app.clone();
                if let Err(error) = app.run_on_main_thread(move || {
                    if let Err(error) = crash_report::show(&handle, path) {
                        eprintln!("Could not open crash report: {error}");
                    }
                }) {
                    eprintln!("Could not schedule crash report: {error}");
                }
                return;
            }
            if !discord::launch_requested_in(args) {
                game_session::show_launcher(app);
                return;
            }
            let settings = settings::load_settings(app).unwrap_or_default();
            if discord::game_running(&settings.executable_name) {
                discord::signal_running_game();
            } else if let Err(error) = app.emit("discord-launch", ()) {
                eprintln!("discord-launch event failed: {error}");
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            if let Some(path) = report_path {
                if let Err(error) = crash_report::show(app.handle(), path) {
                    game_session::show_launcher(app.handle());
                    eprintln!("Could not open crash report: {error}");
                }
            }
            if let Some(pubkey) = launcher_updater_pubkey() {
                #[cfg(desktop)]
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().pubkey(pubkey).build())?;
            }

            if discord::launch_requested() {
                let settings = settings::load_settings(app.handle()).unwrap_or_default();
                if discord::game_running(&settings.executable_name) {
                    discord::signal_running_game();
                    app.handle().exit(0);
                    return Ok(());
                }
            }

            if let Err(error) = discord::register_launch_handler() {
                eprintln!("Discord launch handler not registered: {error}");
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            crash_report::crash_report_mode,
            game_session::game_session_running,
            game_session::hide_launcher_for_game,
            crash_report::copy_crash_report,
            crash_report::export_crash_bundle,
            crash_report::open_crash_report_folder,
            commands::load_settings,
            commands::save_settings,
            commands::detect_subrosa,
            commands::append_launcher_log,
            commands::open_launcher_logs,
            commands::open_client_crashlogs_folder,
            commands::open_client_config_folder,
            commands::open_cache_folder,
            commands::force_redownload,
            commands::clear_cache,
            commands::clear_synced_assets,
            commands::collect_launcher_diagnostics,
            commands::collect_client_diagnostics,
            commands::copy_text_to_clipboard,
            commands::get_launcher_update_state,
            commands::install_launcher_update,
            commands::get_release_version,
            commands::get_release_details,
            commands::get_release_history,
            commands::download_injection_library,
            commands::launch_game,
            discord::discord_launch_requested
        ])
        .run(context)
        .expect("error while running tauri application");
}
