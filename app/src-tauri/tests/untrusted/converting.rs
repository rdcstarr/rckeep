//! Conversions that another Mac changes the original of while they run.

use std::sync::Arc;

use rckeep_lib::library::{self, Kind};
use rckeep_lib::transfers::Step;
use serde_json::json;

use crate::common::{S3Harness, ended, noise, request, started, upload};
use crate::support::{
    archived, assert_whole, at_step, client_of, listed, now, put_rename, rename_record, source,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_keeps_the_archive_that_another_mac_put_under_the_original_name() {
    let harness = S3Harness::start(false).await;
    let (other, other_log, secrets) = started(&harness).await;
    let other = Arc::new(other);
    let newer = source(Kind::Folder, 9);
    // Files of other sizes, so that the replacement copies them whatever second they were written in.
    for (file, size) in [("a.bin", 30_001), ("sub/b.bin", 20_001)] {
        std::fs::write(newer.path().join("item").join(file), noise(size, 10)).unwrap();
    }
    let (backend, log) = at_step(&secrets, Step::Uploading, {
        let (other, other_log, item) =
            (other.clone(), other_log.clone(), newer.path().join("item"));
        move |_| {
            let (other, other_log, item) = (other.clone(), other_log.clone(), item.clone());
            async move {
                // The original was downloaded and compared already: another Mac replaces it now.
                let events = upload(&other, &other_log, request(&item, "alpha", false, true)).await;
                assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
            }
        }
    });
    let older = source(Kind::Folder, 1);
    archived(&other, &other_log, &older, "alpha").await;

    let id = backend.start_convert("alpha".into()).await.unwrap();
    let last = ended(&log, &id).await.pop().unwrap();

    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_eq!(
        listed(&other).await,
        ["alpha", "alpha.zip"],
        "the newer alpha is gone"
    );
    assert_whole(&other, &newer, "alpha", Kind::Folder).await;
    let told = last.error.expect("the owner is told that both were kept");
    assert!(
        told.contains("alpha.zip") && told.contains("alpha"),
        "{told}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_of_an_archive_that_was_deleted_meanwhile_is_done_and_brings_nothing_back() {
    let harness = S3Harness::start(false).await;
    let (other, other_log, secrets) = started(&harness).await;
    let other = Arc::new(other);
    let (backend, log) = at_step(&secrets, Step::Uploading, {
        let other = other.clone();
        move |_| {
            let other = other.clone();
            async move { other.delete_archive("alpha".into()).await.unwrap() }
        }
    });
    let content = source(Kind::Folder, 1);
    archived(&other, &other_log, &content, "alpha").await;

    let id = backend.start_convert("alpha".into()).await.unwrap();
    let last = ended(&log, &id).await.pop().unwrap();

    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_eq!(last.error, None);
    assert_eq!(listed(&other).await, ["alpha.zip"]);
    let client = client_of(&other).await;
    assert!(library::read(&client, "alpha").await.unwrap().is_none());
    assert!(!library::exists(&client, "alpha").await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_keeps_the_original_that_another_mac_began_to_rename() {
    let harness = S3Harness::start(false).await;
    let (other, other_log, secrets) = started(&harness).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&other, &other_log, &content, "alpha").await;
    let (backend, log) = at_step(&secrets, Step::Uploading, {
        let client = client_of(&other).await;
        move |_| {
            let client = client.clone();
            let archive = archive.clone();
            async move {
                let mut theirs = rename_record("alpha", "beta", "forward", &archive);
                theirs["heartbeat"] = json!(now());
                put_rename(&client, &theirs).await;
            }
        }
    });

    let id = backend.start_convert("alpha".into()).await.unwrap();
    let last = ended(&log, &id).await.pop().unwrap();

    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_eq!(
        listed(&other).await,
        ["alpha", "alpha.zip"],
        "the original is gone"
    );
    assert_whole(&other, &content, "alpha", Kind::Folder).await;
    let told = last.error.expect("the owner is told that both were kept");
    assert!(
        told.contains("alpha.zip") && told.contains("renaming"),
        "{told}"
    );
}
