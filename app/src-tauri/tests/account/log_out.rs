//! Logging out forgets everything this Mac holds of the account and its storages, whatever the account says.

use super::common::S3Harness;
use super::fake::{Fake, Stored};
use super::harness::{EMAIL, Mac, Owner, connection, live_storages, storage_id};

/// A Mac signed in to an account that holds its one storage, and everything the scenario may look at.
async fn with_a_storage() -> (Fake, S3Harness, Owner, Mac) {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    // The served buckets are listed once, so the one a scenario may serve later exists before anybody looks.
    harness.create_bucket("shelf");
    harness.create_bucket("elsewhere");
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "A").await;
    mac.sign_in_as(&fake, &owner);
    mac.add_storage(&harness, "shelf").await;
    (fake, harness, owner, mac)
}

/// The items of the account that are not storages.
fn others(fake: &Fake) -> Vec<Stored> {
    fake.vault(EMAIL)
        .into_iter()
        .filter(|item| item.kind != "storage")
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_forgets_the_account_and_its_storage_while_the_service_answers() {
    let (_fake, _harness, _owner, mac) = with_a_storage().await;

    mac.backend.account_log_out().await.unwrap();

    assert!(mac.holds_nothing(), "{}", mac.item());
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_forgets_the_account_and_its_storage_while_the_service_is_out_of_reach() {
    let (fake, _harness, _owner, mac) = with_a_storage().await;
    fake.mock.close().await;

    mac.backend.account_log_out().await.unwrap();

    assert!(mac.holds_nothing(), "{}", mac.item());
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_forgets_a_storage_the_account_stopped_listing() {
    let (fake, _harness, _owner, mac) = with_a_storage().await;
    fake.restore_vault(EMAIL, others(&fake));

    mac.backend.account_log_out().await.unwrap();

    assert!(mac.holds_nothing(), "{}", mac.item());
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_forgets_a_storage_the_account_stopped_listing_while_the_service_is_out_of_reach()
 {
    let (fake, _harness, _owner, mac) = with_a_storage().await;
    fake.restore_vault(EMAIL, others(&fake));
    mac.backend.sync_account().await.unwrap();
    fake.mock.close().await;

    mac.backend.account_log_out().await.unwrap();

    assert!(mac.holds_nothing(), "{}", mac.item());
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_forgets_a_storage_the_account_lists_with_other_content() {
    let (fake, harness, owner, mac) = with_a_storage().await;
    let held = live_storages(&fake).remove(0);
    let other = owner.seal(
        storage_id(&fake),
        held.revision,
        &connection(&harness.address, "elsewhere"),
        &owner.words,
    );
    let mut items = others(&fake);
    items.push(other);
    fake.restore_vault(EMAIL, items);

    mac.backend.account_log_out().await.unwrap();

    assert!(mac.holds_nothing(), "{}", mac.item());
}
