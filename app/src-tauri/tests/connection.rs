//! The connection test and saving a connection inside an account, against a local S3 endpoint.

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

use rckeep_lib::backend::{ACCOUNT_REQUIRED, PLAIN_HTTP};
use rckeep_lib::connection::{ConnectionInput, Field, Reason, TestResult};
use rckeep_lib::vault::Stage;

use account::fake::Fake;
use account::harness::{EMAIL, Mac};
use common::{ConnectResult, RawKeychain, S3Harness, SECRET, backend, free_port, mock_secrets};

/// A service holding an account, and a Mac signed in to it that holds no storage.
async fn signed_in() -> (Fake, Mac) {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "A").await;
    mac.sign_in_as(&fake, &owner);
    (fake, mac)
}

/// Tests and saves `input` on `mac`, as the connection form does.
async fn connect(mac: &Mac, input: ConnectionInput) -> ConnectResult {
    common::connect(&mac.backend, input).await
}

/// A signed-in Mac with the bucket `bucket` saved and its archive made with the account's words.
async fn with_archive(harness: &S3Harness, bucket: &str) -> (Fake, Mac) {
    let (fake, mac) = signed_in().await;
    mac.add_storage(harness, bucket).await;
    (fake, mac)
}

/// Unwraps a failed connect into its field and reason.
fn failure(result: ConnectResult) -> (Field, Reason, String) {
    match result {
        ConnectResult::Failed(failure) => (failure.field, failure.reason, failure.detail),
        ConnectResult::Connected(stage) => panic!("expected a failure, connected at {stage:?}"),
    }
}

#[tokio::test]
async fn right_values_connect_save_and_lead_to_creating_the_archive() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let (_fake, mac) = signed_in().await;
    assert_eq!(mac.backend.stage().await.unwrap(), Stage::Connect);

    let result = connect(&mac, harness.input("shelf")).await;
    assert!(matches!(result, ConnectResult::Connected(Stage::Create)));

    let stored = mac.keychain.secrets().storage().unwrap().unwrap();
    assert_eq!(stored.connection.bucket, "shelf");
    assert_eq!(stored.connection.region, "us-east-1");
    let saved = serde_json::to_value(mac.backend.saved_connection().unwrap().unwrap()).unwrap();
    assert_eq!(saved["bucket"], "shelf");
    assert!(
        saved.get("secretKey").is_none(),
        "the secret must not be exposed"
    );
    // The probe object is gone: the bucket is as empty as it was.
    assert!(common::names_under(&harness.create_bucket("shelf")).is_empty());
}

#[tokio::test]
async fn an_unreachable_address_marks_the_address() {
    let harness = S3Harness::start(false).await;
    let mut input = harness.input("shelf");
    input.address = format!("http://127.0.0.1:{}", free_port());
    let secrets = mock_secrets();
    let result = common::connect(&backend(&secrets), input).await;
    let (field, reason, _) = failure(result);
    assert_eq!((field, reason), (Field::Address, Reason::Unreachable));
}

#[tokio::test]
async fn a_wrong_secret_or_key_id_marks_the_keys() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    for (id, secret) in [("harness-key-id", "not-the-secret"), ("not-the-id", SECRET)] {
        let mut input = harness.input("shelf");
        input.access_key_id = id.into();
        input.secret_key = secret.into();
        let secrets = mock_secrets();
        let result = common::connect(&backend(&secrets), input).await;
        let (field, reason, detail) = failure(result);
        assert_eq!((field, reason), (Field::Keys, Reason::Refused), "{detail}");
    }
}

#[tokio::test]
async fn a_missing_bucket_marks_the_bucket() {
    let harness = S3Harness::start(false).await;
    let secrets = mock_secrets();
    let result = common::connect(&backend(&secrets), harness.input("nowhere")).await;
    let (field, reason, detail) = failure(result);
    assert_eq!(
        (field, reason),
        (Field::Bucket, Reason::NotFound),
        "{detail}"
    );
}

#[tokio::test]
async fn a_refused_write_is_reported_with_the_storages_detail() {
    let harness = S3Harness::start(true).await;
    harness.create_bucket("shelf");
    let secrets = mock_secrets();
    let result = common::connect(&backend(&secrets), harness.input("shelf")).await;
    let (field, reason, detail) = failure(result);
    // `rclone serve s3 --read-only` cannot say 403: it answers 500, so only the mapping of
    // a real refusal is unit-tested (`connection::tests`); here the write fails and nothing is saved.
    assert_eq!((field, reason), (Field::Address, Reason::Other));
    assert!(detail.contains("PutObject"), "{detail}");
}

