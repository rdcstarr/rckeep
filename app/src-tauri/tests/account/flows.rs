//! The flows end to end against the mock, with the real keys: what is sent must open with what the Mac holds, and what comes back must open here.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rckeep_lib::account::flows::{
    self, ApprovalWait, NewAccount, POLL_INTERVAL, Progress, SignedIn,
};
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::wire::{Challenge, ChallengeSecret, EndedReason, Grant, Kdf, Token};
use rckeep_lib::account::{Client, Error};
use rckeep_lib::keys::{
    AccountKey, ApprovalWords, ItemContext, KdfParams, PasswordKey, RecoveryPhrase,
    generate_passphrase, open_item, unwrap_account_key, wrap_account_key,
};
use rckeep_lib::storages::new_id;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::contract::fake_token;
use super::mock::{Certificate, Mock, Reply};

const EMAIL: &str = "owner@example.test";

/// Bytes as the contract writes them.
fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Bytes read back from a member of a request body.
fn raw(value: &Value) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(value.as_str().unwrap()).unwrap()
}

/// A session of an account whose key this test holds.
fn session() -> SignedIn {
    SignedIn {
        token: rckeep_lib::account::wire::Token::new(fake_token()),
        account_id: new_id(),
        account_key: AccountKey::generate().unwrap(),
    }
}

/// A copy of the account key.
fn same_key(key: &AccountKey) -> AccountKey {
    AccountKey::from_bytes(*key.as_bytes())
}

/// Checks the pieces of a new password in a request body against `password`, and returns the account key they hold.
fn open_new_password(server: &str, sent: &Value, password: &str, account_id: Uuid) -> AccountKey {
    let kdf: Kdf = serde_json::from_value(sent["kdf"].clone()).unwrap();
    let key = PasswordKey::derive(password, &kdf.params(server, EMAIL).unwrap()).unwrap();
    assert_eq!(raw(&sent["auth_key"]), key.auth_key(server).as_bytes());
    unwrap_account_key(&raw(&sent["password_slot"]), &key.wrap_key(), account_id).unwrap()
}

#[tokio::test]
async fn an_account_is_created_with_keys_that_open_what_was_sent() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    mock.serve("post-auth-register-start", "success");
    let handle = client.register_start(EMAIL).await.unwrap();
    mock.serve("post-auth-register-verify", "success");
    let granted = client.register_verify(&handle, "12345678").await.unwrap();

    let phrase = RecoveryPhrase::generate().unwrap();
    let words = phrase.text().to_string();
    let password = generate_passphrase(EMAIL).unwrap();
    let account = NewAccount::with_password(client.server(), EMAIL, &password, phrase)
        .await
        .unwrap();
    mock.arm(
        "post-auth-register",
        Reply::example("post-auth-register", "success")
            .with("/account_id", account.account_id().to_string()),
    );
    let registered = account
        .submit(&client, &granted.grant, "First Mac")
        .await
        .unwrap();

    let sent = &mock.seen_for("post-auth-register")[0].body;
    assert_eq!(sent["grant"], granted.grant.as_str());
    assert_eq!(sent["account_id"], account.account_id().to_string());
    let account_key = open_new_password(client.server(), sent, &password, account.account_id());
    let phrase = RecoveryPhrase::parse(&words).unwrap();
    assert_eq!(
        raw(&sent["rec_auth"]),
        phrase.auth_key(client.server()).as_bytes()
    );
    assert_eq!(
        unwrap_account_key(
            &raw(&sent["recovery_slot"]),
            &phrase.wrap_key(),
            account.account_id()
        )
        .unwrap(),
        account_key
    );
    let item = &sent["phrase_item"];
    assert_eq!(item["revision"], 1);
    let context = ItemContext {
        account_id: account.account_id(),
        item_id: Uuid::parse_str(item["id"].as_str().unwrap()).unwrap(),
        kind: "phrase",
        revision: 1,
    };
    let plain = open_item(&account_key.item_key(), &context, &raw(&item["ciphertext"])).unwrap();
    assert_eq!(std::str::from_utf8(&plain).unwrap(), words);

    let (session, kept) = account.accepted(registered).unwrap();
    assert_eq!(session.account_key, account_key);
    assert_eq!(kept.text().as_str(), words);
    mock.finish();
}

#[tokio::test]
async fn an_account_made_with_google_has_no_password_part() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let phrase = RecoveryPhrase::generate().unwrap();
    let account = NewAccount::without_password(client.server(), phrase).unwrap();
    mock.arm(
        "post-auth-register",
        Reply::example(
            "post-auth-register",
            "success_for_an_account_made_with_google",
        )
        .with("/account_id", account.account_id().to_string()),
    );
    account
        .submit(&client, &Grant::new(b64(&[5; 32])), "First Mac")
        .await
        .unwrap();
    let sent = mock.seen_for("post-auth-register")[0]
        .body
        .as_object()
        .unwrap()
        .clone();
    for member in ["kdf", "auth_key", "password_slot"] {
        assert!(!sent.contains_key(member), "{member}");
    }
    mock.finish();
}

