//! The Keychain item's versions: a newer one is never touched, and every field of the current one survives a save.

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

use rckeep_lib::backend::Backend;
use rckeep_lib::secrets::Secrets;
use rckeep_lib::storages::Item;
use rckeep_lib::vault::Stage;
use serde_json::{Value, json};

use account::fake::Fake;
use account::harness::{EMAIL, Mac};
use common::{RawKeychain, S3Harness, backend};

/// An item as some later version of the app would write it.
const FUTURE: &str = r#"{"version":3,"storages":[],"somethingNew":true}"#;

/// The stored text parsed as JSON.
fn stored(keychain: &RawKeychain) -> Value {
    serde_json::from_str(&keychain.text().unwrap()).unwrap()
}

#[tokio::test]
async fn a_version_2_item_round_trips_through_the_keychain() {
    let (keychain, secrets, _) = seeded("http://s3.example");
    let item = secrets.load().unwrap().unwrap();
    secrets.save(&item).unwrap();
    let first = keychain.text().unwrap();

    let again = secrets.load().unwrap().unwrap();
    assert_eq!(again.storages[0].id, item.storages[0].id);
    secrets.save(&again).unwrap();
    assert_eq!(keychain.text().unwrap(), first);
    assert_eq!(Item::parse(&first).unwrap().storages.len(), 2);
}

#[tokio::test]
async fn a_future_version_is_refused_and_not_overwritten() {
    let keychain = RawKeychain::default();
    keychain.put(FUTURE);
    let secrets = keychain.secrets();
    let mac = backend(&secrets);

    assert!(secrets.load().err().unwrap().contains("update the app"));
    assert!(secrets.storage().is_err());
    assert!(mac.stage().await.is_err());
    assert!(mac.saved_connection().is_err());
    assert!(
        secrets
            .save(&Item::default())
            .unwrap_err()
            .contains("update the app")
    );
    assert!(secrets.update_storage(|_| {}).is_err());
    assert!(secrets.clear().unwrap_err().contains("update the app"));
    assert!(mac.account_log_out().await.is_err());
    assert_eq!(keychain.text().as_deref(), Some(FUTURE));
}

#[tokio::test]
async fn an_item_that_is_not_there_is_saved_and_cleared_freely() {
    let keychain = RawKeychain::default();
    let secrets = keychain.secrets();
    assert!(secrets.load().unwrap().is_none());
    secrets.clear().unwrap();
    // With nothing to keep there is no item.
    secrets.save(&Item::default()).unwrap();
    assert!(keychain.text().is_none());
    let chosen = Item {
        server: Some("https://keep.example.test".into()),
        ..Item::default()
    };
    secrets.save(&chosen).unwrap();
    assert_eq!(
        stored(&keychain),
        json!({ "version": 2, "server": "https://keep.example.test", "storages": [] })
    );
    secrets.save(&Item::default()).unwrap();
    assert!(keychain.text().is_none());
    secrets.save(&chosen).unwrap();
    secrets.clear().unwrap();
    assert!(keychain.text().is_none());
}

/// The id of the storage this Mac is connected to in the fixture.
const FIRST: &str = "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1";

/// The id of the second storage of the fixture, which this Mac does not use.
const SECOND: &str = "b2b2b2b2-b2b2-4b2b-8b2b-b2b2b2b2b2b2";

/// An account with two storages and one removal mark.
fn fixture(address: &str) -> Value {
    json!({
        "version": 2,
        "account": {
            "server": "https://api.example",
            "email": "me@example.com",
            "accountId": "11111111-2222-4333-8444-555555555555",
            "token": "session-token",
            "ak": "ab".repeat(32),
            "words": "one two three four",
        },
        "storages": [
            {
                "id": FIRST, "revision": 4, "hash": "hash-of-first",
                "connection": { "address": address, "bucket": "shelf", "accessKeyId": "old-id", "secretKey": "old-secret", "region": "garage" },
                "recovery": "words of the first",
            },
            {
                "id": SECOND, "revision": 0, "hash": "",
                "connection": { "address": "http://elsewhere.example", "bucket": "second", "accessKeyId": "id-2", "secretKey": "secret-2", "region": "us-east-1" },
            },
        ],
        "removed": [{ "id": "c3c3c3c3-c3c3-4c3c-8c3c-c3c3c3c3c3c3", "revision": 9, "hash": "hash-of-removal" }],
    })
}

/// A Keychain item holding the fixture, with a handle to it and a backend over it.
fn seeded(address: &str) -> (RawKeychain, Secrets, Backend) {
    let keychain = RawKeychain::default();
    keychain.put(&fixture(address).to_string());
    let secrets = keychain.secrets();
    let mac = backend(&secrets);
    (keychain, secrets, mac)
}

