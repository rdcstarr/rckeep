//! Rckeep's backend: a Tauri shell around a bundled rclone that keeps an encrypted archive in S3.

pub mod account;
pub mod awake;
pub mod backend;
pub mod clipboard;
pub mod commands;
pub mod connection;
pub mod contents;
pub mod convert;
pub mod digest;
pub mod download;
pub mod engine;
pub mod file_position;
pub mod keys;
pub mod launch;
pub mod legal;
pub mod library;
pub mod localfs;
pub mod names;
pub mod native;
pub mod preview;
pub mod preview_protocol;
pub mod quarantine;
pub mod rename;
pub mod secrets;
pub mod storages;
pub mod store;
#[cfg(target_os = "macos")]
mod terminate;
pub mod transfer_list;
pub mod transfers;
pub mod tray;
pub mod upload;
pub mod vault;
pub mod work;
pub mod zipping;

use std::sync::Arc;

use tauri::{AppHandle, Emitter as _, Manager, RunEvent, Runtime, Window, WindowEvent};

use awake::Awake;
use backend::Backend;
use clipboard::SecretClipboard;
use secrets::Secrets;
use transfer_list::TransferList;
use transfers::{Emitter, TRANSFER_EVENT};

/// Where the bundled rclone sits: next to the app executable, where Tauri places a sidecar.
fn rclone_path() -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().expect("an executable always has a directory");
    Ok(dir.join("rclone"))
}

/// Registers every command of `src/lib/api.ts` on `builder`, whatever runtime it runs on.
pub fn with_commands<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        commands::stage,
        commands::saved_connection,
        commands::test_connection,
        commands::save_connection,
        commands::create_archive,
        commands::join_archive,
        commands::join_former_words,
        commands::list_archives,
        commands::delete_archive,
        commands::inspect_drop,
        commands::check_name,
        commands::start_upload,
        commands::start_download,
        commands::start_unzip,
        commands::cancel_transfer,
        commands::list_contents,
        commands::prepare_preview,
        commands::close_preview,
        commands::open_preview_externally,
        commands::begin_update,
        commands::end_update,
        commands::file_icon,
        commands::symbol,
        commands::copy_secret,
        commands::start_rename,
        commands::start_convert,
        commands::open_legal_page,
        commands::hide_panel,
        commands::open_main_window,
        commands::transfers,
        commands::clear_finished_transfers,
        commands::quitting,
        commands::open_at_login,
        commands::set_open_at_login,
        commands::relaunch,
        account::commands::account_state,
        account::commands::account_set_server,
        account::commands::account_check_password,
        account::commands::account_generate_passphrase,
        account::commands::account_register,
        account::commands::account_sign_in,
        account::commands::account_recover,
        account::commands::account_submit_code,
        account::commands::account_resend_code,
        account::commands::account_confirm_words,
        account::commands::account_finish_recovery,
        account::commands::account_cancel,
        account::commands::account_oauth_start,
        account::commands::account_oauth_use_words,
        account::commands::account_oauth_connect,
        account::commands::account_oauth_disconnect,
        account::commands::account_approvals,
        account::commands::account_approve,
        account::commands::account_deny,
        account::commands::account_change_password,
        account::commands::account_log_out,
        account::commands::account_log_out_others,
        account::commands::account_save_again,
        account::commands::account_dismiss_notice,
        account::commands::account_sync,
    ])
}

/// Builds the backend whose transfer progress is emitted as events on `app`.
pub fn new_backend<R: Runtime>(
    app: &AppHandle<R>,
    rclone: std::path::PathBuf,
    secrets: Secrets,
    awake: Awake,
) -> Backend {
    let app = app.clone();
    let title_app = app.clone();
    let account_app = app.clone();
    let browser_app = app.clone();
    let list = Arc::new(TransferList::new(move |title| {
        if let Some(icon) = title_app.tray_by_id(tray::TRAY_ID) {
            let _ = icon.set_title(title);
        }
    }));
    let stamping = list.clone();
    let emit: Emitter = Arc::new(move |mut progress| {
        // Stamped before it is emitted, so the event carries what the snapshot will.
        stamping.observe(&mut progress);
        let _ = app.emit(TRANSFER_EVENT, progress);
    });
    Backend::new(rclone, secrets, emit, awake)
        .with_transfer_list(list)
        .with_account_events(Arc::new(move |name, payload| {
            let _ = account_app.emit(name, payload);
        }))
        .with_browser(Arc::new(move |address| {
            native::open_url(&browser_app, address)
        }))
}