#[tokio::test]
async fn a_lost_answer_is_met_with_the_same_request_once_and_no_other_error_is() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let account =
        NewAccount::without_password(client.server(), RecoveryPhrase::generate().unwrap()).unwrap();
    let grant = Grant::new(b64(&[5; 32]));
    mock.arm("post-auth-register", Reply::Drop);
    mock.arm(
        "post-auth-register",
        Reply::example(
            "post-auth-register",
            "success_when_repeated_after_a_lost_answer",
        )
        .with("/account_id", account.account_id().to_string()),
    );
    account.submit(&client, &grant, "First Mac").await.unwrap();
    let sent = mock.seen_for("post-auth-register");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].raw_body, sent[1].raw_body);

    mock.arm("post-auth-register", Reply::Drop);
    mock.arm("post-auth-register", Reply::Drop);
    assert_eq!(
        account
            .submit(&client, &grant, "First Mac")
            .await
            .unwrap_err()
            .code(),
        "no_answer"
    );
    mock.arm(
        "post-auth-register",
        Reply::example("post-auth-register", "invalid_grant"),
    );
    assert_eq!(
        account
            .submit(&client, &grant, "First Mac")
            .await
            .unwrap_err()
            .code(),
        "invalid_grant"
    );
    assert_eq!(mock.seen_for("post-auth-register").len(), 5);
    mock.finish();
}

#[tokio::test]
async fn a_weak_password_is_refused_by_the_floor() {
    for (password, code) in [
        ("short", "password_too_short"),
        ("123456789012345", "password_too_guessable"),
        ("owner@example.test", "password_too_guessable"),
    ] {
        let error = NewAccount::with_password(
            "https://keep.example.test",
            EMAIL,
            password,
            RecoveryPhrase::generate().unwrap(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.code(), code, "{password}");
    }
}

#[tokio::test]
async fn a_sign_in_proves_the_password_and_opens_the_key_with_it() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let password = generate_passphrase(EMAIL).unwrap();
    let params = KdfParams::for_new_password(client.server(), EMAIL);
    let key = PasswordKey::derive(&password, &params).unwrap();
    let (account_key, account_id) = (AccountKey::generate().unwrap(), new_id());
    let slot = wrap_account_key(&account_key, &key.wrap_key(), account_id).unwrap();

    mock.serve("post-auth-params", "success");
    mock.serve("post-auth-login", "success");
    let pending = flows::login(&client, EMAIL, &password).await.unwrap();
    assert_eq!(
        raw(&mock.seen_for("post-auth-login")[0].body["auth_key"]),
        key.auth_key(client.server()).as_bytes()
    );

    let verified = |slot: &[u8], m: u32, id: Uuid| {
        Reply::example("post-auth-login-verify", "success")
            .with("/account_id", id.to_string())
            .with("/kdf/m", m)
            .with("/password_slot", b64(slot))
    };
    // A wrong code may be tried again with the same sign-in.
    mock.serve("post-auth-login-verify", "invalid_code");
    assert_eq!(
        pending
            .verify(&client, "00000000", "Home Mac")
            .await
            .unwrap_err()
            .code(),
        "invalid_code"
    );
    // Another account's slot does not open, and neither does one for parameters the Mac did not use.
    mock.arm(
        "post-auth-login-verify",
        verified(&slot, params.m_kib(), new_id()),
    );
    assert_eq!(
        pending
            .verify(&client, "12345678", "Home Mac")
            .await
            .unwrap_err()
            .code(),
        "decrypt_failed"
    );
    mock.arm(
        "post-auth-login-verify",
        verified(&slot, params.m_kib() + 1, account_id),
    );
    assert_eq!(
        pending
            .verify(&client, "12345678", "Home Mac")
            .await
            .unwrap_err()
            .code(),
        "malformed_answer"
    );
    mock.arm(
        "post-auth-login-verify",
        verified(&slot, params.m_kib(), account_id),
    );
    let session = pending
        .verify(&client, "12345678", "Home Mac")
        .await
        .unwrap();
    assert_eq!(
        (session.account_id, &session.account_key),
        (account_id, &account_key)
    );
    assert_eq!(
        mock.seen_for("post-auth-login-verify")[3].body["name"],
        "Home Mac"
    );
    mock.finish();
}

#[tokio::test]
async fn parameters_outside_the_accepted_range_are_refused_before_the_password_is_stretched() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    for (pointer, value) in [
        ("/kdf/m", 67_108_864u64),
        ("/kdf/m", 1),
        ("/kdf/t", 100),
        ("/kdf/p", 64),
    ] {
        mock.arm(
            "post-auth-params",
            Reply::example("post-auth-params", "success").with(pointer, value),
        );
        assert_eq!(
            flows::login(&client, EMAIL, "whatever")
                .await
                .err()
                .unwrap()
                .code(),
            "kdf_out_of_range",
            "{pointer}"
        );
    }
    assert!(mock.seen_for("post-auth-login").is_empty());
    mock.finish();
}

