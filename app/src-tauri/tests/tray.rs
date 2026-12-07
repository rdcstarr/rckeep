//! The menu bar presence on the mock runtime: menu texts, hide on close, where a click opens what, the panel's place and the quit decision.
//!
//! What a mock cannot show is left to the Mac: building the native icon (it needs a display),
//! closing the window and seeing it hide,
//! the template recolouring, the title next to the real
//! icon, a click on the icon, the panel showing and taking focus, the Dock, the native quit dialog, `RunEvent::Reopen` and Cmd+Q.

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rckeep_lib::transfers::Step;
use rckeep_lib::tray::{
    self, LeftClick, QuitDecision, Quitting, Screen, Texts, is_click_after_blur, left_click,
    panel_origin, quit_decision, quitting_state,
};
use serde_json::json;
use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri::{
    Listener, LogicalPosition, Manager, PhysicalPosition, PhysicalSize, Position, Rect, Size,
    WebviewWindowBuilder,
};
use tempfile::TempDir;

use common::{S3Harness, noise, request, started};

#[test]
fn the_texts_and_the_question_follow_the_os_language() {
    let english = Texts::for_locale(Some("en-US"));
    assert_eq!((english.open, english.quit), ("Open Rckeep", "Quit Rckeep"));
    assert_eq!(
        english.question(1),
        "One transfer is queued or running and will stop."
    );
    assert_eq!(
        english.question(3),
        "3 transfers are queued or running and will stop."
    );
    let romanian = Texts::for_locale(Some("ro-RO"));
    assert_eq!(
        (romanian.open, romanian.quit),
        ("Deschide Rckeep", "Închide Rckeep")
    );
    assert!(romanian.question(2).starts_with("2 transferuri"));
    let unknown = Texts::for_locale(None);
    assert_eq!(unknown.open, "Open Rckeep");
}

// AppKit builds a menu on the main thread only, and no test runs there: on macOS the Mac checks read the real one.
#[cfg(not(target_os = "macos"))]
#[test]
fn the_menu_carries_the_texts_of_its_language() {
    use tauri::menu::MenuItemKind;

    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    for texts in [
        Texts::for_locale(Some("en-US")),
        Texts::for_locale(Some("ro-RO")),
    ] {
        let menu = tray::menu(app.handle(), &texts).unwrap();
        let entries: Vec<(String, String)> = menu
            .items()
            .unwrap()
            .into_iter()
            .map(|item| match item {
                MenuItemKind::MenuItem(item) => {
                    (item.id().as_ref().to_string(), item.text().unwrap())
                }
                _ => panic!("only plain entries"),
            })
            .collect();
        assert_eq!(
            entries,
            [
                ("open".to_string(), texts.open.to_string()),
                ("quit".to_string(), texts.quit.to_string())
            ]
        );
    }
}

#[test]
fn the_window_behaviour_is_registered_and_showing_the_window_is_safe_with_or_without_one() {
    // The mock runtime neither tracks visibility nor emits a close request when a window is closed,
    // so what `hide_on_close` does with one is checked on the Mac; here it is only registered.
    let app = mock_builder()
        .on_window_event(tray::hide_on_close)
        .build(mock_context(noop_assets()))
        .unwrap();
    tray::show_main(app.handle());
    WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    tray::show_main(app.handle());
    assert!(app.get_webview_window("main").is_some());
}

#[test]
fn quitting_asks_only_when_something_is_queued_or_running() {
    assert_eq!(quit_decision(0), QuitDecision::Now);
    assert_eq!(quit_decision(1), QuitDecision::Ask(1));
    assert_eq!(quit_decision(4), QuitDecision::Ask(4));
}

#[test]
fn a_left_click_opens_the_panel_once_ready_and_the_window_before() {
    assert_eq!(left_click(true), LeftClick::Panel);
    assert_eq!(left_click(false), LeftClick::Window);
}

#[test]
fn a_click_right_after_the_panel_lost_focus_is_the_one_that_took_it() {
    let hid = Instant::now();
    assert!(is_click_after_blur(
        Some(hid),
        hid + Duration::from_millis(299)
    ));
    assert!(!is_click_after_blur(
        Some(hid),
        hid + Duration::from_millis(300)
    ));
    assert!(!is_click_after_blur(None, hid));
}

/// A rectangle in physical pixels.
fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        position: Position::Physical(PhysicalPosition::new(x, y)),
        size: Size::Physical(PhysicalSize::new(width, height)),
    }
}

/// A Retina display of 1512 by 982 points with a plain one of 2560 by 1440 on its right, as macOS reports them.
fn retina_and_plain() -> [Screen; 2] {
    [
        Screen {
            x: 0.0,
            y: 0.0,
            width: 1512.0,
            height: 982.0,
            scale: 2.0,
        },
        Screen {
            x: 1512.0,
            y: 0.0,
            width: 2560.0,
            height: 1440.0,
            scale: 1.0,
        },
    ]
}

