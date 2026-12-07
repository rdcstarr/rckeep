//! The menu bar presence: the template icon, its menu, the panel under it, hiding instead of closing, the quit question and what quitting waits for.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter as _, LogicalPosition, Manager, Monitor, Position, Rect, Runtime, Window,
    WindowEvent,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::backend::Backend;
use crate::vault::Stage;

/// The id of the tray icon, for finding it again to set its title.
pub const TRAY_ID: &str = "main";

/// The id of the window the tray opens.
pub const MAIN_WINDOW: &str = "main";

/// The id of the window that previews the transfers under the icon.
const PANEL_WINDOW: &str = "panel";

/// How far below the icon the panel's top sits, in points.
const PANEL_GAP: f64 = 4.0;

/// How long after the panel hid because it lost focus a click on the icon is still the one that took the focus away.
const BLUR_GRACE: Duration = Duration::from_millis(300);

/// The event announcing what quitting waits for.
pub const QUITTING_EVENT: &str = "app://quitting";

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

/// What quitting waits for, once the owner confirmed it.
static QUITTING: Mutex<Option<Quitting>> = Mutex::new(None);

/// When the panel last hid because it lost focus.
static PANEL_BLURRED_AT: Mutex<Option<Instant>> = Mutex::new(None);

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

/// What a left click on the icon opens.
#[derive(Debug, PartialEq, Eq)]
pub enum LeftClick {
    /// The main window, which Rckeep needs the owner in before there is anything to preview.
    Window,
    /// The panel under the icon.
    Panel,
}

/// Decides what a left click opens, given whether Rckeep is ready to use.
pub fn left_click(ready: bool) -> LeftClick {
    if ready {
        LeftClick::Panel
    } else {
        LeftClick::Window
    }
}

/// Whether a click at `clicked_at` is the one that took the focus from the panel, which hid it at `blurred_at`.
pub fn is_click_after_blur(blurred_at: Option<Instant>, clicked_at: Instant) -> bool {
    blurred_at.is_some_and(|at| clicked_at.saturating_duration_since(at) < BLUR_GRACE)
}

/// One monitor as macOS lays them out: its frame in points, from the top left of the main display, and its pixels per point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// The left edge, in points.
    pub x: f64,
    /// The top edge, in points.
    pub y: f64,
    /// The width, in points.
    pub width: f64,
    /// The height, in points.
    pub height: f64,
    /// How many pixels make one point on it.
    pub scale: f64,
}

impl Screen {
    /// The screen of a monitor, whose position and size come in its own pixels.
    pub fn of(monitor: &Monitor) -> Self {
        let scale = monitor.scale_factor();
        let at = monitor.position().to_logical::<f64>(scale);
        let size = monitor.size().to_logical::<f64>(scale);
        Self {
            x: at.x,
            y: at.y,
            width: size.width,
            height: size.height,
            scale,
        }
    }

    /// Whether `point`, in points, lies on this screen.
    fn holds(&self, point: LogicalPosition<f64>) -> bool {
        (self.x..self.x + self.width).contains(&point.x)
            && (self.y..self.y + self.height).contains(&point.y)
    }
}

/// Where the panel's top left goes, in points: its centre under the icon's centre and its top `PANEL_GAP` points below
/// it, kept inside the screen that was clicked; `None` when the cursor is on no screen.
///
/// The icon comes in the pixels of the screen it is on, which only the cursor tells: with a Retina display beside a plain
/// one, the same pixel count lands on either, so the screen is found from the cursor and never from the icon.
pub fn panel_origin(
    icon: &Rect,
    cursor: LogicalPosition<f64>,
    screens: &[Screen],
    panel_width: f64,
) -> Option<LogicalPosition<f64>> {
    let screen = screens.iter().find(|screen| screen.holds(cursor))?;
    let at = icon.position.to_logical::<f64>(screen.scale);
    let size = icon.size.to_logical::<f64>(screen.scale);
    let x = at.x + size.width / 2.0 - panel_width / 2.0;
    // `min` then `max`, not `clamp`: a panel wider than the screen must not panic.
    let x = x.min(screen.x + screen.width - panel_width).max(screen.x);
    Some(LogicalPosition::new(x, at.y + size.height + PANEL_GAP))
}

/// What Rckeep waits for once Quit is confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Quitting {
    /// Stopped transfers are removing what they stored.
    Cleaning,
    /// A rename is being finished safely, and the Mac must not be shut down meanwhile.
    FinishingRename,
}

/// Decides what quitting waits for, given whether a rename is among the transfers being stopped.
pub fn quitting_state(rename_among_stopped: bool) -> Quitting {
    if rename_among_stopped {
        Quitting::FinishingRename
    } else {
        Quitting::Cleaning
    }
}