#[tokio::test]
async fn a_recovery_proves_the_words_opens_the_key_and_sets_a_new_password() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let phrase = RecoveryPhrase::generate().unwrap();
    let (account_key, account_id) = (AccountKey::generate().unwrap(), new_id());
    let slot = wrap_account_key(&account_key, &phrase.wrap_key(), account_id).unwrap();

    mock.serve("post-auth-recover", "success");
    let pending = flows::recover(&client, EMAIL, &phrase.text().to_uppercase())
        .await
        .unwrap();
    assert_eq!(
        raw(&mock.seen_for("post-auth-recover")[0].body["rec_auth"]),
        phrase.auth_key(client.server()).as_bytes()
    );

    mock.arm(
        "post-auth-recover-verify",
        Reply::example("post-auth-recover-verify", "success")
            .with("/account_id", account_id.to_string())
            .with("/recovery_slot", b64(&slot))
            .with("/grant", b64(&[6; 32])),
    );
    let recovered = pending.verify(&client, "12345678").await.unwrap();

    let password = generate_passphrase(EMAIL).unwrap();
    mock.serve("put-account-password", "success_with_a_recovery_grant");
    let session = recovered
        .set_password(&client, EMAIL, &password, "Home Mac")
        .await
        .unwrap();
    assert_eq!(
        (session.account_id, &session.account_key),
        (account_id, &account_key)
    );
    let put = &mock.seen_for("put-account-password")[0];
    assert_eq!(put.body["grant"], b64(&[6; 32]));
    assert_eq!(put.header("authorization"), None);
    assert_eq!(
        open_new_password(client.server(), &put.body, &password, account_id),
        account_key
    );

    // A weak password does not use up the grant: nothing is sent.
    assert_eq!(
        recovered
            .set_password(&client, EMAIL, "short", "Home Mac")
            .await
            .err()
            .unwrap()
            .code(),
        "password_too_short"
    );
    assert_eq!(mock.seen_for("put-account-password").len(), 1);
    mock.finish();
}

#[tokio::test]
async fn words_that_are_not_the_twenty_four_are_refused_before_anything_is_sent() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    for words in ["", "one two three", &"abandon ".repeat(24)] {
        assert_eq!(
            flows::recover(&client, EMAIL, words)
                .await
                .err()
                .unwrap()
                .code(),
            "invalid_words",
            "{words:?}"
        );
    }
    assert!(mock.seen_for("post-auth-recover").is_empty());
}

#[tokio::test]
async fn a_password_is_changed_with_the_current_one_and_a_new_session_comes_back() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let session = session();
    let (current, new) = (
        generate_passphrase(EMAIL).unwrap(),
        generate_passphrase(EMAIL).unwrap(),
    );
    let params = KdfParams::for_new_password(client.server(), EMAIL);
    mock.serve("post-auth-params", "success");
    mock.serve("put-account-password", "success_with_a_session");
    let token = flows::change_password(&client, &session, EMAIL, &current, &new, "Home Mac")
        .await
        .unwrap();
    assert!(token.as_str().contains('|'));
    let put = &mock.seen_for("put-account-password")[0];
    assert_eq!(
        put.header("authorization"),
        Some(format!("Bearer {}", session.token.as_str()).as_str())
    );
    let proved = PasswordKey::derive(&current, &params)
        .unwrap()
        .auth_key(client.server());
    assert_eq!(raw(&put.body["current_auth_key"]), proved.as_bytes());
    assert_eq!(
        open_new_password(client.server(), &put.body, &new, session.account_id),
        session.account_key
    );

    // A weak new password is refused before the current one is even looked up.
    let before = mock.seen().len();
    assert_eq!(
        flows::change_password(&client, &session, EMAIL, &current, "short", "Home Mac")
            .await
            .unwrap_err()
            .code(),
        "password_too_short"
    );
    assert_eq!(mock.seen().len(), before);
    mock.finish();
}

#[tokio::test]
async fn the_words_are_kept_in_the_vault_and_read_back() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let session = session();
    let phrase = RecoveryPhrase::generate().unwrap();
    let item_id = new_id();
    let sealed = flows::seal_phrase(
        &phrase,
        &session.account_key,
        session.account_id,
        item_id,
        1,
    )
    .unwrap();
    for example in ["success", "success_with_a_tombstone"] {
        mock.arm(
            "get-vault",
            Reply::example("get-vault", example)
                .with("/items/0/id", item_id.to_string())
                .with("/items/0/ciphertext", b64(&sealed)),
        );
        assert_eq!(flows::load_phrase(&client, &session).await.unwrap(), phrase);
    }
    mock.arm(
        "get-vault",
        Reply::example("get-vault", "success").with("/items/0/deleted", true),
    );
    assert_eq!(
        flows::load_phrase(&client, &session)
            .await
            .unwrap_err()
            .code(),
        "not_found"
    );
    // Sealed for another account, it does not open.
    let other = session_with_the_same_key(&session);
    mock.arm(
        "get-vault",
        Reply::example("get-vault", "success")
            .with("/items/0/id", item_id.to_string())
            .with("/items/0/ciphertext", b64(&sealed)),
    );
    assert_eq!(
        flows::load_phrase(&client, &other)
            .await
            .unwrap_err()
            .code(),
        "decrypt_failed"
    );
    mock.finish();
}

/// A session of another account that holds the same key.
fn session_with_the_same_key(session: &SignedIn) -> SignedIn {
    SignedIn {
        token: session.token.clone(),
        account_id: new_id(),
        account_key: same_key(&session.account_key),
    }
}

