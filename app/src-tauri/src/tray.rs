//! The menu bar presence: the template icon, its menu, hiding instead of closing, the percent title and the quit question.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime, Window, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::backend::Backend;
use crate::transfers::{Step, TransferProgress};

/// The id of the tray icon, for finding it again to set its title.
pub const TRAY_ID: &str = "main";

/// The id of the window the tray opens.
const MAIN_WINDOW: &str = "main";

/// The id of the menu entry that opens the window.
const OPEN: &str = "open";

/// The id of the menu entry that quits.
const QUIT: &str = "quit";

/// How long quitting waits for cancelled transfers to end before exiting anyway, except for a rename, which is waited for however long it takes.
const CLEANUP_PATIENCE: Duration = Duration::from_secs(15);

/// How long quitting waits for a cancelled upload or conversion to remove what it stored: long enough for tens of thousands of files, and
/// not for ever, since the storage that made it fail may be out of reach and a quit that never ends cannot be asked again.
const STORE_CLEANUP_PATIENCE: Duration = Duration::from_secs(300);

/// Whether the quit question is on screen.
static ASKING: AtomicBool = AtomicBool::new(false);

/// The monochrome glyph, 36 px for the menu bar's @2x scale; macOS recolours it as a template.
const ICON: &[u8] = include_bytes!("../icons/tray@2x.png");

/// The words the menu and the quit question use, in the OS language.
pub struct Texts {
    /// The menu entry that opens the window.
    pub open: &'static str,
    /// The menu entry that quits.
    pub quit: &'static str,
    /// The title of the quit question.
    pub title: &'static str,
    /// The button that quits anyway.
    pub confirm: &'static str,
    /// The button that keeps the app open.
    pub keep: &'static str,
    singular: &'static str,
    plural: &'static str,
}

impl Texts {
    /// The texts for an OS locale such as `ro-RO`; anything but Romanian gets English.
    pub fn for_locale(locale: Option<&str>) -> Self {
        let romanian = locale.is_some_and(|locale| locale.to_lowercase().starts_with("ro"));
        if romanian {
            Self {
                open: "Deschide Rckeep",
                quit: "Închide Rckeep",
                title: "Închizi Rckeep?",
                confirm: "Închide",
                keep: "Rămâne deschis",
                singular: "Un transfer este în coadă sau în desfășurare și se va opri.",
                plural: "{n} transferuri sunt în coadă sau în desfășurare și se vor opri.",
            }
        } else {
            Self {
                open: "Open Rckeep",
                quit: "Quit Rckeep",
                title: "Quit Rckeep?",
                confirm: "Quit",
                keep: "Keep open",
                singular: "One transfer is queued or running and will stop.",
                plural: "{n} transfers are queued or running and will stop.",
            }
        }
    }

    /// The texts for this computer's language.
    pub fn system() -> Self {
        Self::for_locale(tauri_plugin_os::locale().as_deref())
    }

    /// The sentence of the quit question, naming how many transfers would stop.
    pub fn question(&self, count: usize) -> String {
        if count == 1 {
            self.singular.to_string()
        } else {
            self.plural.replace("{n}", &count.to_string())
        }
    }
}

/// What quitting does right now.
#[derive(Debug, PartialEq, Eq)]
pub enum QuitDecision {
    /// Nothing is queued or running: quit at once.
    Now,
    /// This many transfers would stop: ask first.
    Ask(usize),
}

/// Decides whether quitting needs a question, given how many transfers are queued or running.
pub fn quit_decision(active: usize) -> QuitDecision {
    if active == 0 {
        QuitDecision::Now
    } else {
        QuitDecision::Ask(active)
    }
}

/// Builds the tray menu: open the window, quit.
pub fn menu<R: Runtime>(app: &AppHandle<R>, texts: &Texts) -> tauri::Result<Menu<R>> {
    Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, OPEN, texts.open, true, None::<&str>)?,
            &MenuItem::with_id(app, QUIT, texts.quit, true, None::<&str>)?,
        ],
    )
}

