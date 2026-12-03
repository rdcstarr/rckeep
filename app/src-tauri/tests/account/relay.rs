//! What a Mac sends to one account server is worth nothing at another: every proof of the same secrets, sent to two servers, side by side.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::flows::{self, ApprovalWait, NewAccount, SignedIn};
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::wire::{Challenge, ChallengeSecret, Grant, OAuthCode, Token};
use rckeep_lib::keys::{AccountKey, ApprovalWords, RecoveryPhrase, wrap_account_key};
use rckeep_lib::storages::new_id;

use super::contract::fake_token;
use super::mock::{Mock, Reply};

const EMAIL: &str = "owner@example.test";
const PASSWORD: &str = "a long enough passphrase of the owner";

/// The members of a request that prove something.
const PROOFS: [&str; 5] = [
    "auth_key",
    "current_auth_key",
    "rec_auth",
    "appr_auth",
    "proof_hash",
];

/// Bytes as the contract writes them.
fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Sends every proof there is to a server of its own, for the same secrets, and lists what it was sent, by endpoint and member.
async fn proofs_sent(words: &str, six: &ApprovalWords, challenge: &str) -> Vec<(String, String)> {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let phrase = || RecoveryPhrase::parse(words).unwrap();
    let session = SignedIn {
        token: Token::new(fake_token()),
        account_id: new_id(),
        account_key: AccountKey::generate().unwrap(),
    };
    let slot = wrap_account_key(
        &session.account_key,
        &phrase().wrap_key(),
        session.account_id,
    )
    .unwrap();
    let grant = Grant::new(b64(&[5; 32]));
    let google = OAuthCode::Google {
        code: "code",
        verifier: "vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv",
        redirect: "http://127.0.0.1:51234/callback",
        nonce: "seed",
        name: "Mac",
    };
    let secret = || ChallengeSecret::new(b64(&[8; 32]));

    let account = NewAccount::with_password(client.server(), EMAIL, PASSWORD, phrase())
        .await
        .unwrap();
    mock.serve("post-auth-register", "invalid_grant");
    assert!(account.submit(&client, &grant, "Mac").await.is_err());

    mock.serve("post-auth-params", "success");
    mock.serve("post-auth-login", "success");
    flows::login(&client, EMAIL, PASSWORD).await.unwrap();

    mock.serve("post-auth-recover", "success");
    let pending = flows::recover(&client, EMAIL, words).await.unwrap();
    mock.arm(
        "post-auth-recover-verify",
        Reply::example("post-auth-recover-verify", "success")
            .with("/account_id", session.account_id.to_string())
            .with("/recovery_slot", b64(&slot)),
    );
    let recovered = pending.verify(&client, "12345678").await.unwrap();
    mock.serve("put-account-password", "success_with_a_recovery_grant");
    recovered
        .set_password(&client, EMAIL, PASSWORD, "Mac")
        .await
        .unwrap();

    mock.serve("post-auth-params", "success");
    mock.serve("put-account-password", "success_with_a_session");
    flows::change_password(&client, &session, EMAIL, PASSWORD, PASSWORD, "Mac")
        .await
        .unwrap();

    mock.serve("post-auth-params", "success");
    mock.serve("put-account-google", "success");
    flows::connect_oauth(&client, &session, EMAIL, PASSWORD, &google)
        .await
        .unwrap();
    mock.serve("post-auth-params", "success");
    mock.serve("delete-account-google", "success");
    flows::disconnect_oauth(&client, Provider::Google, &session, EMAIL, PASSWORD)
        .await
        .unwrap();

    mock.serve("post-auth-google-recover", "invalid_credentials");
    let attempt = Challenge::new(challenge.to_owned());
    assert!(
        flows::oauth_recover(&client, Provider::Google, &attempt, &secret(), words)
            .await
            .is_err()
    );
    let wait = ApprovalWait::new(
        Provider::Google,
        client.server(),
        attempt,
        secret(),
        Duration::from_secs(600),
        six,
    )
    .await
    .unwrap();
    mock.serve("post-auth-google-result", "waiting");
    wait.poll(&client).await.unwrap();
    mock.serve("get-auth-approvals", "success");
    let mut approval = client.approvals(&session.token).await.unwrap().remove(0);
    approval.id = challenge.to_owned();
    mock.serve("put-auth-approvals-id", "success");
    flows::approve(&client, &session, &approval, six)
        .await
        .unwrap();

    let sent = mock
        .seen()
        .iter()
        .flat_map(|seen| {
            PROOFS.iter().filter_map(|name| {
                seen.body[name].as_str().map(|proof| {
                    (
                        format!("{} {} {name}", seen.method, seen.path),
                        proof.into(),
                    )
                })
            })
        })
        .collect();
    mock.finish();
    sent
}