#[tokio::test]
async fn an_approval_is_answered_with_the_key_wrapped_under_the_six_words() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let session = session();
    mock.serve("get-auth-approvals", "success");
    let approval = client.approvals(&session.token).await.unwrap().remove(0);
    let words = ApprovalWords::generate().unwrap();
    mock.serve("put-auth-approvals-id", "success");
    flows::approve(&client, &session, &approval, &words)
        .await
        .unwrap();

    let put = &mock.seen_for("put-auth-approvals-id")[0];
    assert_eq!(put.path, format!("/v1/auth/approvals/{}", approval.id));
    let keys = words.derive(&approval.id, client.server()).unwrap();
    assert_eq!(
        unwrap_account_key(
            &raw(&put.body["ciphertext"]),
            &keys.wrap,
            session.account_id
        )
        .unwrap(),
        session.account_key
    );
    assert_eq!(
        raw(&put.body["proof_hash"]),
        Sha256::digest(keys.auth.as_bytes()).as_slice()
    );

    mock.serve("delete-auth-approvals-id", "success");
    client
        .deny_approval(&session.token, &approval)
        .await
        .unwrap();
    let delete = &mock.seen_for("delete-auth-approvals-id")[0];
    assert_eq!(
        (delete.method.as_str(), delete.path.as_str()),
        ("DELETE", put.path.as_str())
    );
    mock.finish();
}

#[tokio::test]
async fn a_new_mac_waits_for_the_approval_and_opens_the_key_it_brings() {
    assert_eq!(POLL_INTERVAL, Duration::from_secs(2));
    let mock = Mock::start().await;
    let client = mock.client().await;
    let (account_key, account_id) = (AccountKey::generate().unwrap(), new_id());
    let words = ApprovalWords::generate().unwrap();
    let challenge = Challenge::new(new_id().hyphenated().to_string());
    let secret = ChallengeSecret::new(b64(&[8; 32]));
    let keys = words.derive(challenge.as_str(), client.server()).unwrap();
    let wait = ApprovalWait::new(
        Provider::Google,
        client.server(),
        challenge.clone(),
        secret,
        Duration::from_secs(600),
        &words,
    )
    .await
    .unwrap();

    mock.serve("post-auth-google-result", "waiting");
    mock.serve(
        "post-auth-google-result",
        "waiting_after_words_that_did_not_match",
    );
    mock.arm(
        "post-auth-google-result",
        Reply::example("post-auth-google-result", "approved")
            .with(
                "/ciphertext",
                b64(&wrap_account_key(&account_key, &keys.wrap, account_id).unwrap()),
            )
            .with("/account_id", account_id.to_string()),
    );
    let mut waited = Vec::new();
    let settled = wait
        .until_settled(&client, Duration::from_millis(5), |mismatch, left| {
            waited.push((mismatch, left))
        })
        .await
        .unwrap();
    assert_eq!(waited, [(false, 5), (true, 4)]);
    let Progress::Approved(session) = settled else {
        panic!("{settled:?}")
    };
    assert_eq!(
        (session.account_id, &session.account_key),
        (account_id, &account_key)
    );

    // The words were stretched once, and every question carried the same proof.
    let asked = mock.seen_for("post-auth-google-result");
    assert_eq!(asked.len(), 3);
    for seen in &asked {
        assert_eq!(seen.body["challenge"], challenge.as_str());
        assert_eq!(seen.body["secret"], b64(&[8; 32]));
        assert_eq!(raw(&seen.body["appr_auth"]), keys.auth.as_bytes());
    }
    mock.finish();
}

#[tokio::test]
async fn a_new_mac_learns_that_the_approval_ended_and_never_trusts_a_key_that_does_not_open() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let words = ApprovalWords::generate().unwrap();
    let wait = ApprovalWait::new(
        Provider::Google,
        client.server(),
        Challenge::new(new_id().hyphenated().to_string()),
        ChallengeSecret::new(b64(&[8; 32])),
        Duration::from_secs(600),
        &words,
    )
    .await
    .unwrap();
    mock.serve("post-auth-google-result", "ended");
    assert!(matches!(
        wait.poll(&client).await.unwrap(),
        Progress::Ended(EndedReason::Denied)
    ));
    for (reason, expected) in [
        ("expired", EndedReason::Expired),
        ("failed", EndedReason::Failed),
    ] {
        mock.arm(
            "post-auth-google-result",
            Reply::example("post-auth-google-result", "ended").with("/reason", reason),
        );
        assert!(
            matches!(wait.poll(&client).await.unwrap(), Progress::Ended(got) if got == expected)
        );
    }
    mock.serve("post-auth-google-result", "invalid_challenge");
    assert_eq!(
        wait.until_settled(&client, Duration::from_millis(5), |_, _| {})
            .await
            .unwrap_err()
            .code(),
        "invalid_challenge"
    );
    let (stranger, account_id) = (AccountKey::generate().unwrap(), new_id());
    let other_words = ApprovalWords::generate()
        .unwrap()
        .derive("another challenge", client.server())
        .unwrap();
    mock.arm(
        "post-auth-google-result",
        Reply::example("post-auth-google-result", "approved")
            .with(
                "/ciphertext",
                b64(&wrap_account_key(&stranger, &other_words.wrap, account_id).unwrap()),
            )
            .with("/account_id", account_id.to_string()),
    );
    assert_eq!(
        wait.poll(&client).await.unwrap_err().code(),
        "decrypt_failed"
    );
    mock.finish();
}

