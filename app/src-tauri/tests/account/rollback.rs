//! An account service that replays what the account once held: nothing at or below what this Mac has seen of a storage is taken, written or settled, whichever way it is offered.

use rckeep_lib::account::state::NoticeKind;
use serde_json::{Value, json};
use uuid::Uuid;

use super::common::S3Harness;
use super::fake::{Fake, Stored};
use super::harness::{EMAIL, Mac, Owner, connection};
use super::mock::Reply;

/// The id of the one storage of these stories.
const ID: &str = "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1";

/// The service, the bucket and the account of a story.
struct Story {
    fake: Fake,
    harness: S3Harness,
    owner: Owner,
}

/// Starts a service with an account that holds only its words, and a bucket with an archive that they open.
async fn story() -> Story {
    let fake = Fake::start().await;
    let harness = S3Harness::start(false).await;
    let owner = fake.open_account(EMAIL).await;
    let maker = Mac::new(&fake, "Maker").await;
    maker.sign_in_as(&fake, &owner);
    maker.add_storage(&harness, "shelf").await;
    maker.backend.shutdown();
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
    }
}

impl Story {
    /// The bucket's connection with keys that open it; `mark` tells one from another without closing it.
    fn opening(&self, mark: &str) -> Value {
        let mut connection = connection(&self.harness.address, "shelf");
        connection["region"] = json!(mark);
        connection
    }

    /// The bucket's connection with keys that were rotated away.
    fn closed(&self) -> Value {
        let mut connection = connection(&self.harness.address, "shelf");
        connection["secretKey"] = json!("rotated-away");
        connection
    }

    /// An item of the storage as a Mac of the account once sealed it.
    fn item(&self, revision: u64, connection: &Value) -> Stored {
        self.owner.seal(
            Uuid::parse_str(ID).unwrap(),
            revision,
            connection,
            &self.owner.words,
        )
    }

    /// Makes the account list its words and `items`.
    fn serve(&self, items: Vec<Stored>) {
        let words = self
            .fake
            .vault(EMAIL)
            .into_iter()
            .filter(|item| item.kind == "phrase");
        let served = words.chain(items).collect();
        self.fake.restore_vault(EMAIL, served);
    }

    /// The storage item the account holds now.
    fn held(&self) -> Option<Stored> {
        self.fake
            .vault(EMAIL)
            .into_iter()
            .find(|item| item.kind == "storage")
    }

