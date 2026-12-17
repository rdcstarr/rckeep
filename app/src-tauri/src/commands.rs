//! The Tauri commands the frontend calls, mirroring `src/lib/api.ts`.
//!
//! Every command that reaches a storage, its archive or its settings refuses with `account required` first on a Mac that
//! holds no account; `Backend`'s own methods are not gated, which is how the library's tests drive the engine.

use std::sync::Arc;

use tauri::{AppHandle, Emitter as _, Manager as _, Runtime, State};
use tauri_plugin_autostart::AutoLaunchManager;
use zeroize::Zeroizing;

use crate::backend::{Backend, SaveFailure};
use crate::clipboard::SecretClipboard;
use crate::connection::{ConnectionInput, SavedConnection, TestResult};
use crate::contents::ContentEntry;
use crate::launch;
use crate::legal::LegalPage;
use crate::library::{Archive, DropItem, NameCheck};
use crate::preview::PreviewResult;
use crate::transfers::{TRANSFER_CLEARED_EVENT, TransferProgress};
use crate::tray::{self, Quitting};
use crate::upload::UploadRequest;
use crate::vault::{JoinResult, Stage};

/// Reads where this Mac stands, at launch.
#[tauri::command]
pub async fn stage(backend: State<'_, Backend>) -> Result<Stage, String> {
    backend.stage().await
}

/// Reads the saved connection without its secret.
#[tauri::command]
pub fn saved_connection(backend: State<'_, Backend>) -> Result<Option<SavedConnection>, String> {
    backend.require_account()?;
    backend.saved_connection()
}

/// Tests the four values and saves nothing.
#[tauri::command]
pub async fn test_connection(
    backend: State<'_, Backend>,
    input: ConnectionInput,
) -> Result<TestResult, String> {
    backend.require_account()?;
    backend.test_connection(input).await
}

/// Saves the four values that passed the test and says where the app goes next; `plain_http_agreed` is the owner's yes to an address that is not encrypted.
#[tauri::command]
pub async fn save_connection(
    backend: State<'_, Backend>,
    input: ConnectionInput,
    plain_http_agreed: bool,
) -> Result<Stage, SaveFailure> {
    backend.require_account()?;
    backend.save_connection(input, plain_http_agreed).await
}

/// Creates the archive in the account's empty bucket with the account's words.
#[tauri::command]
pub async fn create_archive(backend: State<'_, Backend>) -> Result<(), SaveFailure> {
    backend.require_account()?;
    backend.create_archive().await
}

/// Opens an existing archive with a pasted recovery text.
#[tauri::command]
pub async fn join_archive(
    backend: State<'_, Backend>,
    text: String,
) -> Result<JoinResult, SaveFailure> {
    backend.require_account()?;
    backend.join_archive(text).await
}

/// Opens an existing archive with words this Mac had for it before others took their place.
#[tauri::command]
pub async fn join_former_words(backend: State<'_, Backend>) -> Result<JoinResult, SaveFailure> {
    backend.require_account()?;
    backend.join_former_words().await
}

/// Lists the verified archives, newest upload first.
#[tauri::command]
pub async fn list_archives(backend: State<'_, Backend>) -> Result<Vec<Archive>, String> {
    backend.require_account()?;
    backend.list_archives().await
}

/// Deletes an archive's data and manifest.
#[tauri::command]
pub async fn delete_archive(backend: State<'_, Backend>, name: String) -> Result<(), String> {
    backend.require_account()?;
    backend.delete_archive(name).await
}

/// Describes dropped Finder paths and proposes a name for each.
#[tauri::command]
pub async fn inspect_drop(
    backend: State<'_, Backend>,
    paths: Vec<String>,
) -> Result<Vec<DropItem>, String> {
    backend.require_account()?;
    backend.inspect_drop(paths).await
}

