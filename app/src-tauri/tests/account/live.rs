//! The stateless examples of the contract against a service that is really running; ignored unless asked for.
//!
//! `RCKEEP_API_URL` is the service's origin and `RCKEEP_API_CA` the file of the authority that vouches for its certificate.

use std::time::Duration;

use rckeep_lib::account::Client;
use rckeep_lib::account::flows;
use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::wire::{Challenge, ChallengeSecret, Grant, Handle, Token};
use rckeep_lib::storages::new_id;

use super::contract::fake_token;

/// Connects as `version` to the service the environment names.
async fn connect(version: &str) -> Client {
    let url = std::env::var("RCKEEP_API_URL").expect("RCKEEP_API_URL");
    let authority = std::fs::read(std::env::var("RCKEEP_API_CA").expect("RCKEEP_API_CA")).unwrap();
    Client::connect_trusting(&url, &authority, version, Duration::from_secs(30))
        .await
        .unwrap()
}

/// 32 bytes as the API writes them.
fn b64() -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32])
}

#[tokio::test]
#[ignore = "needs a running service: RCKEEP_API_URL and RCKEEP_API_CA"]
async fn a_running_service_answers_the_stateless_examples_as_the_files_say() {
    let client = connect("0.3.0").await;
    assert_eq!(client.health().protocol, 2);

    let kdf = client.params("nobody@example.test").await.unwrap();
    assert_eq!((kdf.m, kdf.t, kdf.p), (262_144, 3, 4));
    let key = rckeep_lib::keys::RecoveryPhrase::generate()
        .unwrap()
        .auth_key(client.server());
    let token = Token::new(fake_token());

    let code = |result: Result<(), rckeep_lib::account::Error>| result.unwrap_err().code();
    assert_eq!(
        client.register_start("nope").await.unwrap_err().code(),
        "request_rejected"
    );
    assert_eq!(
        code(
            client
                .register_verify(&Handle::new(b64()), "12345678")
                .await
                .map(|_| ())
        ),
        "invalid_code"
    );
    assert_eq!(
        code(client.login("nobody@example.test", &key).await.map(|_| ())),
        "wrong_credentials"
    );
    assert_eq!(
        code(
            client
                .login_verify(&Challenge::new(b64()), "12345678", "Mac")
                .await
                .map(|_| ())
        ),
        "invalid_code"
    );
    assert_eq!(
        code(
            client
                .recover("nobody@example.test", &key)
                .await
                .map(|_| ())
        ),
        "wrong_credentials"
    );
    assert_eq!(
        code(
            client
                .recover_verify(&Challenge::new(b64()), "12345678")
                .await
                .map(|_| ())
        ),
        "invalid_code"
    );
    assert_eq!(code(client.logout(&token).await), "session_ended");
    assert_eq!(code(client.logout_others(&token).await), "session_ended");
    assert_eq!(
        code(client.vault(&token).await.map(|_| ())),
        "session_ended"
    );
    assert_eq!(
        code(client.approvals(&token).await.map(|_| ())),
        "session_ended"
    );
    let unknown = Challenge::new(new_id().hyphenated().to_string());
    let secret = ChallengeSecret::new(b64());
    assert_eq!(
        code(
            client
                .oauth_result(Provider::Google, &unknown, &secret, &key)
                .await
                .map(|_| ())
        ),
        "invalid_challenge"
    );
    assert_eq!(
        code(
            client
                .oauth_recover(Provider::Google, &unknown, &secret, &key)
                .await
                .map(|_| ())
        ),
        "invalid_challenge"
    );
    assert!(client.oauth_client_id(Provider::Google).await.is_ok());
    let _ = (Grant::new(b64()), flows::POLL_INTERVAL);

    let old = connect("0.0.1").await;
    assert_eq!(
        old.params("a@example.test").await.unwrap_err().code(),
        "upgrade_required"
    );
}

#[tokio::test]
#[ignore = "needs a running service whose certificate the system vouches for: RCKEEP_API_URL"]
async fn the_release_client_reaches_a_running_service_through_the_system_store() {
    let url = std::env::var("RCKEEP_API_URL").expect("RCKEEP_API_URL");
    let client = Client::connect(&url).await.unwrap();
    assert_eq!(client.health().protocol, 2);
}
