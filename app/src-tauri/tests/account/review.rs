//! What the correctness review found: each case against a service that remembers, with the storage in a real bucket where the bucket decides.

use std::time::Duration;

use rckeep_lib::account::state::NoticeKind;
use rckeep_lib::vault::Stage;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::common::RawKeychain;
use super::fake::{Fake, Hostile};
use super::harness::{
    EMAIL, MADE, Mac, Owner, PASSWORD, Pair, connection, fresh_words, pair, seed_bare_storage,
    storage_id,
};
use super::signin::create;

/// Wraps a secret as the commands take it.
fn secret(text: &str) -> Zeroizing<String> {
    Zeroizing::new(text.to_string())
}

/// How many notices of this kind a Mac shows.
fn notices(mac: &Mac, kind: NoticeKind) -> usize {
    mac.state()
        .notices
        .iter()
        .filter(|notice| notice.kind == kind)
        .count()
}

/// A Mac of `owner`'s account that holds two storages the account does not list, so that it shows two notices.
async fn holding_two_the_account_lacks(fake: &Fake, owner: &Owner) -> Mac {
    let mac = Mac::new(fake, "Mac").await;
    let token = fake.open_session(EMAIL, "Mac");
    let storage = |id: &str, bucket: &str| {
        json!({
            "id": id, "revision": 1, "hash": "held",
            "connection": connection("http://127.0.0.1:9", bucket), "recovery": owner.words,
        })
    };
    mac.seed(
        &owner.account_part(fake, &token),
        Some(vec![
            storage("a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1", "first"),
            storage("b2b2b2b2-b2b2-4b2b-8b2b-b2b2b2b2b2b2", "second"),
        ]),
    );
    mac
}

#[tokio::test(flavor = "multi_thread")]
async fn a_log_out_whose_engine_is_gone_still_answers_that_the_account_is_gone() {
    let Pair {
        fake,
        harness: _harness,
        owner,
        a,
        ..
    } = pair().await;
    // The account no longer lists the storage, and the notice for it is shown.
    let mut served = fake.vault(EMAIL);
    served.retain(|item| item.kind != "storage");
    fake.restore_vault(EMAIL, served);
    a.backend.sync_account().await.unwrap();
    assert!(!a.state().notices.is_empty());
    // A recovery is held at its new password.
    a.backend
        .account_recover(EMAIL.into(), secret(&owner.words))
        .await
        .unwrap();
    a.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    // The engine dies, so nothing of this Mac can be undefined in it.
    a.backend.shutdown();

    let out = a.backend.account_log_out().await;

    // The account is gone, so that is what is answered.
    assert!(out.unwrap().session_ended);
    // The next launch starts at Sign in, and nothing else is asked of the owner.
    let again = a.restarted(&fake, "A").await;
    assert_eq!(again.backend.stage().await.unwrap(), Stage::Connect);
    assert!(a.item()["account"].is_null());
    assert!(a.storages().is_empty());
    let finished = a.backend.account_finish_recovery(secret(PASSWORD)).await;
    assert_eq!(finished.unwrap_err().code, "code_expired");
    assert!(a.state().notices.is_empty() && !a.state().signed_in);
    // Nothing is left running against the service.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let asked = fake.mock.seen().len();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(fake.mock.seen().len(), asked);
}

