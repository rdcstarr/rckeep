//! Adding a storage to an account: the account is asked first, and a Mac keeps nothing the account did not take.

use std::os::unix::fs::PermissionsExt;

use rckeep_lib::backend::SaveFailure;
use rckeep_lib::connection::TestResult;
use rckeep_lib::vault::Stage;

use super::common::S3Harness;
use super::fake::Fake;
use super::harness::{EMAIL, Mac, Owner, connection, live_storages};

/// A service holding an account, the buckets `buckets` served by the harness, and a Mac signed in to the account with nothing saved.
async fn start(buckets: &[&str]) -> (Fake, S3Harness, Owner, Mac) {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    // The served buckets are listed once, so every one a scenario uses exists before anybody looks.
    for bucket in buckets {
        harness.create_bucket(bucket);
    }
    let owner = fake.open_account(EMAIL).await;
    let mac = Mac::new(&fake, "A").await;
    mac.sign_in_as(&fake, &owner);
    (fake, harness, owner, mac)
}

/// Tests the connection to `bucket` and saves it, as the connection form does.
async fn save(mac: &Mac, harness: &S3Harness, bucket: &str) -> Result<Stage, SaveFailure> {
    let input = harness.input(bucket);
    let tested = mac.backend.test_connection(input.clone()).await.unwrap();
    assert!(
        matches!(tested, TestResult::Passed),
        "the bucket did not pass"
    );
    mac.backend.save_connection(input, false).await
}

/// A second Mac signed in to the account that has taken in what the account holds.
async fn second_mac(fake: &Fake, owner: &Owner) -> Mac {
    let mac = Mac::new(fake, "B").await;
    mac.sign_in_as(fake, owner);
    mac.backend.sync_account().await.unwrap();
    mac
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_connection_stores_the_storage_in_the_account_and_reads_it_back_before_this_mac_keeps_it()
 {
    let (fake, harness, owner, mac) = start(&["shelf"]).await;

    save(&mac, &harness, "shelf").await.unwrap();

    let items = live_storages(&fake);
    assert_eq!(items.len(), 1, "the account holds the storage");
    let content = owner.open(&items[0]);
    let held = connection(&harness.address, "shelf");
    for field in ["address", "bucket", "accessKeyId", "secretKey", "region"] {
        assert_eq!(content[field], held[field], "{field}");
    }
    let kept = &mac.storages()[0];
    assert_eq!(kept["id"], items[0].id);
    assert_eq!(kept["revision"], items[0].revision);
    assert!(items[0].revision >= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_is_not_saved_on_this_mac_when_the_account_cannot_be_reached() {
    let (fake, harness, _, mac) = start(&["shelf"]).await;
    let input = harness.input("shelf");
    mac.backend.test_connection(input.clone()).await.unwrap();
    fake.mock.close().await;

    let result = mac.backend.save_connection(input, false).await;

    match result {
        Err(SaveFailure::Account(error)) => {
            assert!(
                ["unreachable", "no_answer"].contains(&error.code),
                "{error:?}"
            );
        }
        other => panic!("not refused with an account error: {other:?}"),
    }
    assert!(mac.storages().is_empty(), "{:?}", mac.item());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_the_account_took_but_does_not_give_back_is_not_saved_on_this_mac() {
    let (fake, harness, _, mac) = start(&["shelf"]).await;
    let gate = fake.gate("put-vault-items-uuid");

    // The service takes the storage, then loses it before this Mac reads the account back.
    let (result, ()) = tokio::join!(save(&mac, &harness, "shelf"), async {
        gate.reached().await;
        let others = fake
            .vault(EMAIL)
            .into_iter()
            .filter(|item| item.kind != "storage")
            .collect();
        fake.restore_vault(EMAIL, others);
        gate.open();
    });

    assert!(matches!(result, Err(SaveFailure::Account(_))), "{result:?}");
    assert!(mac.storages().is_empty(), "{:?}", mac.item());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_is_refused_as_a_conflict_when_the_account_already_holds_another_storage() {
    let (fake, harness, owner, first) = start(&["first", "second"]).await;
    first.add_storage(&harness, "first").await;
    let second = Mac::new(&fake, "B").await;
    second.sign_in_as(&fake, &owner);

    let result = save(&second, &harness, "second").await;

    match result {
        Err(SaveFailure::Account(error)) => assert_eq!(error.code, "conflict"),
        other => panic!("not refused as a conflict: {other:?}"),
    }
    assert!(
        second
            .storages()
            .iter()
            .all(|storage| storage["connection"]["bucket"] != "second"),
        "{:?}",
        second.item()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_storage_the_account_took_survives_an_archive_that_could_not_be_made_and_another_mac_makes_it()
 {
    let (fake, harness, owner, first) = start(&["shelf"]).await;
    let bucket = harness.create_bucket("shelf");
    save(&first, &harness, "shelf").await.unwrap();
    std::fs::set_permissions(&bucket, std::fs::Permissions::from_mode(0o555)).unwrap();
    assert!(
        first.backend.create_archive().await.is_err(),
        "the bucket took the archive"
    );
    std::fs::set_permissions(&bucket, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        live_storages(&fake).len(),
        1,
        "the account holds the storage"
    );
    let second = second_mac(&fake, &owner).await;
    assert_eq!(second.backend.stage().await.unwrap(), Stage::Create);
    second.backend.create_archive().await.unwrap();
    assert_eq!(second.storages()[0]["recovery"], owner.words);
    assert_eq!(second.backend.stage().await.unwrap(), Stage::Ready);
    assert!(second.backend.list_archives().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_account_s_item_holds_the_account_s_words_when_the_archive_is_made_and_another_mac_is_ready()
 {
    let (fake, harness, owner, first) = start(&["shelf"]).await;
    save(&first, &harness, "shelf").await.unwrap();

    first.backend.create_archive().await.unwrap();

    let items = live_storages(&fake);
    assert_eq!(items.len(), 1);
    assert_eq!(owner.open(&items[0])["recovery"], owner.words);
    let second = second_mac(&fake, &owner).await;
    assert_eq!(second.backend.stage().await.unwrap(), Stage::Ready);
}
