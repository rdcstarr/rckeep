//! The words a storage had before the account brought others: kept, and opened with when the owner asks for it, never by themselves.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::backend::{SaveFailure, UNREACHABLE, WRONG_WORDS};
use rckeep_lib::storages::content_hash;
use rckeep_lib::vault::JoinResult;
use serde_json::{Value, json};
use uuid::Uuid;

use super::common::{S3Harness, ended, request};
use super::fake::Fake;
use super::harness::{EMAIL, Mac, Owner, connection, fresh_words, live_storages};

/// The id of the one storage of these stories.
const ID: &str = "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1";

/// The service, the buckets, and two accounts: the one the story is in, whose words made `theirs`, and another, whose words made `mine`.
struct Story {
    fake: Fake,
    harness: S3Harness,
    owner: Owner,
    other: Owner,
}

/// Makes the vault of `bucket` with the words of `owner`, and an archive in it called `docs`.
async fn archive(fake: &Fake, harness: &S3Harness, owner: &Owner, bucket: &str) {
    let maker = Mac::new(fake, "Maker").await;
    maker.sign_in_as(fake, owner);
    maker.add_storage(harness, bucket).await;
    let folder = tempfile::TempDir::new().unwrap();
    std::fs::write(folder.path().join("a.txt"), "alpha").unwrap();
    let id = maker
        .backend
        .start_upload(request(folder.path(), "docs", false, false))
        .await
        .unwrap();
    ended(&maker.log, &id).await;
    maker.backend.shutdown();
}

/// Starts the service and the two archives, and leaves the account of the story with its words only.
async fn story() -> Story {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    harness.create_bucket("theirs");
    harness.create_bucket("mine");
    let owner = fake.open_account(EMAIL).await;
    let other = fake.open_account("other@example.test").await;
    archive(&fake, &harness, &owner, "theirs").await;
    archive(&fake, &harness, &other, "mine").await;
    let words = fake
        .vault(EMAIL)
        .into_iter()
        .filter(|item| item.kind == "phrase")
        .collect();
    fake.restore_vault(EMAIL, words);
    Story {
        fake,
        harness,
        owner,
        other,
    }
}

impl Story {
    /// Makes the account list the storage in `bucket` with its own words, at `revision`, and returns the hash a Mac keeps of that item.
    fn serve(&self, bucket: &str, revision: u64) -> String {
        let item = self.owner.seal(
            Uuid::parse_str(ID).unwrap(),
            revision,
            &connection(&self.harness.address, bucket),
            &self.owner.words,
        );
        let words = self
            .fake
            .vault(EMAIL)
            .into_iter()
            .filter(|item| item.kind == "phrase");
        let hash = content_hash(&URL_SAFE_NO_PAD.decode(&item.ciphertext).unwrap());
        let served = words.chain([item]).collect();
        self.fake.restore_vault(EMAIL, served);
        hash
    }