#[tokio::test]
async fn a_pasted_address_is_trimmed_before_use() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let (_fake, mac) = signed_in().await;
    let input = ConnectionInput {
        address: format!("  {}/ \n", harness.address),
        ..harness.input("shelf")
    };
    let result = connect(&mac, input).await;
    assert!(matches!(result, ConnectResult::Connected(_)));
    assert_eq!(
        mac.keychain
            .secrets()
            .storage()
            .unwrap()
            .unwrap()
            .connection
            .address,
        harness.address
    );
}

#[tokio::test]
async fn new_keys_replace_the_saved_ones_only_when_they_work() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let (_fake, mac) = signed_in().await;
    connect(&mac, harness.input("shelf")).await;

    let mut wrong = harness.input("shelf");
    wrong.secret_key = "not-the-secret".into();
    let (field, _, _) = failure(connect(&mac, wrong).await);
    assert_eq!(field, Field::Keys);
    assert_eq!(
        mac.keychain
            .secrets()
            .storage()
            .unwrap()
            .unwrap()
            .connection
            .secret_key,
        SECRET
    );

    // The working remote survives a failed test: the archive is still reachable.
    let result = connect(&mac, harness.input("shelf")).await;
    assert!(matches!(result, ConnectResult::Connected(Stage::Create)));
}

#[tokio::test]
async fn an_unreachable_storage_sends_a_saved_connection_back_to_the_connection_screen() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let (fake, mac) = signed_in().await;
    connect(&mac, harness.input("shelf")).await;
    drop(harness);
    // A new launch: the connection is saved, no words yet, and the storage is gone.
    let relaunched = mac.restarted(&fake, "A").await;
    assert_eq!(relaunched.backend.stage().await.unwrap(), Stage::Connect);
    assert_eq!(
        relaunched
            .backend
            .saved_connection()
            .unwrap()
            .unwrap()
            .bucket,
        "shelf"
    );
}

#[tokio::test]
async fn nothing_is_saved_without_an_account_or_a_storage_already_saved() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let keychain = RawKeychain::default();
    let mac = backend(&keychain.secrets());
    mac.test_connection(harness.input("shelf")).await.unwrap();

    assert_eq!(
        mac.save_connection(harness.input("shelf"), false)
            .await
            .unwrap_err(),
        ACCOUNT_REQUIRED
    );

    assert!(keychain.text().is_none());
    assert_eq!(mac.stage().await.unwrap(), Stage::Connect);
    assert!(mac.saved_connection().unwrap().is_none());
}

#[tokio::test]
async fn another_bucket_or_address_is_refused_by_the_account_and_changes_nothing() {
    let harness = S3Harness::start(false).await;
    // The served folder caches its listing, so every bucket exists before the first request.
    harness.create_bucket("other");
    let (secrets, backend, _) = common::ready(&harness, "shelf").await;
    let elsewhere = ConnectionInput {
        address: harness.address.replace("127.0.0.1", "localhost"),
        ..harness.input("shelf")
    };
    backend.ensure_words_fit().await.unwrap();
    let item_before = secrets.load().unwrap().unwrap().to_json().unwrap();
    let remote_before = store_remote(&backend).await;

    for input in [harness.input("other"), elsewhere] {
        assert!(matches!(
            backend.test_connection(input.clone()).await.unwrap(),
            TestResult::Passed
        ));
        assert_eq!(
            backend.save_connection(input, false).await.unwrap_err(),
            "conflict"
        );
    }

    assert_eq!(
        secrets.load().unwrap().unwrap().to_json().unwrap(),
        item_before
    );
    assert_eq!(store_remote(&backend).await, remote_before);
    assert_eq!(backend.stage().await.unwrap(), Stage::Ready);
    // The verdict on the words was not asked again: the storage is gone and it still stands.
    drop(harness);
    backend.ensure_words_fit().await.unwrap();
}

