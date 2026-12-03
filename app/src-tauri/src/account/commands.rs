//! The commands of `src/lib/accountApi.ts`: each does what its name says on the backend and rejects with an `AccountError`.

use serde_json::Value;
use tauri::State;
use zeroize::Zeroizing;

use super::failure::AccountError;
use super::provider::Provider;
use super::state::{AccountState, AccountStep, ApprovalRequest, Confirmed, LoggedOut};
use crate::backend::Backend;
use crate::vault::WordAnswer;

/// The account as this Mac knows it.
#[tauri::command]
pub async fn account_state(backend: State<'_, Backend>) -> Result<AccountState, AccountError> {
    backend.account_state_for_the_window()
}

/// Uses another account service, or the hosted one with null; only while signed out.
///
/// The argument is read as a value so that a misspelt name is refused and does not quietly mean the hosted service.
#[tauri::command]
pub async fn account_set_server(
    backend: State<'_, Backend>,
    address: Value,
) -> Result<AccountState, AccountError> {
    match address {
        Value::Null => backend.account_set_server(None).await,
        Value::String(address) => backend.account_set_server(Some(address)).await,
        _ => Err(AccountError::new("invalid_address")),
    }
}

/// Says whether a password passes the floor for an email.
#[tauri::command]
pub async fn account_check_password(
    backend: State<'_, Backend>,
    password: String,
    email: String,
) -> Result<Option<&'static str>, AccountError> {
    let password = Zeroizing::new(password);
    Ok(backend.account_check_password(&password, &email))
}

/// A passphrase that passes the floor for an email.
#[tauri::command]
pub async fn account_generate_passphrase(
    backend: State<'_, Backend>,
    email: String,
) -> Result<String, AccountError> {
    backend.account_generate_passphrase(&email)
}

/// Starts creating an account.
#[tauri::command]
pub async fn account_register(
    backend: State<'_, Backend>,
    email: String,
    password: String,
) -> Result<AccountStep, AccountError> {
    backend
        .account_register(email, Zeroizing::new(password))
        .await
}

/// Starts signing in with a password.
#[tauri::command]
pub async fn account_sign_in(
    backend: State<'_, Backend>,
    email: String,
    password: String,
) -> Result<AccountStep, AccountError> {
    backend
        .account_sign_in(email, Zeroizing::new(password))
        .await
}

/// Starts recovering the account with its 24 words.
#[tauri::command]
pub async fn account_recover(
    backend: State<'_, Backend>,
    email: String,
    words: String,
) -> Result<AccountStep, AccountError> {
    backend.account_recover(email, Zeroizing::new(words)).await
}

/// Gives the mailed code of whichever flow is under way.
#[tauri::command]
pub async fn account_submit_code(
    backend: State<'_, Backend>,
    code: String,
) -> Result<AccountStep, AccountError> {
    backend.account_submit_code(code).await
}

/// Asks for the code again.
#[tauri::command]
pub async fn account_resend_code(backend: State<'_, Backend>) -> Result<AccountStep, AccountError> {
    backend.account_resend_code().await
}

/// Checks the three words asked back, and then creates the account.
#[tauri::command]
pub async fn account_confirm_words(
    backend: State<'_, Backend>,
    answers: Vec<WordAnswer>,
) -> Result<Confirmed, AccountError> {
    backend.account_confirm_words(answers).await
}

/// Sets the new password of a recovery.
#[tauri::command]
pub async fn account_finish_recovery(
    backend: State<'_, Backend>,
    password: String,
) -> Result<AccountStep, AccountError> {
    backend
        .account_finish_recovery(Zeroizing::new(password))
        .await
}

/// Leaves the flow under way and forgets everything it held.
#[tauri::command]
pub async fn account_cancel(backend: State<'_, Backend>) -> Result<(), AccountError> {
    backend.account_cancel();
    Ok(())
}

/// Opens the browser for `provider` and waits.
#[tauri::command]
pub async fn account_oauth_start(
    backend: State<'_, Backend>,
    provider: Provider,
) -> Result<AccountStep, AccountError> {
    backend.account_oauth_start(provider).await
}

/// Opens the account with its 24 words instead of an approval.
#[tauri::command]
pub async fn account_oauth_use_words(
    backend: State<'_, Backend>,
    words: String,
) -> Result<AccountStep, AccountError> {
    backend.account_oauth_use_words(Zeroizing::new(words)).await
}

/// Connects an account of `provider` to this one.
#[tauri::command]
pub async fn account_oauth_connect(
    backend: State<'_, Backend>,
    provider: Provider,
    password: String,
) -> Result<AccountState, AccountError> {
    backend
        .account_oauth_connect(provider, Zeroizing::new(password))
        .await
}

/// Disconnects the account of `provider`.
#[tauri::command]
pub async fn account_oauth_disconnect(
    backend: State<'_, Backend>,
    provider: Provider,
    password: String,
) -> Result<AccountState, AccountError> {
    backend
        .account_oauth_disconnect(provider, Zeroizing::new(password))
        .await
}

/// The new Macs waiting to be approved on this one.
#[tauri::command]
pub async fn account_approvals(
    backend: State<'_, Backend>,
) -> Result<Vec<ApprovalRequest>, AccountError> {
    backend.account_approvals().await
}

/// Answers a new Mac with the six words typed here.
#[tauri::command]
pub async fn account_approve(
    backend: State<'_, Backend>,
    id: String,
    words: String,
) -> Result<(), AccountError> {
    backend.account_approve(&id, Zeroizing::new(words)).await
}

/// Denies a new Mac.
#[tauri::command]
pub async fn account_deny(backend: State<'_, Backend>, id: String) -> Result<(), AccountError> {
    backend.account_deny(&id).await
}

/// Changes the password.
#[tauri::command]
pub async fn account_change_password(
    backend: State<'_, Backend>,
    current: String,
    next: String,
) -> Result<AccountState, AccountError> {
    backend
        .account_change_password(Zeroizing::new(current), Zeroizing::new(next))
        .await
}

/// Logs this Mac out.
#[tauri::command]
pub async fn account_log_out(backend: State<'_, Backend>) -> Result<LoggedOut, AccountError> {
    backend.account_log_out().await
}

/// Ends the other Macs' sessions.
#[tauri::command]
pub async fn account_log_out_others(backend: State<'_, Backend>) -> Result<(), AccountError> {
    backend.account_log_out_others().await
}

/// Saves this Mac's copy of a storage again over the account's.
#[tauri::command]
pub async fn account_save_again(
    backend: State<'_, Backend>,
    notice_id: String,
) -> Result<AccountState, AccountError> {
    backend.account_save_again(&notice_id).await
}

/// Dismisses a notice until its condition changes.
#[tauri::command]
pub async fn account_dismiss_notice(
    backend: State<'_, Backend>,
    notice_id: String,
) -> Result<AccountState, AccountError> {
    backend.account_dismiss_notice(&notice_id)
}

/// Asks the service now.
#[tauri::command]
pub async fn account_sync(backend: State<'_, Backend>) -> Result<AccountState, AccountError> {
    backend.account_sync_now().await
}