#[tokio::test]
async fn the_connected_storage_is_the_first_and_loading_changes_nothing() {
    let (keychain, secrets, _) = seeded("http://s3.example");
    let first = secrets.storage().unwrap().unwrap();
    assert_eq!(first.id.to_string(), FIRST);
    assert_eq!(first.revision, 4);
    assert_eq!(first.hash, "hash-of-first");
    assert_eq!(first.recovery.as_deref(), Some("words of the first"));
    let item = secrets.load().unwrap().unwrap();
    assert_eq!(item.account.as_ref().unwrap().server, "https://api.example");
    assert_eq!(item.storages.len(), 2);
    assert_eq!(stored(&keychain), fixture("http://s3.example"));
}

#[tokio::test]
async fn saving_the_loaded_item_writes_back_every_field_of_it() {
    let (keychain, secrets, _) = seeded("http://s3.example");
    secrets.save(&secrets.load().unwrap().unwrap()).unwrap();
    assert_eq!(stored(&keychain), fixture("http://s3.example"));
}

#[tokio::test]
async fn updating_the_storage_changes_only_the_first_storage_and_nothing_else() {
    let (keychain, secrets, _) = seeded("http://s3.example");
    let changed = secrets
        .update_storage(|storage| storage.hash = "changed".into())
        .unwrap();
    assert_eq!(changed.id.to_string(), FIRST);

    let mut expected = fixture("http://s3.example");
    expected["storages"][0]["hash"] = json!("changed");
    assert_eq!(stored(&keychain), expected);
}

#[tokio::test]
async fn new_keys_for_a_storage_in_an_account_whose_service_cannot_be_reached_change_nothing() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    // The fixture's service does not exist, so the account cannot take the change first.
    let (keychain, _, mac) = seeded(&harness.address);

    let tested = mac.test_connection(harness.input("shelf")).await.unwrap();
    assert!(matches!(tested, rckeep_lib::connection::TestResult::Passed));
    assert_eq!(
        mac.save_connection(harness.input("shelf"), false)
            .await
            .unwrap_err(),
        rckeep_lib::backend::SaveFailure::Account(rckeep_lib::account::AccountError::new(
            "unreachable"
        ))
    );
    assert_eq!(stored(&keychain), fixture(&harness.address));
}

#[tokio::test]
async fn another_address_or_bucket_is_refused_inside_an_account_and_changes_nothing() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    harness.create_bucket("other");
    let (keychain, _, mac) = seeded(&harness.address);

    let tested = mac.test_connection(harness.input("other")).await.unwrap();
    assert!(matches!(tested, rckeep_lib::connection::TestResult::Passed));
    assert_eq!(
        mac.save_connection(harness.input("other"), false)
            .await
            .unwrap_err(),
        "conflict"
    );
    assert_eq!(stored(&keychain), fixture(&harness.address));
}

#[tokio::test]
async fn the_same_bucket_at_another_address_is_refused_inside_an_account_and_changes_nothing() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let (keychain, _, mac) = seeded(&harness.address);
    let mut elsewhere = harness.input("shelf");
    elsewhere.address = harness.address.replace("127.0.0.1", "localhost");
    assert_ne!(elsewhere.address, harness.address);

    let tested = mac.test_connection(elsewhere.clone()).await.unwrap();
    assert!(matches!(tested, rckeep_lib::connection::TestResult::Passed));
    assert_eq!(
        mac.save_connection(elsewhere, false).await.unwrap_err(),
        "conflict"
    );
    assert_eq!(stored(&keychain), fixture(&harness.address));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_storage_of_an_account_without_one_is_saved_with_the_account_kept() {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "A").await;
    mac.sign_in_as(&fake, &owner);
    let mut bare = mac.item();
    bare["removed"] = fixture(&harness.address)["removed"].clone();
    mac.keychain.put(&bare.to_string());
    // Written once by the app, so that what is compared is the shape it writes.
    let secrets = mac.keychain.secrets();
    secrets.save(&secrets.load().unwrap().unwrap()).unwrap();
    let bare = mac.item();

    let saved = common::connect(&mac.backend, harness.input("shelf")).await;
    assert!(matches!(
        saved,
        common::ConnectResult::Connected(Stage::Create)
    ));

    let written = mac.item();
    assert_eq!(written["account"], bare["account"]);
    assert_eq!(written["removed"], bare["removed"]);
    assert_eq!(written["storages"].as_array().unwrap().len(), 1);
}