/// Tells the backend when the window comes to the front or leaves it, which is when the account is asked and the approvals are watched.
fn follow_window<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    // The panel coming and going is not the window coming to the front, which refreshes the account.
    if window.label() != tray::MAIN_WINDOW {
        return;
    }
    let front = match event {
        WindowEvent::Focused(front) => *front,
        // Hiding the window is leaving it, whether or not the system also says it lost the focus.
        WindowEvent::CloseRequested { .. } => false,
        _ => return,
    };
    if let Some(backend) = window.app_handle().try_state::<Backend>() {
        let backend = backend.inner().clone();
        tauri::async_runtime::spawn(async move { backend.set_in_front(front).await });
    }
}

/// Stops the backend and clears the secret clipboard, which every way out of the app does first.
pub fn before_exit<R: Runtime>(app: &AppHandle<R>) {
    if let Some(backend) = app.try_state::<Backend>() {
        backend.shutdown();
    }
    if let Some(clipboard) = app.try_state::<Arc<SecretClipboard>>() {
        clipboard.clear();
    }
}

/// Builds the Tauri application with its plugins and runs it until it is quit.
///
/// On macOS it lives in the menu bar: no Dock icon, a tray icon, and closing the window only hides it.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let menu_bar = cfg!(target_os = "macos");
    let login = launch::is_login_launch(&std::env::args_os().collect::<Vec<_>>());
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // The name becomes the login item's file, `~/Library/LaunchAgents/com.rckeep.desktop.plist`, and its launchd
        // label, so it never changes. On macOS the builder defaults to that Launch Agent.
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name("com.rckeep.desktop")
                .arg(launch::LOGIN_ARG)
                .build(),
        );
    // A start at login takes the focus from nobody: the owner may already be typing in another app.
    #[cfg(target_os = "macos")]
    {
        builder = builder.activate_ignoring_other_apps(!login);
    }
    builder = builder.on_window_event(move |window, event| {
        if menu_bar {
            tray::hide_on_close(window, event);
            tray::hide_panel_on_blur(window, event);
        }
        follow_window(window, event);
    });
    // Only the macOS login launch changes the app's activation policy before it runs.
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut app = preview_protocol::with_previews(with_commands(builder))
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    // Managed after the build because the backend emits through the app handle that only exists now.
    let backend = new_backend(
        app.handle(),
        rclone_path().expect("the app executable's path is known"),
        Secrets::system().expect("the Keychain item can be opened"),
        Awake::system(),
    );
    // A previous run may have been killed with a decrypted copy open: start from an empty folder.
    backend.clear_previews();
    // Aside, because a conversion can leave hundreds of thousands of files and the window does not wait for that.
    std::thread::spawn({
        let backend = backend.clone();
        move || backend.clear_work()
    });
    app.manage(backend);
    app.manage(SecretClipboard::system(app.handle()));
    // The account is asked once at launch; a Mac without one says nothing to anybody.
    let launched = app.state::<Backend>().inner().clone();
    tauri::async_runtime::spawn(async move {
        launched.account_refresh().await;
    });
    if menu_bar {
        // A launch by hand shows the window and starts as a regular Dock app; closing the window turns it into a
        // menu-bar-only one (tray::hide_on_close). A launch at login never shows the window, so it starts as one.
        tray::install(app.handle()).expect("the menu bar icon can be created");
        #[cfg(target_os = "macos")]
        {
            if login {
                // Set before the loop runs, which is what keeps the Dock icon from flashing.
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }
            let main = objc2::MainThreadMarker::new().expect("the app is built on the main thread");
            launch::follow_login_item(
                main,
                commands::open_at_login(app.handle().clone()).unwrap_or(false),
            );
            let handle = app.handle().clone();
            let added = terminate::ask_first(main, move || tray::may_quit(&handle));
            if !added {
                eprintln!(
                    "quitting through macOS cannot ask first: the window library answers it itself"
                );
            }
        }
    }
    app.run(move |app, event| match event {
        // Without a menu bar icon the window is the only way in, whatever started the app.
        RunEvent::Ready if !(menu_bar && login) => tray::show_main(app),
        // Opened again from Applications or Spotlight while the window is hidden.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => tray::show_main(app),
        // The last window is gone without anybody quitting: the same question. Cmd+Q does not come here, see `terminate`.
        RunEvent::ExitRequested {
            api, code: None, ..
        } => {
            api.prevent_exit();
            tray::request_quit(app);
        }
        RunEvent::Exit => before_exit(app),
        _ => {}
    });
}
