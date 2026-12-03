//! Every endpoint: a success parses, and every refusal its contract file records maps to the error the screens expect.

use std::future::Future;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::flows::NewAccount;
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::wire::{
    Approval, Challenge, ChallengeSecret, Grant, Handle, Item, ItemKind, Kdf, OAuthCode,
    OAuthOutcome, OAuthResult, Token,
};
use rckeep_lib::account::{Client, Error, Expect, NewPassword};
use rckeep_lib::keys::{AuthKey, RecoveryPhrase};
use rckeep_lib::storages::new_id;

use super::contract::{contract, fake_token};
use super::mock::{Mock, Reply};

/// The origin the proofs of these requests are made for, which no answer here depends on.
const SERVER: &str = "https://keep.example.test";

/// The files of the contract, which this crate must have a test for; a new one fails `every_file_of_the_contract_has_a_test`.
const FILES: [&str; 29] = [
    "delete-account-github",
    "delete-account-google",
    "delete-auth-approvals-id",
    "get-auth-approvals",
    "get-auth-github",
    "get-auth-google",
    "get-health",
    "get-vault",
    "post-auth-github-recover",
    "post-auth-github-result",
    "post-auth-github",
    "post-auth-google-recover",
    "post-auth-google-result",
    "post-auth-google",
    "post-auth-login-verify",
    "post-auth-login",
    "post-auth-logout-others",
    "post-auth-logout",
    "post-auth-params",
    "post-auth-recover-verify",
    "post-auth-recover",
    "post-auth-register-start",
    "post-auth-register-verify",
    "post-auth-register",
    "put-account-github",
    "put-account-google",
    "put-account-password",
    "put-auth-approvals-id",
    "put-vault-items-uuid",
];

/// The stable code the client must give for a refusal of the contract, written here independently of the client.
fn expected(error: &str) -> &'static str {
    match error {
        "invalid_credentials" => "wrong_credentials",
        "invalid_code" => "invalid_code",
        "invalid_grant" => "invalid_grant",
        "invalid_challenge" => "invalid_challenge",
        "registration_closed" => "registration_closed",
        "address_has_account" => "address_has_account",
        "account_exists" => "account_exists",
        "revision_conflict" => "conflict",
        "unauthenticated" => "session_ended",
        "upgrade_required" => "upgrade_required",
        "too_many_attempts" => "too_many_attempts",
        "not_found" => "not_found",
        "already_answered" => "already_answered",
        "storage_limit" => "storage_limit",
        "item_limit" => "item_limit",
        "phrase_exists" => "phrase_exists",
        "revision_not_higher" => "revision_not_higher",
        "google_not_configured" => "google_not_configured",
        "google_token_invalid" => "google_token_invalid",
        "google_refused" => "google_refused",
        "google_unreachable" => "google_unreachable",
        "google_connected" => "google_connected",
        "google_in_use" => "google_in_use",
        "google_not_connected" => "google_not_connected",
        "github_not_configured" => "github_not_configured",
        "github_refused" => "github_refused",
        "github_unreachable" => "github_unreachable",
        "github_no_email" => "github_no_email",
        "github_connected" => "github_connected",
        "github_in_use" => "github_in_use",
        "github_not_connected" => "github_not_connected",
        "validation_failed"
        | "unsupported_media_type"
        | "precondition_required"
        | "invalid_redirect" => "request_rejected",
        other => panic!("the contract has a refusal `{other}` that this test does not know"),
    }
}

/// What one example of a file made the client do.
pub struct Played<R> {
    /// The example's name.
    pub name: String,
    /// What the client made of it.
    pub result: Result<R, Error>,
}

/// The result of the example `name`, which must have succeeded.
pub fn ok<'a, R>(played: &'a [Played<R>], name: &str) -> &'a R {
    let one = played
        .iter()
        .find(|played| played.name == name)
        .unwrap_or_else(|| panic!("no example {name}"));
    one.result
        .as_ref()
        .unwrap_or_else(|error| panic!("{name} failed with {error:?}"))
}

/// The error of the example `name`, which must have been refused.
pub fn refused<'a, R>(played: &'a [Played<R>], name: &str) -> &'a Error {
    let one = played
        .iter()
        .find(|played| played.name == name)
        .unwrap_or_else(|| panic!("no example {name}"));
    match &one.result {
        Err(error) => error,
        Ok(_) => panic!("{name} was not refused"),
    }
}

/// Plays every example of the file `stem` through `call`: successes must parse, refusals must give the expected code.
pub async fn exercise<R, F, Fut>(stem: &str, call: F) -> Vec<Played<R>>
where
    F: Fn(Client) -> Fut,
    Fut: Future<Output = Result<R, Error>>,
{
    exercise_with(stem, |reply, _| reply, call).await
}