#[tokio::test]
async fn a_google_challenge_opens_with_the_twenty_four_words() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let phrase = RecoveryPhrase::generate().unwrap();
    let (account_key, account_id) = (AccountKey::generate().unwrap(), new_id());
    let slot = wrap_account_key(&account_key, &phrase.wrap_key(), account_id).unwrap();
    mock.arm(
        "post-auth-google-recover",
        Reply::example("post-auth-google-recover", "success")
            .with("/account_id", account_id.to_string())
            .with("/recovery_slot", b64(&slot)),
    );
    let challenge = Challenge::new(new_id().hyphenated().to_string());
    let session = flows::oauth_recover(
        &client,
        Provider::Google,
        &challenge,
        &ChallengeSecret::new(b64(&[8; 32])),
        phrase.text().as_str(),
    )
    .await
    .unwrap();
    assert_eq!(
        (session.account_id, &session.account_key),
        (account_id, &account_key)
    );
    assert_eq!(
        raw(&mock.seen_for("post-auth-google-recover")[0].body["rec_auth"]),
        phrase.auth_key(client.server()).as_bytes()
    );
    mock.finish();
}

#[tokio::test]
async fn google_is_connected_and_disconnected_with_the_current_password() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let session = session();
    let password = generate_passphrase(EMAIL).unwrap();
    let params = KdfParams::for_new_password(client.server(), EMAIL);
    let proved = PasswordKey::derive(&password, &params)
        .unwrap()
        .auth_key(client.server());
    let code = rckeep_lib::account::wire::OAuthCode::Google {
        code: "authorization-code",
        verifier: "vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv",
        redirect: "http://127.0.0.1:51234/callback",
        nonce: "nonce-1",
        name: "New Mac",
    };
    mock.serve("post-auth-params", "success");
    mock.serve("put-account-google", "success");
    flows::connect_oauth(&client, &session, EMAIL, &password, &code)
        .await
        .unwrap();
    let put = &mock.seen_for("put-account-google")[0];
    assert_eq!(raw(&put.body["current_auth_key"]), proved.as_bytes());
    assert_eq!(
        (put.body["code"].as_str(), put.body["nonce"].as_str()),
        (Some("authorization-code"), Some("nonce-1"))
    );

    mock.serve("post-auth-params", "success");
    mock.serve("delete-account-google", "success");
    flows::disconnect_oauth(&client, Provider::Google, &session, EMAIL, &password)
        .await
        .unwrap();
    let delete = &mock.seen_for("delete-account-google")[0];
    assert_eq!(raw(&delete.body["current_auth_key"]), proved.as_bytes());
    assert_eq!(delete.body.as_object().unwrap().len(), 1);
    mock.finish();
}

#[tokio::test]
async fn logging_out_ends_the_session_it_names() {
    let mock = Mock::start().await;
    let client: Client = mock.client().await;
    let session = session();
    mock.serve("post-auth-logout", "success");
    client.logout(&session.token).await.unwrap();
    mock.serve("post-auth-logout-others", "success");
    client.logout_others(&session.token).await.unwrap();
    for seen in mock.seen().iter().skip(1) {
        assert_eq!(
            seen.header("authorization"),
            Some(format!("Bearer {}", session.token.as_str()).as_str())
        );
    }
    mock.finish();
}

/// A reply that answers 429 and says to wait `seconds`.
fn busy(seconds: u64) -> Reply {
    Reply::Raw {
        status: 429,
        headers: vec![("Retry-After".to_owned(), seconds.to_string())],
        body: br#"{"error":"too_many_attempts"}"#.to_vec(),
    }
}

/// A recovery that went through, which can set a password.
async fn recovered(mock: &Mock, client: &Client) -> flows::RecoveredAccount {
    let phrase = RecoveryPhrase::generate().unwrap();
    let (account_key, account_id) = (AccountKey::generate().unwrap(), new_id());
    let slot = wrap_account_key(&account_key, &phrase.wrap_key(), account_id).unwrap();
    mock.serve("post-auth-recover", "success");
    let pending = flows::recover(client, EMAIL, &phrase.text()).await.unwrap();
    mock.arm(
        "post-auth-recover-verify",
        Reply::example("post-auth-recover-verify", "success")
            .with("/account_id", account_id.to_string())
            .with("/recovery_slot", b64(&slot)),
    );
    pending.verify(client, "12345678").await.unwrap()
}

#[tokio::test]
async fn a_repeat_after_a_lost_answer_that_is_not_conclusive_is_still_no_answer() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let account =
        NewAccount::without_password(client.server(), RecoveryPhrase::generate().unwrap()).unwrap();
    let grant = Grant::new(b64(&[5; 32]));
    let inconclusive = [
        Reply::json(500, "<html>boom</html>"),
        Reply::json(503, ""),
        busy(1),
        Reply::json(429, ""),
        Reply::json(200, "not json"),
        Reply::json(200, r#"{"account_id":"x"}"#),
        Reply::Redirect(307, "/v1/auth/register".to_owned()),
        Reply::Drop,
        Reply::Silent,
    ];
    for second in inconclusive {
        mock.arm("post-auth-register", Reply::Drop);
        mock.arm("post-auth-register", second);
        let error = account
            .submit(&client, &grant, "First Mac")
            .await
            .unwrap_err();
        assert_eq!(error.code(), "no_answer");
    }
    // A repeat that meets a certificate it cannot trust settles nothing either.
    mock.arm(
        "post-auth-register",
        Reply::DropThenPresent(Certificate::SelfSigned),
    );
    assert_eq!(
        account
            .submit(&client, &grant, "First Mac")
            .await
            .unwrap_err()
            .code(),
        "no_answer"
    );
    mock.present(Certificate::Trusted);
    // Nobody there for the repeat.
    mock.arm("post-auth-register", Reply::DropAndClose);
    assert_eq!(
        account
            .submit(&client, &grant, "First Mac")
            .await
            .unwrap_err()
            .code(),
        "no_answer"
    );
    mock.reopen().await;
    // A conclusive repeat is passed on as it is.
    for (name, code) in [
        ("invalid_grant", "invalid_grant"),
        ("account_exists", "account_exists"),
    ] {
        mock.arm("post-auth-register", Reply::Drop);
        mock.serve("post-auth-register", name);
        assert_eq!(
            account
                .submit(&client, &grant, "First Mac")
                .await
                .unwrap_err()
                .code(),
            code
        );
    }
    assert_eq!(
        mock.seen_for("post-auth-register").len(),
        2 * 9 + 1 + 1 + 2 * 2
    );
    mock.finish();
}

