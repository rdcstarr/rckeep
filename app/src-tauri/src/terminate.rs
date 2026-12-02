//! Quitting through macOS itself: Cmd+Q, the app menu's and the Dock's Quit, a logout.
//!
//! All of them reach an app as `applicationShouldTerminate:`, which the windowing library does not answer, so the app
//! would end without a question: the framework's own event comes when it is already ending.

use std::sync::OnceLock;

use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, ffi, sel};
use objc2_app_kit::NSApplication;

/// Answers whether the app may quit now.
type MayQuit = Box<dyn Fn() -> bool + Send + Sync>;

/// The shape of the method: the object, the selector and the sender, answered with an unsigned word.
type ShouldTerminate = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;

/// What `applicationShouldTerminate:` asks; a method added to a class has nowhere else to keep it.
static MAY_QUIT: OnceLock<MayQuit> = OnceLock::new();

/// `applicationShouldTerminate:`, answered with `NSTerminateNow` (1) or `NSTerminateCancel` (0).
extern "C-unwind" fn should_terminate(
    _this: *mut AnyObject,
    _command: Sel,
    _sender: *mut AnyObject,
) -> usize {
    usize::from(MAY_QUIT.get().is_none_or(|may_quit| may_quit()))
}

/// Makes every quit that comes through macOS ask `may_quit` first; tells whether the method could be added.
pub fn ask_first(
    main: MainThreadMarker,
    may_quit: impl Fn() -> bool + Send + Sync + 'static,
) -> bool {
    let app = NSApplication::sharedApplication(main);
    let Some(delegate) = app.delegate() else {
        return false;
    };
    if MAY_QUIT.set(Box::new(may_quit)).is_err() {
        return false;
    }
    let object: &AnyObject = (*delegate).as_ref();
    // SAFETY: "Q@:@" is the encoding of `ShouldTerminate`, and the class is never deallocated.
    let added = unsafe {
        ffi::class_addMethod(
            std::ptr::from_ref(object.class()).cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<ShouldTerminate, Imp>(should_terminate),
            c"Q@:@".as_ptr(),
        )
    };
    // AppKit notes what its delegate answers to when the delegate is set.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
    added.as_bool()
}