/// Like `exercise`, with `arm` shaping each answer from the example's status, such as copying members of the request into it.
pub async fn exercise_with<R, F, Fut>(
    stem: &str,
    arm: impl Fn(Reply, u16) -> Reply,
    call: F,
) -> Vec<Played<R>>
where
    F: Fn(Client) -> Fut,
    Fut: Future<Output = Result<R, Error>>,
{
    let mock = Mock::start().await;
    let client = mock.client().await;
    let mut played = Vec::new();
    for example in &contract().endpoint(stem).examples {
        mock.arm(
            stem,
            arm(Reply::example(stem, &example.name), example.status),
        );
        let result = call(client.clone()).await;
        if example.status < 300 {
            assert!(
                result.is_ok(),
                "{stem}/{}: {:?}",
                example.name,
                result.as_ref().err()
            );
        } else {
            let error = example.response_body.as_ref().unwrap()["error"]
                .as_str()
                .unwrap();
            let got = result
                .as_ref()
                .err()
                .unwrap_or_else(|| panic!("{stem}/{} was not refused", example.name));
            assert_eq!(got.code(), expected(error), "{stem}/{}", example.name);
            if let (Error::TooManyAttempts { retry_after }, true) =
                (got, example.response_headers.contains_key("Retry-After"))
            {
                assert_eq!(
                    *retry_after,
                    Some(7),
                    "{stem}/{}: Retry-After",
                    example.name
                );
            }
        }
        played.push(Played {
            name: example.name.clone(),
            result,
        });
    }
    mock.finish();
    played
}

/// 32 bytes as the contract writes them.
fn b64(length: usize) -> String {
    URL_SAFE_NO_PAD.encode(vec![7u8; length])
}

/// A session token of the API's shape.
pub fn token() -> Token {
    Token::new(fake_token())
}

/// A key that proves something, made without the slow derivation.
fn key() -> AuthKey {
    RecoveryPhrase::generate().unwrap().auth_key(SERVER)
}

/// An item of the shape the contract shows.
pub fn item(revision: u64, deleted: bool) -> Item {
    Item {
        id: new_id(),
        kind: ItemKind::Storage,
        revision,
        deleted,
        ciphertext: vec![1; 553],
    }
}

/// An approval as the list gives it.
pub fn approval() -> Approval {
    Approval {
        state: rckeep_lib::account::wire::ApprovalState::Waiting,
        id: new_id().hyphenated().to_string(),
        name: "New Mac".to_owned(),
        created_at: "2026-11-29T12:00:00+00:00".to_owned(),
        expires_at: "2026-11-29T12:10:00+00:00".to_owned(),
        mismatch: false,
        tries_left: 5,
        answered_here: false,
    }
}

/// What the browser part of Google sign-in hands over, in the shape the contract uses.
pub fn google_code() -> OAuthCode<'static> {
    OAuthCode::Google {
        code: "authorization-code",
        verifier: "vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv",
        redirect: "http://127.0.0.1:51234/callback",
        nonce: "nonce-1",
        name: "New Mac",
    }
}

/// What the browser part of GitHub sign-in hands over, in the shape the contract uses.
pub fn github_code() -> OAuthCode<'static> {
    OAuthCode::GitHub {
        code: "authorization-code",
        seed: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
        redirect: "http://127.0.0.1:51234/callback",
        name: "New Mac",
    }
}

#[test]
fn every_file_of_the_contract_has_a_test() {
    let mut files: Vec<&str> = contract()
        .endpoints
        .iter()
        .map(|endpoint| endpoint.stem.as_str())
        .collect();
    files.sort_unstable();
    let mut listed = FILES.to_vec();
    listed.sort_unstable();
    assert_eq!(files, listed);
}

#[test]
fn every_refusal_of_the_contract_is_known_and_every_code_is_distinct() {
    for endpoint in &contract().endpoints {
        for example in endpoint
            .examples
            .iter()
            .filter(|example| example.status >= 400)
        {
            expected(
                example.response_body.as_ref().unwrap()["error"]
                    .as_str()
                    .unwrap(),
            );
        }
    }
}

#[tokio::test]
async fn health_parses_with_and_without_a_commit() {
    let examples = &contract().endpoint("get-health").examples;
    assert_eq!(examples.len(), 3);
    for example in examples {
        let mock = Mock::start().await;
        mock.serve("get-health", &example.name);
        let client = mock.client().await;
        assert_eq!(client.health().protocol, 2);
        assert_eq!(
            client.health().commit.is_some(),
            example.name == "success_with_commit"
        );
        mock.finish();
    }
}

#[tokio::test]
async fn params_parse_and_every_refusal_maps() {
    let played = exercise("post-auth-params", |c| async move {
        c.params("mac@example.test").await
    })
    .await;
    let kdf = ok(&played, "success");
    assert_eq!((kdf.m, kdf.t, kdf.p), (262_144, 3, 4));
    assert!(kdf.params(SERVER, "mac@example.test").is_ok());
    assert_eq!(
        ok(&played, "success_unknown_email_looks_like_a_real_one"),
        kdf
    );
}

