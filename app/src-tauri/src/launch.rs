//! How this process was started and how it starts again: the login item passes `--login`, a restart drops it, and macOS does
//! not reopen Rckeep at login while the login item does.

use std::ffi::OsString;

/// The argument the login item starts Rckeep with, which is how a start at login is told from one by hand.
pub const LOGIN_ARG: &str = "--login";

/// Whether the process was started by the login item, that is, any argument after the program name is `--login`.
pub fn is_login_launch(args: &[OsString]) -> bool {
    args.iter().skip(1).any(|arg| arg == LOGIN_ARG)
}

/// The arguments without `--login`, the program name kept as it is.
pub fn without_login(args: &[OsString]) -> Vec<OsString> {
    args.iter()
        .enumerate()
        .filter(|(position, arg)| *position == 0 || *arg != LOGIN_ARG)
        .map(|(_, arg)| arg.clone())
        .collect()
}

/// Whether this process has asked macOS not to reopen it at the next login.
#[cfg(target_os = "macos")]
static RELAUNCH_DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps macOS from reopening Rckeep at login while its own login item (`on`) starts it, so the two never start a second copy.
#[cfg(target_os = "macos")]
pub fn follow_login_item(main: objc2::MainThreadMarker, on: bool) {
    // AppKit counts these calls, so each turn is made once.
    if RELAUNCH_DISABLED.swap(on, std::sync::atomic::Ordering::SeqCst) == on {
        return;
    }
    let app = objc2_app_kit::NSApplication::sharedApplication(main);
    if on {
        app.disableRelaunchOnLogin();
    } else {
        app.enableRelaunchOnLogin();
    }
}
