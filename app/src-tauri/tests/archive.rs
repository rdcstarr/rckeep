//! Creating, joining and reading the encrypted archive, against a local S3 endpoint.

mod common;

/// The account's stand-in service and the contract files it answers by, as the account tests use them.
#[allow(dead_code)]
mod account {
    use crate::common;
    #[path = "contract.rs"]
    pub mod contract;
    #[path = "fake.rs"]
    pub mod fake;
    #[path = "harness.rs"]
    pub mod harness;
    #[path = "mock.rs"]
    pub mod mock;
}

use std::process::Command;

use rckeep_lib::library::Kind;
use rckeep_lib::vault::{JoinResult, Stage};
use serde_json::json;

use account::fake::Fake;
use account::harness::{EMAIL, Mac, Owner, fresh_words};
use common::{
    ConnectResult, KEY_ID, S3Harness, SECRET, backend, files_under, mock_secrets, names_under, put,
    rclone, ready,
};

/// A service holding an account, and a Mac signed in to it that has saved `bucket` of the harness and not made its archive yet.
async fn signed_in_with(harness: &S3Harness, bucket: &str) -> (Fake, Mac, Owner, Stage) {
    let fake = Fake::start().await;
    harness.create_bucket(bucket);
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "B").await;
    mac.sign_in_as(&fake, &owner);
    let saved = common::connect(&mac.backend, harness.input(bucket)).await;
    let ConnectResult::Connected(stage) = saved else {
        panic!("the bucket did not pass");
    };
    (fake, mac, owner, stage)
}

#[tokio::test(flavor = "multi_thread")]
async fn creating_the_archive_uses_the_accounts_words_and_a_later_launch_opens_straight_to_ready() {
    let harness = S3Harness::start(false).await;
    let bucket = harness.create_bucket("shelf");
    let (fake, mac, owner, stage) = signed_in_with(&harness, "shelf").await;
    assert_eq!(stage, Stage::Create);

    mac.backend.create_archive().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(bucket.join("rckeep.json")).unwrap(),
        "{\"format\":1}"
    );
    let stored = mac.keychain.secrets().storage().unwrap().unwrap();
    assert_eq!(stored.recovery, Some(owner.words.clone()));
    assert_eq!(mac.backend.stage().await.unwrap(), Stage::Ready);
    assert!(mac.backend.create_archive().await.is_err());

    // Daily use: a later launch opens straight to ready, with no network involved.
    drop(harness);
    drop(fake);
    let relaunched = backend(&mac.keychain.secrets());
    assert_eq!(relaunched.stage().await.unwrap(), Stage::Ready);
}

#[tokio::test]
async fn another_mac_joins_only_with_the_right_words() {
    let harness = S3Harness::start(false).await;
    let (_, mac_a, words) = ready(&harness, "shelf").await;
    put(&mac_a, "tax-2019", "Return 2019.txt", "figures").await;

    let (_fake, mac, _, stage) = signed_in_with(&harness, "shelf").await;
    assert_eq!(stage, Stage::Join);
    let (secrets_b, mac_b) = (mac.keychain.secrets(), &mac.backend);

    // Not recovery words at all, then valid words that belong to nobody here.
    assert_eq!(
        mac_b.join_archive("hello there".into()).await.unwrap(),
        JoinResult::Invalid
    );
    assert_eq!(
        mac_b.join_archive(fresh_words()).await.unwrap(),
        JoinResult::Mismatch
    );
    assert!(secrets_b.storage().unwrap().unwrap().recovery.is_none());
    let remotes = mac_b
        .engine()
        .await
        .unwrap()
        .client()
        .call("config/listremotes", json!({}))
        .await
        .unwrap();
    assert!(!common::has_remote(&remotes, "vault"), "{remotes}");
    assert_eq!(mac_b.stage().await.unwrap(), Stage::Join);

    // The right words, pasted the way people paste them, show the same archive.
    let pasted = format!(
        "  {}\n{} ",
        words[..10].join(" ").to_uppercase(),
        words[10..].join("  ")
    );
    assert_eq!(
        mac_b.join_archive(pasted).await.unwrap(),
        JoinResult::Joined
    );
    assert_eq!(
        secrets_b.storage().unwrap().unwrap().recovery,
        Some(words.join(" "))
    );
    assert_eq!(mac_b.stage().await.unwrap(), Stage::Ready);
    let listed = mac_b
        .engine()
        .await
        .unwrap()
        .client()
        .call(
            "operations/list",
            json!({ "fs": "vault:tax-2019", "remote": "" }),
        )
        .await
        .unwrap();
    assert_eq!(listed["list"][0]["Name"], "Return 2019.txt");
}

