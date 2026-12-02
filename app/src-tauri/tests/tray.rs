//! The menu bar presence on the mock runtime: menu texts, hide on close, the percent title and the quit decision.
//!
//! What a mock cannot show is left to the Mac: building the native icon (it needs a display),
//! closing the window and seeing it hide,
//! the template recolouring, the title next to the real
//! icon, the Dock, the native quit dialog, `RunEvent::Reopen` and Cmd+Q.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rckeep_lib::transfers::{Step, TransferKind, TransferProgress};
use rckeep_lib::tray::{self, Overall, QuitDecision, Texts, quit_decision};
use serde_json::json;
use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri::{Manager, WebviewWindowBuilder};
use tempfile::TempDir;

use common::{S3Harness, noise, request, started};

/// A progress event of an upload in `step` with the given byte counters.
fn event(id: &str, step: Step, bytes: u64, total_bytes: u64) -> TransferProgress {
    TransferProgress {
        id: id.into(),
        kind: TransferKind::Upload,
        name: "x".into(),
        step,
        bytes,
        total_bytes,
        eta_seconds: None,
        error: None,
        saved_to: None,
    }
}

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
fn the_title_shows_the_overall_percent_while_busy_and_clears_when_idle() {
    let titles: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let sink = titles.clone();
    let overall = Overall::new(move |title| sink.lock().unwrap().push(title));

    overall.observe(&event("a", Step::Queued, 0, 0));
    overall.observe(&event("a", Step::Uploading, 25, 100));
    overall.observe(&event("a", Step::Uploading, 25, 100));
    overall.observe(&event("b", Step::Queued, 0, 0));
    overall.observe(&event("a", Step::Uploading, 100, 100));
    overall.observe(&event("a", Step::Done, 100, 100));
    overall.observe(&event("b", Step::Verifying, 0, 50));
    overall.observe(&event("b", Step::Failed, 0, 50));
    overall.observe(&event("b", Step::Failed, 0, 50));

    let recorded = titles.lock().unwrap().clone();
    let shown: Vec<Option<&str>> = recorded.iter().map(|title| title.as_deref()).collect();
    assert_eq!(
        shown,
        [
            Some("0%"),
            Some("25%"),
            Some("12%"),
            Some("50%"),
            Some("0%"),
            Some("100%"),
            None
        ],
        "a title is shown only when it changes, and cleared once nothing is queued"
    );
}

#[test]
fn quitting_asks_only_when_something_is_queued_or_running() {
    assert_eq!(quit_decision(0), QuitDecision::Now);
    assert_eq!(quit_decision(1), QuitDecision::Ask(1));
    assert_eq!(quit_decision(4), QuitDecision::Ask(4));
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
