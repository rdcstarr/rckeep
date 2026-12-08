//! Records of renames that nobody is running: what a recovery ends, what it leaves alone, and what it keeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use rckeep_lib::awake::Awake;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::rename;
use rckeep_lib::transfers::{Step, TransferKind, TransferProgress};
use serde_json::json;
use tempfile::TempDir;

use crate::common::{S3Harness, backend_logging, manifest_of, noise, request, started, upload};
use crate::support::{
    added, archived, assert_whole, client_of, copied, damaged, listed, long_to_recover, now,
    proxied, put_record, put_rename, rename_record, renamed, running, source, stored_as,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_record_of_a_rename_whose_names_are_not_archive_names_runs_and_touches_nothing() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.bin"), noise(50_000, 1)).unwrap();
    upload(&backend, &log, request(source.path(), "kept", false, false)).await;
    let client = client_of(&backend).await;
    let canary = source.path().join("canary");

    for (file, from, to) in [
        // The name the file carries is an archive's, the one inside is not.
        ("x", running(&canary), "kept-2".to_string()),
        ("x", "x".into(), running(&canary)),
        // Inside another archive, the folder of the records itself, and one that its file does not carry.
        ("x", ".rckeep".into(), "kept".into()),
        ("x", "kept/sub".into(), "kept".into()),
        ("x", "kept".into(), "other".into()),
        // A rename to itself.
        ("kept", "kept".into(), "kept".into()),
    ] {
        put_record(
            &client,
            &format!(".pending-rename-{file}.json"),
            &json!({ "from": from, "to": to, "direction": "forward" }),
        )
        .await;
        let _ = backend.list_archives().await;
        assert!(!canary.exists(), "{from} -> {to} ran a command");
        assert_eq!(listed(&backend).await, ["kept"], "{from} -> {to}");
        assert!(
            rename::list_pending(&client).await.unwrap().is_empty(),
            "{from} -> {to} does not count"
        );
        backend
            .cryptcheck(source.path(), "kept", Kind::Folder, |_| {})
            .await
            .unwrap();
        library::delete_file_in_manifest_dir(&client, &format!(".pending-rename-{file}.json"))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_of_a_rename_that_ended_does_nothing_to_the_archives_that_have_its_names_now() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (backend, log, _) = started(&harness).await;
        let client = client_of(&backend).await;
        let (older, newer) = (source(kind, 1), source(kind, 7));
        let moved = archived(&backend, &log, &older, "alpha").await;
        renamed(&backend, &log, "alpha", "beta").await;
        let current = archived(&backend, &log, &newer, "alpha").await;

        for direction in ["forward", "back"] {
            let case = format!("{kind:?} {direction}");
            put_rename(&client, &rename_record("alpha", "beta", direction, &moved)).await;
            assert_eq!(listed(&backend).await, ["alpha", "beta"], "{case}");
            assert_whole(&backend, &newer, "alpha", kind).await;
            assert_whole(&backend, &older, "beta", kind).await;
            assert!(
                rename::list_pending(&client).await.unwrap().is_empty(),
                "{case}"
            );

            // The old manifest is put back with it: both archives have the same record by now, and their data is their own.
            library::write(&client, "alpha", &moved).await.unwrap();
            put_rename(&client, &rename_record("alpha", "beta", direction, &moved)).await;
            backend.list_archives().await.unwrap();
            assert_whole(&backend, &newer, "alpha", kind).await;
            assert_whole(&backend, &older, "beta", kind).await;
            library::write(&client, "alpha", &current).await.unwrap();
            library::write(&client, "beta", &moved).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_put_back_after_the_rename_succeeded_leaves_the_archive_under_its_new_name() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (backend, log, _) = started(&harness).await;
        let client = client_of(&backend).await;
        let content = source(kind, 1);
        let moved = archived(&backend, &log, &content, "alpha").await;
        renamed(&backend, &log, "alpha", "beta").await;
        put_rename(&client, &rename_record("alpha", "beta", "back", &moved)).await;
        assert_eq!(listed(&backend).await, ["beta"], "{kind:?}");
        assert_whole(&backend, &content, "beta", kind).await;
        assert!(rename::list_pending(&client).await.unwrap().is_empty());

        // With the old manifest put back too, the rename is undone, as if it had been cut short: the archive stays listed and whole.
        library::write(&client, "alpha", &moved).await.unwrap();
        put_rename(&client, &rename_record("alpha", "beta", "back", &moved)).await;
        assert_eq!(listed(&backend).await, ["alpha"], "{kind:?}");
        assert_whole(&backend, &content, "alpha", kind).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rollback_put_back_does_nothing_to_what_another_mac_is_uploading_under_the_new_name() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (backend, log, _) = started(&harness).await;
        let client = client_of(&backend).await;
        let kept = source(kind, 1);
        // As large as the archive, so that only what it holds tells it from a copy.
        let coming = source(kind, 7);
        let archive = archived(&backend, &log, &kept, "alpha").await;
        // What an upload under way has stored so far: the data, and no manifest yet.
        archived(&backend, &log, &coming, "beta").await;
        library::delete_manifest(&client, "beta").await.unwrap();
        for direction in ["back", "forward"] {
            put_rename(
                &client,
                &rename_record("alpha", "beta", direction, &archive),
            )
            .await;
            assert_eq!(listed(&backend).await, ["alpha"], "{kind:?} {direction}");
            assert_whole(&backend, &coming, "beta", kind).await;
            assert_whole(&backend, &kept, "alpha", kind).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_never_replaces_an_object_that_differs() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    // As many bytes under the new name as the file of that name has, so that only the bytes tell them apart.
    client
        .upload_file("vault:beta", "", "a.bin", noise(30_000, 99))
        .await
        .unwrap();
    for direction in ["forward", "back"] {
        put_rename(
            &client,
            &rename_record("alpha", "beta", direction, &archive),
        )
        .await;
        let failures = || {
            let log = log.lock().unwrap();
            let failed = log.iter().filter(|event| event.step == Step::Failed);
            failed.count()
        };
        let before = failures();
        for _ in 0..3 {
            let _ = backend.list_archives().await;
        }
        // It was taken over when it was first tried, and is left as it is from then on: nothing about it changed.
        let marker = rename::list_pending(&client).await.unwrap().remove(0);
        assert_eq!(marker.owner, backend.owner());
        let _ = backend.list_archives().await;
        assert_eq!(
            rename::list_pending(&client).await.unwrap().remove(0),
            marker
        );
        // Told once for this direction, however often the list is loaded.
        assert!(failures() <= before + 1);
        assert!(failures() > 0, "{direction}");
        assert_eq!(
            client.get_file("vault:beta", "a.bin").await.unwrap(),
            Some(noise(30_000, 99)),
            "{direction}"
        );
        // Nothing is lost: what did not move is still under the old name.
        assert_eq!(
            client.get_file("vault:alpha", "a.bin").await.unwrap(),
            Some(noise(30_000, 1)),
            "{direction}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_of_a_file_cut_short_at_any_point_is_finished_or_undone() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::File, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    let place = async |from: &str, to: &str| {
        client
            .call(
                "operations/copyfile",
                json!({ "srcFs": "vault:", "srcRemote": from, "dstFs": "vault:", "dstRemote": to }),
            )
            .await
            .unwrap();
    };
    let drop_data = async |name: &str| {
        library::remove_data(&client, name, Some(Kind::File))
            .await
            .unwrap();
    };
    let recover = async |direction: &str| {
        put_rename(
            &client,
            &rename_record("alpha", "beta", direction, &archive),
        )
        .await;
        let names = listed(&backend).await;
        assert!(rename::list_pending(&client).await.unwrap().is_empty());
        names
    };
    // Back to one archive, stored and listed as alpha.
    let reset = async || {
        place("beta", "alpha").await;
        drop_data("beta").await;
        library::delete_manifest(&client, "beta").await.unwrap();
        library::write(&client, "alpha", &archive).await.unwrap();
    };

    // Nothing moved yet.
    assert_eq!(recover("forward").await, ["beta"]);
    assert_whole(&backend, &content, "beta", Kind::File).await;
    reset().await;
    assert_eq!(recover("back").await, ["alpha"]);
    // Copied, the original still there: the side that the direction leaves behind goes.
    place("alpha", "beta").await;
    assert_eq!(recover("back").await, ["alpha"]);
    assert!(!library::exists(&client, "beta").await.unwrap());
    assert_whole(&backend, &content, "alpha", Kind::File).await;
    place("alpha", "beta").await;
    assert_eq!(recover("forward").await, ["beta"]);
    assert!(!library::exists(&client, "alpha").await.unwrap());
    assert_whole(&backend, &content, "beta", Kind::File).await;
    reset().await;
    // Moved, not listed yet.
    place("alpha", "beta").await;
    drop_data("alpha").await;
    assert_eq!(recover("back").await, ["alpha"]);
    assert_whole(&backend, &content, "alpha", Kind::File).await;
    place("alpha", "beta").await;
    drop_data("alpha").await;
    assert_eq!(recover("forward").await, ["beta"]);
    assert_whole(&backend, &content, "beta", Kind::File).await;
    // Moved and listed, the old manifest still there.
    library::write(&client, "alpha", &archive).await.unwrap();
    assert_eq!(recover("forward").await, ["beta"]);
    assert_whole(&backend, &content, "beta", Kind::File).await;
    assert!(!library::exists(&client, "alpha").await.unwrap());
    // Only the marker is left.
    assert_eq!(recover("forward").await, ["beta"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_name_listed_for_something_else_or_unreadable_stops_the_recovery() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let (content, other) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
    let archive = archived(&backend, &log, &content, "alpha").await;
    archived(&backend, &log, &other, "beta").await;
    let recover = async |direction: &str| {
        put_rename(
            &client,
            &rename_record("alpha", "beta", direction, &archive),
        )
        .await;
        let names = listed(&backend).await;
        assert_whole(&backend, &content, "alpha", Kind::Folder).await;
        assert_whole(&backend, &other, "beta", Kind::Folder).await;
        names
    };
    for direction in ["forward", "back"] {
        assert_eq!(recover(direction).await, ["alpha", "beta"]);
    }
    put_record(&client, "beta.json", &json!("not a manifest")).await;
    for direction in ["forward", "back"] {
        assert_eq!(recover(direction).await, ["alpha"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archive_that_is_not_the_one_a_rename_was_moving_is_not_renamed_by_its_record() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 7);
    let moved = archived(&backend, &log, &source(Kind::Folder, 1), "alpha").await;
    backend.delete_archive("alpha".into()).await.unwrap();
    archived(&backend, &log, &content, "alpha").await;
    for direction in ["forward", "back"] {
        put_rename(&client, &rename_record("alpha", "beta", direction, &moved)).await;
        assert_eq!(listed(&backend).await, ["alpha"]);
        assert_whole(&backend, &content, "alpha", Kind::Folder).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_archives_are_not_mixed_however_large_the_record_of_the_first_says_it_is() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let (content, other) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
    let mut archive = archived(&backend, &log, &content, "alpha").await;
    let listed_other = archived(&backend, &log, &other, "beta").await;
    archive.size = 1 << 40;
    library::write(&client, "alpha", &archive).await.unwrap();
    for record in [json!(listed_other), json!("not a manifest")] {
        for direction in ["forward", "back"] {
            put_record(&client, "beta.json", &record).await;
            put_rename(
                &client,
                &rename_record("alpha", "beta", direction, &archive),
            )
            .await;
            backend.list_archives().await.unwrap();
            assert_whole(&backend, &content, "alpha", Kind::Folder).await;
            assert_whole(&backend, &other, "beta", Kind::Folder).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_has_another_size_under_the_other_name_stops_the_recovery() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    client
        .upload_file("vault:beta", "", "a.bin", b"another".to_vec())
        .await
        .unwrap();
    for direction in ["forward", "back"] {
        put_rename(
            &client,
            &rename_record("alpha", "beta", direction, &archive),
        )
        .await;
        assert_eq!(listed(&backend).await, ["alpha"]);
        assert_whole(&backend, &content, "alpha", Kind::Folder).await;
        assert_eq!(
            client.get_file("vault:beta", "a.bin").await.unwrap(),
            Some(b"another".to_vec())
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_listed_and_stored_under_both_names_is_moved_back_and_never_forward() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    client
        .call(
            "operations/movefile",
            json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:beta", "dstRemote": "a.bin" }),
        )
        .await
        .unwrap();
    library::write(&client, "beta", &archive).await.unwrap();
    put_rename(
        &client,
        &rename_record("alpha", "beta", "forward", &archive),
    )
    .await;
    assert_eq!(listed(&backend).await, ["alpha", "beta"]);
    assert_eq!(
        client.get_file("vault:alpha", "1.txt").await.unwrap(),
        Some(b"its own".to_vec())
    );
    put_rename(&client, &rename_record("alpha", "beta", "back", &archive)).await;
    assert_eq!(listed(&backend).await, ["alpha"]);
    assert_whole(&backend, &content, "alpha", Kind::Folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_record_of_a_rename_holds_its_own_archive_and_no_other() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let archive = archived(&backend, &log, &source(Kind::Folder, 1), "alpha").await;
    archived(&backend, &log, &source(Kind::Folder, 1), "beta").await;
    damaged(&harness, async {
        put_rename(
            &client,
            &rename_record("alpha", "gamma", "forward", &archive),
        )
        .await;
    })
    .await;
    assert_eq!(listed(&backend).await, ["alpha", "beta"]);
    assert_eq!(
        backend.delete_archive("alpha".into()).await.unwrap_err(),
        "pending recovery"
    );
    renamed(&backend, &log, "beta", "delta").await;
    backend.delete_archive("delta".into()).await.unwrap();
    archived(&backend, &log, &source(Kind::File, 1), "epsilon").await;
    assert_eq!(listed(&backend).await, ["alpha", "epsilon"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recovery_deletes_only_what_a_mover_in_the_same_direction_deletes() {
    // Another Mac's move, which sleeps between its copy and its delete, ends with the delete whatever this one did meanwhile.
    for direction in ["forward", "back"] {
        let harness = S3Harness::start(false).await;
        let (backend, log, _) = started(&harness).await;
        let client = client_of(&backend).await;
        let content = source(Kind::File, 1);
        let archive = archived(&backend, &log, &content, "alpha").await;
        copied(&client, "alpha", "beta").await;
        put_rename(
            &client,
            &rename_record("alpha", "beta", direction, &archive),
        )
        .await;
        backend.list_archives().await.unwrap();
        let kept = if direction == "forward" {
            "beta"
        } else {
            "alpha"
        };
        assert_eq!(stored_as(&client, kept).await.len(), 1, "{direction}");
        // The sleeper wakes up.
        let its = if direction == "forward" {
            "alpha"
        } else {
            "beta"
        };
        library::remove_data(&client, its, Some(Kind::File))
            .await
            .unwrap();
        assert_whole(&backend, &content, kept, Kind::File).await;
        assert_eq!(listed(&backend).await, [kept]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_recoveries_at_the_same_moment_leave_the_archive_whole() {
    let harness = S3Harness::start(false).await;
    let (mac_a, log, secrets) = started(&harness).await;
    let (mac_b, _) = backend_logging(&secrets, Awake::none(), |_| {});
    let client = client_of(&mac_a).await;
    client_of(&mac_b).await;
    let content = source(Kind::File, 1);
    for round in 0..40u64 {
        let archive = archived(&mac_a, &log, &content, "alpha").await;
        put_rename(
            &client,
            &rename_record("alpha", "beta", "forward", &archive),
        )
        .await;
        // Every other round both listings are the same Mac's, as when its library loads a second time.
        let second = if round % 2 == 0 { &mac_b } else { &mac_a };
        let _ = tokio::join!(mac_a.list_archives(), async {
            tokio::time::sleep(Duration::from_micros(round * 1200)).await;
            second.list_archives().await
        });
        let left = [
            stored_as(&client, "alpha").await,
            stored_as(&client, "beta").await,
        ]
        .concat();
        assert!(!left.is_empty(), "round {round}: nothing is left of it");
        for name in ["alpha", "beta"] {
            library::remove_data(&client, name, Some(Kind::File))
                .await
                .unwrap();
            library::delete_manifest(&client, name).await.unwrap();
        }
        library::delete_file_in_manifest_dir(&client, ".pending-rename-alpha.json")
            .await
            .unwrap();
        for mac in [&mac_a, &mac_b] {
            let _ = mac.list_archives().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_of_a_rename_that_lacks_the_archive_or_what_was_stored_is_no_record_and_moves_nothing()
 {
    for (kind, copied_over, missing) in [
        (Kind::Folder, false, ["archive"].as_slice()),
        (Kind::Folder, false, ["stored"].as_slice()),
        (Kind::File, false, ["archive", "stored"].as_slice()),
        (Kind::File, true, ["archive", "stored"].as_slice()),
        (Kind::File, true, ["stored"].as_slice()),
    ] {
        for direction in ["forward", "back"] {
            let harness = S3Harness::start(false).await;
            let (backend, log, _) = started(&harness).await;
            let client = client_of(&backend).await;
            let content = source(kind, 1);
            let archive = archived(&backend, &log, &content, "alpha").await;
            if copied_over {
                copied(&client, "alpha", "beta").await;
            }
            let (alpha, beta) = (
                stored_as(&client, "alpha").await,
                stored_as(&client, "beta").await,
            );
            let mut record = rename_record("alpha", "beta", direction, &archive);
            for field in missing {
                record.as_object_mut().unwrap().remove(*field);
            }
            put_rename(&client, &record).await;
            let case = format!("{kind:?} {copied_over} {missing:?} {direction}");
            assert_eq!(listed(&backend).await, ["alpha"], "{case}");
            assert_eq!(stored_as(&client, "alpha").await, alpha, "{case}");
            assert_eq!(stored_as(&client, "beta").await, beta, "{case}");
            assert!(rename::list_pending(&client).await.unwrap().is_empty());
            // Nothing was done on its say, so nothing was cleared either.
            let kept = client
                .get_file("vault:.rckeep", ".pending-rename-alpha.json")
                .await
                .unwrap();
            assert!(kept.is_some(), "{case}: the record was removed");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_cut_short_is_finished_whatever_size_the_manifest_says() {
    for direction in ["forward", "back"] {
        for smaller in [true, false] {
            let harness = S3Harness::start(false).await;
            let (backend, log, _) = started(&harness).await;
            let client = client_of(&backend).await;
            let content = source(Kind::Folder, 1);
            let mut archive = archived(&backend, &log, &content, "alpha").await;
            let stored = json!({ "files": 3, "bytes": archive.size });
            // A manifest that says less than is stored, and one that says more.
            archive.size = if smaller { 10 } else { 1 << 40 };
            library::write(&client, "alpha", &archive).await.unwrap();
            let moved = json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:beta", "dstRemote": "a.bin" });
            client.call("operations/movefile", moved).await.unwrap();
            let mut record = rename_record("alpha", "beta", direction, &archive);
            record["stored"] = stored;
            put_rename(&client, &record).await;
            let name = if direction == "forward" {
                "beta"
            } else {
                "alpha"
            };
            assert_eq!(listed(&backend).await, [name], "{direction} {smaller}");
            assert_whole(&backend, &content, name, Kind::Folder).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_deleted_while_nothing_is_seen_under_either_name() {
    for kind in [Kind::File, Kind::Folder] {
        for direction in ["forward", "back"] {
            for both_listed in [true, false] {
                let harness = S3Harness::start(false).await;
                let (backend, log, _) = started(&harness).await;
                let client = client_of(&backend).await;
                let archive = archived(&backend, &log, &source(kind, 1), "alpha").await;
                if both_listed {
                    library::write(&client, "beta", &archive).await.unwrap();
                }
                // The storage hides the objects: they are somewhere the app does not look.
                let away = match kind {
                    Kind::File => (
                        "operations/movefile",
                        json!({ "srcFs": "vault:", "srcRemote": "alpha", "dstFs": "vault:", "dstRemote": "hidden" }),
                    ),
                    Kind::Folder => (
                        "sync/move",
                        json!({ "srcFs": "vault:alpha", "dstFs": "vault:hidden" }),
                    ),
                };
                client.call(away.0, away.1).await.unwrap();
                put_rename(
                    &client,
                    &rename_record("alpha", "beta", direction, &archive),
                )
                .await;
                let case = format!("{kind:?} {direction} {both_listed}");
                let names = listed(&backend).await;
                let expected: &[&str] = if both_listed {
                    &["alpha", "beta"]
                } else {
                    &["alpha"]
                };
                assert_eq!(names, expected, "{case}");
                // It cannot be told what happened, so the rename is not forgotten either.
                assert_eq!(
                    rename::list_pending(&client).await.unwrap().len(),
                    1,
                    "{case}"
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_cannot_be_settled_is_kept_and_told_once() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    // Something is stored under the new name that is not this archive's and that nothing lists.
    client
        .upload_file("vault:beta", "", "a.bin", b"another".to_vec())
        .await
        .unwrap();
    put_rename(
        &client,
        &rename_record("alpha", "beta", "forward", &archive),
    )
    .await;
    for _ in 0..3 {
        assert_eq!(listed(&backend).await, ["alpha"]);
    }
    assert_whole(&backend, &content, "alpha", Kind::Folder).await;
    assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);
    assert_eq!(
        backend.delete_archive("alpha".into()).await.unwrap_err(),
        "pending recovery"
    );
    let told: Vec<TransferProgress> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event.step == Step::Failed)
        .cloned()
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].kind, TransferKind::Rename);
    assert_eq!(told[0].name, "alpha");
    let error = told[0].error.as_ref().unwrap();
    assert!(
        error.contains("beta") && error.contains("nothing was touched"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_that_hides_the_manifest_of_a_rename_does_not_make_the_app_forget_it() {
    // The storage does not show the manifest for a moment, with two of the files already under the new name.
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    let moved = json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:beta", "dstRemote": "a.bin" });
    client.call("operations/movefile", moved).await.unwrap();
    let record = rename_record("alpha", "beta", "forward", &archive);
    put_rename(&client, &record).await;
    library::delete_manifest(&client, "alpha").await.unwrap();
    backend.list_archives().await.unwrap();
    assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);
    let told = log.lock().unwrap().last().cloned().unwrap();
    assert_eq!((told.step, told.name.as_str()), (Step::Failed, "alpha"));
    // An older manifest of the same name in its place is no reason either.
    library::write(&client, "alpha", &manifest_of("alpha", Kind::Folder, 7))
        .await
        .unwrap();
    backend.list_archives().await.unwrap();
    assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);

    library::write(&client, "alpha", &archive).await.unwrap();
    assert_eq!(listed(&backend).await, ["beta"]);
    assert_whole(&backend, &content, "beta", Kind::Folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_listings_of_one_mac_recover_one_after_the_other() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let (content, _client) = long_to_recover(&backend, &log).await;
    let (one, two) = tokio::join!(backend.recover_pending(), backend.recover_pending());
    let recovered = one.unwrap().len() + two.unwrap().len();
    assert_eq!(recovered, 1, "the second one found nothing left to do");
    assert_whole(&backend, &content, "beta", Kind::Folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_that_changed_while_another_rename_was_recovered_is_left_to_whoever_wrote_it() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let other = source(Kind::Folder, 7);
    let archive = archived(&backend, &log, &other, "gamma").await;
    let (content, client) = long_to_recover(&backend, &log).await;
    put_rename(
        &client,
        &rename_record("gamma", "delta", "forward", &archive),
    )
    .await;
    let recovering = tokio::spawn({
        let backend = backend.clone();
        async move { backend.recover_pending().await }
    });
    // The first one is taken over; meanwhile another Mac ended the second and began another rename from the same name.
    for _ in 0..1000 {
        let markers = rename::list_pending(&client).await.unwrap();
        let taken = markers
            .iter()
            .any(|marker| marker.from == "alpha" && marker.owner == backend.owner());
        if taken {
            break;
        }
    }
    let mut theirs = rename_record("gamma", "epsilon", "forward", &archive);
    theirs["owner"] = json!("mac-b");
    theirs["heartbeat"] = json!(now());
    put_rename(&client, &theirs).await;
    recovering.await.unwrap().unwrap();

    assert_whole(&backend, &content, "beta", Kind::Folder).await;
    assert_whole(&backend, &other, "gamma", Kind::Folder).await;
    let left = rename::list_pending(&client).await.unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(
        (left[0].to.as_str(), left[0].owner.as_str()),
        ("epsilon", "mac-b")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn objects_under_an_old_name_that_nothing_lists_keep_the_record() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    // Cut short while it was moved back, and the storage does not show the old manifest.
    let moved = json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:beta", "dstRemote": "a.bin" });
    client.call("operations/movefile", moved).await.unwrap();
    library::write(&client, "beta", &archive).await.unwrap();
    library::delete_manifest(&client, "alpha").await.unwrap();
    put_rename(&client, &rename_record("alpha", "beta", "back", &archive)).await;
    assert_eq!(listed(&backend).await, ["beta"]);
    assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);
    library::write(&client, "alpha", &archive).await.unwrap();
    assert_eq!(listed(&backend).await, ["alpha"]);
    assert_whole(&backend, &content, "alpha", Kind::Folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_ends_differently_is_no_copy() {
    for direction in ["forward", "back"] {
        let harness = S3Harness::start(false).await;
        let (backend, log, _) = started(&harness).await;
        let client = client_of(&backend).await;
        let (mine, theirs) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let whole = noise(200_000, 1);
        let mut other = whole.clone();
        *other.last_mut().unwrap() ^= 0xff;
        std::fs::write(mine.path().join("item"), &whole).unwrap();
        std::fs::write(theirs.path().join("item"), &other).unwrap();
        let archive = archived(&backend, &log, &mine, "alpha").await;
        archived(&backend, &log, &theirs, "beta").await;
        library::delete_manifest(&client, "beta").await.unwrap();
        put_rename(
            &client,
            &rename_record("alpha", "beta", direction, &archive),
        )
        .await;
        assert_eq!(listed(&backend).await, ["alpha"], "{direction}");
        assert_whole(&backend, &mine, "alpha", Kind::File).await;
        assert_whole(&backend, &theirs, "beta", Kind::File).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_name_listed_for_another_archive_ends_the_rename_only_when_the_old_one_is_whole() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    library::write(&client, "beta", &manifest_of("beta", Kind::Folder, 5))
        .await
        .unwrap();
    let record = rename_record("alpha", "beta", "forward", &archive);
    put_rename(&client, &record).await;
    assert_eq!(listed(&backend).await, ["alpha", "beta"]);
    assert!(rename::list_pending(&client).await.unwrap().is_empty());

    // One of its files is under the other name: without the record nothing would say so.
    let moved = json!({ "srcFs": "vault:alpha", "srcRemote": "a.bin", "dstFs": "vault:beta", "dstRemote": "a.bin" });
    client.call("operations/movefile", moved).await.unwrap();
    put_rename(&client, &record).await;
    assert_eq!(listed(&backend).await, ["alpha", "beta"]);
    assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_cannot_be_settled_is_not_examined_again_until_something_changed() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    client
        .upload_file("vault:beta", "", "a.bin", b"another".to_vec())
        .await
        .unwrap();
    let record = rename_record("alpha", "beta", "forward", &archive);
    put_rename(&client, &record).await;
    assert_eq!(listed(&backend).await, ["alpha"]);
    let marker = rename::list_pending(&client).await.unwrap().remove(0);
    assert_eq!(
        marker.owner, "a-launch-that-is-gone",
        "it was not taken over"
    );
    // What stood in the way is gone, which the records do not show, so it waits.
    client
        .call(
            "operations/purge",
            json!({ "fs": "vault:", "remote": "beta" }),
        )
        .await
        .unwrap();
    assert!(backend.recover_pending().await.unwrap().is_empty());
    // Any change of them is a reason to look again.
    put_rename(&client, &rename_record("alpha", "beta", "back", &archive)).await;
    assert_eq!(backend.recover_pending().await.unwrap().len(), 1);
    assert_whole(&backend, &content, "alpha", Kind::Folder).await;
    // And once it is settled, a later trouble of that name is told again.
    let failures = || {
        let log = log.lock().unwrap();
        log.iter()
            .filter(|event| event.step == Step::Failed)
            .count()
    };
    assert_eq!(failures(), 1);
    client
        .upload_file("vault:beta", "", "a.bin", b"another".to_vec())
        .await
        .unwrap();
    put_rename(&client, &record).await;
    backend.list_archives().await.unwrap();
    assert_eq!(failures(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_manifest_of_a_rename_that_cannot_be_settled_stops_no_other_recovery() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let archive = archived(&backend, &log, &source(Kind::Folder, 1), "alpha").await;
    let other = source(Kind::Folder, 7);
    let moved = archived(&backend, &log, &other, "gamma").await;
    client
        .upload_file("vault:beta", "", "a.bin", b"another".to_vec())
        .await
        .unwrap();
    put_rename(
        &client,
        &rename_record("alpha", "beta", "forward", &archive),
    )
    .await;
    backend.list_archives().await.unwrap();
    damaged(&harness, async {
        library::write(&client, "beta", &manifest_of("beta", Kind::Folder, 1))
            .await
            .unwrap();
    })
    .await;
    put_rename(&client, &rename_record("gamma", "delta", "forward", &moved)).await;
    assert_eq!(listed(&backend).await, ["alpha", "delta"]);
    assert_whole(&backend, &other, "delta", Kind::Folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recovery_never_removes_the_only_copy_when_the_rename_was_undone_while_it_looked() {
    // The Mac that began the rename wakes up and undoes it: before the recovery reads its record again, or right before it writes its own.
    for at_the_write in [false, true] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let content = source(Kind::File, 1);
        let archive = archived(&first, &first_log, &content, "alpha").await;
        copied(&client, "alpha", "beta").await;
        let record = rename_record("alpha", "beta", "forward", &archive);
        let marker = added(&harness, put_rename(&client, &record)).await;
        let marker = marker.file_name().unwrap().to_string_lossy().into_owned();
        let (armed, fired) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let reads = Arc::new(AtomicUsize::new(0));
        let handle = tokio::runtime::Handle::current();
        let address = proxied(&harness.address, {
            let (client, armed, fired, reads) =
                (client.clone(), armed.clone(), fired.clone(), reads.clone());
            move |part| {
                let part = String::from_utf8_lossy(part);
                let line = part.lines().next().unwrap_or_default();
                if armed.load(Ordering::SeqCst) && line.contains(&marker) {
                    // The listing read it, the recovery read it, and then it reads it again after it has looked.
                    let now = match at_the_write {
                        true => line.starts_with("PUT "),
                        false => {
                            line.starts_with("GET ") && reads.fetch_add(1, Ordering::SeqCst) == 2
                        }
                    };
                    if now && !fired.swap(true, Ordering::SeqCst) {
                        handle.block_on(async {
                            library::remove_data(&client, "beta", Some(Kind::File))
                                .await
                                .unwrap();
                            library::delete_file_in_manifest_dir(
                                &client,
                                ".pending-rename-alpha.json",
                            )
                            .await
                            .unwrap();
                        });
                    }
                }
                Duration::ZERO
            }
        });
        secrets
            .update_storage(|storage| storage.connection.address = address)
            .unwrap();
        let (backend, _) = backend_logging(&secrets, Awake::none(), |_| {});
        armed.store(true, Ordering::SeqCst);
        let _ = backend.recover_pending().await;
        let case = format!("at the write: {at_the_write}");
        assert!(fired.load(Ordering::SeqCst), "{case}: the hook did not run");
        assert_eq!(listed(&first).await, ["alpha"], "{case}");
        assert_whole(&first, &content, "alpha", Kind::File).await;
        assert!(stored_as(&client, "beta").await.is_empty(), "{case}");
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_of_a_folder_without_files_that_was_cut_short_is_finished_or_undone() {
    for direction in ["forward", "back"] {
        let harness = S3Harness::start(false).await;
        let (backend, log, _) = started(&harness).await;
        let client = client_of(&backend).await;
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("item")).unwrap();
        let archive = archived(&backend, &log, &dir, "alpha").await;
        let mut record = rename_record("alpha", "beta", direction, &archive);
        record["stored"] = json!({ "files": 0, "bytes": 0 });
        put_rename(&client, &record).await;
        let name = if direction == "forward" {
            "beta"
        } else {
            "alpha"
        };
        assert_eq!(listed(&backend).await, [name], "{direction}");
        assert!(
            rename::list_pending(&client).await.unwrap().is_empty(),
            "{direction}"
        );
        assert_eq!(listed(&backend).await, [name], "{direction}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_archive_that_a_record_says_held_no_files_is_not_taken_for_an_empty_one() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let archive = archived(&backend, &log, &source(Kind::File, 1), "alpha").await;
    // The storage hides the object, and the record says that nothing was stored: nothing can be told, so nothing is done.
    let away = json!({ "srcFs": "vault:", "srcRemote": "alpha", "dstFs": "vault:", "dstRemote": "hidden" });
    client.call("operations/movefile", away).await.unwrap();
    let mut record = rename_record("alpha", "beta", "forward", &archive);
    record["stored"] = json!({ "files": 0, "bytes": 0 });
    put_rename(&client, &record).await;
    assert_eq!(listed(&backend).await, ["alpha"]);
    assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);
}