    /// A signed-in Mac of the account that holds the storage in `bucket` with the other account's words, and whatever else `more` says of it.
    async fn mac(&self, bucket: &str, more: Value) -> Mac {
        let mac = Mac::new(&self.fake, "Mac").await;
        let mut storage = json!({
            "id": ID, "revision": 0, "hash": "",
            "connection": connection(&self.harness.address, bucket),
            "recovery": self.other.words,
        });
        for (name, value) in more.as_object().unwrap() {
            storage[name] = value.clone();
        }
        let token = self.fake.open_session(EMAIL, "Mac");
        mac.seed(
            &self.owner.account_part(&self.fake, &token),
            Some(vec![storage]),
        );
        mac
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn words_the_account_brought_newer_do_not_cost_this_mac_the_ones_that_open_the_archive() {
    let story = story().await;
    let mac = story
        .mac("mine", json!({ "revision": 1, "hash": "first" }))
        .await;
    story.serve("mine", 2);
    mac.backend.sync_account().await.unwrap();
    assert_eq!(mac.storages()[0]["recovery"], story.owner.words);
    assert_eq!(mac.storages()[0]["formerWords"], json!([story.other.words]));
    let written = story.fake.taken("put-vault-items-uuid");

    // The words it was given do not open the archive. The ones it had do, and that is the owner's to say: a storage that
    // answers with what it once held could otherwise bring back words that were given up.
    assert!(
        mac.backend
            .saved_connection()
            .unwrap()
            .unwrap()
            .former_words
    );
    for _ in 0..2 {
        assert_eq!(mac.backend.list_archives().await.unwrap_err(), WRONG_WORDS);
    }
    assert_eq!(mac.storages()[0]["recovery"], story.owner.words);
    assert_eq!(story.fake.taken("put-vault-items-uuid"), written);

    assert_eq!(
        mac.backend.join_former_words().await.unwrap(),
        JoinResult::Joined
    );

    assert_eq!(mac.storages()[0]["recovery"], story.other.words);
    assert_eq!(
        mac.storages()[0]["formerWords"],
        json!([story.other.words, story.owner.words])
    );
    assert_eq!(mac.backend.list_archives().await.unwrap()[0].name, "docs");
    // The account holds them now, so the same listing changes nothing here.
    let stored = story.fake.taken("put-vault-items-uuid");
    assert_eq!(stored, written + 1);
    mac.backend.sync_account().await.unwrap();
    assert_eq!(story.fake.taken("put-vault-items-uuid"), stored);
    assert_eq!(mac.storages()[0]["recovery"], story.other.words);
    assert_eq!(mac.storages()[0]["revision"], 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn former_words_that_could_not_be_tried_are_not_said_to_open_nothing() {
    let story = story().await;
    let mac = story
        .mac(
            "mine",
            json!({
                "revision": 2, "hash": "h", "formerWords": [story.owner.words],
                "connection": connection("http://127.0.0.1:9", "mine"),
            }),
        )
        .await;
    let before = mac.item();
    assert_eq!(
        mac.backend.join_former_words().await.unwrap_err(),
        SaveFailure::Storage(UNREACHABLE.to_string())
    );
    assert_eq!(mac.item(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn former_words_that_open_nothing_change_nothing_and_a_storage_without_any_offers_none() {
    let story = story().await;
    let lost = fresh_words();
    let mac = story
        .mac(
            "mine",
            json!({ "revision": 2, "hash": "h", "recovery": lost, "formerWords": [story.owner.words] }),
        )
        .await;
    let before = mac.item();
    assert_eq!(
        mac.backend.join_former_words().await.unwrap(),
        JoinResult::Mismatch
    );
    assert_eq!(mac.item(), before);
    mac.backend.shutdown();

    let mac = story
        .mac("mine", json!({ "revision": 2, "hash": "h" }))
        .await;
    assert!(
        !mac.backend
            .saved_connection()
            .unwrap()
            .unwrap()
            .former_words
    );
    assert_eq!(
        mac.backend.join_former_words().await.unwrap(),
        JoinResult::Mismatch
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn words_the_owner_types_take_the_place_of_the_ones_that_failed_and_those_are_kept() {
    let story = story().await;
    let lost = fresh_words();
    let hash = story.serve("mine", 2);
    let mac = story
        .mac(
            "mine",
            json!({ "revision": 2, "hash": hash, "recovery": lost }),
        )
        .await;
    mac.backend
        .join_archive(story.other.words.clone())
        .await
        .unwrap();
    assert_eq!(mac.storages()[0]["recovery"], story.other.words);
    assert_eq!(mac.storages()[0]["formerWords"], json!([lost]));
}

/// A Mac whose words were replaced by the account's, which do not open the archive, while its former ones do.
async fn taken_over(story: &Story) -> Mac {
    let mac = story
        .mac("mine", json!({ "revision": 1, "hash": "first" }))
        .await;
    story.serve("mine", 2);
    mac.backend.sync_account().await.unwrap();
    assert_eq!(mac.storages()[0]["formerWords"], json!([story.other.words]));
    mac
}

#[tokio::test(flavor = "multi_thread")]
async fn former_words_are_stored_in_the_account_before_this_mac_uses_them() {
    let story = story().await;
    let mac = taken_over(&story).await;

    assert_eq!(
        mac.backend.join_former_words().await.unwrap(),
        JoinResult::Joined
    );

    let held = live_storages(&story.fake)
        .into_iter()
        .find(|item| item.id == ID)
        .unwrap();
    assert_eq!(story.owner.open(&held)["recovery"], story.other.words);
    assert_eq!(mac.storages()[0]["recovery"], story.other.words);
    assert_eq!(mac.backend.list_archives().await.unwrap()[0].name, "docs");
}

#[tokio::test(flavor = "multi_thread")]
async fn former_words_that_meet_another_macs_change_take_it_in_and_say_so() {
    let story = story().await;
    let mac = taken_over(&story).await;
    // Another Mac stored a newer version of the storage since this Mac last asked.
    let newer = story.serve("mine", 3);

    let result = mac.backend.join_former_words().await;

    match result {
        Err(SaveFailure::Account(error)) => assert_eq!(error.code, "conflict"),
        other => panic!("not refused as a conflict: {other:?}"),
    }
    assert_eq!(mac.storages()[0]["revision"], 3);
    assert_eq!(mac.storages()[0]["hash"], newer);
}

#[tokio::test(flavor = "multi_thread")]
async fn former_words_are_not_put_back_while_the_account_cannot_be_reached() {
    let story = story().await;
    let mac = taken_over(&story).await;
    let before = mac.item();
    story.fake.mock.close().await;

    let result = mac.backend.join_former_words().await;

    match result {
        Err(SaveFailure::Account(error)) => {
            assert!(
                ["unreachable", "no_answer"].contains(&error.code),
                "{error:?}"
            );
        }
        other => panic!("not refused with an account error: {other:?}"),
    }
    assert_eq!(mac.item(), before);
    assert_eq!(mac.backend.list_archives().await.unwrap_err(), WRONG_WORDS);
}