#[tokio::test]
async fn testing_a_connection_saves_nothing() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let keychain = RawKeychain::default();
    let mac = backend(&keychain.secrets());

    let passed = mac.test_connection(harness.input("shelf")).await.unwrap();
    assert!(matches!(passed, TestResult::Passed));
    let mut wrong = harness.input("shelf");
    wrong.secret_key = "not-the-secret".into();
    assert!(matches!(
        mac.test_connection(wrong).await.unwrap(),
        TestResult::Failed(_)
    ));

    assert!(
        keychain.text().is_none(),
        "the Keychain item was not written"
    );
    assert_eq!(mac.stage().await.unwrap(), Stage::Connect);
    assert!(mac.saved_connection().unwrap().is_none());
    let client = mac.engine().await.unwrap().client().clone();
    let remotes = client
        .call("config/listremotes", serde_json::json!({}))
        .await
        .unwrap();
    assert!(
        !common::has_remote(&remotes, "store"),
        "the working remote was not defined"
    );
}

#[tokio::test]
async fn a_save_needs_the_values_the_last_test_passed() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    harness.create_bucket("other");
    let (_fake, mac) = signed_in().await;
    let backend = &mac.backend;

    assert_eq!(
        backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap_err(),
        "not tested"
    );
    backend
        .test_connection(harness.input("shelf"))
        .await
        .unwrap();
    assert_eq!(
        backend
            .save_connection(harness.input("other"), false)
            .await
            .unwrap_err(),
        "not tested"
    );
    let mut wrong = harness.input("shelf");
    wrong.secret_key = "not-the-secret".into();
    backend.test_connection(wrong).await.unwrap();
    assert_eq!(
        backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap_err(),
        "not tested"
    );
    assert!(mac.storages().is_empty(), "nothing was saved");

    // Spaces around a tested value do not make it another value.
    backend
        .test_connection(harness.input("shelf"))
        .await
        .unwrap();
    let mut padded = harness.input("shelf");
    padded.bucket = " shelf ".into();
    assert_eq!(
        backend.save_connection(padded, false).await.unwrap(),
        Stage::Create
    );
}

/// The same endpoint under an address that is not this Mac's own, though it reaches it: `0.0.0.0` is neither `127.0.0.0/8`, `::1` nor `localhost`.
fn plain_http_elsewhere(harness: &S3Harness, bucket: &str) -> ConnectionInput {
    ConnectionInput {
        address: harness.address.replace("127.0.0.1", "0.0.0.0"),
        ..harness.input(bucket)
    }
}

#[tokio::test]
async fn plain_http_elsewhere_is_refused_without_the_owners_yes_and_changes_nothing() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let (_fake, mac) = with_archive(&harness, "shelf").await;
    let backend = &mac.backend;
    let input = plain_http_elsewhere(&harness, "shelf");
    assert!(matches!(
        backend.test_connection(input.clone()).await.unwrap(),
        TestResult::Passed
    ));
    let before = mac.keychain.text();

    assert_eq!(
        backend
            .save_connection(input.clone(), false)
            .await
            .unwrap_err(),
        PLAIN_HTTP
    );
    assert_eq!(mac.keychain.text(), before);
    assert!(!backend.saved_connection().unwrap().unwrap().plain_http);

    // Other values than the tested ones are not judged by the address that was tested.
    let untested = ConnectionInput {
        bucket: "other".into(),
        ..input.clone()
    };
    assert_eq!(
        backend.save_connection(untested, false).await.unwrap_err(),
        "not tested"
    );

    // With the yes the address meets the rules every address meets: an account keeps its own.
    assert_eq!(
        backend.save_connection(input, true).await.unwrap_err(),
        "conflict"
    );
    assert_eq!(mac.storages().len(), 1);
    assert_eq!(
        backend.saved_connection().unwrap().unwrap().address,
        harness.address
    );
}

#[tokio::test]
async fn a_plain_http_address_that_passes_its_test_while_it_is_being_saved_is_refused_all_the_same()
{
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let secrets = mock_secrets();
    let mac = backend(&secrets);
    let input = plain_http_elsewhere(&harness, "shelf");
    // The save is asked for while the test of the same values runs: it is tested only once the save's turn comes.
    let (tested, saved) = tokio::join!(
        mac.test_connection(input.clone()),
        mac.save_connection(input.clone(), false)
    );
    assert!(matches!(tested.unwrap(), TestResult::Passed));
    assert_eq!(saved.unwrap_err(), PLAIN_HTTP);
    assert!(secrets.load().unwrap().is_none());
}