/// What Rckeep is waiting for, or `None` while it is not quitting.
pub fn quitting() -> Option<Quitting> {
    *QUITTING.lock().expect("never held across a panic")
}

/// Records what quitting waits for and announces it on `app://quitting`.
pub fn set_quitting<R: Runtime>(app: &AppHandle<R>, state: Quitting) {
    *QUITTING.lock().expect("never held across a panic") = Some(state);
    let _ = app.emit(QUITTING_EVENT, state);
}

/// Claims the quit question; false while one is open or Quit was confirmed, so a second request is refused.
pub fn begin_asking() -> bool {
    !ASKING.swap(true, Ordering::SeqCst)
}

/// Gives the quit question back when the owner keeps the app open.
pub fn stop_asking() {
    ASKING.store(false, Ordering::SeqCst);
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

/// Adds the menu bar icon: left click opens the panel, or the window before Rckeep is ready, and right click shows the menu.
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
                rect,
                ..
            } = event
            {
                on_left_click(tray.app_handle(), rect);
            }
        })
        .build(app)
}

/// Opens what a left click on the icon at `icon` opens: the panel once Rckeep is ready, the window before.
fn on_left_click<R: Runtime>(app: &AppHandle<R>, icon: Rect) {
    // Taken before the stage is read, which waits on the Keychain: the click is measured, not the answer.
    let clicked_at = Instant::now();
    let blurred_at = *PANEL_BLURRED_AT.lock().expect("never held across a panic");
    if is_click_after_blur(blurred_at, clicked_at) {
        return;
    }
    // Read now, while it is still on the icon; it comes in the main display's pixels.
    let cursor = app
        .cursor_position()
        .ok()
        .zip(app.primary_monitor().ok().flatten())
        .map(|(at, main)| at.to_logical::<f64>(main.scale_factor()));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let ready = matches!(app.state::<Backend>().stage().await, Ok(Stage::Ready));
        match left_click(ready) {
            LeftClick::Window => show_main(&app),
            LeftClick::Panel => toggle_panel(&app, &icon, cursor),
        }
    });
}

/// Hides the panel if it is open, otherwise places it under the icon at `icon`, on the screen the `cursor` is on, and
/// shows it focused.
///
/// The activation policy is left alone, so the panel never brings the Dock icon.
fn toggle_panel<R: Runtime>(app: &AppHandle<R>, icon: &Rect, cursor: Option<LogicalPosition<f64>>) {
    let Some(panel) = app.get_webview_window(PANEL_WINDOW) else {
        return;
    };
    if panel.is_visible().unwrap_or(false) {
        let _ = panel.hide();
        return;
    }
    let screens: Vec<Screen> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(Screen::of)
        .collect();
    let width = panel
        .outer_size()
        .ok()
        .zip(panel.scale_factor().ok())
        .map(|(size, scale)| size.to_logical::<f64>(scale).width);
    // Points go to the window as they are: macOS places windows in points on every screen.
    if let Some(origin) = cursor
        .zip(width)
        .and_then(|(cursor, width)| panel_origin(icon, cursor, &screens, width))
    {
        let _ = panel.set_position(Position::Logical(origin));
    }
    let _ = panel.show();
    let _ = panel.set_focus();
}

/// Hides the panel.
pub fn hide_panel<R: Runtime>(app: &AppHandle<R>) {
    if let Some(panel) = app.get_webview_window(PANEL_WINDOW) {
        let _ = panel.hide();
    }
}

/// Hides the panel when it loses focus, which is how a click anywhere else closes it, and remembers when.
pub fn hide_panel_on_blur<R: Runtime>(window: &Window<R>, event: &WindowEvent) {
    if window.label() != PANEL_WINDOW || !matches!(event, WindowEvent::Focused(false)) {
        return;
    }
    // Hidden already (Esc, Open Rckeep): nothing here was a click on the icon.
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
        *PANEL_BLURRED_AT.lock().expect("never held across a panic") = Some(Instant::now());
    }
}

/// Shows the main window in front, visible, not minimised and focused, with the app back in the Dock, and closes the panel.
pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    hide_panel(app);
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
        // Cmd+W on the panel closes only the panel: the Dock icon belongs to the main window.
        #[cfg(target_os = "macos")]
        if window.label() == MAIN_WINDOW {
            let _ = window
                .app_handle()
                .set_activation_policy(tauri::ActivationPolicy::Accessory);
        }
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
    if !begin_asking() {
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
                stop_asking();
                return;
            }
            // Confirmed, ASKING stays set: while the transfers clean up there is nothing left to ask.
            set_quitting(&handle, quitting_state(backend.queue.has_rename()));
            tauri::async_runtime::spawn(async move {
                backend
                    .cancel_all(CLEANUP_PATIENCE, STORE_CLEANUP_PATIENCE)
                    .await;
                handle.exit(0);
            });
        });
}