/// Checks a typed archive name against the rule and the bucket, as the archive it will be stored as.
#[tauri::command]
pub async fn check_name(
    backend: State<'_, Backend>,
    name: String,
    zip: bool,
) -> Result<NameCheck, String> {
    backend.require_account()?;
    backend.check_name(name, zip).await
}

/// Queues an upload and returns its transfer id.
#[tauri::command]
pub async fn start_upload(
    backend: State<'_, Backend>,
    request: UploadRequest,
) -> Result<String, String> {
    backend.require_account()?;
    backend.start_upload(request).await
}

/// Starts downloading an archive into a folder and returns its transfer id.
#[tauri::command]
pub async fn start_download(
    backend: State<'_, Backend>,
    name: String,
    destination: String,
) -> Result<String, String> {
    backend.require_account()?;
    backend.start_download(name, destination)
}

/// Starts unpacking a downloaded zip next to it and returns its transfer id.
#[tauri::command]
pub async fn start_unzip(backend: State<'_, Backend>, path: String) -> Result<String, String> {
    backend.require_account()?;
    backend.start_unzip(path)
}

/// Cancels a queued or running transfer.
#[tauri::command]
pub async fn cancel_transfer(backend: State<'_, Backend>, id: String) -> Result<(), String> {
    backend.cancel_transfer(&id);
    Ok(())
}

/// Lists one level inside a folder or zip archive; `path` is "" for its top.
#[tauri::command]
pub async fn list_contents(
    backend: State<'_, Backend>,
    name: String,
    path: String,
) -> Result<Vec<ContentEntry>, String> {
    backend.require_account()?;
    backend.list_contents(name, path).await
}

/// Fetches and decrypts one file for a preview (the archive itself when `path` is null).
#[tauri::command]
pub async fn prepare_preview(
    backend: State<'_, Backend>,
    id: String,
    name: String,
    path: Option<String>,
) -> Result<PreviewResult, String> {
    backend.require_account()?;
    // A preview only reads, but with words that do not fit it would show nothing true.
    backend.ensure_words_fit().await?;
    Ok(backend.prepare_preview(id, name, path).await)
}

/// Deletes a preview's decrypted copy, or cancels its fetch if still running.
#[tauri::command]
pub fn close_preview(backend: State<'_, Backend>, id: String) {
    backend.close_preview(&id);
}

/// Opens a preview's decrypted copy in the default app for its type.
#[tauri::command]
pub fn open_preview_externally(backend: State<'_, Backend>, id: String) -> Result<(), String> {
    backend.require_account()?;
    backend.open_preview_externally(&id)
}

/// Takes the update lock unless a transfer is queued or running; resolves to whether it was taken.
#[tauri::command]
pub fn begin_update(backend: State<'_, Backend>) -> bool {
    backend.begin_update()
}

/// Releases the update lock after a failed or abandoned install.
#[tauri::command]
pub fn end_update(backend: State<'_, Backend>) {
    backend.end_update();
}

/// Finder's icon for a folder (`"folder"`) or a file extension, as a PNG data URL; `None` off macOS.
#[tauri::command]
pub async fn file_icon<R: Runtime>(
    app: AppHandle<R>,
    kind: String,
    size: u32,
) -> Result<Option<String>, String> {
    Ok(crate::native::file_icon(&app, &kind, size).await)
}

/// An SF Symbol as a black-on-transparent PNG data URL; `None` off macOS or for an unknown name.
#[tauri::command]
pub async fn symbol<R: Runtime>(
    app: AppHandle<R>,
    name: String,
    size: u32,
    weight: String,
) -> Result<Option<String>, String> {
    Ok(crate::native::symbol(&app, &name, size, &weight).await)
}