/// How many rounds of the race on the published state run; `PUBLISH_ROUNDS` raises it for a long run.
fn publish_rounds() -> usize {
    std::env::var("PUBLISH_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(150)
}

/// How many threads keep the machine busy during the race on the published state; `PUBLISH_BURNERS` changes it.
fn publish_burners() -> usize {
    std::env::var("PUBLISH_BURNERS")
        .ok()
        .and_then(|burners| burners.parse().ok())
        .unwrap_or(24)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_state_emitted_is_the_state_the_screens_would_read_after_changes_at_the_same_moment()
 {
    let fake = Fake::start().await;
    let owner = fake.open_account(EMAIL).await;
    // The machine is busy, as it is when the app works: a thread is often stopped between computing the state and saying it.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let burners: Vec<_> = (0..publish_burners())
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
        })
        .collect();
    let (mut wrong, mut ran) = (0, 0);
    for _ in 0..publish_rounds() {
        // Each round starts from an account that holds nothing, or the items it carries would pile up round after round.
        fake.restore_vault(EMAIL, Vec::new());
        let mac = holding_two_the_account_lacks(&fake, &owner).await;
        // A service starved by the burners may fail a round's setup: that round says nothing and is not counted.
        if mac.backend.sync_account().await.is_err() || mac.state().notices.len() != 2 {
            continue;
        }
        ran += 1;
        let ids: Vec<String> = mac.state().notices.iter().map(|n| n.id.clone()).collect();
        // Two dismissals change the state while others only say it again.
        let others: Vec<String> = (0..6).map(|n| format!("other-{n}")).collect();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(ids.len() + others.len()));
        let threads: Vec<_> = ids
            .into_iter()
            .map(|id| (id, 1))
            .chain(others.into_iter().map(|id| (id, 20)))
            .map(|(id, times)| {
                let backend = mac.backend.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for _ in 0..times {
                        backend.account_dismiss_notice(&id).unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let emitted = mac.emitted(rckeep_lib::account::hub::ACCOUNT_EVENT);
        if emitted.last() != Some(&json!(mac.state())) {
            wrong += 1;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    for burner in burners {
        burner.join().unwrap();
    }
    assert_eq!(wrong, 0);
    assert!(ran * 10 >= publish_rounds() * 9, "only {ran} rounds ran");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn words_tried_on_the_live_remote_are_not_redefined_by_a_call_that_starts_meanwhile() {
    let Pair {
        fake: _fake,
        harness: _harness,
        b,
        ..
    } = pair().await;
    let words = b.storages()[0]["recovery"].as_str().unwrap().to_string();
    // Another command is always asking for the engine, which makes the remotes follow the Keychain whenever it has changed.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asking = tokio::spawn({
        let backend = b.backend.clone();
        let stop = stop.clone();
        async move {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = backend.engine().await;
                tokio::task::yield_now().await;
            }
        }
    });
    for round in 0..30 {
        let mut item = b.item();
        item["storages"][0]
            .as_object_mut()
            .unwrap()
            .remove("recovery");
        b.keychain.put(&item.to_string());

        let joined = b.backend.join_archive(words.clone()).await;

        assert_eq!(
            joined.unwrap(),
            rckeep_lib::vault::JoinResult::Joined,
            "round {round}"
        );
        assert_eq!(b.storages()[0]["recovery"], words.as_str());
        // The live remote holds the words: the archives are listed through it.
        b.backend.list_archives().await.unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    asking.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_log_out_that_cannot_ask_where_the_app_goes_next_sends_it_to_the_connection_screen() {
    let Pair {
        fake,
        harness: _harness,
        a,
        ..
    } = pair().await;
    let mut served = fake.vault(EMAIL);
    served.retain(|item| item.kind != "storage");
    fake.restore_vault(EMAIL, served);
    // With no words saved the stage would be read from the bucket, which the dead engine cannot do.
    let mut item = a.item();
    item["storages"][0]
        .as_object_mut()
        .unwrap()
        .remove("recovery");
    a.keychain.put(&item.to_string());
    a.backend.shutdown();

    let out = a.backend.account_log_out().await.unwrap();

    assert_eq!(out.stage, Stage::Connect);
    assert!(a.item()["account"].is_null());
    assert!(a.storages().is_empty());
}

/// An address that takes every connection and never answers, as a bucket that has stopped responding does.
async fn bucket_that_never_answers() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread")]
async fn a_join_or_a_create_waiting_on_a_bucket_that_never_answers_blocks_no_other_command() {
    for case in ["join", "create"] {
        let fake = Fake::start().await;
        let owner = fake.open_account(EMAIL).await;
        let mac = Mac::new(&fake, "Mac").await;
        let address = bucket_that_never_answers().await;
        seed_bare_storage(&fake, &owner, &mac.keychain, &connection(&address, "shelf"));
        mac.backend.engine().await.unwrap();
        let waiting = tokio::spawn({
            let backend = mac.backend.clone();
            let words = fresh_words();
            async move {
                if case == "join" {
                    let _ = backend.join_archive(words).await;
                } else {
                    let _ = backend.create_archive().await;
                }
            }
        });
        tokio::time::sleep(Duration::from_millis(500)).await;

        let asked = tokio::time::timeout(Duration::from_secs(2), mac.backend.engine()).await;

        assert!(
            asked.is_ok(),
            "{case}: another command waited for the bucket"
        );
        waiting.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_in_the_way_is_a_service_out_of_reach_and_is_tried_again() {
    let Pair {
        fake,
        harness: _harness,
        b,
        ..
    } = pair().await;
    fake.mock.arm(
        "get-vault",
        super::mock::Reply::Redirect(302, "https://captive.example/".into()),
    );

    let first = b.backend.sync_account().await.unwrap_err();

    assert_eq!(first.code, "redirect_refused");
    assert!(b.state().offline);
    b.until("it asks again and the service answers", |mac| {
        !mac.state().offline
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_that_fails_after_log_out_puts_nothing_back_and_starts_no_timer() {
    let Pair {
        fake,
        harness: _harness,
        b,
        ..
    } = pair().await;
    fake.set_hostile(Some(Hostile::Status(429)));
    let gate = fake.gate("get-vault");
    let syncing = tokio::spawn({
        let backend = b.backend.clone();
        async move { backend.sync_account().await }
    });
    gate.reached().await;
    b.backend.account_log_out().await.unwrap();
    gate.open();

    assert_eq!(
        syncing.await.unwrap().unwrap_err().code,
        "too_many_attempts"
    );
    assert!(!b.state().offline && b.state().notices.is_empty());
    // No retry is left running against the service.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let asked = fake.mock.seen().len();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(fake.mock.seen().len(), asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_password_refused_for_too_many_attempts_keeps_the_grant_and_a_captive_portal_keeps_the_account_being_made()
 {
    let fake = Fake::start().await;
    let words = create(&fake, &Mac::new(&fake, "First").await).await;
    let lost = Mac::new(&fake, "Lost").await;
    lost.backend
        .account_recover(EMAIL.into(), secret(&words))
        .await
        .unwrap();
    lost.backend
        .account_submit_code(fake.code(EMAIL, "recover"))
        .await
        .unwrap();
    fake.mock.arm(
        "put-account-password",
        super::mock::Reply::Raw {
            status: 429,
            headers: vec![("Retry-After".into(), "3".into())],
            body: br#"{"error":"too_many_attempts"}"#.to_vec(),
        },
    );
    let refused = lost.backend.account_finish_recovery(secret(PASSWORD)).await;
    assert_eq!(refused.unwrap_err().code, "too_many_attempts");
    // The grant was not used, so pressing again finishes it.
    lost.backend
        .account_finish_recovery(secret(PASSWORD))
        .await
        .unwrap();

    // Creating: no answer, then a redirect in the way on the repeat, and the account being made is kept for another press.
    let mac = Mac::new(&fake, "Mac").await;
    let other = "other@example.test";
    mac.backend
        .account_register(other.into(), secret(PASSWORD))
        .await
        .unwrap();
    let step = mac
        .backend
        .account_submit_code(fake.code(other, "register"))
        .await
        .unwrap();
    fake.mock
        .arm("post-auth-register", super::mock::Reply::Drop);
    fake.mock.arm(
        "post-auth-register",
        super::mock::Reply::Redirect(302, "https://captive.example/".into()),
    );
    let lost_answer = mac
        .backend
        .account_confirm_words(super::harness::answers(&step))
        .await;
    assert_eq!(lost_answer.unwrap_err().code, "no_answer");
    let made = mac
        .backend
        .account_confirm_words(super::harness::answers(&step))
        .await
        .unwrap();
    assert!(matches!(
        made,
        rckeep_lib::account::state::Confirmed::Yes(_)
    ));
    assert!(fake.account_id(other).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn choosing_another_service_keeps_what_learning_it_found_and_forgets_the_old_ones_answers() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    // The new service refuses this version: that stays said, and is not cleared by the choice itself.
    let other = Fake::start().await;
    other.mock.arm(
        "get-auth-google",
        super::mock::Reply::json(426, r#"{"error":"upgrade_required"}"#),
    );
    let state = mac
        .backend
        .account_set_server(Some(other.base()))
        .await
        .unwrap();
    assert!(state.upgrade_required);
    assert_eq!(state.google_available, None);

    // Going back to the hosted service while it cannot be reached keeps nothing of the other one's answers.
    let real = fake.connect();
    let hosted = rckeep_lib::account::HOSTED.to_string();
    let base = fake.base();
    let connect: rckeep_lib::account::hub::Connect = std::sync::Arc::new(move |address| {
        if address == hosted {
            Box::pin(async { Err(rckeep_lib::account::Error::Unreachable) })
        } else {
            real(base.clone())
        }
    });
    let keychain = RawKeychain::default();
    let backend = rckeep_lib::backend::Backend::new(
        super::common::rclone(),
        keychain.secrets(),
        std::sync::Arc::new(|_| {}),
        rckeep_lib::awake::Awake::none(),
    )
    .with_account_connect(connect);
    let state = backend.account_set_server(Some(fake.base())).await.unwrap();
    assert_eq!(state.google_available, Some(true));
    let state = backend.account_set_server(None).await.unwrap();
    assert_eq!(state.google_available, None);
    assert!(state.offline && state.hosted_server && !state.upgrade_required);
    backend.shutdown();
}

/// Words that are valid and are not the account's.
fn other_words() -> String {
    fresh_words()
}

/// Serves `connection` and `words` as the content of the account's one storage item at `revision`.
fn serve(fake: &Fake, owner: &Owner, revision: u64, connection: &Value, words: &str) {
    let id = storage_id(fake);
    let items = fake
        .vault(EMAIL)
        .into_iter()
        .map(|held| {
            if held.kind == "storage" {
                owner.seal(id, revision, connection, words)
            } else {
                held
            }
        })
        .collect();
    fake.restore_vault(EMAIL, items);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_join_puts_the_old_words_back_and_a_conflict_takes_the_served_values_in() {
    let Pair {
        fake,
        harness,
        owner,
        a,
        ..
    } = pair().await;
    let words = a.storages()[0]["recovery"].as_str().unwrap().to_string();
    assert!(a.backend.list_archives().await.unwrap().is_empty());

    // Words that do not open the archive: refused, and the words the storage has go on opening it.
    let tried = a.backend.join_archive(other_words()).await.unwrap();
    assert_eq!(tried, rckeep_lib::vault::JoinResult::Mismatch);
    assert!(a.backend.list_archives().await.unwrap().is_empty());
    assert_eq!(a.storages()[0]["recovery"], words);

    // Another Mac saved first: the right words are refused as a conflict, and what the account holds is what this Mac has now.
    let mut theirs = connection(&harness.address, "shelf");
    theirs["region"] = json!("garage");
    serve(&fake, &owner, MADE + 1, &theirs, &words);
    let refused = a.backend.join_archive(words.clone()).await.unwrap_err();
    assert_eq!(
        refused,
        rckeep_lib::backend::SaveFailure::Account(rckeep_lib::account::AccountError::new(
            "conflict"
        ))
    );
    assert_eq!(a.storages()[0]["revision"], MADE + 1);
    assert_eq!(a.storages()[0]["connection"]["region"], "garage");
    assert!(a.backend.list_archives().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_keys_against_a_service_that_was_rolled_back_or_no_longer_lists_the_storage_says_so()
{
    for rolled_back in [true, false] {
        let Pair {
            fake, harness, a, ..
        } = pair().await;
        let snapshot = fake.vault(EMAIL);
        a.backend
            .test_connection(harness.input("shelf"))
            .await
            .unwrap();
        a.backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap();
        if rolled_back {
            // The service is restored to version 1, which this Mac has not been told.
            fake.restore_vault(EMAIL, snapshot);
        } else {
            fake.restore_vault(EMAIL, Vec::new());
        }
        a.backend
            .test_connection(harness.input("shelf"))
            .await
            .unwrap();

        let refused = a
            .backend
            .save_connection(harness.input("shelf"), false)
            .await;

        assert_eq!(refused.unwrap_err(), "conflict", "{rolled_back}");
        let wanted = if rolled_back {
            NoticeKind::OldData
        } else {
            NoticeKind::Missing
        };
        assert!(
            a.state().notices.iter().any(|n| n.kind == wanted),
            "{rolled_back}"
        );
        assert_eq!(a.storages()[0]["revision"], MADE + 1, "{rolled_back}");
        // Said again by a second press, it is still said once.
        a.backend
            .test_connection(harness.input("shelf"))
            .await
            .unwrap();
        let _ = a
            .backend
            .save_connection(harness.input("shelf"), false)
            .await;
        assert_eq!(notices(&a, wanted), 1, "{rolled_back}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_again_is_refused_for_a_storage_whose_setup_is_not_finished_or_whose_bucket_is_not_the_noticed_one()
 {
    for case in ["unfinished", "other_bucket"] {
        let Pair {
            fake, harness, a, ..
        } = pair().await;
        let snapshot = fake.vault(EMAIL);
        a.backend
            .test_connection(harness.input("shelf"))
            .await
            .unwrap();
        a.backend
            .save_connection(harness.input("shelf"), false)
            .await
            .unwrap();
        fake.restore_vault(EMAIL, snapshot);
        a.backend.sync_account().await.unwrap();
        let warning = a
            .state()
            .notices
            .into_iter()
            .find(|n| n.kind == NoticeKind::OldData)
            .unwrap();
        let served = fake.vault(EMAIL);
        // What the notice was about is no longer what this Mac holds.
        let mut item = a.item();
        if case == "unfinished" {
            item["storages"][0]
                .as_object_mut()
                .unwrap()
                .remove("recovery");
        } else {
            item["storages"][0]["connection"]["bucket"] = json!("elsewhere");
        }
        a.keychain.put(&item.to_string());

        let refused = a.backend.account_save_again(&warning.id).await;

        assert_eq!(refused.unwrap_err().code, "conflict", "{case}");
        let after = fake.vault(EMAIL);
        assert_eq!(
            after.iter().map(|i| i.revision).collect::<Vec<_>>(),
            served.iter().map(|i| i.revision).collect::<Vec<_>>(),
            "{case}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_again_over_a_conflict_takes_the_values_in_keeps_the_warning_and_a_stale_notice_is_a_conflict()
 {
    let Pair {
        fake,
        harness,
        owner,
        a,
        ..
    } = pair().await;
    let snapshot = fake.vault(EMAIL);
    a.backend
        .test_connection(harness.input("shelf"))
        .await
        .unwrap();
    a.backend
        .save_connection(harness.input("shelf"), false)
        .await
        .unwrap();
    assert_eq!(a.storages()[0]["revision"], MADE + 1);
    // The service is restored to version 1: this Mac warns.
    fake.restore_vault(EMAIL, snapshot);
    a.backend.sync_account().await.unwrap();
    let warning = a
        .state()
        .notices
        .into_iter()
        .find(|n| n.kind == NoticeKind::OldData)
        .unwrap();
    // Another Mac then writes version 2 with other content, before the owner presses Save again.
    let mut theirs = connection(&harness.address, "shelf");
    theirs["region"] = json!("garage");
    serve(
        &fake,
        &owner,
        MADE + 1,
        &theirs,
        a.storages()[0]["recovery"].as_str().unwrap(),
    );

    let refused = a.backend.account_save_again(&warning.id).await.unwrap_err();

    assert_eq!(refused.code, "conflict");
    assert!(
        a.state()
            .notices
            .iter()
            .any(|n| n.kind == NoticeKind::OldData),
        "the warning holds until a listing says otherwise"
    );
    // What the account served instead is said as well.
    assert!(
        a.state()
            .notices
            .iter()
            .any(|n| n.kind == NoticeKind::ConflictingData)
    );
    // A notice that no longer holds is the account having changed, which is what a conflict says.
    assert_eq!(
        a.backend
            .account_save_again("old_data:nothing:0")
            .await
            .unwrap_err()
            .code,
        "conflict"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_again_a_storage_the_account_lost_creates_it_one_above_what_this_mac_holds() {
    let Pair {
        fake,
        harness: _harness,
        b,
        ..
    } = pair().await;
    let mut served = fake.vault(EMAIL);
    served.retain(|item| item.kind != "storage");
    fake.restore_vault(EMAIL, served);
    b.backend.sync_account().await.unwrap();
    let notice = b
        .state()
        .notices
        .into_iter()
        .find(|n| n.kind == NoticeKind::Missing)
        .unwrap();
    let held = b.storages()[0]["revision"].as_u64().unwrap();

    b.backend.account_save_again(&notice.id).await.unwrap();

    let stored = fake
        .vault(EMAIL)
        .into_iter()
        .find(|i| i.kind == "storage")
        .unwrap();
    assert_eq!(stored.revision, held + 1);
    assert_eq!(b.storages()[0]["revision"], held + 1);
    assert!(b.state().notices.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_the_words_in_the_account_is_not_hidden_by_a_verdict_that_was_found_for_the_old_ones()
 {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    assert!(b.backend.list_archives().await.unwrap().is_empty());
    b.backend.ensure_words_fit().await.unwrap();

    // The account now carries other words for the bucket, and the remotes are defined for them as the connection changes.
    serve(
        &fake,
        &owner,
        MADE + 1,
        &connection(&harness.address, "shelf"),
        &other_words(),
    );
    b.backend.sync_account().await.unwrap();

    assert_eq!(b.storages()[0]["revision"], MADE + 1);
    assert_eq!(
        b.backend.ensure_words_fit().await.unwrap_err(),
        "wrong words"
    );
    assert_eq!(b.backend.list_archives().await.unwrap_err(), "wrong words");
    let client = b.backend.engine().await.unwrap().client().clone();
    let remote = client
        .call("config/get", json!({ "name": "vault" }))
        .await
        .unwrap();
    assert!(remote["password"].is_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_of_the_words_running_while_the_connection_changes_never_leaves_a_verdict_for_the_old_one()
 {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    let right = b.storages()[0]["recovery"].as_str().unwrap().to_string();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let checking = tokio::spawn({
        let backend = b.backend.clone();
        let stop = stop.clone();
        async move {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = backend.ensure_words_fit().await;
                tokio::task::yield_now().await;
            }
        }
    });
    for round in 0..20u64 {
        let wrong = round % 2 == 0;
        let words = if wrong { other_words() } else { right.clone() };
        serve(
            &fake,
            &owner,
            MADE + 1 + round,
            &connection(&harness.address, "shelf"),
            &words,
        );

        b.backend.sync_account().await.unwrap();

        let verdict = b.backend.ensure_words_fit().await;
        assert_eq!(verdict.is_err(), wrong, "round {round}");
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    checking.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_tested_for_the_old_connection_is_not_saved_once_the_account_changed_it() {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    b.backend
        .test_connection(harness.input("shelf"))
        .await
        .unwrap();
    let mut next = connection(&harness.address, "shelf");
    next["region"] = json!("garage");
    serve(
        &fake,
        &owner,
        MADE + 1,
        &next,
        b.storages()[0]["recovery"].as_str().unwrap(),
    );
    b.backend.sync_account().await.unwrap();
    assert_eq!(b.storages()[0]["revision"], MADE + 1);

    let refused = b
        .backend
        .save_connection(harness.input("shelf"), false)
        .await;

    assert_eq!(refused.unwrap_err(), "not tested");
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_keys_in_an_account_whose_session_ended_says_so_and_drops_only_the_token() {
    let Pair {
        fake, harness, a, ..
    } = pair().await;
    a.backend
        .test_connection(harness.input("shelf"))
        .await
        .unwrap();
    fake.end_every_session();

    let refused = a
        .backend
        .save_connection(harness.input("shelf"), false)
        .await;

    assert_eq!(refused.unwrap_err(), "session_ended");
    assert!(a.account()["token"].is_null());
    assert!(a.state().sign_in_again);
    assert_eq!(a.storages().len(), 1);
    assert_eq!(a.storages()[0]["revision"], MADE);
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_keys_in_an_account_defines_the_remotes_for_the_keys_that_were_saved() {
    let Pair {
        fake,
        harness,
        owner,
        a,
        ..
    } = pair().await;
    // The account's copy was taken in with another region, and the remotes were defined for it.
    let mut garage = connection(&harness.address, "shelf");
    garage["region"] = json!("garage");
    serve(
        &fake,
        &owner,
        MADE + 1,
        &garage,
        a.storages()[0]["recovery"].as_str().unwrap(),
    );
    a.backend.sync_account().await.unwrap();
    let client = a.backend.engine().await.unwrap().client().clone();
    let store = |client: rckeep_lib::engine::RcClient| async move {
        client
            .call("config/get", json!({ "name": "store" }))
            .await
            .unwrap()["region"]
            .clone()
    };
    assert_eq!(store(client.clone()).await, "garage");

    // The keys are tested and saved again: the region the test found is what the remotes use now.
    a.backend
        .test_connection(harness.input("shelf"))
        .await
        .unwrap();
    a.backend
        .save_connection(harness.input("shelf"), false)
        .await
        .unwrap();

    assert_eq!(a.storages()[0]["connection"]["region"], "us-east-1");
    assert_eq!(store(client).await, "us-east-1");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_the_sync_applied_is_told_to_the_screens_even_when_the_state_reads_the_same() {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    b.backend.sync_account().await.unwrap();
    let before = b.emitted(rckeep_lib::account::hub::ACCOUNT_EVENT).len();
    let mut next = connection(&harness.address, "shelf");
    next["region"] = json!("garage");
    serve(
        &fake,
        &owner,
        MADE + 1,
        &next,
        b.storages()[0]["recovery"].as_str().unwrap(),
    );

    b.backend.sync_account().await.unwrap();

    assert_eq!(b.storages()[0]["revision"], MADE + 1);
    assert_eq!(
        b.emitted(rckeep_lib::account::hub::ACCOUNT_EVENT).len(),
        before + 1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_leaves_the_remotes_defined_for_what_it_applied() {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    assert!(b.backend.list_archives().await.unwrap().is_empty());
    let mut next = connection(&harness.address, "shelf");
    next["region"] = json!("garage");
    serve(
        &fake,
        &owner,
        MADE + 1,
        &next,
        b.storages()[0]["recovery"].as_str().unwrap(),
    );

    b.backend.sync_account().await.unwrap();

    let client = b.backend.engine().await.unwrap().client().clone();
    let store = client
        .call("config/get", json!({ "name": "store" }))
        .await
        .unwrap();
    assert_eq!(store["region"], "garage");
    assert!(b.backend.list_archives().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_refuses_this_version_is_noted_and_the_archive_goes_on() {
    let Pair {
        fake,
        harness: _harness,
        b,
        ..
    } = pair().await;
    fake.mock.arm(
        "get-vault",
        super::mock::Reply::json(426, r#"{"error":"upgrade_required"}"#),
    );

    assert_eq!(
        b.backend.sync_account().await.unwrap_err().code,
        "upgrade_required"
    );

    assert!(b.state().upgrade_required);
    assert!(b.backend.list_archives().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_an_old_session_does_not_drop_the_newer_one_that_took_its_place() {
    let Pair {
        fake,
        harness: _harness,
        owner,
        b,
        ..
    } = pair().await;
    let old = b.account()["token"].as_str().unwrap().to_string();
    fake.set_hostile(Some(Hostile::Status(401)));
    let gate = fake.gate("get-vault");
    let syncing = tokio::spawn({
        let backend = b.backend.clone();
        async move { backend.sync_account().await }
    });
    gate.reached().await;
    // This Mac signed in again meanwhile, and holds another session.
    let newer = fake.open_session(EMAIL, "Mac");
    let mut part = owner.account_part(&fake, &newer);
    part["hasPassword"] = json!(false);
    b.seed(&part, None);
    gate.open();

    assert_eq!(syncing.await.unwrap().unwrap_err().code, "session_ended");

    assert_ne!(old, newer);
    assert_eq!(b.account()["token"], newer);
    assert!(!b.state().sign_in_again);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_to_another_account_than_the_one_held_is_refused_and_writes_nothing() {
    let fake = Fake::start().await;
    create(&fake, &Mac::new(&fake, "First").await).await;
    // This Mac holds an account of the same address that no longer is the one the service has.
    let mac = Mac::new(&fake, "Mac").await;
    let owner = Owner {
        email: EMAIL.into(),
        account_id: rckeep_lib::storages::new_id(),
        key: [7; 32],
        words: other_words(),
    };
    let mut part = owner.account_part(&fake, "7|aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    part.as_object_mut().unwrap().remove("token");
    mac.seed(&part, None);
    let before = mac.item();
    let sessions = fake.sessions(EMAIL);

    mac.backend
        .account_sign_in(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let refused = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "login"))
        .await;

    assert_eq!(refused.unwrap_err().code, "other");
    assert_eq!(mac.item(), before);
    mac.until("the session it made is ended", |_| {
        fake.sessions(EMAIL) == sessions
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_lost_after_the_service_applied_it_is_not_taken_for_a_failure() {
    let fake = Fake::start().await;
    let mac = Mac::new(&fake, "Mac").await;
    // Creating: the first request is applied and its answer is lost, and the same request is sent again and accepted.
    mac.backend
        .account_register(EMAIL.into(), secret(PASSWORD))
        .await
        .unwrap();
    let step = mac
        .backend
        .account_submit_code(fake.code(EMAIL, "register"))
        .await
        .unwrap();
    fake.lose_the_answer_of("post-auth-register");
    let made = mac
        .backend
        .account_confirm_words(super::harness::answers(&step))
        .await
        .unwrap();
    assert!(matches!(
        made,
        rckeep_lib::account::state::Confirmed::Yes(_)
    ));
    let sent = fake.mock.seen_for("post-auth-register");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].raw_body, sent[1].raw_body);
    assert_eq!(mac.account()["accountId"], fake.account_id(EMAIL).unwrap());

    // Changing the password: applied, the answer lost, and it is not said that nothing changed.
    fake.lose_the_answer_of("put-account-password");
    let lost = mac
        .backend
        .account_change_password(
            secret(PASSWORD),
            secret("another-long-passphrase-with-words-3821"),
        )
        .await;
    assert_eq!(lost.unwrap_err().code, "no_answer");
    let other = Mac::new(&fake, "Other").await;
    assert_eq!(
        other
            .backend
            .account_sign_in(EMAIL.into(), secret(PASSWORD))
            .await
            .unwrap_err()
            .code,
        "wrong_credentials"
    );
    other
        .backend
        .account_sign_in(
            EMAIL.into(),
            secret("another-long-passphrase-with-words-3821"),
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_waits_for_an_update_to_end_does_not_ask_the_service_meanwhile() {
    let Pair {
        fake,
        harness,
        owner,
        b,
        ..
    } = pair().await;
    let mut next = connection(&harness.address, "shelf");
    next["region"] = json!("garage");
    serve(
        &fake,
        &owner,
        MADE + 1,
        &next,
        b.storages()[0]["recovery"].as_str().unwrap(),
    );
    // An update is being installed, which no change of the connection may run over.
    assert!(b.backend.begin_update());
    let asked = fake.taken("get-vault");

    assert_eq!(
        b.backend.sync_account().await.unwrap(),
        rckeep_lib::account::sync::Outcome::Deferred
    );
    tokio::time::sleep(Duration::from_millis(400)).await;

    // It waited without asking again, at the pace of a timer that is twenty times a second in these tests.
    assert_eq!(fake.taken("get-vault"), asked + 1);
    assert_eq!(b.storages()[0]["revision"], MADE);
    b.backend.end_update();
    b.until("it is applied when the update is over", |mac| {
        mac.storages()[0]["revision"] == MADE + 1
    })
    .await;
}