#[tokio::test]
async fn the_bucket_shows_no_plain_names_or_content() {
    let harness = S3Harness::start(false).await;
    let (_, backend, _) = ready(&harness, "shelf").await;
    put(
        &backend,
        "quarterly-taxes",
        "Invoice Acme.txt",
        "needle-in-the-content",
    )
    .await;

    let bucket = harness.create_bucket("shelf");
    let names = names_under(&bucket);
    assert!(names.iter().any(|name| name == "rckeep.json"), "{names:?}");
    for plain in [
        "quarterly",
        "taxes",
        "invoice",
        "acme",
        "Invoice",
        ".rckeep-check",
    ] {
        assert!(
            !names.iter().any(|name| name.contains(plain)),
            "{plain} leaks in {names:?}"
        );
    }
    for file in files_under(&bucket) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains("needle-in-the-content"),
            "{file:?}"
        );
    }
}

#[tokio::test]
async fn stock_rclone_with_only_the_words_reads_an_uploaded_file() {
    let harness = S3Harness::start(false).await;
    let (_, backend, words) = ready(&harness, "shelf").await;
    put(
        &backend,
        "tax-2019",
        "Return 2019.txt",
        "stock rclone can read this",
    )
    .await;

    // A plain rclone, no Rckeep: the S3 connection, a crypt remote with default settings, and the words.
    let obscured = Command::new(rclone())
        .args(["obscure", &words.join(" ")])
        .output()
        .unwrap();
    let obscured = String::from_utf8(obscured.stdout)
        .unwrap()
        .trim()
        .to_string();
    let stock = |args: &[&str]| {
        let output = Command::new(rclone())
            .args(args)
            .args(["--config", ""])
            .env_clear()
            .env("RCLONE_CONFIG_S3_TYPE", "s3")
            .env("RCLONE_CONFIG_S3_PROVIDER", "Other")
            .env("RCLONE_CONFIG_S3_ENDPOINT", &harness.address)
            .env("RCLONE_CONFIG_S3_ACCESS_KEY_ID", KEY_ID)
            .env("RCLONE_CONFIG_S3_SECRET_ACCESS_KEY", SECRET)
            .env("RCLONE_CONFIG_CRYPT_TYPE", "crypt")
            .env("RCLONE_CONFIG_CRYPT_REMOTE", "s3:shelf/vault")
            .env("RCLONE_CONFIG_CRYPT_PASSWORD", &obscured)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(stock(&["lsf", "crypt:", "--recursive"]).contains("tax-2019/Return 2019.txt"));
    assert_eq!(
        stock(&["cat", "crypt:tax-2019/Return 2019.txt"]),
        "stock rclone can read this"
    );
}

#[tokio::test]
async fn cryptcheck_passes_on_a_matching_copy_and_fails_on_a_tampered_one() {
    let harness = S3Harness::start(false).await;
    let (_, backend, _) = ready(&harness, "shelf").await;
    let source = put(
        &backend,
        "tax-2019",
        "Return 2019.txt",
        &"payload ".repeat(20_000),
    )
    .await;

    backend
        .cryptcheck(source.path(), "tax-2019", Kind::Folder, |_| {})
        .await
        .unwrap();

    // Flip one byte of the stored data: the hashes can no longer agree.
    let stored = files_under(&harness.create_bucket("shelf").join("vault"))
        .into_iter()
        .max_by_key(|path| std::fs::metadata(path).unwrap().len())
        .unwrap();
    let mut bytes = std::fs::read(&stored).unwrap();
    bytes[100] ^= 0xff;
    std::fs::write(&stored, bytes).unwrap();
    let error = backend
        .cryptcheck(source.path(), "tax-2019", Kind::Folder, |_| {})
        .await
        .unwrap_err();
    assert!(error.contains("differ"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_simultaneous_create_calls_make_the_archive_once() {
    let harness = S3Harness::start(false).await;
    let (_fake, mac, _, _) = signed_in_with(&harness, "shelf").await;
    let (first, second) = tokio::join!(mac.backend.create_archive(), mac.backend.create_archive());
    assert_eq!(
        [first.is_ok(), second.is_ok()]
            .iter()
            .filter(|ok| **ok)
            .count(),
        1
    );
    assert_eq!(mac.backend.stage().await.unwrap(), Stage::Ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_with_the_words_writes_a_lost_marker_and_check_file_again() {
    let harness = S3Harness::start(false).await;
    let (_, mac_a, words) = ready(&harness, "shelf").await;
    let bucket = harness.create_bucket("shelf");
    let client = mac_a.engine().await.unwrap().client().clone();
    // Someone (or a bad cleanup) removes both files from the bucket.
    // Through the S3 API, because the served folder caches what it lists.
    for (fs, remote) in [("store:shelf", "rckeep.json"), ("vault:", ".rckeep-check")] {
        client
            .call(
                "operations/deletefile",
                json!({ "fs": fs, "remote": remote }),
            )
            .await
            .unwrap();
    }
    assert!(!bucket.join("rckeep.json").exists());

    mac_a.list_archives().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(bucket.join("rckeep.json")).unwrap(),
        "{\"format\":1}"
    );
    assert!(
        rckeep_lib::vault::opens(&client).await.unwrap(),
        "the check file reads back with the words"
    );
    // Another Mac now finds an archive and is let in with the same words.
    let (_fake, mac_b, _, stage) = signed_in_with(&harness, "shelf").await;
    assert_eq!(stage, Stage::Join);
    assert_eq!(
        mac_b.backend.join_archive(words.join(" ")).await.unwrap(),
        JoinResult::Joined
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_existing_marker_and_check_file_are_never_overwritten() {
    let harness = S3Harness::start(false).await;
    let (secrets, mac, _) = ready(&harness, "shelf").await;
    let bucket = harness.create_bucket("shelf");
    std::fs::write(bucket.join("rckeep.json"), "{\"format\":1,\"kept\":true}").unwrap();
    let before = names_under(&bucket);

    mac.list_archives().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(bucket.join("rckeep.json")).unwrap(),
        "{\"format\":1,\"kept\":true}"
    );
    let mut after = names_under(&bucket);
    let mut expected = before;
    after.sort();
    expected.sort();
    assert_eq!(after, expected, "nothing was added");

    // Only the check file lost: it comes back, the marker is left as it is.
    let client = mac.engine().await.unwrap().client().clone();
    client
        .call(
            "operations/deletefile",
            json!({ "fs": "vault:", "remote": ".rckeep-check" }),
        )
        .await
        .unwrap();
    let relaunched = backend(&secrets);
    relaunched.list_archives().await.unwrap();
    assert!(rckeep_lib::vault::opens(&client).await.unwrap());
    assert_eq!(
        std::fs::read_to_string(bucket.join("rckeep.json")).unwrap(),
        "{\"format\":1,\"kept\":true}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bucket_whose_vault_belongs_to_other_words_is_left_alone() {
    let harness = S3Harness::start(false).await;
    let (secrets_a, mac_a, _) = ready(&harness, "shelf").await;
    put(&mac_a, "theirs", "a.txt", "their data").await;
    let bucket = harness.create_bucket("shelf");
    let client = mac_a.engine().await.unwrap().client().clone();
    for (fs, remote) in [("store:shelf", "rckeep.json"), ("vault:", ".rckeep-check")] {
        client
            .call(
                "operations/deletefile",
                json!({ "fs": fs, "remote": remote }),
            )
            .await
            .unwrap();
    }
    let before = names_under(&bucket);

    // A Mac holding different words, pointed at the same bucket.
    let mut item = secrets_a.load().unwrap().unwrap();
    item.storages[0].recovery = Some(fresh_words());
    let secrets_c = mock_secrets();
    secrets_c.save(&item).unwrap();
    let mac_c = backend(&secrets_c);
    assert_eq!(mac_c.list_archives().await.unwrap_err(), "wrong words");

    let mut after = names_under(&bucket);
    let mut expected = before;
    after.sort();
    expected.sort();
    assert_eq!(
        after, expected,
        "nothing was written into the other words' bucket"
    );
    assert!(!bucket.join("rckeep.json").exists());
}

/// Every file under `dir` with its bytes, to compare a bucket before and after.
fn snapshot(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    files_under(dir)
        .into_iter()
        .map(|file| {
            (
                file.strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                std::fs::read(&file).unwrap(),
            )
        })
        .collect()
}

/// Removes the archive marker, and with `vault` the whole vault, through the S3 API (the served folder caches what it lists).
async fn remove_from_bucket(client: &rckeep_lib::engine::RcClient, vault: bool) {
    client
        .call(
            "operations/deletefile",
            json!({ "fs": "store:shelf", "remote": "rckeep.json" }),
        )
        .await
        .unwrap();
    if vault {
        client
            .call(
                "operations/purge",
                json!({ "fs": "store:shelf", "remote": "vault" }),
            )
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bucket_with_encrypted_data_but_no_marker_is_joined_never_created_over() {
    let harness = S3Harness::start(false).await;
    let (_, mac_a, _) = ready(&harness, "shelf").await;
    put(&mac_a, "kept", "a.txt", "precious").await;
    let client = mac_a.engine().await.unwrap().client().clone();
    remove_from_bucket(&client, false).await;
    let before = snapshot(&harness.create_bucket("shelf"));

    let (_fake, mac_b, _, stage) = signed_in_with(&harness, "shelf").await;
    assert_eq!(stage, Stage::Join, "no marker, but the vault is full");
    assert!(
        mac_b.backend.create_archive().await.is_err(),
        "creating is refused even when asked for"
    );
    assert_eq!(
        snapshot(&harness.create_bucket("shelf")),
        before,
        "nothing was written"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn words_that_no_longer_open_the_archive_are_refused_and_nothing_is_written() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let old_fake = Fake::start().await;
    let old_owner = old_fake.open_account(EMAIL).await;
    let old = Mac::new(&old_fake, "A").await;
    old.sign_in_as(&old_fake, &old_owner);
    old.add_storage(&harness, "shelf").await;
    let secrets_old = old.keychain.secrets();
    put(&old.backend, "old", "a.txt", "old data").await;
    let client = old.backend.engine().await.unwrap().client().clone();
    // The bucket is emptied and an archive with other words is created in it, as another Mac did.
    remove_from_bucket(&client, true).await;
    let (_new_fake, new, new_owner, stage) = signed_in_with(&harness, "shelf").await;
    assert_eq!(stage, Stage::Create);
    new.backend.create_archive().await.unwrap();
    let new_words = new_owner.words.clone();
    put(&new.backend, "fresh", "b.txt", "new data").await;
    let new_client = new.backend.engine().await.unwrap().client().clone();
    let manifest = common::manifest_of("fresh", Kind::Folder, 8);
    rckeep_lib::library::write(&new_client, "fresh", &manifest)
        .await
        .unwrap();
    let bucket = harness.create_bucket("shelf");
    // Even the marker is gone, so a repair would have something to write.
    remove_from_bucket(&new_client, false).await;
    let before = snapshot(&bucket);

    // The Mac that still holds the old words opens again.
    let relaunched = old.restarted(&old_fake, "A").await.backend;
    let folder = tempfile::TempDir::new().unwrap();
    std::fs::write(folder.path().join("x.txt"), "x").unwrap();
    for result in [
        relaunched.list_archives().await.map(|_| ()),
        relaunched
            .start_upload(common::request(folder.path(), "x", false, false))
            .await
            .map(|_| ()),
        relaunched.delete_archive("fresh".into()).await,
        relaunched
            .start_rename("fresh".into(), "other".into())
            .await
            .map(|_| ()),
        relaunched.start_convert("fresh".into()).await.map(|_| ()),
        relaunched
            .list_contents("fresh".into(), String::new())
            .await
            .map(|_| ()),
        relaunched.check_name("x".into(), false).await.map(|_| ()),
    ] {
        assert_eq!(result.unwrap_err(), "wrong words");
    }
    assert_eq!(
        snapshot(&bucket),
        before,
        "the bucket is byte for byte what it was"
    );

    // Pasting the new words fixes it: the library opens and lists the new archive.
    assert_eq!(
        relaunched.join_archive(new_words.clone()).await.unwrap(),
        JoinResult::Joined
    );
    let names: Vec<String> = relaunched
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();
    assert_eq!(names, ["fresh"]);
    assert_eq!(
        secrets_old.storage().unwrap().unwrap().recovery,
        Some(new_words),
        "the new words replaced the old"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_storage_does_not_decide_whether_the_words_fit() {
    let harness = S3Harness::start(false).await;
    let (secrets, _, _) = ready(&harness, "shelf").await;
    let relaunched = backend(&secrets);
    drop(harness);
    // Neither answer is "wrong words": the verdict waits for a storage that can be asked.
    assert_eq!(relaunched.list_archives().await.unwrap_err(), "unreachable");
    assert_eq!(
        relaunched.check_name("x".into(), false).await.unwrap_err(),
        "unreachable"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bucket_that_lost_its_marker_and_check_file_can_still_be_joined_with_the_right_words() {
    let harness = S3Harness::start(false).await;
    let (_, mac_a, words) = ready(&harness, "shelf").await;
    put(&mac_a, "kept", "a.txt", "precious").await;
    let manifest = common::manifest_of("kept", Kind::Folder, 8);
    let client = mac_a.engine().await.unwrap().client().clone();
    rckeep_lib::library::write(&client, "kept", &manifest)
        .await
        .unwrap();
    // The marker and the check file are both gone; the archive's data is still there.
    for (fs, remote) in [("store:shelf", "rckeep.json"), ("vault:", ".rckeep-check")] {
        client
            .call(
                "operations/deletefile",
                json!({ "fs": fs, "remote": remote }),
            )
            .await
            .unwrap();
    }
    let bucket = harness.create_bucket("shelf");

    let (_fake, mac, _, stage) = signed_in_with(&harness, "shelf").await;
    assert_eq!(stage, Stage::Join);
    let (secrets_b, mac_b) = (mac.keychain.secrets(), &mac.backend);
    // Other words decrypt nothing here, so they are still refused.
    assert_eq!(
        mac_b.join_archive(fresh_words()).await.unwrap(),
        JoinResult::Mismatch
    );
    assert!(secrets_b.storage().unwrap().unwrap().recovery.is_none());

    assert_eq!(
        mac_b.join_archive(words.join(" ")).await.unwrap(),
        JoinResult::Joined
    );

    // The first listing writes the marker and the check file again.
    let names: Vec<String> = mac_b
        .list_archives()
        .await
        .unwrap()
        .into_iter()
        .map(|archive| archive.name)
        .collect();
    assert_eq!(names, ["kept"]);
    assert_eq!(
        std::fs::read_to_string(bucket.join("rckeep.json")).unwrap(),
        "{\"format\":1}"
    );
    let client_b = mac_b.engine().await.unwrap().client().clone();
    assert!(rckeep_lib::vault::opens(&client_b).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_file_that_exists_but_does_not_decrypt_is_still_a_mismatch() {
    let harness = S3Harness::start(false).await;
    let (_, mac_a, _) = ready(&harness, "shelf").await;
    put(&mac_a, "kept", "a.txt", "precious").await;
    let client = mac_a.engine().await.unwrap().client().clone();
    client
        .call(
            "operations/deletefile",
            json!({ "fs": "store:shelf", "remote": "rckeep.json" }),
        )
        .await
        .unwrap();
    let (_fake, mac_b, _, _) = signed_in_with(&harness, "shelf").await;
    assert_eq!(
        mac_b.backend.join_archive(fresh_words()).await.unwrap(),
        JoinResult::Mismatch
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_that_is_not_signed_in_is_at_connect_whatever_its_keychain_holds() {
    let harness = S3Harness::start(false).await;
    let (secrets, ready_backend, _) = ready(&harness, "shelf").await;
    ready_backend.shutdown();
    let keychain = common::keychain_like(&secrets, false);
    let backend = backend(&keychain.secrets());
    assert_eq!(backend.stage().await.unwrap(), Stage::Connect);
    backend.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_whose_session_ended_is_still_signed_in_and_is_at_ready() {
    let harness = S3Harness::start(false).await;
    let (secrets, ready_backend, _) = ready(&harness, "shelf").await;
    ready_backend.shutdown();
    let keychain = common::keychain_like(&secrets, true);
    let backend = backend(&keychain.secrets());
    assert_eq!(backend.stage().await.unwrap(), Stage::Ready);
    backend.shutdown();
}
