//! Which account server a signed-out Mac uses: only one that was accepted, in what it says and in what it sends to, and still that one after a relaunch or a log out.

use std::sync::{Arc, Mutex};

use rckeep_lib::account::HOSTED;
use rckeep_lib::account::hub::Connect;
use rckeep_lib::account::state::AccountStep;
use rckeep_lib::awake::Awake;
use rckeep_lib::backend::Backend;
use zeroize::Zeroizing;

use super::common::{RawKeychain, S3Harness, rclone};
use super::fake::Fake;
use super::harness::{EMAIL, Mac, PASSWORD};
use super::mock::Reply;

/// A backend over `keychain` whose service at `HOSTED` is `hosted`, with every address it reached.
fn backend(
    keychain: &RawKeychain,
    hosted: &Fake,
    others: &Fake,
) -> (Backend, Arc<Mutex<Vec<String>>>) {
    let reached: Arc<Mutex<Vec<String>>> = Arc::default();
    let (to_hosted, to_others, base, seen) = (
        hosted.connect(),
        others.connect(),
        hosted.base(),
        reached.clone(),
    );
    let connect: Connect = Arc::new(move |address| {
        seen.lock().unwrap().push(address.clone());
        if address == HOSTED {
            to_hosted(base.clone())
        } else {
            to_others(address)
        }
    });
    let backend = Backend::new(
        rclone(),
        keychain.secrets(),
        Arc::new(|_| {}),
        Awake::none(),
    )
    .with_account_connect(connect);
    (backend, reached)
}