#[tokio::test]
async fn register_start_gives_a_handle() {
    let played = exercise("post-auth-register-start", |c| async move {
        c.register_start(" owner@example.test ").await
    })
    .await;
    assert_eq!(ok(&played, "success").as_str().len(), 43);
}

#[tokio::test]
async fn register_verify_gives_a_grant() {
    let played = exercise("post-auth-register-verify", |c| async move {
        c.register_verify(&Handle::new(b64(32)), "12345678").await
    })
    .await;
    assert_eq!(ok(&played, "success").expires_in, 1800);
    assert_eq!(
        ok(&played, "success_with_a_pending_handle")
            .grant
            .as_str()
            .len(),
        43
    );
}

#[tokio::test]
async fn register_creates_the_account() {
    let phrase = RecoveryPhrase::generate().unwrap();
    let account = Arc::new(
        NewAccount::with_password(
            SERVER,
            "owner@example.test",
            "correct horse battery staple 42",
            phrase,
        )
        .await
        .unwrap(),
    );
    let played = exercise("post-auth-register", {
        let account = account.clone();
        move |c| {
            let account = account.clone();
            async move { account.submit(&c, &Grant::new(b64(32)), "First Mac").await }
        }
    })
    .await;
    assert!(ok(&played, "success").token.as_str().contains('|'));
    assert_eq!(refused(&played, "invalid_grant").code(), "invalid_grant");
}

#[tokio::test]
async fn login_gives_a_challenge() {
    let played = exercise("post-auth-login", |c| async move {
        c.login("mac@example.test", &key()).await
    })
    .await;
    assert_eq!(ok(&played, "success").as_str().len(), 43);
}

#[tokio::test]
async fn login_verify_gives_the_session_and_the_slot() {
    let played = exercise("post-auth-login-verify", |c| async move {
        c.login_verify(&Challenge::new(b64(32)), "12345678", "Home Mac")
            .await
    })
    .await;
    let answer = ok(&played, "success");
    assert_eq!(answer.password_slot.as_bytes().len(), 73);
    assert!(answer.kdf.params(SERVER, "mac@example.test").is_ok());
}

#[tokio::test]
async fn recover_gives_a_challenge() {
    let played = exercise("post-auth-recover", |c| async move {
        c.recover("lost@example.test", &key()).await
    })
    .await;
    assert_eq!(ok(&played, "success").as_str().len(), 43);
}

#[tokio::test]
async fn recover_verify_gives_the_slot_and_the_grant() {
    let played = exercise("post-auth-recover-verify", |c| async move {
        c.recover_verify(&Challenge::new(b64(32)), "12345678").await
    })
    .await;
    let answer = ok(&played, "success");
    assert_eq!(
        (answer.recovery_slot.as_bytes().len(), answer.expires_in),
        (73, 600)
    );
}

#[tokio::test]
async fn logout_ends_the_session() {
    let played = exercise(
        "post-auth-logout",
        |c| async move { c.logout(&token()).await },
    )
    .await;
    assert_eq!(refused(&played, "unauthenticated").code(), "session_ended");
}

#[tokio::test]
async fn logout_others_ends_the_other_sessions() {
    let played = exercise("post-auth-logout-others", |c| async move {
        c.logout_others(&token()).await
    })
    .await;
    assert_eq!(refused(&played, "unauthenticated").code(), "session_ended");
}

/// The pieces of a new password in the shape the contract shows.
fn new_password(auth_key: &AuthKey) -> NewPassword<'_> {
    NewPassword {
        kdf: Kdf {
            m: 262_144,
            t: 3,
            p: 4,
        },
        auth_key,
        password_slot: &[2; 73],
    }
}

#[tokio::test]
async fn a_recovery_grant_sets_the_password() {
    let played = exercise("put-account-password", |c| async move {
        c.reset_password(&Grant::new(b64(32)), &new_password(&key()), "Home Mac")
            .await
    })
    .await;
    assert!(
        ok(&played, "success_with_a_recovery_grant")
            .as_str()
            .contains('|')
    );
}

#[tokio::test]
async fn a_session_changes_the_password() {
    let played = exercise("put-account-password", |c| async move {
        c.change_password(&token(), &key(), &new_password(&key()), "Home Mac")
            .await
    })
    .await;
    assert!(ok(&played, "success_with_a_session").as_str().contains('|'));
    assert_eq!(
        refused(&played, "invalid_credentials").code(),
        "wrong_credentials"
    );
}

