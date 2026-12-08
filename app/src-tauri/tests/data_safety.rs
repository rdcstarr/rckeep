//! Data-loss guards around rename and convert: rollbacks that fail, zips that cannot be unpacked faithfully, links, recovery.

mod common;

use std::fs::File;
use std::io::Write;
use std::path::Path;

use rckeep_lib::connection::Connection;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::rename::restore_move;
use rckeep_lib::transfers::{Cancel, Step};
use serde_json::json;
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use common::{S3Harness, ended, noise, request, started, upload};

/// A folder with a few files of different sizes.
fn tree() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("a.txt"), "alpha").unwrap();
    std::fs::write(dir.path().join("sub/b.bin"), noise(150_000, 1)).unwrap();
    std::fs::write(dir.path().join("sub/c.txt"), "gamma").unwrap();
    dir
}

/// How many files live under `fs` right now.
async fn files_in(client: &rckeep_lib::engine::RcClient, fs: &str) -> usize {
    let listing = client
        .call(
            "operations/list",
            json!({ "fs": fs, "remote": "", "opt": { "recurse": true, "filesOnly": true } }),
        )
        .await
        .unwrap();
    listing["list"].as_array().unwrap().len()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_move_back_is_reported_and_deletes_nothing() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "whole", false, false),
    )
    .await;
    let client = backend.engine().await.unwrap().client().clone();
    // A move that got this far: two files under the new name, one under the old one.
    for file in ["sub/b.bin", "sub/c.txt"] {
        client
            .call(
                "operations/movefile",
                json!({ "srcFs": "vault:whole", "srcRemote": file, "dstFs": "vault:half", "dstRemote": file }),
            )
            .await
            .unwrap();
    }
    // Moving back fails: the storage refuses the key for a moment.
    let broken = Connection {
        address: harness.address.clone(),
        bucket: "shelf".into(),
        access_key_id: common::KEY_ID.into(),
        secret_key: "not-the-secret".into(),
        region: "us-east-1".into(),
    };
    let words = secrets.storage().unwrap().unwrap().recovery.unwrap();
    broken.define_as(&client, "store").await.unwrap();
    // The vault is made over the store it was defined with: it follows a new one when it is defined again, as the app always does.
    rckeep_lib::vault::define(&client, "shelf", &words)
        .await
        .unwrap();

    let result = restore_move(&client, "whole", "half", Kind::Folder, &Cancel::default()).await;

    let working = Connection {
        secret_key: common::SECRET.into(),
        ..broken
    };
    working.define_as(&client, "store").await.unwrap();
    rckeep_lib::vault::define(&client, "shelf", &words)
        .await
        .unwrap();
    assert!(result.is_err(), "the failure is reported, not swallowed");
    assert_eq!(
        files_in(&client, "vault:half").await,
        2,
        "the objects that did not come back are still there"
    );
    assert_eq!(files_in(&client, "vault:whole").await, 1);
    // The next attempt, with the storage working again, completes the move back.
    restore_move(&client, "whole", "half", Kind::Folder, &Cancel::default())
        .await
        .unwrap();
    backend
        .cryptcheck(folder.path(), "whole", Kind::Folder, |_| {})
        .await
        .unwrap();
    assert_eq!(files_in(&client, "vault:half").await, 0);
}

/// A zip's name, its entries and the reason a conversion of it must fail with.
type UnpackCase<'a> = (&'a str, &'a [(&'a str, &'a [u8])], &'a str);

/// Writes a zip with exactly the given entries (names as given, so unsafe ones can be made).
fn zip_with(path: &Path, entries: &[(&str, &[u8])]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, content) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

