//! Zips made to unpack to more than they say, or to be read without end.

use std::sync::atomic::Ordering;

use rckeep_lib::awake::Awake;
use rckeep_lib::transfers::Step;
use serde_json::json;
use tempfile::TempDir;

use crate::common::{RawEntry, S3Harness, backend_logging, raw_zip, request, started, upload};
use crate::support::{client_of, endless, lying, unpacked, with_room, zipped};

#[tokio::test(flavor = "multi_thread")]
async fn every_entry_of_a_zip_counts_for_the_room_a_conversion_needs() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    // Not listed, since its name leaves its folder on the way, and unpacked all the same.
    zipped(&backend, &log, "hidden.zip", |path| {
        let zeros = vec![0u8; 4_000_000];
        let entry = |name, content, declared| RawEntry {
            name,
            content,
            declared,
        };
        raw_zip(
            path,
            &[
                entry("a.txt", b"alpha".as_slice(), 5),
                entry("sub/../zeros.bin", &zeros, 4_000_000),
            ],
        );
    })
    .await;
    // Two sizes whose sum is beyond a number of 64 bits, and comes round to almost nothing.
    zipped(&backend, &log, "wide.zip", |path| {
        lying(path, u64::MAX - 4);
    })
    .await;
    let (short, _) = with_room(&secrets, 1_000_000);
    for name in ["hidden.zip", "wide.zip"] {
        let listing = short.list_contents(name.into(), String::new()).await;
        assert_eq!(
            short.start_convert(name.into()).await.unwrap_err(),
            "no space",
            "{name}: {listing:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_that_gives_more_than_it_declares_stops_the_unpacking() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let dir = TempDir::new().unwrap();
    let zip = dir.path().join("bundle.zip");
    lying(&zip, 100);
    let (last, left) = unpacked(&backend, &log, &zip).await;
    assert_eq!(last.step, Step::Failed, "{last:?}");
    assert_eq!(left, ["bundle.zip"]);
    let most = log
        .lock()
        .unwrap()
        .iter()
        .map(|event| event.bytes)
        .max()
        .unwrap();
    assert!(most <= 106, "{most} bytes were written");

    // One that gives less than it declares fails too, and leaves nothing.
    lying(&zip, 5_000_000);
    let (last, left) = unpacked(&backend, &log, &zip).await;
    assert_eq!((last.step, left.len()), (Step::Failed, 1), "{last:?}");
    // And sizes that add up to more than any disk are refused as they are.
    lying(&zip, u64::MAX - 4);
    let (last, left) = unpacked(&backend, &log, &zip).await;
    assert_eq!(left, ["bundle.zip"]);
    assert_eq!(last.error.as_deref(), Some("not enough free space"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_is_unpacked_only_into_room_for_all_of_it() {
    let harness = S3Harness::start(false).await;
    let (_, _, secrets) = started(&harness).await;
    let dir = TempDir::new().unwrap();
    let zip = dir.path().join("bundle.zip");
    lying(&zip, 4_000_000);
    let (short, log) = with_room(&secrets, 4_000_004);
    let (last, left) = unpacked(&short, &log, &zip).await;
    assert_eq!(last.step, Step::Failed);
    assert_eq!(last.error.as_deref(), Some("not enough free space"));
    assert_eq!(left, ["bundle.zip"]);
    let (enough, log) = with_room(&secrets, 4_000_005);
    let (last, left) = unpacked(&enough, &log, &zip).await;
    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_eq!(left, ["bundle", "bundle.zip"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_of_an_entry_stops_at_what_the_entry_declares() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let root = TempDir::new().unwrap();
    let backend = backend.with_preview_root(root.path().join("preview"));
    zipped(&backend, &log, "bundle.zip", |path| lying(path, 100)).await;
    let result = backend
        .prepare_preview("p".into(), "bundle.zip".into(), Some("zeros.bin".into()))
        .await;
    assert!(
        matches!(&result, rckeep_lib::preview::PreviewResult::Failed { .. }),
        "{result:?}"
    );
    assert!(!backend.preview_root().unwrap().join("p").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_an_index_stops_at_its_budget_and_is_not_tried_again_for_the_same_archive() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let scratch = TempDir::new().unwrap();
    let other = || {
        let path = scratch.path().join("other");
        let entry = RawEntry {
            name: "only.txt",
            content: b"alpha",
            declared: 5,
        };
        raw_zip(&path, &[entry]);
        path
    };
    zipped(&backend, &log, "endless.zip", endless).await;
    let fetched = || backend.range_bytes.load(Ordering::SeqCst);
    let browse = || backend.list_contents("endless.zip".into(), String::new());

    // Three at a time, as a visit, a preview and a second visit would ask: one of them reads, and the others take its answer.
    let (one, two, three) = tokio::join!(browse(), browse(), browse());
    assert!(one.is_err() && two.is_err() && three.is_err());
    let first = fetched();
    assert!(
        first > 0 && first <= 2 * 2_000_000 + (8 << 20),
        "{first} bytes were fetched"
    );
    assert!(browse().await.is_err());
    assert_eq!(fetched(), first, "nothing more is asked of the storage");

    // Another archive under the same name is read again.
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("item");
    lying(&path, 4_000_000);
    upload(&backend, &log, request(&path, "endless.zip", false, true)).await;
    assert_eq!(browse().await.unwrap().len(), 2);
    // Also one that another Mac put there, of which this one is told nothing.
    let (mac_b, b_log) = backend_logging(&secrets, Awake::none(), |_| {});
    let events = upload(
        &mac_b,
        &b_log,
        request(&other(), "endless.zip", false, true),
    )
    .await;
    assert_eq!(events.last().unwrap().step, Step::Done);
    assert_eq!(browse().await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_that_could_not_be_fetched_is_tried_again() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    zipped(&backend, &log, "bundle.zip", |path| lying(path, 4_000_000)).await;
    // The archive's object is away for a moment, as behind a storage that fails.
    let moved = json!({ "srcFs": "vault:", "srcRemote": "bundle.zip", "dstFs": "vault:", "dstRemote": "away.zip" });
    client.call("operations/movefile", moved).await.unwrap();
    let browse = || backend.list_contents("bundle.zip".into(), String::new());
    assert!(browse().await.is_err());
    let back = json!({ "srcFs": "vault:", "srcRemote": "away.zip", "dstFs": "vault:", "dstRemote": "bundle.zip" });
    client.call("operations/movefile", back).await.unwrap();
    assert_eq!(browse().await.unwrap().len(), 2);
}