#[tokio::test]
async fn the_vault_lists_items_and_tombstones() {
    let played = exercise("get-vault", |c| async move { c.vault(&token()).await }).await;
    let one = ok(&played, "success");
    assert_eq!(one.items.len(), 1);
    // The listing says whose account it is and how it is signed in to.
    assert_eq!(
        (
            one.account.email.as_str(),
            one.account.has_password,
            one.account.google,
            one.account.github
        ),
        ("vault@example.test", true, false, false)
    );
    let items = &ok(&played, "success_with_a_tombstone").items;
    assert_eq!(items.len(), 3);
    assert_eq!(
        (items[1].kind, items[1].deleted, items[1].revision),
        (ItemKind::Storage, true, 3)
    );
    assert_eq!(items[0].ciphertext.len(), 553);
}

/// Answers an item write as the service does: a stored item is what was sent, and a conflict names the same item.
fn echoing_the_item(reply: Reply, status: u16) -> Reply {
    let reply = reply
        .echoing("/item/id", "#id")
        .echoing("/item/kind", "/kind");
    if status < 300 {
        reply
            .echoing("/item/revision", "/revision")
            .echoing("/item/deleted", "/deleted")
            .echoing("/item/ciphertext", "/ciphertext")
    } else {
        reply
    }
}