/// The bucket's vault files right now.
fn stored(harness: &S3Harness) -> std::collections::BTreeSet<std::path::PathBuf> {
    common::files_under(&harness.create_bucket("shelf").join("vault"))
        .into_iter()
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_that_cannot_be_unpacked_faithfully_is_never_converted_and_never_deleted() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let cases: [UnpackCase; 2] = [
        (
            "unsafe.zip",
            &[("ok.txt", b"fine"), ("../evil.txt", b"outside")],
            "unsafe paths",
        ),
        // Two names that resolve to one place: on a case-insensitive disk `A.txt` and `a.txt` do the same.
        (
            "clash.zip",
            &[("x.txt", b"first"), ("sub/../x.txt", b"second")],
            "repeat or differ only in letter case",
        ),
    ];
    for (name, entries, reason) in cases {
        let zip = source.path().join(name);
        zip_with(&zip, entries);
        upload(&backend, &log, request(&zip, name, false, false)).await;
        let listed_before = backend.list_archives().await.unwrap();
        let files_before = stored(&harness);

        let id = backend.start_convert(name.into()).await.unwrap();
        let events = ended(&log, &id).await;

        let last = events.last().unwrap();
        assert_eq!(last.step, Step::Failed, "{name}: {events:?}");
        assert!(
            last.error.as_ref().unwrap().contains(reason),
            "{name}: {last:?}"
        );
        assert_eq!(
            backend.list_archives().await.unwrap(),
            listed_before,
            "{name}: the original is still listed"
        );
        assert_eq!(
            stored(&harness),
            files_before,
            "{name}: nothing of the target is left, the original is intact"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_of_compressible_data_needs_room_for_what_it_unpacks_to() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let source = TempDir::new().unwrap();
    let zip = source.path().join("zeros.zip");
    // 8 MB of zeros: a few KB zipped.
    zip_with(&zip, &[("zeros.bin", &vec![0u8; 8_000_000])]);
    upload(&backend, &log, request(&zip, "zeros.zip", false, false)).await;
    let size = backend.list_archives().await.unwrap()[0].size;
    assert!(size < 100_000, "the zip is small ({size})");

    // Twice the zip's size is plenty for a copy of it, not for what it unpacks to.
    let (short, _) = common::backend_logging(&secrets, rckeep_lib::awake::Awake::none(), |_| {});
    let short = short.with_free_space(move |_| Ok(size * 2));
    assert_eq!(
        short.start_convert("zeros.zip".into()).await.unwrap_err(),
        "no space"
    );

    let (enough, enough_log) =
        common::backend_logging(&secrets, rckeep_lib::awake::Awake::none(), |_| {});
    let enough = enough.with_free_space(move |_| Ok(size + 8_000_000));
    let id = enough.start_convert("zeros.zip".into()).await.unwrap();
    assert_eq!(
        ended(&enough_log, &id).await.last().unwrap().step,
        Step::Done
    );
}

/// Where a symlink in the folder `root` points, or `None` when it is not a symlink.
fn link_target(root: &Path, name: &str) -> Option<String> {
    std::fs::read_link(root.join(name))
        .ok()
        .map(|target| target.to_string_lossy().into_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_archive_keeps_its_symlinks_through_upload_download_and_both_conversions() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let folder = TempDir::new().unwrap();
    std::fs::create_dir_all(folder.path().join("sub")).unwrap();
    std::fs::write(folder.path().join("a.txt"), "alpha").unwrap();
    std::os::unix::fs::symlink("a.txt", folder.path().join("link")).unwrap();
    std::os::unix::fs::symlink("../a.txt", folder.path().join("sub/up")).unwrap();
    let preview_root = TempDir::new().unwrap();
    let backend = backend.with_preview_root(preview_root.path().join("preview"));
    upload(
        &backend,
        &log,
        request(folder.path(), "linked", false, false),
    )
    .await;
    backend
        .cryptcheck(folder.path(), "linked", Kind::Folder, |_| {})
        .await
        .unwrap();

    // Download: the links come back as links.
    let destination = TempDir::new().unwrap();
    let id = backend
        .start_download(
            "linked".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    let saved = ended(&log, &id)
        .await
        .last()
        .unwrap()
        .saved_to
        .clone()
        .unwrap();
    let saved = Path::new(&saved);
    assert_eq!(link_target(saved, "link").as_deref(), Some("a.txt"));
    assert_eq!(link_target(saved, "sub/up").as_deref(), Some("../a.txt"));
    assert_eq!(
        std::fs::read_to_string(saved.join("a.txt")).unwrap(),
        "alpha"
    );

    // Folder to zip and back to a folder: still links.
    let id = backend.start_convert("linked".into()).await.unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);
    let id = backend
        .start_download(
            "linked.zip".into(),
            destination.path().to_string_lossy().into_owned(),
        )
        .unwrap();
    let zip = ended(&log, &id)
        .await
        .last()
        .unwrap()
        .saved_to
        .clone()
        .unwrap();
    let id = backend.start_unzip(zip).unwrap();
    let unpacked = ended(&log, &id)
        .await
        .last()
        .unwrap()
        .saved_to
        .clone()
        .unwrap();
    assert_eq!(
        link_target(Path::new(&unpacked), "link").as_deref(),
        Some("a.txt")
    );
    let id = backend.start_convert("linked.zip".into()).await.unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);
    backend
        .cryptcheck(folder.path(), "linked", Kind::Folder, |_| {})
        .await
        .unwrap();
    let again = TempDir::new().unwrap();
    let id = backend
        .start_download("linked".into(), again.path().to_string_lossy().into_owned())
        .unwrap();
    let saved = ended(&log, &id)
        .await
        .last()
        .unwrap()
        .saved_to
        .clone()
        .unwrap();
    assert_eq!(
        link_target(Path::new(&saved), "sub/up").as_deref(),
        Some("../a.txt")
    );
}

/// The marker a rename in progress leaves on the storage, written by `owner` with a heartbeat `seconds_ago` seconds old.
async fn write_marker(
    client: &rckeep_lib::engine::RcClient,
    (from, to, direction): (&str, &str, &str),
    owner: &str,
    seconds_ago: i64,
) {
    let beat = (time::OffsetDateTime::now_utc() - time::Duration::seconds(seconds_ago))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let archive = library::read(client, from).await.unwrap().unwrap();
    // The two names hold all of it, as the archive was when the rename began.
    let mut objects = library::objects(client, from, Kind::Folder).await.unwrap();
    objects.extend(library::objects(client, to, Kind::Folder).await.unwrap());
    let marker = json!({
        "from": from, "to": to, "direction": direction, "owner": owner, "heartbeat": beat,
        "archive": archive,
        "stored": { "files": objects.len(), "bytes": objects.values().sum::<u64>() },
    });
    client
        .upload_file(
            "vault:.rckeep",
            "",
            &format!(".pending-rename-{from}.json"),
            marker.to_string().into_bytes(),
        )
        .await
        .unwrap();
}

/// The pending-rename markers on the storage right now, by the name they rename from.
async fn markers(client: &rckeep_lib::engine::RcClient) -> Vec<rckeep_lib::rename::Pending> {
    let mut found = rckeep_lib::rename::list_pending(client).await.unwrap();
    found.sort_by(|a, b| a.from.cmp(&b.from));
    found
}

/// A folder archive `whole` with two of its three files already moved under `half`, as an interrupted rename leaves it.
async fn half_moved(
    backend: &rckeep_lib::backend::Backend,
    log: &common::Log,
) -> (TempDir, rckeep_lib::engine::RcClient) {
    let folder = tree();
    upload(backend, log, request(folder.path(), "whole", false, false)).await;
    let client = backend.engine().await.unwrap().client().clone();
    for file in ["sub/b.bin", "sub/c.txt"] {
        client
            .call(
                "operations/movefile",
                json!({ "srcFs": "vault:whole", "srcRemote": file, "dstFs": "vault:half", "dstRemote": file }),
            )
            .await
            .unwrap();
    }
    (folder, client)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_interrupted_going_forward_is_finished_at_the_next_listing() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let (folder, client) = half_moved(&backend, &log).await;
    write_marker(&client, ("whole", "half", "forward"), "another-launch", 600).await;

    // While the marker stands, the two names cannot be touched.
    assert_eq!(
        backend
            .start_rename("whole".into(), "other".into())
            .await
            .unwrap_err(),
        "pending recovery"
    );
    assert_eq!(
        backend.start_convert("whole".into()).await.unwrap_err(),
        "pending recovery"
    );
    assert_eq!(
        backend.delete_archive("whole".into()).await.unwrap_err(),
        "pending recovery"
    );

    // A new launch: the first listing finishes the move.
    let (relaunched, _) =
        common::backend_logging(&secrets, rckeep_lib::awake::Awake::none(), |_| {});
    let names: Vec<String> = relaunched
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();
    assert_eq!(names, ["half"]);
    relaunched
        .cryptcheck(folder.path(), "half", Kind::Folder, |_| {})
        .await
        .unwrap();
    let client = relaunched.engine().await.unwrap().client().clone();
    let top = client
        .call("operations/list", json!({ "fs": "vault:", "remote": "" }))
        .await
        .unwrap();
    assert!(
        top["list"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["Name"] != "whole")
    );
    assert!(
        client
            .get_file("vault:.rckeep", ".pending-rename.json")
            .await
            .unwrap()
            .is_none(),
        "the marker is gone"
    );
    // And the names are free again.
    assert!(
        relaunched
            .start_rename("half".into(), "again".into())
            .await
            .is_ok()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_interrupted_while_rolling_back_is_rolled_back_at_the_next_listing() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let (folder, client) = half_moved(&backend, &log).await;
    // The new manifest, the same as the old one, had been written before the rollback began.
    let manifest = rckeep_lib::library::read(&client, "whole")
        .await
        .unwrap()
        .unwrap();
    rckeep_lib::library::write(&client, "half", &manifest)
        .await
        .unwrap();
    write_marker(&client, ("whole", "half", "back"), "another-launch", 600).await;

    let (relaunched, _) =
        common::backend_logging(&secrets, rckeep_lib::awake::Awake::none(), |_| {});
    let names: Vec<String> = relaunched
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();

    assert_eq!(names, ["whole"]);
    relaunched
        .cryptcheck(folder.path(), "whole", Kind::Folder, |_| {})
        .await
        .unwrap();
    let client = relaunched.engine().await.unwrap().client().clone();
    assert_eq!(files_in(&client, "vault:half").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn quitting_waits_for_a_rename_however_long_it_takes() {
    let harness = S3Harness::start(false).await;
    let (secrets, _, _) = common::ready(&harness, "shelf").await;
    // The first progress of the move is held for a second, so the rename is in flight when the quit arrives.
    let (backend, log) =
        common::backend_logging(&secrets, rckeep_lib::awake::Awake::none(), |event| {
            if event.kind == rckeep_lib::transfers::TransferKind::Rename
                && event.step == Step::Moving
            {
                std::thread::sleep(std::time::Duration::from_millis(1500));
            }
        });
    let folder = tree();
    upload(
        &backend,
        &log,
        request(folder.path(), "whole", false, false),
    )
    .await;
    let id = backend
        .start_rename("whole".into(), "moved".into())
        .await
        .unwrap();
    for _ in 0..100 {
        if log
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.id == id && event.step == Step::Moving)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // No patience at all: an upload would be abandoned at once, a rename is waited for.
    backend
        .cancel_all(std::time::Duration::ZERO, std::time::Duration::ZERO)
        .await;

    assert_eq!(backend.active_transfers(), 0);
    let last = ended(&log, &id).await.last().unwrap().step;
    assert_eq!(last, Step::Cancelled);
    assert_eq!(
        backend
            .list_archives()
            .await
            .unwrap()
            .iter()
            .map(|archive| archive.name.as_str())
            .collect::<Vec<_>>(),
        ["whole"]
    );
    backend
        .cryptcheck(folder.path(), "whole", Kind::Folder, |_| {})
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_that_is_running_on_another_mac_is_left_alone() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let (_folder, client) = half_moved(&backend, &log).await;
    // Mac A is in the middle of renaming `whole` to `half`: its marker has a fresh heartbeat.
    write_marker(&client, ("whole", "half", "forward"), "mac-a-launch", 5).await;
    let before = stored(&harness);

    // Mac B lists, again and again, as the window refreshes.
    let (mac_b, mac_b_log) =
        common::backend_logging(&secrets, rckeep_lib::awake::Awake::none(), |_| {});
    for _ in 0..3 {
        let names: Vec<String> = mac_b
            .list_archives()
            .await
            .unwrap()
            .into_iter()
            .map(|archive| archive.name)
            .collect();
        assert_eq!(
            names,
            ["whole"],
            "the archive stays listed under its manifest"
        );
    }

    assert_eq!(stored(&harness), before, "nothing was moved or purged");
    let left = markers(&client).await;
    assert_eq!(
        (left.len(), left[0].owner.as_str(), left[0].direction),
        (1, "mac-a-launch", rckeep_lib::rename::Direction::Forward)
    );
    // The two names stay off limits while that rename lives.
    assert_eq!(
        mac_b
            .start_rename("whole".into(), "x".into())
            .await
            .unwrap_err(),
        "pending recovery"
    );
    let spare = tree();
    upload(
        &mac_b,
        &mac_b_log,
        request(spare.path(), "spare", false, false),
    )
    .await;
    assert_eq!(
        mac_b
            .start_rename("spare".into(), "half".into())
            .await
            .unwrap_err(),
        "pending recovery"
    );
    assert_eq!(
        mac_b.start_convert("whole".into()).await.unwrap_err(),
        "pending recovery"
    );
    assert_eq!(
        mac_b.delete_archive("whole".into()).await.unwrap_err(),
        "pending recovery"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_marker_with_a_stale_heartbeat_is_recovered() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let (folder, client) = half_moved(&backend, &log).await;
    write_marker(&client, ("whole", "half", "forward"), "mac-a-launch", 301).await;

    let (mac_b, _) = common::backend_logging(&secrets, rckeep_lib::awake::Awake::none(), |_| {});
    let names: Vec<String> = mac_b
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();

    assert_eq!(names, ["half"]);
    mac_b
        .cryptcheck(folder.path(), "half", Kind::Folder, |_| {})
        .await
        .unwrap();
    assert!(markers(&client).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn renames_of_different_archives_keep_separate_markers_and_clear_only_their_own() {
    let harness = S3Harness::start(false).await;
    let (secrets, _, _) = common::ready(&harness, "shelf").await;
    // Two Macs, each holding its rename at its move until the test lets it go.
    let held_until = |gate: &tokio::sync::watch::Sender<bool>| {
        let open = gate.subscribe();
        move |event: &rckeep_lib::transfers::TransferProgress| {
            if event.step == Step::Moving {
                // The event is emitted on a runtime worker, which must not stop with the test's own task on it.
                let mut open = open.clone();
                tokio::task::block_in_place(|| {
                    let _ = tokio::runtime::Handle::current().block_on(open.wait_for(|open| *open));
                });
            }
        }
    };
    let (quick_gate, _) = tokio::sync::watch::channel(false);
    let (slow_gate, _) = tokio::sync::watch::channel(false);
    let (mac_a, log_a) = common::backend_logging(
        &secrets,
        rckeep_lib::awake::Awake::none(),
        held_until(&quick_gate),
    );
    let (mac_b, log_b) = common::backend_logging(
        &secrets,
        rckeep_lib::awake::Awake::none(),
        held_until(&slow_gate),
    );
    let folder = tree();
    upload(
        &mac_a,
        &log_a,
        request(folder.path(), "alpha", false, false),
    )
    .await;
    upload(&mac_a, &log_a, request(folder.path(), "beta", false, false)).await;
    let client = mac_a.engine().await.unwrap().client().clone();

    let slow = mac_b
        .start_rename("beta".into(), "beta-2".into())
        .await
        .unwrap();
    let quick = mac_a
        .start_rename("alpha".into(), "alpha-2".into())
        .await
        .unwrap();
    // The listing that shows both is the one that is checked: the quick rename may be over by the next.
    let mut both = markers(&client).await;
    for _ in 0..1500 {
        if both.len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        both = markers(&client).await;
    }
    assert_eq!(
        both.iter()
            .map(|marker| marker.from.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta"]
    );
    assert_ne!(both[0].owner, both[1].owner);

    // The quick one is let go, finishes and clears its own marker only; the slow one is still held.
    quick_gate.send_replace(true);
    assert_eq!(ended(&log_a, &quick).await.last().unwrap().step, Step::Done);
    let left = markers(&client).await;
    assert_eq!(
        left.iter()
            .map(|marker| marker.from.as_str())
            .collect::<Vec<_>>(),
        ["beta"],
        "the other rename's marker survived"
    );
    slow_gate.send_replace(true);
    assert_eq!(ended(&log_b, &slow).await.last().unwrap().step, Step::Done);
    assert!(markers(&client).await.is_empty());
    let mut names: Vec<String> = mac_a
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();
    names.sort();
    assert_eq!(names, ["alpha-2", "beta-2"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_marker_left_by_a_failed_rollback_survives_a_later_rename_and_is_recovered_afterwards() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let (folder, client) = half_moved(&backend, &log).await;
    // The rollback of `whole` to `half` failed earlier in this launch and left its marker behind.
    write_marker(&client, ("whole", "half", "back"), backend.owner(), 5).await;
    let other = tree();
    upload(&backend, &log, request(other.path(), "other", false, false)).await;

    // A different archive can be renamed meanwhile; its marker is its own and so is its clearing.
    let id = backend
        .start_rename("other".into(), "other-2".into())
        .await
        .unwrap();
    assert_eq!(ended(&log, &id).await.last().unwrap().step, Step::Done);
    let left = markers(&client).await;
    assert_eq!(
        left.len(),
        1,
        "the failed rollback's marker was not overwritten or cleared"
    );
    assert_eq!(
        (left[0].from.as_str(), left[0].to.as_str()),
        ("whole", "half")
    );

    // Nothing of this launch is running it, so the next listing finishes the rollback.
    let mut names: Vec<String> = backend
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();
    names.sort();
    assert_eq!(names, ["other-2", "whole"]);
    backend
        .cryptcheck(folder.path(), "whole", Kind::Folder, |_| {})
        .await
        .unwrap();
    assert!(markers(&client).await.is_empty());
}