/// Where the panel goes, in whole points.
fn placed(icon: Rect, cursor: (f64, f64), screens: &[Screen]) -> Option<(i64, i64)> {
    panel_origin(
        &icon,
        LogicalPosition::new(cursor.0, cursor.1),
        screens,
        320.0,
    )
    .map(|at| (at.x.round() as i64, at.y.round() as i64))
}

#[test]
fn the_panel_sits_centred_under_the_icon_four_points_below_it() {
    let screens = retina_and_plain();
    // The icon at 1100 points on the Retina display comes as 2200 px, which would be on the plain one read as points.
    assert_eq!(
        placed(rect(2200, 0, 48, 48), (1110.0, 10.0), &screens),
        Some((1100 + 12 - 160, 24 + 4))
    );
    // The same icon on the plain display's menu bar comes in its own pixels, one per point.
    assert_eq!(
        placed(rect(3000, 0, 24, 24), (3010.0, 10.0), &screens),
        Some((3000 + 12 - 160, 24 + 4))
    );
}

#[test]
fn the_panel_stays_inside_the_screen_that_was_clicked() {
    let screens = retina_and_plain();
    assert_eq!(
        placed(rect(3000, 0, 48, 48), (1505.0, 10.0), &screens).map(|at| at.0),
        Some(1512 - 320),
        "pushed back from the right edge of the Retina display"
    );
    assert_eq!(
        placed(rect(1515, 0, 24, 24), (1520.0, 10.0), &screens).map(|at| at.0),
        Some(1512),
        "pushed back from the left edge of the plain one, which the Retina display owns beyond it"
    );
    let left = [Screen {
        x: -1920.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
        scale: 1.0,
    }];
    assert_eq!(
        placed(rect(-500, 0, 24, 24), (-490.0, 10.0), &left),
        Some((-500 + 12 - 160, 28)),
        "a screen on the left of the main one has negative points"
    );
    let narrow = [Screen {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 600.0,
        scale: 1.0,
    }];
    assert_eq!(
        placed(rect(100, 0, 24, 24), (110.0, 10.0), &narrow).map(|at| at.0),
        Some(0),
        "a panel wider than the screen starts at its edge"
    );
    assert_eq!(
        placed(rect(100, 0, 24, 24), (9000.0, 10.0), &screens),
        None,
        "a cursor on no screen places nothing"
    );
}

#[test]
fn quitting_waits_for_the_cleanup_or_for_a_rename_to_finish() {
    assert_eq!(quitting_state(false), Quitting::Cleaning);
    assert_eq!(quitting_state(true), Quitting::FinishingRename);
    assert_eq!(
        serde_json::to_value(Quitting::Cleaning).unwrap(),
        json!("cleaning")
    );
    assert_eq!(
        serde_json::to_value(Quitting::FinishingRename).unwrap(),
        json!("finishingRename")
    );
}

#[test]
fn the_quitting_state_is_read_and_announced_once_set_and_a_second_question_is_refused_meanwhile() {
    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    let announced: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = announced.clone();
    app.listen(tray::QUITTING_EVENT, move |event| {
        sink.lock().unwrap().push(event.payload().to_string());
    });
    assert_eq!(tray::quitting(), None);

    assert!(tray::begin_asking(), "the first request opens the question");
    assert!(
        !tray::begin_asking(),
        "a second one while it is open is refused"
    );
    tray::set_quitting(app.handle(), quitting_state(true));
    assert!(!tray::begin_asking(), "and so is one while quitting");
    tray::stop_asking();
    assert!(
        tray::begin_asking(),
        "keeping the app open lets the owner ask again"
    );
    tray::stop_asking();

    assert_eq!(tray::quitting(), Some(Quitting::FinishingRename));
    assert_eq!(*announced.lock().unwrap(), ["\"finishingRename\""]);
}

#[tokio::test(flavor = "multi_thread")]
async fn confirming_the_quit_cancels_every_queued_and_running_transfer() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = backend.engine().await.unwrap().client().clone();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(4_000_000, 6)).unwrap();
    client
        .call("core/bwlimit", json!({ "rate": "512k" }))
        .await
        .unwrap();
    assert_eq!(backend.active_transfers(), 0);

    let first = backend
        .start_upload(request(folder.path(), "first", false, false))
        .await
        .unwrap();
    let second = backend
        .start_upload(request(folder.path(), "second", false, false))
        .await
        .unwrap();
    for _ in 0..100 {
        if log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.step == Step::Uploading && event.bytes > 0)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(backend.active_transfers(), 2);
    assert_eq!(
        quit_decision(backend.active_transfers()),
        QuitDecision::Ask(2)
    );

    backend
        .cancel_all(Duration::from_secs(15), Duration::from_secs(300))
        .await;

    assert_eq!(backend.active_transfers(), 0);
    for id in [first, second] {
        let last = log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|event| event.id == id)
            .cloned()
            .unwrap();
        assert_eq!(last.step, Step::Cancelled);
    }
    assert!(backend.list_archives().await.unwrap().is_empty());
    assert_eq!(
        common::files_under(&harness.create_bucket("shelf").join("vault")).len(),
        1,
        "what they wrote was purged"
    );
}