#[tokio::test]
async fn no_proof_sent_to_one_server_is_a_proof_at_another() {
    let words = RecoveryPhrase::generate().unwrap().text().to_string();
    let six = ApprovalWords::generate().unwrap();
    let challenge = new_id().hyphenated().to_string();
    let (here, there) = tokio::join!(
        proofs_sent(&words, &six, &challenge),
        proofs_sent(&words, &six, &challenge)
    );
    // Registration, sign-in, both password changes, Google connected and gone, both recoveries, the six words asked and answered.
    let places: Vec<&str> = here.iter().map(|(place, _)| place.as_str()).collect();
    assert_eq!(
        places,
        there
            .iter()
            .map(|(place, _)| place.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(here.len(), 12, "{places:?}");
    for (place, proof) in &here {
        assert!(
            there.iter().all(|(_, other)| other != proof),
            "{place} is the same at another server"
        );
    }
    // At one server the same secret proves the same thing, or nobody could sign in twice.
    let of = |sent: &[(String, String)], place: &str| {
        sent.iter()
            .find(|(held, _)| held == place)
            .map(|(_, proof)| proof.clone())
            .unwrap()
    };
    let login = of(&here, "POST /v1/auth/login auth_key");
    assert_eq!(of(&here, "POST /v1/auth/register auth_key"), login);
    assert_eq!(of(&here, "PUT /v1/account/password auth_key"), login);
    assert_eq!(of(&here, "PUT /v1/account/google current_auth_key"), login);
    assert_eq!(
        of(&here, "POST /v1/auth/register rec_auth"),
        of(&here, "POST /v1/auth/recover rec_auth")
    );
}

#[tokio::test]
async fn the_password_of_an_address_is_stretched_the_same_however_the_address_is_typed() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    for typed in ["ana@münchen.example", " ANA@xn--MNCHEN-3ya.example "] {
        mock.serve("post-auth-params", "success");
        mock.serve("post-auth-login", "success");
        flows::login(&client, typed, PASSWORD).await.unwrap();
    }
    mock.serve("post-auth-params", "success");
    mock.serve("post-auth-login", "success");
    flows::login(&client, "ion@münchen.example", PASSWORD)
        .await
        .unwrap();
    let sent = mock.seen_for("post-auth-login");
    assert_eq!(sent[0].body["auth_key"], sent[1].body["auth_key"]);
    assert_ne!(sent[0].body["auth_key"], sent[2].body["auth_key"]);
    mock.finish();
}

#[tokio::test]
async fn the_address_that_is_sent_is_the_very_one_the_salt_is_made_from() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let typed = "\u{200b} ANA@MÜNCHEN.example\u{200e}";
    mock.serve("post-auth-register-start", "success");
    client.register_start(typed).await.unwrap();
    mock.serve("post-auth-params", "success");
    mock.serve("post-auth-login", "success");
    flows::login(&client, typed, PASSWORD).await.unwrap();
    mock.serve("post-auth-recover", "success");
    let words = RecoveryPhrase::generate().unwrap().text().to_string();
    flows::recover(&client, typed, &words).await.unwrap();

    let sent: Vec<_> = mock
        .seen()
        .iter()
        .filter_map(|seen| seen.body["email"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(sent, ["ana@xn--mnchen-3ya.example"; 4]);
    mock.finish();
}