/// Puts a secret on the clipboard where histories and other devices do not get it and takes it back after a minute; false when this system has no such clipboard.
#[tauri::command]
pub async fn copy_secret(
    clipboard: State<'_, Arc<SecretClipboard>>,
    text: String,
) -> Result<bool, String> {
    let text = Zeroizing::new(text);
    let clipboard = clipboard.inner().clone();
    let runtime = tokio::runtime::Handle::current();
    // The pasteboard is written on the main thread, which may be busy for a while.
    tokio::task::spawn_blocking(move || {
        let _minute = runtime.enter();
        clipboard.copy(&text)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Starts moving an archive to a new name and returns its transfer id.
#[tauri::command]
pub async fn start_rename(
    backend: State<'_, Backend>,
    name: String,
    new_name: String,
) -> Result<String, String> {
    backend.require_account()?;
    backend.start_rename(name, new_name).await
}

/// Starts converting an archive between zip and folder and returns its transfer id.
#[tauri::command]
pub async fn start_convert(backend: State<'_, Backend>, name: String) -> Result<String, String> {
    backend.require_account()?;
    backend.start_convert(name).await
}

/// Opens a legal page of rckeep.com in the browser; it has no account gate, since it runs before sign-in.
#[tauri::command]
pub async fn open_legal_page(backend: State<'_, Backend>, page: LegalPage) -> Result<(), String> {
    backend.open_legal_page(page)
}

/// Hides the menu bar panel.
#[tauri::command]
pub fn hide_panel<R: Runtime>(app: AppHandle<R>) {
    tray::hide_panel(&app);
}

/// Shows the main window in front, which closes the menu bar panel.
#[tauri::command]
pub fn open_main_window<R: Runtime>(app: AppHandle<R>) {
    tray::show_main(&app);
}

/// The last progress of every transfer of this launch, in the order each first appeared.
#[tauri::command]
pub fn transfers(backend: State<'_, Backend>) -> Vec<TransferProgress> {
    backend.transfer_list.snapshot()
}

/// Removes the finished transfers from the list and tells every window with `transfer://cleared`, carrying the highest `seq` stamped so far.
#[tauri::command]
pub fn clear_finished_transfers<R: Runtime>(app: AppHandle<R>, backend: State<'_, Backend>) {
    let seq = backend.transfer_list.clear_finished();
    let _ = app.emit(TRANSFER_CLEARED_EVENT, serde_json::json!({ "seq": seq }));
}

/// What Rckeep is waiting for after Quit was confirmed, or `None` while it is not quitting.
#[tauri::command]
pub fn quitting() -> Option<Quitting> {
    tray::quitting()
}

/// The login item's manager, or the reason there is none, as an app without the autostart plugin (a test app) has no login item.
fn login_item<R: Runtime>(app: &AppHandle<R>) -> Result<State<'_, AutoLaunchManager>, String> {
    app.try_state::<AutoLaunchManager>()
        .ok_or_else(|| "open at login is not available".to_string())
}

/// Whether Rckeep is set to open when this Mac's owner logs in.
#[tauri::command]
pub fn open_at_login<R: Runtime>(app: AppHandle<R>) -> Result<bool, String> {
    login_item(&app)?.is_enabled().map_err(|e| e.to_string())
}

/// Turns opening at login on or off and answers what is really set afterwards.
#[tauri::command]
pub fn set_open_at_login<R: Runtime>(app: AppHandle<R>, on: bool) -> Result<bool, String> {
    let item = login_item(&app)?;
    if on { item.enable() } else { item.disable() }.map_err(|e| e.to_string())?;
    let set = item.is_enabled().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    let _ = app.run_on_main_thread(move || {
        if let Some(main) = objc2::MainThreadMarker::new() {
            launch::follow_login_item(main, set);
        }
    });
    Ok(set)
}

/// Starts Rckeep again as a launch by hand, so an update installed in a session started at login comes back with its window.
///
/// Sync, so that Tauri runs it on the main thread, where a restart skips the exit events and goes straight to the new process.
#[tauri::command]
pub fn relaunch<R: Runtime>(app: AppHandle<R>) {
    crate::before_exit(&app);
    app.cleanup_before_exit();
    let mut env = app.env();
    env.args_os = launch::without_login(&env.args_os);
    tauri::process::restart(&env);
}