#[tokio::test]
async fn a_password_change_says_what_it_does_not_know() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let session = session();
    let (current, new) = (
        generate_passphrase(EMAIL).unwrap(),
        generate_passphrase(EMAIL).unwrap(),
    );
    let change = || flows::change_password(&client, &session, EMAIL, &current, &new, "Home Mac");
    // The lookup of the parameters writes nothing, so failing to hear back from it means nothing was changed.
    for lookup in [Reply::Drop, Reply::Silent, Reply::DropAndClose] {
        let closes = matches!(lookup, Reply::DropAndClose);
        mock.arm("post-auth-params", lookup);
        assert_eq!(change().await.unwrap_err().code(), "unreachable");
        if closes {
            mock.reopen().await;
        }
    }
    assert!(mock.seen_for("put-account-password").is_empty());
    mock.arm("post-auth-params", Reply::json(500, ""));
    assert_eq!(change().await.unwrap_err().code(), "server_error");
    // Once the write was sent, whatever is not a verdict leaves the outcome unknown.
    for write in [
        Reply::json(500, "<html>"),
        Reply::json(502, ""),
        Reply::json(200, "not json"),
        Reply::json(200, r#"{"token":""}"#),
        Reply::Drop,
        Reply::Silent,
    ] {
        mock.serve("post-auth-params", "success");
        mock.arm("put-account-password", write);
        assert_eq!(change().await.unwrap_err().code(), "no_answer");
    }
    for (write, code) in [
        (
            Reply::example("put-account-password", "invalid_credentials"),
            "wrong_credentials",
        ),
        (
            Reply::example("put-account-password", "unauthenticated"),
            "session_ended",
        ),
        (busy(1), "too_many_attempts"),
    ] {
        mock.serve("post-auth-params", "success");
        mock.arm("put-account-password", write);
        assert_eq!(change().await.unwrap_err().code(), code);
    }
    mock.finish();
}

#[tokio::test]
async fn setting_a_password_after_recovery_says_what_it_does_not_know() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let account = recovered(&mock, &client).await;
    let password = generate_passphrase(EMAIL).unwrap();
    for write in [
        Reply::json(500, "<html>"),
        Reply::json(200, "not json"),
        Reply::json(200, r#"{"token":""}"#),
        Reply::Drop,
        Reply::Silent,
    ] {
        mock.arm("put-account-password", write);
        assert_eq!(
            account
                .set_password(&client, EMAIL, &password, "Home Mac")
                .await
                .err()
                .unwrap()
                .code(),
            "no_answer"
        );
    }
    mock.serve("put-account-password", "invalid_grant");
    assert_eq!(
        account
            .set_password(&client, EMAIL, &password, "Home Mac")
            .await
            .err()
            .unwrap()
            .code(),
        "invalid_grant"
    );
    mock.finish();
}

/// A new Mac that waits for an approval of a challenge that lives `lifetime`, and the reply that approves it.
async fn waiting_for(
    client: &Client,
    lifetime: Duration,
) -> (ApprovalWait, Reply, AccountKey, Uuid) {
    let (account_key, account_id) = (AccountKey::generate().unwrap(), new_id());
    let words = ApprovalWords::generate().unwrap();
    let challenge = Challenge::new(new_id().hyphenated().to_string());
    let keys = words.derive(challenge.as_str(), client.server()).unwrap();
    let approved = Reply::example("post-auth-google-result", "approved")
        .with(
            "/ciphertext",
            b64(&wrap_account_key(&account_key, &keys.wrap, account_id).unwrap()),
        )
        .with("/account_id", account_id.to_string());
    let wait = ApprovalWait::new(
        Provider::Google,
        client.server(),
        challenge,
        ChallengeSecret::new(b64(&[8; 32])),
        lifetime,
        &words,
    )
    .await
    .unwrap();
    (wait, approved, account_key, account_id)
}

/// The key and account a settled wait holds.
fn approved(progress: Progress) -> SignedIn {
    match progress {
        Progress::Approved(session) => session,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn waiting_goes_on_through_what_may_pass_and_obeys_retry_after() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let (wait, approval, account_key, account_id) =
        waiting_for(&client, Duration::from_secs(600)).await;
    mock.arm("post-auth-google-result", Reply::Drop);
    mock.arm("post-auth-google-result", Reply::Silent);
    mock.arm(
        "post-auth-google-result",
        Reply::json(500, "<html>boom</html>"),
    );
    mock.arm("post-auth-google-result", Reply::json(502, ""));
    mock.arm("post-auth-google-result", Reply::json(429, ""));
    mock.arm("post-auth-google-result", Reply::json(200, "not json"));
    mock.arm(
        "post-auth-google-result",
        Reply::Redirect(307, "/v1/auth/google/result".to_owned()),
    );
    mock.arm("post-auth-google-result", busy(1));
    mock.serve("post-auth-google-result", "waiting");
    mock.arm("post-auth-google-result", approval);
    let started = std::time::Instant::now();
    let settled = wait
        .until_settled(&client, Duration::from_millis(10), |_, _| {})
        .await
        .unwrap();
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "Retry-After was not waited for"
    );
    let session = approved(settled);
    assert_eq!(
        (session.account_id, &session.account_key),
        (account_id, &account_key)
    );
    assert_eq!(mock.seen_for("post-auth-google-result").len(), 10);
    mock.finish();
}

