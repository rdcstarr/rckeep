//! What an upload or a conversion stores, lists and removes beside other Macs.

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use rckeep_lib::digest;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::rename;
use rckeep_lib::store;
use rckeep_lib::transfers::Step;
use serde_json::json;
use tempfile::TempDir;

use crate::common::{
    S3Harness, assert_same_tree, backend_logging, ended, files_under, noise, ready, request,
    started, upload,
};
use crate::support::{
    archived, assert_whole, at_step, client_of, downloaded, listed, now, proxied, put_rename,
    refusing, rename_record, renamed, running_elsewhere, source, stored_as, unpacked,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_an_unfinished_rename_names_is_not_uploaded_to() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let content = source(Kind::Folder, 1);
    let archive = archived(&backend, &log, &content, "alpha").await;
    let mut record = rename_record("alpha", "beta", "forward", &archive);
    record["heartbeat"] = json!(now());
    put_rename(&client, &record).await;
    for name in ["alpha", "beta"] {
        let item = content.path().join("item");
        assert_eq!(
            backend
                .start_upload(request(&item, name, false, true))
                .await
                .unwrap_err(),
            "pending recovery"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_that_ends_after_another_mac_published_the_name_removes_nothing() {
    // The last one is not listed yet: the other Mac is still verifying it.
    for (cancel, is_listed) in [(false, true), (true, true), (true, false)] {
        let harness = S3Harness::start(false).await;
        let (secrets, _, _) = ready(&harness, "shelf").await;
        let theirs = source(Kind::Folder, 7);
        let slot: Arc<OnceLock<Backend>> = Arc::default();
        // While this Mac zips, which takes hours, another one uploads an archive of the same name.
        let (backend, log) = at_step(&secrets, Step::Zipping, {
            let (secrets, slot) = (secrets.clone(), slot.clone());
            let item = theirs.path().to_path_buf();
            move |id| {
                let (secrets, slot, item) = (secrets.clone(), slot.clone(), item.clone());
                async move {
                    let (mac, log) = backend_logging(&secrets, Awake::none(), |_| {});
                    let other = request(&item.join("item"), "alpha", true, false);
                    let events = upload(&mac, &log, other).await;
                    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
                    if !is_listed {
                        let client = client_of(&mac).await;
                        library::delete_manifest(&client, "alpha.zip")
                            .await
                            .unwrap();
                    }
                    if cancel {
                        slot.get().unwrap().cancel_transfer(&id);
                    }
                }
            }
        });
        slot.set(backend.clone()).ok();
        let mine = source(Kind::Folder, 1);
        let events = upload(
            &backend,
            &log,
            request(&mine.path().join("item"), "alpha", true, false),
        )
        .await;
        let last = events.last().unwrap();
        if cancel {
            assert_eq!(last.step, Step::Cancelled, "{last:?}");
        } else {
            assert_eq!(last.error.as_deref(), Some("name exists"), "{last:?}");
        }
        if !is_listed {
            let client = client_of(&backend).await;
            assert!(library::exists(&client, "alpha.zip").await.unwrap());
            backend.shutdown();
            continue;
        }
        assert_eq!(listed(&backend).await, ["alpha.zip"]);
        let (last, destination) = downloaded(&backend, &log, "alpha.zip").await;
        assert_eq!(last.step, Step::Done, "{last:?}");
        let (last, _) = unpacked(&backend, &log, &destination.path().join("alpha.zip")).await;
        assert_eq!(last.step, Step::Done);
        assert_same_tree(
            &theirs.path().join("item"),
            &destination.path().join("alpha"),
        );
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_that_fails_over_a_name_that_is_listed_by_then_leaves_its_data_there() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    for cancel in [false, true] {
        let name = if cancel { "alpha" } else { "beta" };
        let slot: Arc<OnceLock<Backend>> = Arc::default();
        // The data is up, and another Mac lists an archive under the name before this one does.
        let (backend, log) = at_step(&secrets, Step::Verifying, {
            let (client, slot) = (client.clone(), slot.clone());
            move |id| {
                let (client, slot) = (client.clone(), slot.clone());
                async move {
                    library::write(
                        &client,
                        name,
                        &crate::common::manifest_of(name, Kind::File, 1),
                    )
                    .await
                    .unwrap();
                    if cancel {
                        slot.get().unwrap().cancel_transfer(&id);
                    }
                }
            }
        });
        slot.set(backend.clone()).ok();
        let content = source(Kind::File, 1);
        let item = content.path().join("item");
        let events = upload(&backend, &log, request(&item, name, false, false)).await;
        let last = events.last().unwrap();
        let ending = if cancel {
            Step::Cancelled
        } else {
            Step::Failed
        };
        assert_eq!(last.step, ending, "{last:?}");
        if !cancel {
            let error = last.error.as_ref().unwrap();
            assert!(error.contains("upload that archive again"), "{error}");
        }
        assert_whole(&backend, &content, name, Kind::File).await;
        let kept = library::read(&client, name).await.unwrap().unwrap();
        assert_eq!(kept.size, 1, "the other Mac's record stays");
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_that_ends_after_another_mac_published_the_name_removes_nothing() {
    for (cancel, is_listed) in [(false, true), (true, true), (true, false)] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let (mine, theirs) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
        archived(&first, &first_log, &mine, "alpha").await;
        let slot: Arc<OnceLock<Backend>> = Arc::default();
        let (backend, log) = at_step(&secrets, Step::Downloading, {
            let (secrets, slot) = (secrets.clone(), slot.clone());
            let item = theirs.path().join("item");
            move |id| {
                let (secrets, slot, item) = (secrets.clone(), slot.clone(), item.clone());
                async move {
                    let (mac, log) = backend_logging(&secrets, Awake::none(), |_| {});
                    // An upload is refused under the twin of a name that is listed, so the zip comes to its name by a rename.
                    upload(&mac, &log, request(&item, "theirs", true, false)).await;
                    renamed(&mac, &log, "theirs.zip", "alpha.zip").await;
                    if !is_listed {
                        let client = client_of(&mac).await;
                        library::delete_manifest(&client, "alpha.zip")
                            .await
                            .unwrap();
                    }
                    if cancel {
                        slot.get().unwrap().cancel_transfer(&id);
                    }
                }
            }
        });
        slot.set(backend.clone()).ok();
        let id = backend.start_convert("alpha".into()).await.unwrap();
        let last = ended(&log, &id).await.last().unwrap().clone();
        let ending = if cancel {
            Step::Cancelled
        } else {
            Step::Failed
        };
        assert_eq!(last.step, ending, "{last:?}");
        if !is_listed {
            let client = client_of(&first).await;
            assert!(library::exists(&client, "alpha.zip").await.unwrap());
            backend.shutdown();
            continue;
        }
        assert_eq!(listed(&first).await, ["alpha", "alpha.zip"]);
        assert_whole(&first, &mine, "alpha", Kind::Folder).await;
        let (last, _destination) = downloaded(&first, &first_log, "alpha.zip").await;
        assert_eq!(last.step, Step::Done, "{last:?}");
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_upload_of_a_file_removes_nothing_that_it_did_not_store() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let dir = TempDir::new().unwrap();
    let item = dir.path().join("item");
    std::fs::write(&item, noise(4_000_000, 7)).unwrap();
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    let slow = client_of(&backend).await;
    let limit = async |rate: &str| {
        slow.call("core/bwlimit", json!({ "rate": rate }))
            .await
            .unwrap();
    };
    limit("1M").await;
    let id = backend
        .start_upload(request(&item, "alpha", false, false))
        .await
        .unwrap();
    for _ in 0..500 {
        let sending = log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.step == Step::Uploading && event.bytes > 0);
        if sending {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The other Mac's object is stored, and it is verifying it: nothing is listed yet.
    client
        .upload_file("vault:", "", "alpha", noise(30_000, 1))
        .await
        .unwrap();
    backend.cancel_transfer(&id);
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Cancelled);
    limit("off").await;
    assert_eq!(
        client.get_file("vault:", "alpha").await.unwrap(),
        Some(noise(30_000, 1))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_upload_removes_what_it_stored_and_not_what_took_its_place() {
    for kind in [Kind::File, Kind::Folder] {
        for replaced in [false, true] {
            let harness = S3Harness::start(false).await;
            let (first, _, secrets) = started(&harness).await;
            let client = client_of(&first).await;
            let slot: Arc<OnceLock<Backend>> = Arc::default();
            let (backend, log) = at_step(&secrets, Step::Verifying, {
                let (client, slot) = (client.clone(), slot.clone());
                move |id| {
                    let (client, slot) = (client.clone(), slot.clone());
                    async move {
                        if replaced {
                            let (fs, name) = match kind {
                                Kind::File => ("vault:", "alpha"),
                                Kind::Folder => ("vault:alpha", "theirs.bin"),
                            };
                            client
                                .upload_file(fs, "", name, noise(30_000, 9))
                                .await
                                .unwrap();
                        }
                        slot.get().unwrap().cancel_transfer(&id);
                    }
                }
            });
            slot.set(backend.clone()).ok();
            let content = source(kind, 1);
            let item = content.path().join("item");
            let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
            assert_eq!(events.last().unwrap().step, Step::Cancelled);
            let left = stored_as(&client, "alpha").await;
            let case = format!("{kind:?} {replaced}: {left:?}");
            assert_eq!(left.is_empty(), !replaced, "{case}");
            if replaced {
                let theirs = match kind {
                    Kind::File => ("alpha".to_string(), 30_000),
                    Kind::Folder => ("alpha/theirs.bin".to_string(), 30_000),
                };
                assert!(left.contains(&theirs), "{case}");
            }
            backend.shutdown();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_whose_data_went_away_while_it_was_verified_is_not_listed() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (first, _, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        // Between the comparison and the listing there is no event to wait for, so the object goes while the hash is taken,
        // and the check is answered by what is there: nothing.
        let (backend, log) = at_step(&secrets, Step::Verifying, {
            let client = client.clone();
            move |_| {
                let client = client.clone();
                async move {
                    library::remove_data(&client, "alpha", Some(kind))
                        .await
                        .unwrap();
                }
            }
        });
        let content = source(kind, 1);
        let item = content.path().join("item");
        let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
        assert_eq!(events.last().unwrap().step, Step::Failed, "{kind:?}");
        assert!(listed(&first).await.is_empty());
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_whose_object_was_replaced_while_it_was_verified_is_not_listed() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::File, 1);
    // The same content stored again at another time, so that every comparison agrees and only the object is another one.
    let again = source(Kind::File, 1);
    let yesterday = std::time::SystemTime::now() - Duration::from_secs(86_400);
    std::fs::File::options()
        .write(true)
        .open(again.path().join("item"))
        .unwrap()
        .set_modified(yesterday)
        .unwrap();
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let (client, again) = (client.clone(), again.path().to_path_buf());
        move |_| {
            let (client, again) = (client.clone(), again.clone());
            async move {
                library::remove_data(&client, "alpha", Some(Kind::File))
                    .await
                    .unwrap();
                let copy = json!({ "srcFs": again, "srcRemote": "item", "dstFs": "vault:", "dstRemote": "alpha" });
                client.call("operations/copyfile", copy).await.unwrap();
            }
        }
    });
    let item = content.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    let error = last.error.as_ref().unwrap();
    assert!(error.contains("changed while it was verified"), "{error}");
    assert!(listed(&first).await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_is_cancelled_removes_nothing_even_when_the_storage_hides_the_record() {
    for kind in [Kind::File, Kind::Folder] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        archived(&first, &first_log, &source(kind, 7), "alpha").await;
        let slot: Arc<OnceLock<Backend>> = Arc::default();
        let (backend, log) = at_step(&secrets, Step::Verifying, {
            let (client, slot) = (client.clone(), slot.clone());
            move |id| {
                let (client, slot) = (client.clone(), slot.clone());
                async move {
                    library::delete_manifest(&client, "alpha").await.unwrap();
                    slot.get().unwrap().cancel_transfer(&id);
                }
            }
        });
        slot.set(backend.clone()).ok();
        let content = source(kind, 1);
        let item = content.path().join("item");
        let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
        assert_eq!(events.last().unwrap().step, Step::Cancelled);
        assert!(
            !stored_as(&client, "alpha").await.is_empty(),
            "{kind:?}: it may be all there is of the archive"
        );
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_replacement_of_another_kind_keeps_the_old_data() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    let newer = source(Kind::File, 7);
    let item = newer.path().join("item");
    let (backend, log) = at_step(&secrets, Step::Uploading, {
        let item = item.clone();
        move |_| {
            // The source disappears, as when a disk is unplugged, right as the upload begins.
            std::fs::remove_file(&item).unwrap();
            async {}
        }
    });
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    assert_eq!(events.last().unwrap().step, Step::Failed, "{events:?}");
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    assert_eq!(listed(&first).await, ["alpha"]);
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_folder_replacement_keeps_the_old_data() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    let newer = source(Kind::Folder, 7);
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let slot = slot.clone();
        move |id| {
            slot.get().unwrap().cancel_transfer(&id);
            async {}
        }
    });
    slot.set(backend.clone()).ok();
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    assert_eq!(events.last().unwrap().step, Step::Cancelled, "{events:?}");
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    assert_eq!(listed(&first).await, ["alpha"]);
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn replacing_nothing_keeps_the_archive_that_another_mac_listed_meanwhile() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let theirs = source(Kind::Folder, 9);
    let first = Arc::new(first);
    // The owner confirmed a replacement that was gone by then, and another Mac lists the name while this one starts.
    let (backend, log) = at_step(&secrets, Step::Uploading, {
        let (first, first_log) = (first.clone(), first_log.clone());
        let item = theirs.path().join("item");
        move |_| {
            let (first, first_log, item) = (first.clone(), first_log.clone(), item.clone());
            async move {
                let events = upload(&first, &first_log, request(&item, "poze", false, false)).await;
                assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
            }
        }
    });
    let ours = source(Kind::Folder, 1);
    let item = ours.path().join("item");
    let events = upload(&backend, &log, request(&item, "poze", false, true)).await;
    let last = events.last().unwrap();
    assert_eq!(
        (last.step, last.error.as_deref()),
        (Step::Failed, Some("name exists"))
    );
    assert_whole(&first, &theirs, "poze", Kind::Folder).await;
    assert_eq!(listed(&first).await, ["poze"]);
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_cancelled_while_it_is_sent_keeps_the_old_data_and_leaves_no_working_name() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    let newer = TempDir::new().unwrap();
    std::fs::create_dir(newer.path().join("item")).unwrap();
    std::fs::write(newer.path().join("item/big.bin"), noise(4_000_000, 3)).unwrap();
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    let slow = client_of(&backend).await;
    let limit = async |rate: &str| {
        slow.call("core/bwlimit", json!({ "rate": rate }))
            .await
            .unwrap();
    };
    limit("1M").await;
    let item = newer.path().join("item");
    let id = backend
        .start_upload(request(&item, "alpha", false, true))
        .await
        .unwrap();
    for _ in 0..500 {
        let sending = log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.step == Step::Uploading && event.bytes > 0);
        if sending {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    backend.cancel_transfer(&id);
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Cancelled);
    limit("off").await;
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    assert_eq!(listed(&first).await, ["alpha"]);
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_fails_its_check_keeps_the_old_data_and_leaves_no_working_name() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    // The source changes after it was copied: the stored copy no longer matches it.
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let item = item.clone();
        move |_| {
            std::fs::write(item.join("a.bin"), noise(30_000, 99)).unwrap();
            async {}
        }
    });
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    assert_eq!(listed(&first).await, ["alpha"]);
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_and_a_file_replace_each_other_and_a_cancelled_one_keeps_the_old_archive() {
    for (before, after) in [(Kind::Folder, Kind::File), (Kind::File, Kind::Folder)] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let client = client_of(&first).await;
        let old = source(before, 1);
        archived(&first, &first_log, &old, "alpha").await;
        let newer = source(after, 7);
        let item = newer.path().join("item");

        let slot: Arc<OnceLock<Backend>> = Arc::default();
        let (backend, log) = at_step(&secrets, Step::Verifying, {
            let slot = slot.clone();
            move |id| {
                slot.get().unwrap().cancel_transfer(&id);
                async {}
            }
        });
        slot.set(backend.clone()).ok();
        let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
        assert_eq!(events.last().unwrap().step, Step::Cancelled, "{before:?}");
        assert_whole(&first, &old, "alpha", before).await;
        assert_eq!(listed(&first).await, ["alpha"]);
        assert!(stored_as(&client, "alpha-replacement").await.is_empty());
        backend.shutdown();

        let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
        let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
        let case = format!("{before:?} to {after:?}: {events:?}");
        assert_eq!(events.last().unwrap().step, Step::Done, "{case}");
        assert!(
            events.iter().any(|event| event.step == Step::Moving),
            "{case}"
        );
        assert_whole(&first, &newer, "alpha", after).await;
        assert_eq!(listed(&first).await, ["alpha"]);
        let kept = library::read(&client, "alpha").await.unwrap().unwrap();
        assert_eq!(kept.kind, after, "{case}");
        let left = stored_as(&client, "alpha").await;
        assert_eq!(
            left.iter().any(|(path, _)| path == "alpha"),
            after == Kind::File
        );
        assert_eq!(left.len() == 1, after == Kind::File, "{left:?}");
        assert!(stored_as(&client, "alpha-replacement").await.is_empty());
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_cancelled_once_it_is_listed_and_before_the_old_archive_goes_keeps_the_old_one()
 {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    // The vault's file that holds the record of the working name, which is written when the new archive is listed.
    let before = files_under(&harness.create_bucket("shelf"));
    library::write(
        &client,
        "alpha-replacement",
        &crate::common::manifest_of("alpha-replacement", Kind::Folder, 1),
    )
    .await
    .unwrap();
    let record = files_under(&harness.create_bucket("shelf"))
        .into_iter()
        .find(|path| !before.contains(path))
        .unwrap();
    let record = record.file_name().unwrap().to_string_lossy().into_owned();
    library::delete_manifest(&client, "alpha-replacement")
        .await
        .unwrap();
    // The owner cancels at the moment the record is written: nothing is left to look at but the exchange itself.
    let slot: Arc<OnceLock<(Backend, String)>> = Arc::default();
    let address = proxied(&harness.address, {
        let slot = slot.clone();
        move |part| {
            let part = String::from_utf8_lossy(part);
            let line = part.lines().next().unwrap_or_default();
            if line.starts_with("PUT ") && line.contains(&record) {
                let (backend, id) = slot.get().unwrap();
                backend.cancel_transfer(id);
            }
            Duration::ZERO
        }
    });
    secrets
        .update_storage(|storage| storage.connection.address = address)
        .unwrap();
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    let id = backend
        .start_upload(request(&item, "alpha", false, true))
        .await
        .unwrap();
    slot.set((backend.clone(), id.clone())).ok();
    let events = ended(&log, &id).await;
    assert_eq!(events.last().unwrap().step, Step::Cancelled, "{events:?}");
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    assert_eq!(listed(&first).await, ["alpha"]);
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_made_while_a_replacement_is_being_renamed_leaves_the_rename_alone() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    // The window lists the archives every so often, and the exchange's rename has its record there by then.
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let (backend, log) = at_step(&secrets, Step::Moving, {
        let slot = slot.clone();
        move |_| {
            let backend = slot.get().unwrap().clone();
            async move {
                backend.list_archives().await.unwrap();
            }
        }
    });
    slot.set(backend.clone()).ok();
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_whole(&first, &newer, "alpha", Kind::Folder).await;
    assert_eq!(listed(&first).await, ["alpha"]);
    assert!(rename::list_pending(&client).await.unwrap().is_empty());
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_cannot_remove_the_old_data_leaves_the_old_archive_unlisted_and_the_new_one_listed()
 {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    // The first removal is the old record's, which the exchange makes first; the storage refuses every one after it.
    let removals = Arc::new(AtomicUsize::new(0));
    let address = refusing(&harness.address, {
        let removals = removals.clone();
        move |part| {
            let part = String::from_utf8_lossy(part);
            let line = part.lines().next().unwrap_or_default();
            let removal = line.starts_with("DELETE ")
                || (line.starts_with("POST ") && line.contains("delete"));
            removal && removals.fetch_add(1, Ordering::SeqCst) >= 1
        }
    });
    secrets
        .update_storage(|storage| storage.connection.address = address)
        .unwrap();
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    assert_eq!(events.last().unwrap().step, Step::Failed, "{events:?}");
    // Not the old name with part of its data: the new archive, whole, under the working name.
    assert_eq!(listed(&first).await, ["alpha-replacement"]);
    assert_whole(&first, &newer, "alpha-replacement", Kind::Folder).await;
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_another_mac_removed_before_the_exchange_leaves_the_old_archive_alone() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    archived(&first, &first_log, &old, "alpha").await;
    let before = files_under(&harness.create_bucket("shelf"));
    library::write(
        &client,
        "alpha-replacement",
        &crate::common::manifest_of("alpha-replacement", Kind::Folder, 1),
    )
    .await
    .unwrap();
    let record = files_under(&harness.create_bucket("shelf"))
        .into_iter()
        .find(|path| !before.contains(path))
        .unwrap();
    let record = record.file_name().unwrap().to_string_lossy().into_owned();
    library::delete_manifest(&client, "alpha-replacement")
        .await
        .unwrap();
    // Once the record is written it is read twice: when the upload ends and when the exchange asks again. Between them another Mac
    // removes the new archive.
    let (written, reads) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let handle = tokio::runtime::Handle::current();
    let address = proxied(&harness.address, {
        let (client, written, reads) = (client.clone(), written.clone(), reads.clone());
        move |part| {
            let part = String::from_utf8_lossy(part);
            let line = part.lines().next().unwrap_or_default();
            if line.contains(&record) {
                if line.starts_with("PUT ") {
                    written.store(true, Ordering::SeqCst);
                } else if line.starts_with("GET ")
                    && written.load(Ordering::SeqCst)
                    && reads.fetch_add(1, Ordering::SeqCst) == 1
                {
                    handle
                        .block_on(library::delete_manifest(&client, "alpha-replacement"))
                        .unwrap();
                }
            }
            Duration::ZERO
        }
    });
    secrets
        .update_storage(|storage| storage.connection.address = address)
        .unwrap();
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    let error = last.error.as_ref().unwrap();
    assert!(
        error.contains("removed or changed by another Mac"),
        "{error}"
    );
    assert_eq!(listed(&first).await, ["alpha"]);
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_killed_in_the_middle_of_the_exchange_leaves_the_new_archive_listed_and_whole()
 {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    archived(&first, &first_log, &source(Kind::Folder, 1), "alpha").await;
    // The old record is gone and the rename has begun when the app is stopped.
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let (backend, log) = at_step(&secrets, Step::Moving, {
        let slot = slot.clone();
        move |_| {
            slot.get().unwrap().shutdown();
            async {}
        }
    });
    slot.set(backend.clone()).ok();
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    upload(&backend, &log, request(&item, "alpha", false, true)).await;

    let (relaunched, _) = backend_logging(&secrets, Awake::none(), |_| {});
    assert_eq!(listed(&relaunched).await, ["alpha-replacement"]);
    assert_whole(&relaunched, &newer, "alpha-replacement", Kind::Folder).await;
    // Its rename is not abandoned until its owner has been silent for a while.
    let mut pending = rename::list_pending(&client).await.unwrap();
    assert_eq!(pending.len(), 1);
    let mut silent = serde_json::to_value(pending.remove(0)).unwrap();
    silent["heartbeat"] = json!("2026-01-01T00:00:00Z");
    put_rename(&client, &silent).await;
    for _ in 0..2 {
        assert_eq!(listed(&relaunched).await, ["alpha"]);
        assert_whole(&relaunched, &newer, "alpha", Kind::Folder).await;
        assert!(rename::list_pending(&client).await.unwrap().is_empty());
        assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    }
    relaunched.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_gives_way_to_a_rename_that_names_the_archive_before_the_exchange() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    let archive = archived(&first, &first_log, &old, "alpha").await;
    let theirs = running_elsewhere(&archive);
    // The other Mac begins to rename it while the new one is verified.
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let client = client.clone();
        move |_| {
            let (client, theirs) = (client.clone(), theirs.clone());
            async move { put_rename(&client, &theirs).await }
        }
    });
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    let error = last.error.as_ref().unwrap();
    assert!(error.contains("changed or is being renamed"), "{error}");
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    assert_eq!(
        library::read(&client, "alpha").await.unwrap().unwrap(),
        archive
    );
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    assert!(
        !library::has_manifest(&client, "alpha-replacement")
            .await
            .unwrap()
    );
    assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_gives_way_to_an_archive_that_another_mac_listed_in_the_meantime() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let old = source(Kind::Folder, 1);
    let archive = archived(&first, &first_log, &old, "alpha").await;
    // Another Mac replaced the archive while the new one was verified.
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let (client, size) = (client.clone(), archive.size + 1);
        move |_| {
            let client = client.clone();
            async move {
                library::write(
                    &client,
                    "alpha",
                    &crate::common::manifest_of("alpha", Kind::Folder, size),
                )
                .await
                .unwrap();
            }
        }
    });
    let newer = source(Kind::Folder, 7);
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    let error = last.error.as_ref().unwrap();
    assert!(error.contains("changed or is being renamed"), "{error}");
    let kept = library::read(&client, "alpha").await.unwrap().unwrap();
    assert_eq!(kept.size, archive.size + 1, "the other Mac's record stays");
    assert_whole(&first, &old, "alpha", Kind::Folder).await;
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    assert!(
        !library::has_manifest(&client, "alpha-replacement")
            .await
            .unwrap()
    );
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_has_the_size_and_the_time_of_the_old_archive_replaces_it() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let (old, newer) = (source(Kind::File, 1), source(Kind::File, 7));
    // As large as each other and made in the same instant: rclone takes such files for one and copies nothing over the other.
    let then = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for dir in [&old, &newer] {
        std::fs::File::options()
            .write(true)
            .open(dir.path().join("item"))
            .unwrap()
            .set_modified(then)
            .unwrap();
    }
    archived(&first, &first_log, &old, "alpha").await;
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
    assert_whole(&first, &newer, "alpha", Kind::File).await;
    assert_eq!(listed(&first).await, ["alpha"]);
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_is_stored_under_a_working_name_that_nothing_and_no_twin_has() {
    for taken in ["alpha-replacement", "alpha-replacement.zip"] {
        let harness = S3Harness::start(false).await;
        let (first, first_log, secrets) = started(&harness).await;
        let (old, theirs) = (source(Kind::File, 1), source(Kind::File, 3));
        archived(&first, &first_log, &old, "alpha").await;
        archived(&first, &first_log, &theirs, taken).await;
        // What is listed when the new archive is about to take the name: it is stored under the working name still.
        let seen: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let (backend, log) = at_step(&secrets, Step::Moving, {
            let (first, seen) = (first.clone(), seen.clone());
            move |_| {
                let (first, seen) = (first.clone(), seen.clone());
                async move { *seen.lock().unwrap() = listed(&first).await }
            }
        });
        let newer = source(Kind::File, 7);
        let item = newer.path().join("item");
        let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
        assert_eq!(
            events.last().unwrap().step,
            Step::Done,
            "{taken}: {events:?}"
        );
        let mut expected = vec!["alpha-replacement-2".to_string(), taken.to_string()];
        expected.sort();
        assert_eq!(*seen.lock().unwrap(), expected, "{taken}");
        assert_whole(&first, &newer, "alpha", Kind::File).await;
        assert_whole(&first, &theirs, taken, Kind::File).await;
        let mut now = vec!["alpha".to_string(), taken.to_string()];
        now.sort();
        assert_eq!(listed(&first).await, now, "{taken}");
        backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_does_not_take_the_working_name_of_an_upload_that_waits_for_it() {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    archived(&first, &first_log, &source(Kind::File, 1), "alpha").await;
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    let slow = client_of(&backend).await;
    slow.call("core/bwlimit", json!({ "rate": "1M" }))
        .await
        .unwrap();
    let big = TempDir::new().unwrap();
    std::fs::write(big.path().join("item"), noise(1_500_000, 5)).unwrap();
    let (newer, waiting) = (source(Kind::File, 7), source(Kind::File, 3));
    let (blocker, newer_item, waiting_item) = (
        big.path().join("item"),
        newer.path().join("item"),
        waiting.path().join("item"),
    );
    // Nothing is listed under that name while the replacement waits for its turn, and another upload takes the name then.
    let queue = async |item: &std::path::Path, name: &str, replace: bool| {
        backend
            .start_upload(request(item, name, false, replace))
            .await
            .unwrap()
    };
    let ids = [
        queue(&blocker, "blocker", false).await,
        queue(&newer_item, "alpha", true).await,
        queue(&blocker, "later", false).await,
        queue(&waiting_item, "alpha-replacement", false).await,
    ];
    // The replacement is over and the name is still the waiting upload's.
    ended(&log, &ids[1]).await;
    assert_eq!(
        backend
            .start_upload(request(&waiting_item, "alpha-replacement", false, false))
            .await
            .unwrap_err(),
        "name exists"
    );
    for id in &ids {
        let events = ended(&log, id).await;
        assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
    }
    assert_whole(&first, &newer, "alpha", Kind::File).await;
    assert_whole(&first, &waiting, "alpha-replacement", Kind::File).await;
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ds_store_written_during_an_upload_does_not_fail_it() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let content = source(Kind::Folder, 1);
    let late = content.path().join("item/.DS_Store");
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        move |_| {
            std::fs::write(&late, noise(6_148, 5)).unwrap();
            async {}
        }
    });
    let item = content.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
    assert_eq!(events.last().unwrap().step, Step::Done, "{events:?}");
    assert_eq!(listed(&first).await, ["alpha"]);
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_macs_own_files_that_appear_change_or_go_do_not_fail_an_upload_and_it_comes_back_as_it_was()
 {
    for name in [".DS_Store", "._x"] {
        for when in ["from the start", "added", "changed", "deleted"] {
            let case = format!("{name} {when}");
            let harness = S3Harness::start(false).await;
            let (first, first_log, secrets) = started(&harness).await;
            let content = source(Kind::Folder, 1);
            let item = content.path().join("item");
            let own = item.join(name);
            if when != "added" {
                std::fs::write(&own, noise(6_148, 5)).unwrap();
            }
            // After the copy, as Finder does it, and before the stored copy is looked at.
            let (backend, log) = at_step(&secrets, Step::Verifying, {
                move |_| {
                    match when {
                        "added" | "changed" => std::fs::write(&own, noise(9_000, 6)).unwrap(),
                        "deleted" => std::fs::remove_file(&own).unwrap(),
                        _ => {}
                    }
                    async {}
                }
            });
            let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
            assert_eq!(
                events.last().unwrap().step,
                Step::Done,
                "{case}: {events:?}"
            );
            backend.shutdown();

            // What a download brings back is what the manifest says, the way a download and a conversion compare it.
            let manifest = library::read(&client_of(&first).await, "alpha")
                .await
                .unwrap()
                .unwrap();
            let (last, _kept) = downloaded(&first, &first_log, "alpha").await;
            assert_eq!(last.step, Step::Done, "{case}: {last:?}");
            let saved = std::path::PathBuf::from(last.saved_to.unwrap());
            for exactly in [false, true] {
                let compared = digest::matches(&saved, &manifest, exactly, &Arc::default()).await;
                assert_eq!(compared, Ok(Some(true)), "{case} exactly {exactly}");
            }
            // To a zip and back to a folder: the second unpacks into the conversion's own folder.
            for converted in ["alpha", "alpha.zip"] {
                let id = first.start_convert(converted.into()).await.unwrap();
                let last = ended(&first_log, &id).await.last().unwrap().clone();
                assert_eq!(last.step, Step::Done, "{case} {converted}: {last:?}");
            }
            assert_eq!(listed(&first).await, ["alpha"], "{case}");
            first.shutdown();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_not_the_macs_and_changes_during_an_upload_still_fails_it() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let content = source(Kind::Folder, 1);
    let item = content.path().join("item");
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let changing = item.join("a.bin");
        move |_| {
            std::fs::write(&changing, noise(30_000, 99)).unwrap();
            async {}
        }
    });
    let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Failed, "{last:?}");
    assert!(listed(&first).await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_folder_upload_leaves_nothing_though_a_file_changed_meanwhile() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::Folder, 1);
    let grown = content.path().join("item/1.txt");
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let slot = slot.clone();
        move |id| {
            std::fs::write(&grown, noise(5_000, 2)).unwrap();
            slot.get().unwrap().cancel_transfer(&id);
            async {}
        }
    });
    slot.set(backend.clone()).ok();
    let item = content.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, false)).await;
    assert_eq!(events.last().unwrap().step, Step::Cancelled);
    assert!(stored_as(&client, "alpha").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_gives_way_to_a_rename_that_began_after_it_was_queued() {
    // Found before the first byte, and found when it was about to be listed or cleaned up.
    for step in [Step::Uploading, Step::Verifying] {
        for (name, replace, cancel) in [
            ("beta", false, false),
            ("beta", false, true),
            ("alpha", true, false),
            ("alpha", true, true),
        ] {
            let harness = S3Harness::start(false).await;
            let (first, first_log, secrets) = started(&harness).await;
            let client = client_of(&first).await;
            let older = source(Kind::Folder, 1);
            let archive = archived(&first, &first_log, &older, "alpha").await;
            let slot: Arc<OnceLock<Backend>> = Arc::default();
            let (backend, log) = at_step(&secrets, step, {
                let (client, slot) = (client.clone(), slot.clone());
                let theirs = running_elsewhere(&archive);
                move |id| {
                    let (client, slot, theirs) = (client.clone(), slot.clone(), theirs.clone());
                    async move {
                        put_rename(&client, &theirs).await;
                        if cancel {
                            slot.get().unwrap().cancel_transfer(&id);
                        }
                    }
                }
            });
            slot.set(backend.clone()).ok();
            let newer = source(Kind::Folder, 1);
            std::fs::write(newer.path().join("item/a.bin"), noise(30_000, 9)).unwrap();
            let item = newer.path().join("item");
            let before = stored_as(&client, name).await;
            let events = upload(&backend, &log, request(&item, name, false, replace)).await;
            let last = events.last().unwrap();
            let case = format!("{step:?} {name} {cancel}: {last:?}");
            assert!(
                [Step::Failed, Step::Cancelled].contains(&last.step),
                "{case}"
            );
            if step == Step::Uploading {
                assert_eq!(stored_as(&client, name).await, before, "{case}");
                assert_whole(&first, &older, "alpha", Kind::Folder).await;
            } else {
                // What is there may be all that the rename has left of its archive, so nothing is taken away.
                assert!(!stored_as(&client, name).await.is_empty(), "{case}");
            }
            // The record of the archive is the one that the rename moves.
            let recorded = library::read(&client, "alpha").await.unwrap().unwrap();
            assert_eq!(recorded, archive, "{case}");
            assert_eq!(
                library::read(&client, "beta").await.unwrap(),
                None,
                "{case}"
            );
            assert_eq!(rename::list_pending(&client).await.unwrap().len(), 1);
            backend.shutdown();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_is_asked_for_among_the_renames_first_and_among_the_archives_last() {
    // A rename lists its archive and then removes its record: asked the other way round, one that ends in between is seen by neither
    // question, and its archive is written over or cleaned away.
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let before = files_under(&harness.create_bucket("shelf"));
    library::write(
        &client,
        "beta",
        &crate::common::manifest_of("beta", Kind::Folder, 1),
    )
    .await
    .unwrap();
    let record = files_under(&harness.create_bucket("shelf"))
        .into_iter()
        .find(|path| !before.contains(path))
        .unwrap();
    library::delete_manifest(&client, "beta").await.unwrap();
    let record = record.file_name().unwrap().to_string_lossy().into_owned();
    let asked: Arc<std::sync::Mutex<Vec<&str>>> = Arc::default();
    let address = proxied(&harness.address, {
        let asked = asked.clone();
        move |part| {
            let part = String::from_utf8_lossy(part);
            let line = part.lines().next().unwrap_or_default();
            if line.starts_with("HEAD ") && line.contains(&record) {
                asked.lock().unwrap().push("archive");
            } else if line.starts_with("GET ") && line.contains("prefix=") {
                asked.lock().unwrap().push("renames");
            }
            Duration::ZERO
        }
    });
    secrets
        .update_storage(|storage| storage.connection.address = address)
        .unwrap();
    let (backend, _) = backend_logging(&secrets, Awake::none(), |_| {});
    client_of(&backend).await;
    asked.lock().unwrap().clear();
    assert_eq!(store::is_free(&backend, "beta").await, Ok(true));
    let seen = asked.lock().unwrap().clone();
    let at = |what| seen.iter().position(|asked| *asked == what);
    let (renames, archive) = (at("renames").unwrap(), at("archive").unwrap());
    assert!(renames < archive, "{seen:?}");

    let listed_beta = crate::common::manifest_of("beta", Kind::Folder, 1);
    library::write(&client, "beta", &listed_beta).await.unwrap();
    assert_eq!(store::is_free(&backend, "beta").await, Ok(false));
    let mut theirs = rename_record("alpha", "beta", "forward", &listed_beta);
    theirs["heartbeat"] = json!(now());
    put_rename(&client, &theirs).await;
    assert!(store::is_free(&backend, "beta").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_of_an_archive_that_another_mac_renamed_meanwhile_ends_beside_the_renamed_one()
 {
    let harness = S3Harness::start(false).await;
    let (first, first_log, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let (old, newer) = (source(Kind::Folder, 1), source(Kind::Folder, 7));
    archived(&first, &first_log, &old, "alpha").await;
    // The other Mac renames it, and ends the rename, while the new one is verified.
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let (first, first_log) = (first.clone(), first_log.clone());
        move |_| {
            let (first, first_log) = (first.clone(), first_log.clone());
            async move { renamed(&first, &first_log, "alpha", "beta").await }
        }
    });
    let item = newer.path().join("item");
    let events = upload(&backend, &log, request(&item, "alpha", false, true)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Done, "{last:?}");
    assert_eq!(listed(&first).await, ["alpha", "beta"]);
    assert_whole(&first, &newer, "alpha", Kind::Folder).await;
    assert_whole(&first, &old, "beta", Kind::Folder).await;
    assert!(rename::list_pending(&client).await.unwrap().is_empty());
    assert!(stored_as(&client, "alpha-replacement").await.is_empty());
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn quitting_waits_for_the_cleanup_of_a_cancelled_folder_upload_however_slow_the_storage_is() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("item");
    std::fs::create_dir(&folder).unwrap();
    for number in 0..10 {
        std::fs::write(folder.join(format!("{number}.bin")), noise(2_000, number)).unwrap();
    }
    std::fs::write(folder.join("zz-big.bin"), noise(6_000_000, 99)).unwrap();
    // Once the owner quits, the storage takes longer to list what the upload stored than the patience quitting has.
    let slow = Arc::new(AtomicBool::new(false));
    let address = proxied(&harness.address, {
        let slow = slow.clone();
        move |part| {
            let part = String::from_utf8_lossy(part);
            let line = part.lines().next().unwrap_or_default();
            let lists = line.starts_with("GET ") && line.contains("prefix=");
            if lists && slow.swap(false, Ordering::SeqCst) {
                return Duration::from_secs(3);
            }
            Duration::ZERO
        }
    });
    secrets
        .update_storage(|storage| storage.connection.address = address)
        .unwrap();
    let (backend, log) = backend_logging(&secrets, Awake::none(), |_| {});
    client_of(&backend)
        .await
        .call("core/bwlimit", json!({ "rate": "1M" }))
        .await
        .unwrap();
    let id = backend
        .start_upload(request(&folder, "alpha", false, false))
        .await
        .unwrap();
    for _ in 0..500 {
        if !stored_as(&client, "alpha").await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!stored_as(&client, "alpha").await.is_empty());

    slow.store(true, Ordering::SeqCst);
    backend
        .cancel_all(Duration::from_secs(1), Duration::from_secs(60))
        .await;
    // The app exits right after, and stops its rclone; the final event follows the end of the transfer by a moment.
    backend.shutdown();
    let events = ended(&log, &id).await;

    assert_eq!(stored_as(&client, "alpha").await, []);
    assert_eq!(events.last().unwrap().step, Step::Cancelled);
}

/// A backend whose upload of `alpha` is held for `held` right after its copy ended, when the Mac quits with these patiences; returns
/// the quit, which ends with how long it took.
async fn quit_while_held_before_the_cleanup(
    secrets: &rckeep_lib::secrets::Secrets,
    folder: &std::path::Path,
    held: Duration,
    patience: (Duration, Duration),
) -> (
    Backend,
    crate::common::Log,
    String,
    tokio::task::JoinHandle<Duration>,
) {
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let quit: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<Duration>>>> = Arc::default();
    // The copy has ended and the owner quits: the upload is cancelled and has not begun to remove what it stored.
    let (backend, log) = at_step(secrets, Step::Verifying, {
        let (slot, quit) = (slot.clone(), quit.clone());
        move |_| {
            let (slot, quit) = (slot.clone(), quit.clone());
            async move {
                let backend = slot.get().unwrap().clone();
                *quit.lock().unwrap() = Some(tokio::spawn(async move {
                    let began = std::time::Instant::now();
                    backend.cancel_all(patience.0, patience.1).await;
                    began.elapsed()
                }));
                tokio::time::sleep(held).await;
            }
        }
    });
    slot.set(backend.clone()).ok();
    let id = backend
        .start_upload(request(folder, "alpha", false, false))
        .await
        .unwrap();
    let quitting = loop {
        if let Some(handle) = quit.lock().unwrap().take() {
            break handle;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    (backend, log, id, quitting)
}

#[tokio::test(flavor = "multi_thread")]
async fn quitting_waits_for_an_upload_cancelled_before_its_cleanup_begins_to_end() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let content = source(Kind::Folder, 3);
    let folder = content.path().join("item");
    // The copy took a while to stop, longer than the patience: the cleanup has not begun when the patience ends.
    let (backend, log, id, quitting) = quit_while_held_before_the_cleanup(
        &secrets,
        &folder,
        Duration::from_secs(3),
        (Duration::from_secs(1), Duration::from_secs(60)),
    )
    .await;
    quitting.await.unwrap();
    backend.shutdown();
    let events = ended(&log, &id).await;

    assert_eq!(stored_as(&client, "alpha").await, []);
    assert_eq!(events.last().unwrap().step, Step::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn quitting_gives_up_on_a_cleanup_that_takes_longer_than_its_patience() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let _ = client_of(&first).await;
    let content = source(Kind::Folder, 3);
    let folder = content.path().join("item");
    let (backend, _, _, quitting) = quit_while_held_before_the_cleanup(
        &secrets,
        &folder,
        Duration::from_secs(6),
        (Duration::from_millis(300), Duration::from_secs(2)),
    )
    .await;
    let waited = quitting.await.unwrap();

    assert!(waited >= Duration::from_secs(2), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    assert_eq!(backend.active_transfers(), 1);
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_upload_of_a_folder_with_control_characters_in_its_names_is_removed() {
    let harness = S3Harness::start(false).await;
    let (first, _, secrets) = started(&harness).await;
    let client = client_of(&first).await;
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("item");
    std::fs::create_dir_all(folder.join("sub\u{7}dir")).unwrap();
    for name in ["Icon\r", "a\tb", "plain.txt", "sub\u{7}dir/new\nline"] {
        std::fs::write(folder.join(name), name).unwrap();
    }
    let slot: Arc<OnceLock<Backend>> = Arc::default();
    let (backend, log) = at_step(&secrets, Step::Verifying, {
        let slot = slot.clone();
        move |id| {
            let slot = slot.clone();
            async move { slot.get().unwrap().cancel_transfer(&id) }
        }
    });
    slot.set(backend.clone()).ok();
    let events = upload(&backend, &log, request(&folder, "alpha", false, false)).await;
    let last = events.last().unwrap();
    assert_eq!(last.step, Step::Cancelled, "{last:?}");
    assert_eq!(stored_as(&client, "alpha").await, []);
    backend.shutdown();
}
