//! A crash between any two steps of a change leaves the Keychain item as it was or complete, and the next start finishes the work.

use serde_json::{Value, json};

use super::common::{RawKeychain, S3Harness, SECRET};
use super::fake::Fake;
use super::harness::{EMAIL, MADE, Mac, quick};

/// Whether an item holds together: an account part is whole, ids are one each, and every storage says which version of it the account holds.
fn holds_together(item: &Value) {
    if let Some(account) = item.get("account").filter(|account| !account.is_null()) {
        for member in ["server", "email", "accountId", "ak", "words"] {
            assert!(account[member].is_string(), "the account has no {member}");
        }
    }
    let storages = item["storages"].as_array().unwrap();
    let mut ids: Vec<&str> = storages.iter().map(|s| s["id"].as_str().unwrap()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), storages.len());
    for storage in storages {
        assert!(storage["connection"]["secretKey"].is_string());
        assert!(storage["revision"].as_u64().unwrap() >= 1);
        assert!(!storage["hash"].as_str().unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_after_the_account_took_new_keys_and_before_this_mac_did_is_caught_up_by_the_next_sync()
 {
    let harness = S3Harness::start(false).await;
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let first = Mac::new(&fake, "First").await;
    first.sign_in_as(&fake, &owner);
    first.add_storage(&harness, "shelf").await;
    let item = first.item();
    first.backend.shutdown();

    // The keys are saved: the account takes the change, then the Mac's Keychain write dies.
    let keychain = RawKeychain::default();
    keychain.put(&item.to_string());
    let mut stale = item.clone();
    stale["storages"][0]["connection"]["region"] = json!("garage");
    keychain.put(&stale.to_string());
    let (secrets, writes) = keychain.dying_at(1);
    let dying = Mac::over_secrets(&fake, "Dying", keychain.clone(), secrets, quick()).await;
    let input = harness.input("shelf");
    assert!(matches!(
        dying.backend.test_connection(input.clone()).await.unwrap(),
        rckeep_lib::connection::TestResult::Passed
    ));
    assert!(dying.backend.save_connection(input, false).await.is_err());
    assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 1);
    dying.backend.shutdown();

    // The account holds the next version, and the Keychain still holds the one before with the old values.
    assert_eq!(
        fake.vault(EMAIL)
            .iter()
            .find(|i| i.kind == "storage")
            .unwrap()
            .revision,
        MADE + 1
    );
    let held: Value = serde_json::from_str(&keychain.text().unwrap()).unwrap();
    assert_eq!(held["storages"][0]["revision"], MADE);
    holds_together(&held);
    let again = Mac::over(&fake, "Again", keychain.clone()).await;
    again.backend.sync_account().await.unwrap();
    assert_eq!(again.storages()[0]["revision"], MADE + 1);
    assert_eq!(again.storages()[0]["connection"]["region"], "us-east-1");
    assert_eq!(again.storages()[0]["connection"]["secretKey"], SECRET);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_while_logging_out_leaves_the_account_whole_on_this_mac() {
    let harness = S3Harness::start(false).await;
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    let first = Mac::new(&fake, "First").await;
    first.sign_in_as(&fake, &owner);
    first.add_storage(&harness, "shelf").await;
    first.backend.shutdown();
    let keychain = first.keychain.clone();
    let before = keychain.text().unwrap();

    let (secrets, _) = keychain.dying_at(1);
    let dying = Mac::over_secrets(&fake, "Dying", keychain.clone(), secrets, quick()).await;
    assert!(dying.backend.account_log_out().await.is_err());
    // Neither the account nor the storage was half forgotten.
    assert_eq!(keychain.text().unwrap(), before);
    let again = Mac::over(&fake, "Again", keychain.clone()).await;
    assert!(again.state().signed_in);
    let out = again.backend.account_log_out().await.unwrap();
    // The first try ended the session on the service before it died, and the second forgets what this Mac held.
    assert_eq!(out.stage, rckeep_lib::vault::Stage::Connect);
    let held: Value = serde_json::from_str(&keychain.text().unwrap()).unwrap();
    assert!(held.get("account").is_none());
    assert!(held["storages"].as_array().unwrap().is_empty());
}
