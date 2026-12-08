//! Renames that are running: cancelled, taken over, overtaken by another Mac, or begun at the same moment as another.

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::rename;
use rckeep_lib::transfers::Step;
use serde_json::json;
use tempfile::TempDir;

use crate::common::{S3Harness, backend_logging, ended, ended_within, noise, request, started};
use crate::support::{
    after_the_copy, archived, asleep_before_the_move, assert_whole, client_of, finished_by_another,
    held_at_the_move, listed, marker_object, now, proxied, put_beside, put_over, put_rename,
    refusing, rename_record, source, stored_as,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_another_mac_took_over_stops_and_moves_nothing_back() {
    // Found by the beat, and found only when the rename is to be rolled back.
    for (beat, cancel) in [
        (Duration::from_millis(50), false),
        (Duration::from_secs(60), true),
    ] {
        let harness = S3Harness::start(false).await;
        let (mac_b, b_log, secrets) = started(&harness).await;
        let content = source(Kind::Folder, 1);
        archived(&mac_b, &b_log, &content, "alpha").await;
        let (mac_a, log, gate) = held_at_the_move(&secrets, beat);
        let id = mac_a
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        let client = client_of(&mac_b).await;
        let mut marker = None;
        for _ in 0..1500 {
            marker = rename::list_pending(&client).await.unwrap().pop();
            if marker.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mut theirs = marker.expect("the rename wrote its marker");
        // Another Mac takes it over and has moved everything.
        theirs.owner = "mac-b".into();
        theirs.heartbeat = now();
        put_over(&client, &serde_json::to_value(&theirs).unwrap()).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        client
            .call(
                "sync/move",
                json!({ "srcFs": "vault:alpha", "dstFs": "vault:beta" }),
            )
            .await
            .unwrap();
        if cancel {
            mac_a.cancel_transfer(&id);
        }
        gate.send_replace(true);
        let last = ended(&log, &id).await.last().unwrap().clone();

        assert_eq!(last.step, Step::Failed, "{last:?}");
        let error = last.error.unwrap();
        assert!(error.contains("taken this rename over"), "{error}");
        assert_whole(&mac_b, &content, "beta", Kind::Folder).await;
        let left = rename::list_pending(&client).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(
            (left[0].owner.as_str(), left[0].direction),
            ("mac-b", rename::Direction::Forward)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_rename_of_an_archive_whose_size_is_wrong_is_moved_back() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::Folder, 1);
    let mut archive = archived(&first, &first_log, &content, "alpha").await;
    archive.size = 10;
    library::write(&client, "alpha", &archive).await.unwrap();
    let (backend, log, gate) = held_at_the_move(&secrets, Duration::from_secs(60));
    let id = backend
        .start_rename("alpha".into(), "beta".into())
        .await
        .unwrap();
    for _ in 0..1500 {
        if !rename::list_pending(&client).await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    backend.cancel_transfer(&id);
    gate.send_replace(true);
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Cancelled);
    assert_eq!(listed(&first).await, ["alpha"]);
    assert_whole(&first, &content, "alpha", Kind::Folder).await;
    assert!(rename::list_pending(&client).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_rename_writes_its_own_record_back_over_an_old_one_that_was_put_there() {
    let harness = S3Harness::start(false).await;
    let (other, other_log, secrets) = started(&harness).await;
    let client = client_of(&other).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&other, &other_log, &content, "alpha").await;
    let (backend, log, gate) = held_at_the_move(&secrets, Duration::from_millis(50));
    let id = backend
        .start_rename("alpha".into(), "beta".into())
        .await
        .unwrap();
    for _ in 0..1500 {
        if !rename::list_pending(&client).await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    put_beside(&client, &rename_record("alpha", "beta", "back", &archive)).await;
    let mut restored = false;
    for _ in 0..200 {
        let marker = rename::list_pending(&client).await.unwrap().pop();
        restored = marker.is_some_and(|marker| marker.owner == backend.owner());
        if restored {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(restored, "another Mac would take over the live rename");
    gate.send_replace(true);
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);
    assert_eq!(listed(&other).await, ["beta"]);
    assert_whole(&other, &content, "beta", Kind::Folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_archive_is_never_moved_over_another_object() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::File, 1);
    archived(&first, &first_log, &content, "alpha").await;
    let (backend, log, gate) = held_at_the_move(&secrets, Duration::from_secs(60));
    let id = backend
        .start_rename("alpha".into(), "beta".into())
        .await
        .unwrap();
    for _ in 0..1500 {
        if !rename::list_pending(&client).await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Another Mac's upload of that name ends right before the move.
    client
        .upload_file("vault:", "", "beta", noise(1_234, 7))
        .await
        .unwrap();
    gate.send_replace(true);
    let last = ended(&log, &id).await.last().unwrap().clone();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    assert_eq!(
        client.get_file("vault:", "beta").await.unwrap(),
        Some(noise(1_234, 7))
    );
    assert_whole(&first, &content, "alpha", Kind::File).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_is_cancelled_while_a_delete_is_on_its_way_loses_nothing() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let content = source(kind, 1);
        archived(&first, &first_log, &content, "alpha").await;
        // The first delete arrives late.
        let deletes: Arc<AtomicUsize> = Arc::default();
        let address = proxied(&harness.address, {
            let deletes = deletes.clone();
            move |part| {
                let first =
                    part.starts_with(b"DELETE ") && deletes.fetch_add(1, Ordering::SeqCst) == 0;
                Duration::from_secs(if first { 4 } else { 0 })
            }
        });
        secrets
            .update_storage(|storage| storage.connection.address = address)
            .unwrap();
        let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
        let id = backend
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        for _ in 0..1000 {
            if deletes.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        backend.cancel_transfer(&id);
        let last = ended_within(&log, &id, 60).await.last().unwrap().clone();
        tokio::time::sleep(Duration::from_secs(5)).await;
        // A delete has been sent, so it only goes forward.
        assert_eq!(last.step, Step::Done, "{kind:?}: {last:?}");
        assert_eq!(listed(&first).await, ["beta"], "{kind:?}");
        assert_whole(&first, &content, "beta", kind).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_touches_nothing_under_the_old_name_until_every_object_is_copied() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let content = source(kind, 1);
        archived(&first, &first_log, &content, "alpha").await;
        let before = stored_as(&client, "alpha").await;
        let slot: Arc<OnceLock<Backend>> = Arc::default();
        let seen: Arc<std::sync::Mutex<Vec<(String, u64)>>> = Arc::default();
        // At the first bytes that are reported, whether the copy still runs or has just ended.
        let (backend, log) = backend_logging(&secrets, Awake::none(), {
            let (slot, seen, client) = (slot.clone(), seen.clone(), client.clone());
            let done = AtomicBool::new(false);
            move |event| {
                if event.step != Step::Moving
                    || event.bytes == 0
                    || done.swap(true, Ordering::SeqCst)
                {
                    return;
                }
                let found = tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(stored_as(&client, "alpha"))
                });
                *seen.lock().unwrap() = found;
                slot.get().unwrap().cancel_transfer(&event.id);
            }
        });
        slot.set(backend.clone()).ok();
        let id = backend
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Cancelled);
        assert_eq!(*seen.lock().unwrap(), before, "{kind:?}");
        assert_eq!(stored_as(&client, "alpha").await, before, "{kind:?}");
        assert!(stored_as(&client, "beta").await.is_empty(), "{kind:?}");
        assert!(rename::list_pending(&client).await.unwrap().is_empty());
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_that_wakes_after_its_rename_was_finished_leaves_a_newer_archive_of_that_name_alone()
{
    // Also when it thinks that nobody had the time to: its own clock or the other's may be off.
    for recently in [false, true] {
        let harness = S3Harness::start(false).await;
        let (other, other_log, secrets) = started(&harness).await;
        let client = client_of(&other).await;
        let (older, newer) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
        archived(&other, &other_log, &older, "alpha").await;
        let (_backend, log, gate, id) =
            asleep_before_the_move(&secrets, &client, Duration::from_secs(3600), recently).await;
        finished_by_another(&client).await;
        archived(&other, &other_log, &newer, "alpha").await;
        gate.send_replace(true);
        let last = ended(&log, &id).await.last().unwrap().clone();
        assert_eq!(last.step, Step::Failed, "{last:?}");
        assert_eq!(listed(&other).await, ["alpha", "beta"]);
        assert_whole(&other, &newer, "alpha", Kind::Folder).await;
        assert_whole(&other, &older, "beta", Kind::Folder).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_renames_of_one_archive_at_the_same_moment_one_gives_way() {
    let harness = S3Harness::start(false).await;
    let (other, other_log, secrets) = started(&harness).await;
    let client = client_of(&other).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&other, &other_log, &content, "alpha").await;
    let (_backend, log, gate, id) =
        asleep_before_the_move(&secrets, &client, Duration::from_millis(50), false).await;
    // Another Mac renames the same archive to another name and has moved a part of it.
    let moved = json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:gamma", "dstRemote": "a.bin" });
    client.call("operations/movefile", moved).await.unwrap();
    let mut theirs = rename_record("alpha", "gamma", "forward", &archive);
    theirs["owner"] = json!("mac-b");
    theirs["heartbeat"] = json!(now());
    put_over(&client, &theirs).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    gate.send_replace(true);
    let last = ended(&log, &id).await.last().unwrap().clone();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    let left = rename::list_pending(&client).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(
        (left[0].to.as_str(), left[0].owner.as_str()),
        ("gamma", "mac-b")
    );
    assert!(stored_as(&client, "beta").await.is_empty());
    assert_eq!(listed(&other).await, ["alpha"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_of_a_different_rename_that_is_alive_is_never_written_over() {
    // Found by the beat, and found when this one is rolled back.
    for (beat, cancel) in [
        (Duration::from_millis(50), false),
        (Duration::from_secs(60), true),
    ] {
        let harness = S3Harness::start(false).await;
        let (other, other_log, secrets) = started(&harness).await;
        let client = client_of(&other).await;
        let (older, newer) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
        archived(&other, &other_log, &older, "alpha").await;
        let (backend, log, gate, id) = asleep_before_the_move(&secrets, &client, beat, false).await;
        // The other Mac finished it; a newer archive has the old name and is half way to a third one.
        finished_by_another(&client).await;
        let archive = archived(&other, &other_log, &newer, "alpha").await;
        let moved = json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:gamma", "dstRemote": "a.bin" });
        client.call("operations/movefile", moved).await.unwrap();
        let mut theirs = rename_record("alpha", "gamma", "forward", &archive);
        theirs["owner"] = json!("mac-b");
        theirs["heartbeat"] = json!(now());
        put_over(&client, &theirs).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        if cancel {
            backend.cancel_transfer(&id);
        }
        gate.send_replace(true);
        let last = ended(&log, &id).await.last().unwrap().clone();
        assert_eq!(last.step, Step::Failed, "{cancel}: {last:?}");
        let left = rename::list_pending(&client).await.unwrap();
        assert_eq!(left.len(), 1, "{cancel}");
        assert_eq!(
            (left[0].to.as_str(), left[0].owner.as_str()),
            ("gamma", "mac-b")
        );
        // Whoever takes that one over later finds all of it.
        theirs["heartbeat"] = json!("2026-01-01T00:00:00Z");
        put_rename(&client, &theirs).await;
        assert_eq!(listed(&other).await, ["beta", "gamma"], "{cancel}");
        assert_whole(&other, &newer, "gamma", Kind::Folder).await;
        assert_whole(&other, &older, "beta", Kind::Folder).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_or_a_takeover_stops_the_copying_at_once() {
    for taken_over in [false, true] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("item")).unwrap();
        for number in 0..60 {
            std::fs::write(dir.path().join(format!("item/{number}.txt")), "x").unwrap();
        }
        let archive = archived(&first, &first_log, &dir, "alpha").await;
        // Sixty copies, four at a time: five seconds and more.
        let address = proxied(&harness.address, |part| {
            let copies = part.starts_with(b"PUT ")
                && part
                    .windows(13)
                    .any(|at| at.eq_ignore_ascii_case(b"x-amz-copy-so"));
            Duration::from_millis(if copies { 350 } else { 0 })
        });
        secrets
            .update_storage(|storage| storage.connection.address = address)
            .unwrap();
        let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
        let backend = backend.with_heartbeat_every(Duration::from_millis(100));
        let id = backend
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        for _ in 0..500 {
            if !stored_as(&client, "beta").await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if taken_over {
            let mut theirs = rename_record("alpha", "beta", "forward", &archive);
            theirs["owner"] = json!("mac-b");
            theirs["heartbeat"] = json!(now());
            put_over(&client, &theirs).await;
        } else {
            backend.cancel_transfer(&id);
        }
        let ending = if taken_over {
            Step::Failed
        } else {
            Step::Cancelled
        };
        let last = ended(&log, &id).await.last().unwrap().clone();
        assert_eq!(last.step, ending, "{last:?}");
        assert!(last.bytes < 40, "{taken_over}: {} were copied", last.bytes);
        assert_eq!(stored_as(&client, "alpha").await.len(), 60);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_is_not_exactly_the_archive_is_never_listed_and_deletes_nothing() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::Folder, 1);
    archived(&first, &first_log, &content, "alpha").await;
    let (backend, log, gate) = held_at_the_move(&secrets, Duration::from_secs(60));
    let id = backend
        .start_rename("alpha".into(), "beta".into())
        .await
        .unwrap();
    for _ in 0..1500 {
        if !rename::list_pending(&client).await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Another Mac has begun to upload something under the new name.
    client
        .upload_file("vault:beta", "", "theirs.bin", noise(1_000, 7))
        .await
        .unwrap();
    gate.send_replace(true);
    let last = ended(&log, &id).await.last().unwrap().clone();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    assert_whole(&first, &content, "alpha", Kind::Folder).await;
    assert!(!library::has_manifest(&client, "beta").await.unwrap());
    assert_eq!(
        client.get_file("vault:beta", "theirs.bin").await.unwrap(),
        Some(noise(1_000, 7))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_waited_its_turn_gives_way_to_one_that_another_mac_began_meanwhile() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&first, &first_log, &content, "alpha").await;
    archived(&first, &first_log, &source(Kind::File, 7), "other").await;
    let (backend, log, gate) = held_at_the_move(&secrets, Duration::from_secs(60));
    let earlier = backend
        .start_rename("other".into(), "other-2".into())
        .await
        .unwrap();
    let id = backend
        .start_rename("alpha".into(), "beta".into())
        .await
        .unwrap();
    let mut theirs = rename_record("alpha", "gamma", "forward", &archive);
    theirs["owner"] = json!("mac-b");
    theirs["heartbeat"] = json!(now());
    put_rename(&client, &theirs).await;
    gate.send_replace(true);
    assert_eq!(ended(&log, &earlier).await.last().unwrap().step, Step::Done);
    let last = ended(&log, &id).await.last().unwrap().clone();
    assert_eq!(last.error.as_deref(), Some("pending recovery"));
    let left = rename::list_pending(&client).await.unwrap();
    assert_eq!((left.len(), left[0].owner.as_str()), (1, "mac-b"));
    assert!(stored_as(&client, "beta").await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_without_files_is_renamed_and_its_rename_can_be_cancelled() {
    for cancel in [false, true] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("item")).unwrap();
        archived(&first, &first_log, &dir, "alpha").await;
        let (backend, log, gate) = held_at_the_move(&secrets, Duration::from_secs(60));
        let id = backend
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        for _ in 0..1500 {
            if !rename::list_pending(&client).await.unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if cancel {
            backend.cancel_transfer(&id);
        }
        gate.send_replace(true);
        let last = ended(&log, &id).await.last().unwrap().clone();
        let (ending, name) = if cancel {
            (Step::Cancelled, "alpha")
        } else {
            (Step::Done, "beta")
        };
        assert_eq!(last.step, ending, "{last:?}");
        assert_eq!(listed(&first).await, [name]);
        assert!(rename::list_pending(&client).await.unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_was_taken_over_when_its_copying_ended_deletes_nothing() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&first, &first_log, &content, "alpha").await;
    let done = AtomicBool::new(false);
    let mut theirs = rename_record("alpha", "beta", "forward", &archive);
    theirs["owner"] = json!("mac-b");
    theirs["heartbeat"] = json!(now());
    let (backend, log) = backend_logging(&secrets, Awake::none(), {
        let client = client.clone();
        move |event| {
            let ended = event.step == Step::Moving && event.bytes > 0;
            if ended && !done.swap(true, Ordering::SeqCst) {
                tokio::task::block_in_place(|| {
                    tokio::runtime::Handle::current().block_on(put_rename(&client, &theirs))
                });
            }
        }
    });
    let backend = backend.with_heartbeat_every(Duration::from_secs(3600));
    let before = stored_as(&client, "alpha").await;
    let id = backend
        .start_rename("alpha".into(), "beta".into())
        .await
        .unwrap();
    let last = ended(&log, &id).await.last().unwrap().clone();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    assert_eq!(stored_as(&client, "alpha").await, before);
    assert_eq!(listed(&first).await, ["alpha"]);
    let left = rename::list_pending(&client).await.unwrap();
    assert_eq!((left.len(), left[0].owner.as_str()), (1, "mac-b"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_that_a_rename_refuses_leaves_the_name_free_of_the_deletion() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    let mut theirs = rename_record("alpha", "beta", "forward", &archive);
    theirs["heartbeat"] = json!(now());
    put_rename(&client, &theirs).await;

    // The second answer is the rename's too, not that of a deletion that still holds the name.
    for _ in 0..2 {
        assert_eq!(
            backend.delete_archive("alpha".into()).await.unwrap_err(),
            "pending recovery"
        );
    }
    assert_whole(&backend, &content, "alpha", Kind::Folder).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_renames_of_two_archives_to_one_name_leave_both_whole_and_no_name_held() {
    for _ in 0..2 {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let (mac_a, a_log) = backend_logging(&secrets, Awake::none(), |_| {});
        let (mac_b, b_log) = backend_logging(&secrets, Awake::none(), |_| {});
        let small = source(Kind::File, 1);
        archived(&first, &first_log, &small, "alpha").await;
        // Large, so that the two renames overlap.
        let large = TempDir::new().unwrap();
        std::fs::write(large.path().join("item"), noise(60_000_000, 3)).unwrap();
        let id = first
            .start_upload(request(&large.path().join("item"), "gamma", false, false))
            .await
            .unwrap();
        ended_within(&first_log, &id, 120).await;
        mac_a.list_archives().await.unwrap();
        mac_b.list_archives().await.unwrap();
        let (one, two) = tokio::join!(
            mac_a.start_rename("alpha".into(), "beta".into()),
            mac_b.start_rename("gamma".into(), "beta".into())
        );
        // Refused at the start is as good: nothing began.
        if let Ok(one) = one {
            ended_within(&a_log, &one, 60).await;
        }
        if let Ok(two) = two {
            ended_within(&b_log, &two, 60).await;
        }
        let client = client_of(&first).await;
        // Whatever is left to recover is recovered by listing.
        for _ in 0..3 {
            let _ = first.list_archives().await;
        }
        assert!(rename::list_pending(&client).await.unwrap().is_empty());
        for (content, kept) in [(&small, "alpha"), (&large, "gamma")] {
            let mut whole = Vec::new();
            for name in listed(&first).await {
                let item = content.path().join("item");
                if first
                    .cryptcheck(&item, &name, Kind::File, |_| {})
                    .await
                    .is_ok()
                {
                    whole.push(name);
                }
            }
            assert_eq!(whole.len(), 1, "{kept} is whole under {whole:?}");
            // A new rename of it is accepted.
            let id = first
                .start_rename(whole[0].clone(), format!("{}-again", whole[0]))
                .await
                .unwrap();
            assert_eq!(
                ended(&first_log, &id).await.last().unwrap().step,
                Step::Done
            );
        }
        mac_a.shutdown();
        mac_b.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_gives_way_to_another_that_is_alive_and_names_its_new_name_and_not_to_one_that_is_gone()
 {
    for alive in [true, false] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let (mine, theirs) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
        archived(&first, &first_log, &mine, "alpha").await;
        let other = archived(&first, &first_log, &theirs, "gamma").await;
        // Another Mac's marker appears right after this rename's own, and before anything is copied.
        let mut record = rename_record("gamma", "beta", "forward", &other);
        if alive {
            record["owner"] = json!("mac-b");
            record["heartbeat"] = json!(now());
        }
        let done = AtomicBool::new(false);
        let (backend, log) = backend_logging(&secrets, Awake::none(), {
            let client = client.clone();
            move |event| {
                if event.step == Step::Moving && !done.swap(true, Ordering::SeqCst) {
                    tokio::task::block_in_place(|| {
                        tokio::runtime::Handle::current().block_on(put_rename(&client, &record))
                    });
                }
            }
        });
        let id = backend
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        let last = ended(&log, &id).await.last().unwrap().clone();
        if alive {
            assert_eq!(last.step, Step::Failed, "{last:?}");
            assert_eq!(last.error.as_deref(), Some("name exists"));
            assert!(stored_as(&client, "beta").await.is_empty());
            let left = rename::list_pending(&client).await.unwrap();
            assert_eq!((left.len(), left[0].owner.as_str()), (1, "mac-b"));
            assert_eq!(listed(&first).await, ["alpha", "gamma"]);
            assert_whole(&first, &mine, "alpha", Kind::Folder).await;
        } else {
            // Nobody runs the other one: it is recovered, not waited for.
            assert_eq!(last.step, Step::Done, "{last:?}");
            assert_eq!(listed(&first).await, ["beta", "gamma"]);
            assert_whole(&first, &mine, "beta", Kind::Folder).await;
        }
        assert_whole(&first, &theirs, "gamma", Kind::Folder).await;
        assert!(
            !rename::list_pending(&client)
                .await
                .unwrap()
                .iter()
                .any(|marker| marker.from == "alpha")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_cancelled_while_the_storage_cannot_be_reached_is_finished_by_the_next_listing_and_loses_nothing()
 {
    // What is accepted: the next recovery finishes the rename, whichever way its record says, and the archive is whole under one name.
    // The record that is left may also be taken over, meanwhile, by another launch that is gone.
    for (kind, foreign) in [
        (Kind::File, false),
        (Kind::Folder, false),
        (Kind::Folder, true),
    ] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let content = source(kind, 1);
        let archive = archived(&first, &first_log, &content, "alpha").await;
        // The owner cancels as the first copy is asked for, and the storage cannot be reached from then on.
        let (asked, down) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let slot: Arc<OnceLock<(Backend, String)>> = Arc::default();
        let address = refusing(&harness.address, {
            let (asked, down, slot) = (asked.clone(), down.clone(), slot.clone());
            move |part| {
                let copy = part.starts_with(b"PUT ")
                    && part
                        .windows(13)
                        .any(|at| at.eq_ignore_ascii_case(b"x-amz-copy-so"));
                if copy && !asked.swap(true, Ordering::SeqCst) {
                    down.store(true, Ordering::SeqCst);
                    let (backend, id) = slot.get().unwrap();
                    backend.cancel_transfer(id);
                }
                down.load(Ordering::SeqCst)
            }
        });
        secrets
            .update_storage(|storage| storage.connection.address = address)
            .unwrap();
        let (backend, log, gate) = held_at_the_move(&secrets, Duration::from_secs(3600));
        let id = backend
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        slot.set((backend.clone(), id.clone())).ok();
        gate.send_replace(true);
        let last = ended(&log, &id).await.last().unwrap().clone();
        let error = last.error.clone().unwrap_or_default();
        assert!(error.contains("could not be undone"), "{kind:?}: {last:?}");
        assert!(
            down.load(Ordering::SeqCst),
            "{kind:?}: the copy was never asked for"
        );
        down.store(false, Ordering::SeqCst);
        if foreign {
            let theirs = rename_record("alpha", "beta", "forward", &archive);
            put_rename(&client, &theirs).await;
        }

        let names = listed(&backend).await;
        assert_eq!(names.len(), 1, "{kind:?} {foreign}: {names:?}");
        assert_whole(&first, &content, &names[0], kind).await;
        let other = if names[0] == "alpha" { "beta" } else { "alpha" };
        assert!(stored_as(&client, other).await.is_empty(), "{kind:?}");
        assert!(rename::list_pending(&client).await.unwrap().is_empty());
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_copies_of_a_rename_that_was_taken_over_before_it_deleted_anything_go_unless_they_are_wanted()
 {
    // Another Mac renames the same archive to another name, to the same name, or to another name while the new name is listed; or it
    // renames it to another name and has moved a part of it already, so that the old name no longer holds all that it began with.
    for (to, listed_new, part_moved, goes) in [
        ("gamma", false, false, true),
        ("beta", false, false, false),
        ("gamma", true, false, false),
        ("gamma", false, true, false),
    ] {
        for kind in [Kind::File, Kind::Folder] {
            if part_moved && kind == Kind::File {
                continue;
            }
            let harness = S3Harness::start(false).await;
            let (first, first_log, secrets) = started(&harness).await;
            let client = client_of(&first).await;
            let content = source(kind, 1);
            let archive = archived(&first, &first_log, &content, "alpha").await;
            let mut theirs = rename_record("alpha", to, "forward", &archive);
            theirs["owner"] = json!("mac-b");
            theirs["heartbeat"] = json!(now());
            // The rename has copied all of it when it looks at its record again, and finds that record another Mac's.
            let marker = marker_object(&harness, &client).await;
            let handle = tokio::runtime::Handle::current();
            let address = after_the_copy(&harness.address, marker, {
                let client = client.clone();
                move || {
                    handle.block_on(async {
                        put_rename(&client, &theirs).await;
                        if listed_new {
                            let other = crate::common::manifest_of("beta", kind, 5);
                            library::write(&client, "beta", &other).await.unwrap();
                        }
                        if part_moved {
                            let moved = json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:gamma", "dstRemote": "a.bin" });
                            client.call("operations/movefile", moved).await.unwrap();
                        }
                    });
                }
            });
            secrets
                .update_storage(|storage| storage.connection.address = address)
                .unwrap();
            let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
            let backend = backend.with_heartbeat_every(Duration::from_secs(3600));
            let id = backend
                .start_rename("alpha".into(), "beta".into())
                .await
                .unwrap();
            let last = ended(&log, &id).await.last().unwrap().clone();
            let case = format!("{to} {listed_new} {part_moved} {kind:?}: {last:?}");
            assert_eq!(last.step, Step::Failed, "{case}");
            assert_eq!(stored_as(&client, "beta").await.is_empty(), goes, "{case}");
            if !part_moved {
                assert_whole(&first, &content, "alpha", kind).await;
            }
            backend.shutdown();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_gives_way_removes_its_marker_even_when_the_storage_refuses_once_and_says_so_when_it_always_does()
 {
    for always in [false, true] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let (mine, theirs) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
        archived(&first, &first_log, &mine, "alpha").await;
        let other = archived(&first, &first_log, &theirs, "gamma").await;
        let marker = marker_object(&harness, &client).await;
        // The first removal of this rename's own record is refused.
        let refused = AtomicBool::new(false);
        let address = refusing(&harness.address, move |part| {
            let part = String::from_utf8_lossy(part);
            let line = part.lines().next().unwrap_or_default();
            line.starts_with("DELETE ")
                && line.contains(&marker)
                && (always || !refused.swap(true, Ordering::SeqCst))
        });
        secrets
            .update_storage(|storage| storage.connection.address = address)
            .unwrap();
        let mut record = rename_record("gamma", "beta", "forward", &other);
        record["owner"] = json!("mac-b");
        record["heartbeat"] = json!(now());
        let done = AtomicBool::new(false);
        let (backend, log) = backend_logging(&secrets, Awake::none(), {
            let client = client.clone();
            move |event| {
                if event.step == Step::Moving && !done.swap(true, Ordering::SeqCst) {
                    tokio::task::block_in_place(|| {
                        tokio::runtime::Handle::current().block_on(put_rename(&client, &record))
                    });
                }
            }
        });
        let id = backend
            .start_rename("alpha".into(), "beta".into())
            .await
            .unwrap();
        let last = ended(&log, &id).await.last().unwrap().clone();
        let left = rename::list_pending(&client).await.unwrap();
        if always {
            // Accepted: the record stays, and the failure does not say that a name is taken.
            assert_eq!(last.step, Step::Failed, "{last:?}");
            assert_ne!(last.error.as_deref(), Some("name exists"), "{last:?}");
            assert_eq!(left.len(), 2, "{left:?}");
        } else {
            assert_eq!(last.error.as_deref(), Some("name exists"), "{last:?}");
            assert_eq!(left.len(), 1, "{left:?}");
            assert_eq!(left[0].from, "gamma");
        }
        assert!(stored_as(&client, "beta").await.is_empty());
        backend.shutdown();
    }
}