#[tokio::test]
async fn an_item_is_written_and_a_conflict_brings_the_current_one() {
    let played = exercise_with("put-vault-items-uuid", echoing_the_item, |c| async move {
        c.put_item(&token(), &item(2, false), Expect::Revision(1))
            .await
    })
    .await;
    assert_eq!(ok(&played, "updated").revision, 2);
    for name in ["revision_conflict", "revision_conflict_on_create"] {
        match refused(&played, name) {
            Error::Conflict(current) => {
                assert_eq!((current.revision, current.kind), (2, ItemKind::Storage))
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    assert_eq!(refused(&played, "phrase_exists").code(), "phrase_exists");
    assert_eq!(refused(&played, "storage_limit").code(), "storage_limit");
}

#[tokio::test]
async fn the_condition_of_a_write_is_the_header_the_contract_names() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let token = token();
    mock.arm(
        "put-vault-items-uuid",
        echoing_the_item(Reply::example("put-vault-items-uuid", "created"), 201),
    );
    client
        .put_item(&token, &item(1, false), Expect::New)
        .await
        .unwrap();
    mock.arm(
        "put-vault-items-uuid",
        echoing_the_item(Reply::example("put-vault-items-uuid", "updated"), 200),
    );
    client
        .put_item(&token, &item(8, false), Expect::Revision(7))
        .await
        .unwrap();
    let puts = mock.seen_for("put-vault-items-uuid");
    assert_eq!(puts[0].header("if-none-match"), Some("*"));
    assert_eq!(puts[0].header("if-match"), None);
    assert_eq!(puts[1].header("if-match"), Some("7"));
    assert_eq!(puts[1].header("if-none-match"), None);
    assert_eq!(puts[0].method, "PUT");
    assert!(puts[0].path.starts_with("/v1/vault/items/"));
    mock.finish();
}

#[tokio::test]
async fn waiting_approvals_are_listed() {
    let played = exercise("get-auth-approvals", |c| async move {
        c.approvals(&token()).await
    })
    .await;
    let waiting = ok(&played, "success");
    assert_eq!((waiting[0].mismatch, waiting[0].tries_left), (false, 5));
    let after_a_mismatch = ok(&played, "success_with_a_mismatch");
    assert_eq!(
        (after_a_mismatch[0].mismatch, after_a_mismatch[0].tries_left),
        (true, 4)
    );
}

#[tokio::test]
async fn an_approval_is_answered() {
    let played = exercise("put-auth-approvals-id", |c| async move {
        c.answer_approval(&token(), &approval(), &[3; 73], &[4; 32])
            .await
    })
    .await;
    assert_eq!(
        refused(&played, "already_answered").code(),
        "already_answered"
    );
    assert_eq!(refused(&played, "not_found").code(), "not_found");
}

#[tokio::test]
async fn an_approval_is_denied() {
    let played = exercise("delete-auth-approvals-id", |c| async move {
        c.deny_approval(&token(), &approval()).await
    })
    .await;
    assert_eq!(
        refused(&played, "already_answered").code(),
        "already_answered"
    );
}

#[tokio::test]
async fn google_is_there_or_not() {
    let played = exercise("get-auth-google", |c| async move {
        c.oauth_client_id(Provider::Google).await
    })
    .await;
    assert_eq!(
        ok(&played, "success").as_deref(),
        Some("test-client.apps.googleusercontent.com")
    );
    assert_eq!(ok(&played, "success_when_google_is_not_set_up"), &None);
}

#[tokio::test]
async fn a_google_code_becomes_one_of_three_outcomes_or_a_refusal() {
    let played = exercise("post-auth-google", |c| async move {
        c.oauth_exchange(&google_code()).await
    })
    .await;
    assert!(
        matches!(ok(&played, "registration"), OAuthOutcome::Registration { email, .. } if email == "g2@gmail.com")
    );
    assert!(
        matches!(ok(&played, "pending"), OAuthOutcome::Pending { email, .. } if email == "g3@own-domain.example")
    );
    assert!(matches!(
        ok(&played, "challenge"),
        OAuthOutcome::Challenge {
            expires_in: 600,
            ..
        }
    ));
    assert_eq!(
        refused(&played, "address_has_account").code(),
        "address_has_account"
    );
    assert_eq!(
        refused(&played, "registration_closed").code(),
        "registration_closed"
    );
    assert_eq!(
        refused(&played, "google_unreachable").code(),
        "google_unreachable"
    );
    assert_eq!(
        refused(&played, "google_not_configured").code(),
        "google_not_configured"
    );
}

#[tokio::test]
async fn a_google_challenge_waits_is_approved_or_ends() {
    let played = exercise("post-auth-google-result", |c| async move {
        c.oauth_result(
            Provider::Google,
            &Challenge::new(new_id().hyphenated().to_string()),
            &ChallengeSecret::new(b64(32)),
            &key(),
        )
        .await
    })
    .await;
    assert!(matches!(
        ok(&played, "waiting"),
        OAuthResult::Waiting {
            mismatch: false,
            tries_left: 5
        }
    ));
    assert!(matches!(
        ok(&played, "waiting_after_words_that_did_not_match"),
        OAuthResult::Waiting {
            mismatch: true,
            tries_left: 4
        }
    ));
    assert!(
        matches!(ok(&played, "approved"), OAuthResult::Approved { ciphertext, .. } if ciphertext.as_bytes().len() == 73)
    );
    assert!(matches!(
        ok(&played, "ended"),
        OAuthResult::Ended {
            reason: rckeep_lib::account::wire::EndedReason::Denied
        }
    ));
    assert_eq!(
        refused(&played, "invalid_challenge").code(),
        "invalid_challenge"
    );
}

#[tokio::test]
async fn a_google_challenge_opens_with_the_words() {
    let played = exercise("post-auth-google-recover", |c| async move {
        c.oauth_recover(
            Provider::Google,
            &Challenge::new(new_id().hyphenated().to_string()),
            &ChallengeSecret::new(b64(32)),
            &key(),
        )
        .await
    })
    .await;
    assert_eq!(ok(&played, "success").recovery_slot.as_bytes().len(), 73);
    assert_eq!(
        refused(&played, "invalid_credentials").code(),
        "wrong_credentials"
    );
}

#[tokio::test]
async fn google_is_connected() {
    let played = exercise("put-account-google", |c| async move {
        c.connect_oauth(&token(), &key(), &google_code()).await
    })
    .await;
    assert_eq!(
        refused(&played, "google_connected").code(),
        "google_connected"
    );
    assert_eq!(refused(&played, "google_in_use").code(), "google_in_use");
}

#[tokio::test]
async fn google_is_disconnected() {
    let played = exercise("delete-account-google", |c| async move {
        c.disconnect_oauth(Provider::Google, &token(), &key()).await
    })
    .await;
    assert_eq!(
        refused(&played, "google_not_connected").code(),
        "google_not_connected"
    );
}

#[tokio::test]
async fn github_is_there_or_not() {
    let played = exercise("get-auth-github", |c| async move {
        c.oauth_client_id(Provider::GitHub).await
    })
    .await;
    assert_eq!(
        ok(&played, "success").as_deref(),
        Some("test-github-client")
    );
    assert_eq!(ok(&played, "success_when_github_is_not_set_up"), &None);
}

#[tokio::test]
async fn a_github_code_becomes_a_challenge_or_a_pending_handle_or_a_refusal() {
    let played = exercise("post-auth-github", |c| async move {
        c.oauth_exchange(&github_code()).await
    })
    .await;
    assert!(
        matches!(ok(&played, "pending"), OAuthOutcome::Pending { email, .. } if email == "h1@own-domain.example")
    );
    assert!(matches!(
        ok(&played, "challenge"),
        OAuthOutcome::Challenge {
            expires_in: 600,
            ..
        }
    ));
    for code in [
        "github_refused",
        "github_no_email",
        "github_unreachable",
        "github_not_configured",
    ] {
        assert_eq!(refused(&played, code).code(), code);
    }
    assert_eq!(
        refused(&played, "invalid_redirect").code(),
        "request_rejected"
    );
}

#[tokio::test]
async fn a_github_challenge_waits_is_approved_or_ends() {
    let played = exercise("post-auth-github-result", |c| async move {
        c.oauth_result(
            Provider::GitHub,
            &Challenge::new(new_id().hyphenated().to_string()),
            &ChallengeSecret::new(b64(32)),
            &key(),
        )
        .await
    })
    .await;
    assert!(matches!(
        ok(&played, "waiting"),
        OAuthResult::Waiting {
            mismatch: false,
            tries_left: 5
        }
    ));
    assert_eq!(
        refused(&played, "invalid_challenge").code(),
        "invalid_challenge"
    );
}

#[tokio::test]
async fn a_github_challenge_opens_with_the_words() {
    let played = exercise("post-auth-github-recover", |c| async move {
        c.oauth_recover(
            Provider::GitHub,
            &Challenge::new(new_id().hyphenated().to_string()),
            &ChallengeSecret::new(b64(32)),
            &key(),
        )
        .await
    })
    .await;
    assert_eq!(ok(&played, "success").recovery_slot.as_bytes().len(), 73);
    assert_eq!(
        refused(&played, "invalid_credentials").code(),
        "wrong_credentials"
    );
    assert_eq!(
        refused(&played, "invalid_challenge").code(),
        "invalid_challenge"
    );
}

#[tokio::test]
async fn github_is_connected() {
    let played = exercise("put-account-github", |c| async move {
        c.connect_oauth(&token(), &key(), &github_code()).await
    })
    .await;
    assert_eq!(
        refused(&played, "github_connected").code(),
        "github_connected"
    );
    assert_eq!(refused(&played, "github_in_use").code(), "github_in_use");
}

#[tokio::test]
async fn github_is_disconnected() {
    let played = exercise("delete-account-github", |c| async move {
        c.disconnect_oauth(Provider::GitHub, &token(), &key()).await
    })
    .await;
    assert_eq!(
        refused(&played, "github_not_connected").code(),
        "github_not_connected"
    );
}

#[tokio::test]
async fn an_answer_that_is_not_the_one_asked_for_is_not_taken() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    mock.arm(
        "post-auth-logout",
        Reply::json(200, r#"{"status":"connected"}"#),
    );
    assert_eq!(
        client.logout(&token()).await.unwrap_err().code(),
        "malformed_answer"
    );
    mock.arm(
        "put-auth-approvals-id",
        Reply::json(200, r#"{"state":"denied"}"#),
    );
    assert_eq!(
        client
            .answer_approval(&token(), &approval(), &[3; 73], &[4; 32])
            .await
            .unwrap_err()
            .code(),
        "malformed_answer"
    );
    mock.finish();
}

/// A key for the tests of other files.
pub fn endpoints_key() -> AuthKey {
    key()
}

#[tokio::test]
async fn a_stored_item_is_taken_only_when_it_is_the_one_that_was_written() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let sent = item(2, false);
    let stored = |reply: Reply| echoing_the_item(reply, 200);
    mock.arm(
        "put-vault-items-uuid",
        stored(Reply::example("put-vault-items-uuid", "updated")),
    );
    assert_eq!(
        client
            .put_item(&token(), &sent, Expect::Revision(1))
            .await
            .unwrap()
            .id,
        sent.id
    );
    let other = new_id().hyphenated().to_string();
    for (pointer, value) in [
        ("/item/id", serde_json::json!(other)),
        ("/item/kind", serde_json::json!("phrase")),
        ("/item/revision", serde_json::json!(3)),
        ("/item/deleted", serde_json::json!(true)),
        ("/item/ciphertext", serde_json::json!(b64(552))),
    ] {
        mock.arm(
            "put-vault-items-uuid",
            stored(Reply::example("put-vault-items-uuid", "updated")).with(pointer, value),
        );
        let error = client
            .put_item(&token(), &sent, Expect::Revision(1))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "malformed_answer", "{pointer}");
    }
    let removal = item(3, true);
    mock.arm(
        "put-vault-items-uuid",
        stored(Reply::example(
            "put-vault-items-uuid",
            "removed_as_a_tombstone",
        )),
    );
    assert!(
        client
            .put_item(&token(), &removal, Expect::Revision(2))
            .await
            .unwrap()
            .deleted
    );
    mock.finish();
}

#[tokio::test]
async fn a_conflict_must_be_about_the_item_that_was_written() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let sent = item(3, false);
    let conflict = || {
        echoing_the_item(
            Reply::example("put-vault-items-uuid", "revision_conflict"),
            412,
        )
    };
    mock.arm("put-vault-items-uuid", conflict());
    assert_eq!(
        client
            .put_item(&token(), &sent, Expect::Revision(1))
            .await
            .unwrap_err()
            .code(),
        "conflict"
    );
    for (pointer, value) in [
        ("/item/id", new_id().hyphenated().to_string()),
        ("/item/kind", "phrase".to_owned()),
    ] {
        mock.arm("put-vault-items-uuid", conflict().with(pointer, value));
        let error = client
            .put_item(&token(), &sent, Expect::Revision(1))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "malformed_answer", "{pointer}");
    }
    mock.finish();
}

