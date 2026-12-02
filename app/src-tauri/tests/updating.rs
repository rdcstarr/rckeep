//! The update lock: an install never starts over a transfer, and no transfer starts during one.

mod common;

use serde_json::json;
use tempfile::TempDir;

use common::{S3Harness, ended, noise, request, started};

#[tokio::test(flavor = "multi_thread")]
async fn the_lock_is_refused_while_a_transfer_is_queued_or_running_and_taken_when_idle() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = backend.engine().await.unwrap().client().clone();
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), noise(2_000_000, 9)).unwrap();
    client
        .call("core/bwlimit", json!({ "rate": "1M" }))
        .await
        .unwrap();

    let running = backend
        .start_upload(request(folder.path(), "one", false, false))
        .await
        .unwrap();
    let queued = backend
        .start_upload(request(folder.path(), "two", false, false))
        .await
        .unwrap();
    assert!(
        !backend.begin_update(),
        "refused with work queued and running"
    );
    // A refused begin takes nothing: transfers can still start.
    let third = backend
        .start_upload(request(folder.path(), "three", false, false))
        .await
        .unwrap();

    for id in [&running, &queued, &third] {
        ended(&log, id).await;
    }
    assert!(backend.begin_update(), "taken once idle");
    assert!(backend.begin_update(), "taking it again is harmless");
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_lock_is_held_no_transfer_starts_but_previews_and_listing_still_work() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("a.txt"), "alpha").unwrap();
    let id = backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();
    ended(&log, &id).await;
    let zip = folder.path().join("x.zip");
    std::fs::write(&zip, "not really a zip").unwrap();
    let destination = TempDir::new().unwrap();

    assert!(backend.begin_update());
    let upload = backend
        .start_upload(request(folder.path(), "later", false, false))
        .await;
    assert_eq!(upload.unwrap_err(), "updating");
    let download = backend.start_download(
        "docs".into(),
        destination.path().to_string_lossy().into_owned(),
    );
    assert_eq!(download.unwrap_err(), "updating");
    assert_eq!(
        backend
            .start_unzip(zip.to_string_lossy().into_owned())
            .unwrap_err(),
        "updating"
    );
    assert_eq!(backend.active_transfers(), 0, "nothing was queued");
    // Reading is not a transfer.
    assert_eq!(backend.list_archives().await.unwrap().len(), 1);
    let root = TempDir::new().unwrap();
    let backend = backend.with_preview_root(root.path().join("preview"));
    let preview = backend
        .prepare_preview("p".into(), "docs".into(), Some("a.txt".into()))
        .await;
    assert!(matches!(
        preview,
        rckeep_lib::preview::PreviewResult::Ready { .. }
    ));

    backend.end_update();
    // The same name works again: the refused upload gave its claim back.
    let again = backend
        .start_upload(request(folder.path(), "later", false, false))
        .await
        .unwrap();
    assert_eq!(
        ended(&log, &again).await.last().unwrap().step,
        rckeep_lib::transfers::Step::Done
    );
    let id = backend
        .start_download(
            "docs".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    assert_eq!(
        ended(&log, &id).await.last().unwrap().step,
        rckeep_lib::transfers::Step::Done
    );
}