#[tokio::test]
async fn waiting_goes_on_while_nobody_is_there_and_ends_when_somebody_is() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let (wait, approval, account_key, _) = waiting_for(&client, Duration::from_secs(600)).await;
    mock.arm("post-auth-google-result", Reply::DropAndClose);
    let settle = wait.until_settled(&client, Duration::from_millis(20), |_, _| {});
    let revive = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        mock.arm("post-auth-google-result", approval);
        mock.reopen().await;
    };
    let (settled, ()) = tokio::join!(settle, revive);
    assert_eq!(approved(settled.unwrap()).account_key, account_key);
    mock.finish();
}

#[tokio::test]
async fn waiting_stops_at_a_verdict_and_asks_no_more() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let (wait, _, _, _) = waiting_for(&client, Duration::from_secs(600)).await;
    let verdicts = [
        (
            Reply::example("post-auth-google-result", "invalid_challenge"),
            "invalid_challenge",
        ),
        (
            Reply::json(403, r#"{"error":"invalid_credentials"}"#),
            "wrong_credentials",
        ),
        (
            Reply::json(422, r#"{"error":"validation_failed"}"#),
            "request_rejected",
        ),
        (
            Reply::json(401, r#"{"error":"unauthenticated"}"#),
            "session_ended",
        ),
        (
            Reply::json(426, r#"{"error":"upgrade_required"}"#),
            "upgrade_required",
        ),
        (Reply::json(404, r#"{"error":"not_found"}"#), "not_found"),
        // Bytes the key cannot open, with the version byte the format has, so that it is the opening that fails.
        (
            Reply::example("post-auth-google-result", "approved")
                .with("/ciphertext", b64(&[1; 73])),
            "decrypt_failed",
        ),
    ];
    for (round, (reply, code)) in verdicts.into_iter().enumerate() {
        mock.arm("post-auth-google-result", reply);
        let error = wait
            .until_settled(&client, Duration::from_millis(10), |_, _| {})
            .await
            .unwrap_err();
        assert_eq!(error.code(), code);
        assert_eq!(mock.seen_for("post-auth-google-result").len(), round + 1);
    }
    mock.finish();
}

/// What the first answer of a service can be while the challenge of a waiting Mac lives two seconds and every later answer is a 500.
fn the_first_answers() -> Vec<Reply> {
    vec![
        Reply::json(500, ""),
        busy(60),
        busy(u64::MAX),
        busy(i64::MAX as u64),
        Reply::Silent,
        Reply::json(200, "not json"),
    ]
}

/// A new Mac that waits on its own service for a challenge that lives two seconds, with `first` as the first answer.
async fn waited_on(first: Reply) -> (Result<Progress, Error>, ApprovalWait, usize) {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(300))
        .await
        .unwrap();
    let (wait, _, _, _) = waiting_for(&client, Duration::from_secs(2)).await;
    mock.arm("post-auth-google-result", first);
    for _ in 0..200 {
        mock.arm("post-auth-google-result", Reply::json(500, ""));
    }
    let settled = tokio::time::timeout(
        Duration::from_secs(10),
        wait.until_settled(&client, Duration::from_millis(20), |_, _| {}),
    )
    .await
    .expect("the wait never ended");
    let asked = mock.seen_for("post-auth-google-result").len();
    (settled, wait, asked)
}

#[tokio::test]
async fn waiting_ends_when_the_challenge_does_even_if_the_service_cannot_say_so() {
    for (case, first) in the_first_answers().into_iter().enumerate() {
        let (settled, wait, asked) = waited_on(first).await;
        let settled = settled.unwrap();
        assert!(
            matches!(settled, Progress::Ended(EndedReason::Expired)),
            "case {case}: {settled:?}"
        );
        assert!(
            asked >= 2,
            "case {case}: the first answer was not followed by another"
        );
        // It ends at the deadline it reports, not before it and not long after.
        let now = std::time::Instant::now();
        assert!(
            now >= wait.ends_at(),
            "case {case}: ended {:?} early",
            wait.ends_at() - now
        );
        assert!(
            now < wait.ends_at() + Duration::from_secs(2),
            "case {case}: ended late"
        );
    }
}

#[tokio::test]
async fn a_token_that_is_not_empty_is_all_the_session_needs() {
    // The new session of a password change is read as text, so an empty one is not a session.
    let mock = Mock::start().await;
    let client = mock.client().await;
    mock.arm("put-account-password", Reply::json(200, r#"{"token":""}"#));
    let key = RecoveryPhrase::generate()
        .unwrap()
        .auth_key(client.server());
    let new = rckeep_lib::account::NewPassword {
        kdf: Kdf {
            m: 262_144,
            t: 3,
            p: 4,
        },
        auth_key: &key,
        password_slot: &[2; 73],
    };
    let error: rckeep_lib::account::Error = client
        .change_password(&Token::new(fake_token()), &key, &new, "Mac")
        .await
        .unwrap_err();
    assert_eq!(error.code(), "malformed_answer");
}

#[tokio::test]
async fn a_first_answer_that_is_no_verdict_is_a_lost_answer_too() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let account =
        NewAccount::without_password(client.server(), RecoveryPhrase::generate().unwrap()).unwrap();
    let grant = Grant::new(b64(&[5; 32]));
    let repeated = || {
        Reply::example(
            "post-auth-register",
            "success_when_repeated_after_a_lost_answer",
        )
        .with("/account_id", account.account_id().to_string())
    };
    // Whatever the first answer was, the same request is sent once more and its answer is the result.
    for first in [
        Reply::json(500, "<html>boom</html>"),
        Reply::json(502, ""),
        Reply::json(504, "<html>gateway</html>"),
        Reply::json(201, "not json"),
        Reply::json(201, r#"{"account_id":"x"}"#),
        Reply::json(201, ""),
    ] {
        mock.arm("post-auth-register", first);
        mock.arm("post-auth-register", repeated());
        account.submit(&client, &grant, "First Mac").await.unwrap();
    }
    assert_eq!(mock.seen_for("post-auth-register").len(), 12);
    // Twice without a verdict is no answer, and a verdict the first time is final.
    mock.arm("post-auth-register", Reply::json(502, ""));
    mock.arm("post-auth-register", Reply::json(504, ""));
    assert_eq!(
        account
            .submit(&client, &grant, "First Mac")
            .await
            .unwrap_err()
            .code(),
        "no_answer"
    );
    mock.arm("post-auth-register", busy(1));
    assert_eq!(
        account
            .submit(&client, &grant, "First Mac")
            .await
            .unwrap_err()
            .code(),
        "too_many_attempts"
    );
    assert_eq!(mock.seen_for("post-auth-register").len(), 15);
    mock.finish();
}

#[tokio::test]
async fn waiting_goes_on_while_the_certificate_is_wrong() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(500))
        .await
        .unwrap();
    let (wait, approval, account_key, _) = waiting_for(&client, Duration::from_secs(600)).await;
    mock.arm(
        "post-auth-google-result",
        Reply::DropThenPresent(Certificate::SelfSigned),
    );
    let settle = wait.until_settled(&client, Duration::from_millis(20), |_, _| {});
    let repair = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        mock.arm("post-auth-google-result", approval);
        mock.present(Certificate::Trusted);
    };
    let (settled, ()) = tokio::join!(settle, repair);
    assert_eq!(approved(settled.unwrap()).account_key, account_key);
    mock.finish();
}

#[tokio::test]
async fn a_retry_after_of_nothing_still_waits_the_interval() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let (wait, approval, _, _) = waiting_for(&client, Duration::from_secs(600)).await;
    for _ in 0..4 {
        mock.arm("post-auth-google-result", busy(0));
    }
    mock.arm("post-auth-google-result", approval);
    let started = std::time::Instant::now();
    wait.until_settled(&client, Duration::from_millis(150), |_, _| {})
        .await
        .unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(600),
        "{:?}",
        started.elapsed()
    );
    mock.finish();
}

#[tokio::test]
async fn a_lifetime_that_is_not_one_ends_the_wait_without_a_panic() {
    // A hostile `expires_in` must neither panic (the release build aborts on a panic) nor keep a wait alive for ever.
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(300))
        .await
        .unwrap();
    let words = ApprovalWords::generate().unwrap();
    for (lifetime, ends_soon) in [
        (Duration::MAX, false),
        (Duration::from_secs(u64::MAX), false),
        (Duration::from_secs(i64::MAX as u64), false),
        (Duration::from_secs(600), false),
        (Duration::from_secs(30), false),
        (Duration::ZERO, true),
    ] {
        let wait = ApprovalWait::new(
            Provider::Google,
            client.server(),
            Challenge::new(new_id().hyphenated().to_string()),
            ChallengeSecret::new(b64(&[8; 32])),
            lifetime,
            &words,
        )
        .await
        .unwrap();
        // However long the service says, the wait ends within the contract's ten minutes and not before the lifetime it gave.
        let left = wait
            .ends_at()
            .saturating_duration_since(std::time::Instant::now());
        assert!(left <= Duration::from_secs(600), "{lifetime:?}: {left:?}");
        assert_eq!(left.is_zero(), lifetime.is_zero(), "{lifetime:?}: {left:?}");
        if lifetime >= Duration::from_secs(600) {
            assert!(left >= Duration::from_secs(590), "{lifetime:?}: {left:?}");
        }
        mock.arm("post-auth-google-result", Reply::json(500, ""));
        if ends_soon {
            let settled = wait
                .until_settled(&client, Duration::from_millis(10), |_, _| {})
                .await
                .unwrap();
            assert!(
                matches!(settled, Progress::Ended(EndedReason::Expired)),
                "{settled:?}"
            );
        } else {
            // It lives at most the contract's ten minutes: the first failure is asked through, not ended.
            let pending = tokio::time::timeout(
                Duration::from_millis(400),
                wait.until_settled(&client, Duration::from_millis(10), |_, _| {}),
            )
            .await;
            assert!(pending.is_err(), "{lifetime:?} ended at once");
        }
    }
}