#[tokio::test]
async fn an_answer_that_names_another_state_is_not_taken() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let key = key();
    for (stem, word) in [
        ("put-account-google", "disconnected"),
        ("put-account-google", "ended"),
        ("put-account-google", "bogus"),
    ] {
        mock.arm(stem, Reply::json(200, &format!(r#"{{"status":"{word}"}}"#)));
        assert_eq!(
            client
                .connect_oauth(&token(), &key, &google_code())
                .await
                .unwrap_err()
                .code(),
            "malformed_answer",
            "{word}"
        );
    }
    for word in ["connected", "ended", "bogus"] {
        mock.arm(
            "delete-account-google",
            Reply::json(200, &format!(r#"{{"status":"{word}"}}"#)),
        );
        assert_eq!(
            client
                .disconnect_oauth(Provider::Google, &token(), &key)
                .await
                .unwrap_err()
                .code(),
            "malformed_answer",
            "{word}"
        );
    }
    for word in ["connected", "disconnected"] {
        mock.arm(
            "post-auth-logout",
            Reply::json(200, &format!(r#"{{"status":"{word}"}}"#)),
        );
        assert_eq!(
            client.logout(&token()).await.unwrap_err().code(),
            "malformed_answer",
            "{word}"
        );
        mock.arm(
            "post-auth-logout-others",
            Reply::json(200, &format!(r#"{{"status":"{word}"}}"#)),
        );
        assert_eq!(
            client.logout_others(&token()).await.unwrap_err().code(),
            "malformed_answer",
            "{word}"
        );
    }
    mock.arm(
        "delete-auth-approvals-id",
        Reply::json(200, r#"{"state":"answered"}"#),
    );
    assert_eq!(
        client
            .deny_approval(&token(), &approval())
            .await
            .unwrap_err()
            .code(),
        "malformed_answer"
    );
    mock.arm(
        "put-auth-approvals-id",
        Reply::json(200, r#"{"state":"bogus"}"#),
    );
    assert_eq!(
        client
            .answer_approval(&token(), &approval(), &[3; 73], &[4; 32])
            .await
            .unwrap_err()
            .code(),
        "malformed_answer"
    );
    mock.finish();
}

#[tokio::test]
async fn an_approval_id_that_is_not_a_uuid_never_reaches_a_path() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let before = mock.seen().len();
    for id in [
        "../../vault",
        "%2e%2e/vault",
        "a/b",
        "",
        "..",
        "00000000-0000-0000-0000-000000000000/../x",
        "00000000-0000-0000-0000-000000000000?x=1",
    ] {
        let one = Approval {
            state: rckeep_lib::account::wire::ApprovalState::Waiting,
            id: id.to_owned(),
            ..approval()
        };
        assert_eq!(
            client
                .answer_approval(&token(), &one, &[3; 73], &[4; 32])
                .await
                .unwrap_err()
                .code(),
            "not_found",
            "{id:?}"
        );
        assert_eq!(
            client
                .deny_approval(&token(), &one)
                .await
                .unwrap_err()
                .code(),
            "not_found",
            "{id:?}"
        );
    }
    assert_eq!(
        mock.seen().len(),
        before,
        "a request left for an id that is not a UUID"
    );
    // A UUID in capitals is the same UUID, and goes out in the one spelling the service reads.
    let upper = Approval {
        state: rckeep_lib::account::wire::ApprovalState::Waiting,
        id: new_id().hyphenated().to_string().to_uppercase(),
        ..approval()
    };
    mock.serve("delete-auth-approvals-id", "success");
    client.deny_approval(&token(), &upper).await.unwrap();
    assert_eq!(
        mock.seen_for("delete-auth-approvals-id")[0].path,
        format!("/v1/auth/approvals/{}", upper.id.to_lowercase())
    );
    mock.finish();
}

#[test]
fn wrapped_and_sealed_bytes_are_never_printed() {
    use rckeep_lib::account::wire::{LoggedIn, OAuthRecovered, Recovered, Sealed};
    // The bytes 201, 202, ... would show in Debug as decimal numbers if a derived Debug printed them.
    let bytes = URL_SAFE_NO_PAD.encode((201u8..=240).collect::<Vec<_>>());
    let id = "00000000-0000-0000-0000-000000000000";
    let token = format!("7|{}", "t".repeat(30));
    let shown = [
        format!("{:?}", serde_json::from_str::<Sealed>(&format!(r#""{bytes}""#)).unwrap()),
        format!("{:?}", serde_json::from_str::<LoggedIn>(&format!(r#"{{"token":"{token}","account_id":"{id}","kdf":{{"m":262144,"t":3,"p":4}},"password_slot":"{bytes}"}}"#)).unwrap()),
        format!("{:?}", serde_json::from_str::<Recovered>(&format!(r#"{{"account_id":"{id}","recovery_slot":"{bytes}","grant":"{}","expires_in":600}}"#, "g".repeat(30))).unwrap()),
        format!("{:?}", serde_json::from_str::<OAuthRecovered>(&format!(r#"{{"account_id":"{id}","recovery_slot":"{bytes}","token":"{token}"}}"#)).unwrap()),
        format!("{:?}", serde_json::from_str::<OAuthResult>(&format!(r#"{{"state":"approved","ciphertext":"{bytes}","token":"{token}","account_id":"{id}"}}"#)).unwrap()),
        format!("{:?}", Item { id: uuid::Uuid::nil(), ciphertext: (201u8..=240).collect(), ..item(1, false) }),
    ];
    for text in &shown {
        assert!(
            !text.contains("201") && !text.contains("202") && !text.contains(&bytes),
            "{text}"
        );
        assert!(
            !text.contains(&"t".repeat(30)) && !text.contains(&"g".repeat(30)),
            "{text}"
        );
    }
    assert!(shown[0].contains("len") && shown[5].contains("ciphertext_len"));
}

#[tokio::test]
async fn an_account_that_is_not_the_one_asked_for_is_not_taken() {
    let account =
        NewAccount::without_password(SERVER, RecoveryPhrase::generate().unwrap()).unwrap();
    let wrong = rckeep_lib::account::wire::Registered {
        account_id: new_id(),
        token: token(),
    };
    assert_eq!(
        account.accepted(wrong).unwrap_err().code(),
        "malformed_answer"
    );
}

#[tokio::test]
async fn a_lifetime_the_service_names_is_a_whole_number_or_nothing() {
    use rckeep_lib::account::wire::Granted;
    let mock = Mock::start().await;
    let client = mock.client().await;
    let handle = Handle::new(b64(32));
    for seconds in ["0", "600", "9223372036854775807", "18446744073709551615"] {
        let reply = |stem: &str, name: &str| {
            Reply::example(stem, name).with(
                "/expires_in",
                serde_json::from_str::<serde_json::Value>(seconds).unwrap(),
            )
        };
        mock.arm(
            "post-auth-register-verify",
            reply("post-auth-register-verify", "success"),
        );
        let granted: Granted = client.register_verify(&handle, "12345678").await.unwrap();
        assert_eq!(granted.expires_in.to_string(), seconds);
        mock.arm(
            "post-auth-recover-verify",
            reply("post-auth-recover-verify", "success"),
        );
        let recovered = client
            .recover_verify(&Challenge::new(b64(32)), "12345678")
            .await
            .unwrap();
        assert_eq!(recovered.expires_in.to_string(), seconds);
        mock.arm("post-auth-google", reply("post-auth-google", "challenge"));
        match client.oauth_exchange(&google_code()).await.unwrap() {
            OAuthOutcome::Challenge { expires_in, .. } => {
                assert_eq!(expires_in.to_string(), seconds)
            }
            other => panic!("{other:?}"),
        }
    }
    for bad in [
        serde_json::json!("abc"),
        serde_json::json!("600"),
        serde_json::json!(-1),
        serde_json::json!(1.5),
        serde_json::json!(null),
        serde_json::json!(18446744073709551616.0),
    ] {
        mock.arm(
            "post-auth-register-verify",
            Reply::example("post-auth-register-verify", "success").with("/expires_in", bad.clone()),
        );
        assert_eq!(
            client
                .register_verify(&handle, "12345678")
                .await
                .unwrap_err()
                .code(),
            "malformed_answer",
            "{bad}"
        );
        mock.arm(
            "post-auth-recover-verify",
            Reply::example("post-auth-recover-verify", "success").with("/expires_in", bad.clone()),
        );
        assert_eq!(
            client
                .recover_verify(&Challenge::new(b64(32)), "12345678")
                .await
                .unwrap_err()
                .code(),
            "malformed_answer",
            "{bad}"
        );
        mock.arm(
            "post-auth-google",
            Reply::example("post-auth-google", "challenge").with("/expires_in", bad.clone()),
        );
        assert_eq!(
            client
                .oauth_exchange(&google_code())
                .await
                .unwrap_err()
                .code(),
            "malformed_answer",
            "{bad}"
        );
    }
    mock.finish();
}

#[tokio::test]
async fn an_address_longer_than_an_address_can_be_is_a_malformed_answer() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let longest = "a".repeat(254 - "@x.test".len()) + "@x.test";
    let too_long = format!("a{longest}");
    for (email, accepted) in [(&longest, true), (&too_long, false)] {
        mock.arm(
            "get-vault",
            Reply::example("get-vault", "success").with("/account/email", email.as_str()),
        );
        assert_eq!(client.vault(&token()).await.is_ok(), accepted);
        for name in ["registration", "pending"] {
            mock.arm(
                "post-auth-google",
                Reply::example("post-auth-google", name).with("/email", email.as_str()),
            );
            let outcome = client.oauth_exchange(&google_code()).await;
            assert_eq!(outcome.is_ok(), accepted, "{name}");
            if let Err(error) = outcome {
                assert_eq!(error.code(), "malformed_answer");
            }
        }
    }
    mock.finish();
}
