//! Every command against a service that answers every request with a refusal or with nothing: none may hang, and none may leave a lock held.

use std::time::Duration;

use rckeep_lib::account::provider::Provider;
use rckeep_lib::connection::TestResult;
use rckeep_lib::keys::ApprovalWords;
use serde_json::json;
use zeroize::Zeroizing;

use super::fake::Hostile;
use super::harness::{EMAIL, Mac, Pair, connection, fresh_words, pair, storage_id};

/// Wraps a secret as the commands take it.
fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

/// What the commands that hold a signed-in Mac are asked, by number.
const SIGNED_IN: usize = 16;

/// What the commands of a Mac that is signed out are asked, by number.
const SIGNED_OUT: usize = 9;

/// Runs command number `which` of a signed-in Mac, whatever it answers.
async fn signed_in(mac: &Mac, which: usize, notice: &str, words: &str, input: serde_json::Value) {
    let backend = &mac.backend;
    let six = ApprovalWords::generate().unwrap().text().to_string();
    let id = "11111111-1111-4111-8111-111111111111";
    match which {
        0 => drop(backend.account_log_out_others().await),
        1 => drop(backend.account_approvals().await),
        2 => drop(backend.account_approve(id, secret(&six)).await),
        3 => drop(backend.account_deny(id).await),
        4 => drop(
            backend
                .account_change_password(
                    secret("a"),
                    secret("another-long-passphrase-with-words-3821"),
                )
                .await,
        ),
        5 => drop(
            backend
                .account_oauth_connect(Provider::Google, secret("a"))
                .await,
        ),
        6 => drop(
            backend
                .account_oauth_disconnect(Provider::Google, secret("a"))
                .await,
        ),
        7 => drop(backend.account_sync_now().await),
        8 => drop(backend.sync_account().await),
        9 => backend.set_in_front(true).await,
        10 => drop(backend.account_save_again(notice).await),
        11 => {
            let input: rckeep_lib::connection::ConnectionInput =
                serde_json::from_value(input).unwrap();
            let tested = backend.test_connection(input.clone()).await.unwrap();
            assert!(matches!(tested, TestResult::Passed));
            drop(backend.save_connection(input, false).await);
        }
        12 => drop(backend.join_archive(words.to_string()).await),
        13 => drop(backend.create_archive().await),
        14 => drop(backend.account_set_server(None).await),
        15 => drop(backend.account_oauth_start(Provider::Google).await),
        _ => unreachable!(),
    }
}

/// Runs command number `which` of a Mac that is signed out, whatever it answers.
async fn signed_out(mac: &Mac, which: usize, fake_base: &str) {
    let backend = &mac.backend;
    let words = fresh_words();
    match which {
        0 => drop(
            backend
                .account_register(EMAIL.into(), secret("correct-horse-battery-staple-9047"))
                .await,
        ),
        1 => drop(
            backend
                .account_sign_in(EMAIL.into(), secret("correct-horse-battery-staple-9047"))
                .await,
        ),
        2 => drop(backend.account_recover(EMAIL.into(), secret(&words)).await),
        3 => drop(backend.account_submit_code("12345678".into()).await),
        4 => drop(backend.account_resend_code().await),
        5 => drop(backend.account_oauth_start(Provider::Google).await),
        6 => drop(
            backend
                .account_set_server(Some(fake_base.to_string()))
                .await,
        ),
        7 => drop(backend.account_sync_now().await),
        8 => backend.set_in_front(true).await,
        _ => unreachable!(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_command_hangs_when_the_service_answers_everything_with_a_refusal_or_with_nothing() {
    for hostile in [
        Hostile::Status(401),
        Hostile::Status(426),
        Hostile::Status(429),
        Hostile::Silent,
    ] {
        let Pair {
            fake,
            harness,
            owner,
            a,
            ..
        } = pair().await;
        // The account holds an older version than this Mac, so there is a notice to save again.
        let snapshot = fake.vault(EMAIL);
        a.backend
            .test_connection(harness.input("shelf"))
            .await
            .unwrap();
        a.backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap();
        let mut older = snapshot.clone();
        let at = older
            .iter()
            .position(|item| item.kind == "storage")
            .unwrap();
        older[at] = owner.seal(
            storage_id(&fake),
            1,
            &connection(&harness.address, "shelf"),
            &owner.words,
        );
        fake.restore_vault(EMAIL, older);
        a.backend.sync_account().await.unwrap();
        let notice = a
            .state()
            .notices
            .into_iter()
            .find(|notice| notice.can_save_again)
            .expect("an older version is served")
            .id;
        let words = a.storages()[0]["recovery"].as_str().unwrap().to_string();
        let input = json!({ "address": harness.address, "bucket": "shelf", "accessKeyId": super::common::KEY_ID, "secretKey": super::common::SECRET });

        for which in 0..SIGNED_IN {
            // A session of its own for each command, since a refusal of one ends it.
            fake.set_hostile(None);
            let token = fake.open_session(EMAIL, "Mac");
            let mut part = owner.account_part(&fake, &token);
            part["hasPassword"] = json!(true);
            a.seed(&part, None);
            fake.set_hostile(Some(hostile));
            let run = signed_in(&a, which, &notice, &words, input.clone());
            tokio::time::timeout(Duration::from_secs(30), run)
                .await
                .unwrap_or_else(|_| panic!("command {which} hung against a hostile service"));
            // Nothing is left held: the lock of the Keychain item and the one of the transfers are free again.
            // A call that takes the lock of the Keychain item is the probe.
            let probe = a
                .backend
                .test_connection(serde_json::from_value(input.clone()).unwrap());
            tokio::time::timeout(Duration::from_secs(10), probe)
                .await
                .unwrap_or_else(|_| panic!("command {which} left the Keychain item locked"))
                .unwrap();
        }
        a.backend.shutdown();

        let out = Mac::new(&fake, "Out").await;
        let base = fake.base();
        for which in 0..SIGNED_OUT {
            let run = signed_out(&out, which, &base);
            tokio::time::timeout(Duration::from_secs(30), run)
                .await
                .unwrap_or_else(|_| panic!("signed-out command {which} hung"));
        }
        out.backend.shutdown();
    }
}