#[tokio::test]
async fn new_keys_for_the_saved_plain_http_address_are_saved_without_asking_again() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let (_fake, mac) = signed_in().await;
    let input = plain_http_elsewhere(&harness, "shelf");
    // The owner's yes for the first save.
    assert!(matches!(
        mac.backend.test_connection(input.clone()).await.unwrap(),
        TestResult::Passed
    ));
    mac.backend
        .save_connection(input.clone(), true)
        .await
        .unwrap();
    assert!(mac.backend.saved_connection().unwrap().unwrap().plain_http);

    let result = connect(&mac, input).await;

    assert!(matches!(result, ConnectResult::Connected(Stage::Create)));
}

/// What rclone holds for the working remote and the vault over it, to compare before and after a refused save.
async fn store_remote(backend: &rckeep_lib::backend::Backend) -> serde_json::Value {
    let client = backend.engine().await.unwrap().client().clone();
    let mut remotes = serde_json::Map::new();
    for name in ["store", "vault"] {
        let config = client
            .call("config/get", serde_json::json!({ "name": name }))
            .await
            .unwrap();
        remotes.insert(name.into(), config);
    }
    remotes.into()
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_is_refused_while_a_transfer_runs_and_changes_nothing() {
    let harness = S3Harness::start(false).await;
    let (_fake, mac) = with_archive(&harness, "shelf").await;
    let (backend, log, secrets) = (&mac.backend, &mac.log, mac.keychain.secrets());
    let item_before = secrets.load().unwrap().unwrap().to_json().unwrap();
    let remote_before = store_remote(backend).await;
    let folder = tempfile::TempDir::new().unwrap();
    std::fs::write(folder.path().join("big.bin"), common::noise(2_000_000, 1)).unwrap();
    let client = backend.engine().await.unwrap().client().clone();
    client
        .call("core/bwlimit", serde_json::json!({ "rate": "1M" }))
        .await
        .unwrap();
    let id = backend
        .start_upload(common::request(folder.path(), "busy", false, false))
        .await
        .unwrap();

    // Testing only reads, so it goes on; the save of keys that work waits.
    assert!(matches!(
        backend
            .test_connection(harness.input("shelf"))
            .await
            .unwrap(),
        TestResult::Passed
    ));
    assert_eq!(
        backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap_err(),
        "busy"
    );
    assert_eq!(
        secrets.load().unwrap().unwrap().to_json().unwrap(),
        item_before
    );
    assert_eq!(store_remote(backend).await, remote_before);

    common::ended(log, &id).await;
    assert_eq!(
        backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap(),
        Stage::Ready
    );
    assert_ne!(store_remote(backend).await, remote_before);
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_while_an_update_installs_says_so_and_changes_nothing_nor_releases_the_lock() {
    let harness = S3Harness::start(false).await;
    let (_fake, mac) = with_archive(&harness, "shelf").await;
    let (backend, secrets) = (&mac.backend, mac.keychain.secrets());
    let item_before = secrets.load().unwrap().unwrap().to_json().unwrap();
    let remote_before = store_remote(backend).await;
    backend
        .test_connection(harness.input("shelf"))
        .await
        .unwrap();

    assert!(backend.begin_update());
    assert_eq!(
        backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap_err(),
        "updating"
    );
    assert_eq!(
        secrets.load().unwrap().unwrap().to_json().unwrap(),
        item_before
    );
    assert_eq!(store_remote(backend).await, remote_before);
    // The refused save did not release the update's lock.
    assert_eq!(
        backend.start_unzip("/nowhere.zip".into()).unwrap_err(),
        "updating"
    );

    backend.end_update();
    assert_eq!(
        backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap(),
        Stage::Ready
    );
}

#[tokio::test]
async fn saving_the_same_storage_again_keeps_its_id_and_words() {
    let harness = S3Harness::start(false).await;
    let (_fake, mac) = with_archive(&harness, "shelf").await;
    let secrets = mac.keychain.secrets();
    let before = secrets.storage().unwrap().unwrap();

    let again = connect(&mac, harness.input("shelf")).await;
    assert!(matches!(again, ConnectResult::Connected(Stage::Ready)));
    let after = secrets.storage().unwrap().unwrap();
    assert_eq!(after.id, before.id);
    assert_eq!(after.recovery, before.recovery);
    assert_eq!(
        after.recovery.as_deref(),
        mac.account()["words"].as_str(),
        "the account's words stay"
    );
}