    /// A signed-in Mac that holds the storage with `connection` and whatever else `more` says of it.
    async fn mac(&self, connection: &Value, more: Value) -> Mac {
        let mac = Mac::new(&self.fake, "Mac").await;
        let mut storage = json!({
            "id": ID, "revision": 0, "hash": "",
            "connection": connection, "recovery": self.owner.words,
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

/// The mark of the storage a Mac holds that tells one connection from another.
fn region(mac: &Mac) -> Value {
    mac.storages()[0]["connection"]["region"].clone()
}

/// The notice of this kind that a Mac shows, if it shows one.
fn notice(mac: &Mac, kind: NoticeKind) -> Option<String> {
    mac.state()
        .notices
        .into_iter()
        .find(|notice| notice.kind == kind)
        .map(|notice| notice.id)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_that_names_one_storage_twice_is_refused_whole() {
    let story = story().await;
    let mac = story.mac(&story.opening("second"), json!({})).await;
    let before = mac.item();
    // The newest item and an older one whose keys were rotated away, in either order.
    let (newest, oldest) = (
        story.item(3, &story.opening("third")),
        story.item(1, &story.closed()),
    );
    for listing in [
        vec![newest.clone(), oldest.clone()],
        vec![oldest.clone(), newest.clone()],
    ] {
        story.serve(listing.clone());
        assert!(mac.backend.sync_account().await.is_err());
        assert_eq!(mac.item(), before);
        // And nothing was written over what the account holds.
        let held: Vec<u64> = story
            .fake
            .vault(EMAIL)
            .iter()
            .filter(|item| item.kind == "storage")
            .map(|item| item.revision)
            .collect();
        assert_eq!(
            held,
            listing.iter().map(|item| item.revision).collect::<Vec<_>>()
        );
    }
    // Listed once, it is what it always was.
    story.serve(vec![newest]);
    mac.backend.sync_account().await.unwrap();
    assert_eq!(region(&mac), "third");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_that_names_the_words_twice_is_refused_too() {
    let story = story().await;
    let mac = story.mac(&story.opening("mine"), json!({})).await;
    let twice: Vec<Stored> = story
        .fake
        .vault(EMAIL)
        .into_iter()
        .cycle()
        .take(2)
        .collect();
    story.fake.restore_vault(EMAIL, twice);
    assert!(mac.backend.sync_account().await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_again_is_above_what_was_refused_and_not_only_above_what_is_served() {
    let story = story().await;
    let mac = story
        .mac(
            &story.opening("mine"),
            json!({ "revision": 7, "hash": "h" }),
        )
        .await;
    story.serve(vec![story.item(3, &story.opening("third"))]);
    mac.backend.sync_account().await.unwrap();
    let old = notice(&mac, NoticeKind::OldData).unwrap();

    mac.backend.account_save_again(&old).await.unwrap();

    assert_eq!(story.held().unwrap().revision, 8);
    assert_eq!(mac.storages()[0]["revision"], 8);
    story.serve(vec![story.item(6, &story.opening("replayed"))]);
    mac.backend.sync_account().await.unwrap();
    assert_eq!(region(&mac), "mine");
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_missing_storage_again_is_above_its_removal_too() {
    let story = story().await;
    let mac = story
        .mac(
            &story.opening("mine"),
            json!({ "revision": 2, "hash": "h" }),
        )
        .await;
    mac.backend.sync_account().await.unwrap();
    let missing = notice(&mac, NoticeKind::Missing).unwrap();
    let mut item = mac.item();
    item["removed"] = json!([{ "id": ID, "revision": 9, "hash": "removed once" }]);
    mac.keychain.put(&item.to_string());

    mac.backend.account_save_again(&missing).await.unwrap();

    assert_eq!(story.held().unwrap().revision, 10);
}

/// A Mac with a notice to save again, whose connection to the service was dropped, so that saving begins by reaching it.
async fn about_to_save_again(story: &Story) -> (Mac, String) {
    let mac = story
        .mac(
            &story.opening("mine"),
            json!({ "revision": 6, "hash": "sixth" }),
        )
        .await;
    story.serve(vec![story.item(3, &story.opening("third"))]);
    mac.backend.sync_account().await.unwrap();
    let old = notice(&mac, NoticeKind::OldData).unwrap();
    // Set a password asks for the service's health afresh, and is not answered.
    story.fake.mock.arm("get-health", Reply::json(503, "{}"));
    let words = zeroize::Zeroizing::new(story.owner.words.clone());
    assert!(
        mac.backend
            .account_recover(EMAIL.into(), words)
            .await
            .is_err()
    );
    (mac, old)
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_again_ends_with_the_account_it_was_pressed_in() {
    let story = story().await;
    for leaves_for_another in [false, true] {
        let (mac, old) = about_to_save_again(&story).await;
        let gate = story.fake.gate("get-health");
        let saving = tokio::spawn({
            let backend = mac.backend.clone();
            async move { backend.account_save_again(&old).await }
        });
        gate.reached().await;
        // The owner leaves meanwhile, and the service never heard of it: the old session still works.
        story
            .fake
            .mock
            .arm("post-auth-logout", Reply::json(500, "{}"));
        mac.backend.account_log_out().await.unwrap();
        if leaves_for_another {
            let other = format!("other-{EMAIL}");
            let owner = story.fake.open_account(&other).await;
            let token = story.fake.open_session(&other, "Mac");
            let storages = mac.storages();
            mac.seed(&owner.account_part(&story.fake, &token), Some(storages));
        }
        let before = mac.item();
        let written = story.fake.taken("put-vault-items-uuid");
        gate.open();

        assert!(saving.await.unwrap().is_err());

        assert_eq!(story.fake.taken("put-vault-items-uuid"), written);
        assert_eq!(mac.item(), before);
        mac.backend.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_service_answers_after_the_account_was_left_is_not_taken_in() {
    let story = story().await;
    let (mac, old) = about_to_save_again(&story).await;
    // Another Mac saved first, so the write is answered with what the account holds.
    story.serve(vec![story.item(8, &story.opening("eighth"))]);
    // The write is already on its way when the account is left; its answer is an older copy of the storage.
    let gate = story.fake.gate("put-vault-items-uuid");
    let saving = tokio::spawn({
        let backend = mac.backend.clone();
        async move { backend.account_save_again(&old).await }
    });
    gate.reached().await;
    let mut item = mac.item();
    item.as_object_mut().unwrap().remove("account");
    item["storages"][0]["revision"] = json!(0);
    mac.keychain.put(&item.to_string());
    let before = mac.item();
    gate.open();
    let _ = saving.await.unwrap();

    assert_eq!(mac.item(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn conflicting_data_about_a_storage_can_be_saved_over() {
    let story = story().await;
    let mac = story
        .mac(
            &story.opening("mine"),
            json!({ "revision": 5, "hash": "h" }),
        )
        .await;
    story.serve(vec![story.item(5, &story.opening("another fifth"))]);
    mac.backend.sync_account().await.unwrap();
    let conflicting = notice(&mac, NoticeKind::ConflictingData).unwrap();

    mac.backend.account_save_again(&conflicting).await.unwrap();

    assert_eq!(story.held().unwrap().revision, 6);
    assert_eq!(mac.storages()[0]["revision"], 6);
    assert_eq!(region(&mac), "mine");
    assert!(mac.state().notices.is_empty());
}