/// Adds the menu bar icon: left click opens the window, right click shows the menu.
pub fn install<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<TrayIcon<R>> {
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(Image::from_bytes(ICON)?)
        .icon_as_template(true)
        .tooltip("Rckeep")
        .menu(&menu(app, &Texts::system())?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN => show_main(app),
            QUIT => request_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        })
        .build(app)
}

/// Shows the main window in front, visible, not minimised and focused, with the app back in the Dock.
pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Turns a close request into a hide that also takes the app out of the Dock, so it and its transfers keep running
/// from the menu bar.
pub fn hide_on_close<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        api.prevent_close();
        let _ = window.hide();
        #[cfg(target_os = "macos")]
        let _ = window
            .app_handle()
            .set_activation_policy(tauri::ActivationPolicy::Accessory);
    }
}

/// Answers macOS when it wants the app to quit: at once when nothing would stop, otherwise not yet and the question is asked.
pub fn may_quit<R: Runtime>(app: &AppHandle<R>) -> bool {
    let active = app.state::<Backend>().active_transfers();
    if quit_decision(active) == QuitDecision::Now {
        return true;
    }
    request_quit(app);
    false
}

/// Quits now, or first asks through a native dialog when transfers are queued or running.
///
/// Confirming cancels every transfer as a cancel by hand does, waits for their cleanup, then exits.
pub fn request_quit<R: Runtime>(app: &AppHandle<R>) {
    let backend = app.state::<Backend>().inner().clone();
    let QuitDecision::Ask(count) = quit_decision(backend.active_transfers()) else {
        app.exit(0);
        return;
    };
    // Cmd+Q pressed again while the question is open must not open a second one.
    if ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let texts = Texts::system();
    let handle = app.clone();
    app.dialog()
        .message(texts.question(count))
        .title(texts.title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            texts.confirm.to_string(),
            texts.keep.to_string(),
        ))
        .show(move |confirmed| {
            if !confirmed {
                ASKING.store(false, Ordering::SeqCst);
                return;
            }
            // Confirmed, ASKING stays set: while the transfers clean up there is nothing left to ask.
            tauri::async_runtime::spawn(async move {
                backend
                    .cancel_all(CLEANUP_PATIENCE, STORE_CLEANUP_PATIENCE)
                    .await;
                handle.exit(0);
            });
        });
}

/// Follows the progress of every queued or running transfer and shows one overall percent beside the icon.
pub struct Overall {
    fractions: Mutex<HashMap<String, f64>>,
    last: Mutex<Option<String>>,
    show: Box<dyn Fn(Option<String>) + Send + Sync>,
}

impl Overall {
    /// A tracker that calls `show` with the new title, or `None` to clear it, whenever the title changes.
    pub fn new(show: impl Fn(Option<String>) + Send + Sync + 'static) -> Self {
        Self {
            fractions: Mutex::new(HashMap::new()),
            last: Mutex::new(None),
            show: Box::new(show),
        }
    }

    /// Takes one progress event into account and updates the title.
    pub fn observe(&self, event: &TransferProgress) {
        let title = {
            let mut fractions = self.fractions.lock().expect("never held across a panic");
            match event.step {
                Step::Done | Step::Failed | Step::Cancelled => {
                    fractions.remove(&event.id);
                }
                // Uploaded; only the check is left, which has no byte progress.
                Step::Verifying => {
                    fractions.insert(event.id.clone(), 1.0);
                }
                _ => {
                    let fraction = if event.total_bytes == 0 {
                        0.0
                    } else {
                        event.bytes as f64 / event.total_bytes as f64
                    };
                    fractions.insert(event.id.clone(), fraction.min(1.0));
                }
            }
            (!fractions.is_empty()).then(|| {
                format!(
                    "{}%",
                    (fractions.values().sum::<f64>() / fractions.len() as f64 * 100.0).floor()
                        as u32
                )
            })
        };
        let mut last = self.last.lock().expect("never held across a panic");
        if *last != title {
            (self.show)(title.clone());
            *last = title;
        }
    }
}