/// Presses Sign in, and says which of the two services was sent something for it.
async fn sign_in_goes_to(backend: &Backend, hosted: &Fake, other: &Fake) -> (usize, usize) {
    let before = (
        hosted.taken("post-auth-params"),
        other.taken("post-auth-params"),
    );
    let _ = backend
        .account_sign_in(EMAIL.into(), Zeroizing::new(PASSWORD.into()))
        .await;
    (
        hosted.taken("post-auth-params") - before.0,
        other.taken("post-auth-params") - before.1,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_answers_once_and_fails_after_is_used_if_it_is_shown_and_shown_if_it_is_used()
{
    let (hosted, other) = (Fake::start().await, Fake::start().await);
    let keychain = RawKeychain::default();
    let (backend, _) = backend(&keychain, &hosted, &other);
    // It says it is an account service, and then fails whatever it is asked.
    other.mock.serve("get-health", "success");
    other.mock.arm("get-health", Reply::json(503, "{}"));
    other.mock.arm("get-auth-google", Reply::json(503, "{}"));

    // Its health is all that is needed of it: whether it has Google stays unknown.
    let state = backend
        .account_set_server(Some(other.base()))
        .await
        .unwrap();
    assert_eq!((state.server, state.hosted_server), (other.base(), false));
    assert_eq!(state.google_available, None);
    // The failure that was left for a second question is used up first.
    sign_in_goes_to(&backend, &hosted, &other).await;
    assert_eq!(sign_in_goes_to(&backend, &hosted, &other).await, (0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn choosing_a_server_ends_what_was_under_way_with_the_one_that_is_left() {
    let (hosted, other) = (Fake::start().await, Fake::start().await);
    let keychain = RawKeychain::default();
    let (backend, _) = backend(&keychain, &hosted, &other);
    // While the code is asked for, and once the code step is on the screen.
    for answered_first in [false, true] {
        backend.account_set_server(None).await.unwrap();
        let gate = hosted.gate("post-auth-register-start");
        let registering = tokio::spawn({
            let backend = backend.clone();
            async move {
                let password = Zeroizing::new(PASSWORD.to_string());
                backend.account_register(EMAIL.into(), password).await
            }
        });
        gate.reached().await;
        if answered_first {
            gate.open();
            let step = registering.await.unwrap().unwrap();
            assert!(matches!(step, AccountStep::Code { server, .. } if server == hosted.base()));
            backend
                .account_set_server(Some(other.base()))
                .await
                .unwrap();
        } else {
            backend
                .account_set_server(Some(other.base()))
                .await
                .unwrap();
            gate.open();
            assert_eq!(registering.await.unwrap().unwrap_err().code, "code_expired");
        }
        let given = backend.account_submit_code("12345678".into()).await;
        assert_eq!(given.unwrap_err().code, "code_expired");
        assert_eq!(hosted.taken("post-auth-register-verify"), 0);
        assert_eq!(other.taken("post-auth-register-verify"), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_that_was_left_answers_late_says_nothing_of_the_one_chosen_since() {
    let (hosted, other) = (Fake::start().await, Fake::start().await);
    other.without_google();
    let keychain = RawKeychain::default();
    let (backend, _) = backend(&keychain, &hosted, &other);
    for refreshing in [false, true] {
        backend.account_set_server(None).await.unwrap();
        let gate = hosted.gate("get-auth-google");
        let asking = tokio::spawn({
            let backend = backend.clone();
            async move {
                if refreshing {
                    backend.account_refresh().await;
                } else {
                    let _ = backend.account_sync_now().await;
                }
            }
        });
        gate.reached().await;
        backend
            .account_set_server(Some(other.base()))
            .await
            .unwrap();
        gate.open();
        asking.await.unwrap();
        // The one that was left has Google, and the one that is used has not.
        let state = backend.account_state().unwrap();
        assert_eq!(state.google_available, Some(false), "{refreshing}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_was_left_and_is_out_of_reach_does_not_make_the_one_chosen_since_offline() {
    let other = Fake::start().await;
    let (asked, go) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let (real, tell, wait) = (other.connect(), asked.clone(), go.clone());
    let connect: Connect = Arc::new(move |address| {
        if address != HOSTED {
            return real(address);
        }
        let (tell, wait) = (tell.clone(), wait.clone());
        Box::pin(async move {
            tell.notify_one();
            wait.notified().await;
            Err(rckeep_lib::account::Error::Unreachable)
        })
    });
    let keychain = RawKeychain::default();
    let backend = Backend::new(
        rclone(),
        keychain.secrets(),
        Arc::new(|_| {}),
        Awake::none(),
    )
    .with_account_connect(connect);
    let asking = tokio::spawn({
        let backend = backend.clone();
        async move { backend.account_sync_now().await }
    });
    asked.notified().await;
    backend
        .account_set_server(Some(other.base()))
        .await
        .unwrap();
    go.notify_one();
    asking.await.unwrap().unwrap();
    assert!(!backend.account_state().unwrap().offline);
    // Asked again, with nothing else chosen meanwhile, the failure is its own.
    let choosing = tokio::spawn({
        let backend = backend.clone();
        async move { backend.account_set_server(None).await }
    });
    asked.notified().await;
    go.notify_one();
    assert!(choosing.await.unwrap().unwrap().offline);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_server_leaves_the_one_before_chosen_shown_and_used() {
    let (hosted, other, third) = (
        Fake::start().await,
        Fake::start().await,
        Fake::start().await,
    );
    let keychain = RawKeychain::default();
    let (backend, reached) = backend(&keychain, &hosted, &other);
    let mine = backend
        .account_set_server(Some(other.base()))
        .await
        .unwrap()
        .server;
    assert_eq!(mine, other.base());
    // What was checked is what is used: the server is reached once, and not asked again before it counts.
    backend.account_sync_now().await.unwrap();
    assert_eq!(*reached.lock().unwrap(), [other.base()]);
    for answer in [
        Reply::json(503, "{}"),
        Reply::example("get-health", "success").with("/protocol", 1),
        Reply::json(200, "<html>"),
    ] {
        third.mock.arm("get-health", answer);
        assert!(
            backend
                .account_set_server(Some(third.base()))
                .await
                .is_err()
        );
        assert_eq!(backend.account_state().unwrap().server, other.base());
        assert_eq!(sign_in_goes_to(&backend, &hosted, &other).await, (0, 1));
        assert_eq!(third.taken("post-auth-params"), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn while_a_server_is_being_asked_the_one_before_is_still_shown_and_used() {
    let (hosted, other) = (Fake::start().await, Fake::start().await);
    let keychain = RawKeychain::default();
    let (backend, _) = backend(&keychain, &hosted, &other);
    let gate = other.gate("get-auth-google");
    let choosing = tokio::spawn({
        let (backend, base) = (backend.clone(), other.base());
        async move { backend.account_set_server(Some(base)).await }
    });
    gate.reached().await;

    assert!(backend.account_state().unwrap().hosted_server);
    assert_eq!(sign_in_goes_to(&backend, &hosted, &other).await, (1, 0));

    gate.open();
    let state = choosing.await.unwrap().unwrap();
    assert_eq!((state.server, state.hosted_server), (other.base(), false));
    assert_eq!(sign_in_goes_to(&backend, &hosted, &other).await, (0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_while_a_server_is_being_asked_leaves_the_accounts_own() {
    let (hosted, other) = (Fake::start().await, Fake::start().await);
    let owner = hosted.open_account(EMAIL).await;
    let mac = Mac::new(&hosted, "Mac").await;
    let gate = other.gate("get-auth-google");
    let choosing = tokio::spawn({
        let (backend, base) = (mac.backend.clone(), other.base());
        async move { backend.account_set_server(Some(base)).await }
    });
    gate.reached().await;
    mac.sign_in_as(&hosted, &owner);
    gate.open();

    assert!(choosing.await.unwrap().is_err());
    assert_eq!(mac.state().server, hosted.base());
    assert!(mac.item()["account"].is_object());
    assert_eq!(mac.account()["server"], hosted.base());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chosen_server_is_still_the_one_after_a_relaunch_until_the_hosted_one_is_chosen() {
    let (hosted, other) = (Fake::start().await, Fake::start().await);
    let keychain = RawKeychain::default();
    let (first, _) = backend(&keychain, &hosted, &other);
    first.account_set_server(Some(other.base())).await.unwrap();
    first.shutdown();

    let (again, reached) = backend(&keychain, &hosted, &other);
    assert_eq!(again.account_state().unwrap().server, other.base());
    assert!(!again.account_state().unwrap().hosted_server);
    again.account_sync_now().await.unwrap();
    again.account_refresh().await;
    assert_eq!(sign_in_goes_to(&again, &hosted, &other).await, (0, 1));
    assert!(!reached.lock().unwrap().contains(&HOSTED.to_string()));
    again.account_set_server(None).await.unwrap();
    assert_eq!(keychain.text(), None, "the hosted one is no choice to keep");
    again.shutdown();

    let (last, _) = backend(&keychain, &hosted, &other);
    assert!(last.account_state().unwrap().hosted_server);
    assert_eq!(sign_in_goes_to(&last, &hosted, &other).await, (1, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_keeps_the_accounts_server_as_the_one_to_sign_in_with() {
    for holds_a_storage in [false, true] {
        let (hosted, other) = (Fake::start().await, Fake::start().await);
        let harness = S3Harness::start(false).await;
        harness.create_bucket("shelf");
        let owner = other.open_account(EMAIL).await;
        let mac = Mac::new(&other, "Mac").await;
        mac.sign_in_as(&other, &owner);
        if holds_a_storage {
            mac.add_storage(&harness, "shelf").await;
        }
        // Opened again, only the account remembers the server.
        mac.backend.shutdown();
        let (backend, reached) = backend(&mac.keychain, &hosted, &other);
        backend.account_log_out().await.unwrap();

        assert!(mac.storages().is_empty());
        let state = backend.account_state().unwrap();
        assert!(!state.signed_in);
        assert_eq!((state.server, state.hosted_server), (other.base(), false));
        backend.shutdown();
        let (again, _) = self::backend(&mac.keychain, &hosted, &other);
        assert_eq!(sign_in_goes_to(&again, &hosted, &other).await, (0, 1));
        assert!(!reached.lock().unwrap().contains(&HOSTED.to_string()));
        assert!(mac.holds_nothing());
        assert_eq!(again.account_state().unwrap().server, other.base());
        again.shutdown();
    }
}
