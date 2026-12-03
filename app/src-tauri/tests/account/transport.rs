//! The transport: HTTPS only, redirects, certificates, the protocol check, sizes, timeouts and what a refusal without a contract file looks like.

use std::time::Duration;

use rckeep_lib::account::provider::Provider;
use rckeep_lib::account::wire::{Challenge, Token};
use rckeep_lib::account::{Client, Error};

use super::contract::fake_token;
use super::mock::{Certificate, H2Fault, H2Mock, Mock, Reply};

/// A token of the API's shape.
fn token() -> Token {
    Token::new(fake_token())
}

/// A plain TCP port that notes whether anything connected to it.
fn spy() -> (std::net::TcpListener, u16) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// How many connections the spy was given.
fn connections(spy: &std::net::TcpListener) -> usize {
    std::iter::from_fn(|| spy.accept().ok()).count()
}

#[tokio::test]
async fn an_address_that_is_not_https_is_refused_without_a_connection() {
    let (spy, port) = spy();
    for address in [
        format!("http://127.0.0.1:{port}"),
        format!("ftp://127.0.0.1:{port}"),
    ] {
        let error = Client::connect(&address).await.err().unwrap();
        assert_eq!(error.code(), "not_https", "{address}");
    }
    assert_eq!(
        connections(&spy),
        0,
        "the client connected to an address it refused"
    );
}

#[tokio::test]
async fn an_address_that_is_not_an_origin_is_refused_without_a_connection() {
    let (spy, port) = spy();
    for address in [
        "".to_owned(),
        "not a url".to_owned(),
        "https://".to_owned(),
        format!("https://user@127.0.0.1:{port}"),
        format!("https://user:secret@127.0.0.1:{port}"),
        format!("https://127.0.0.1:{port}/v1"),
        format!("https://127.0.0.1:{port}/?x=1"),
        format!("https://127.0.0.1:{port}/#x"),
    ] {
        let error = Client::connect(&address).await.err().unwrap();
        assert_eq!(error.code(), "invalid_address", "{address:?}");
    }
    assert_eq!(
        connections(&spy),
        0,
        "the client connected to an address it refused"
    );
}

#[tokio::test]
async fn the_spy_does_notice_a_connection() {
    let (spy, port) = spy();
    let _ = Client::connect(&format!("https://127.0.0.1:{port}")).await;
    assert!(connections(&spy) > 0);
}

#[tokio::test]
async fn nothing_listening_is_unreachable() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let error = Client::connect(&format!("https://127.0.0.1:{port}"))
        .await
        .err()
        .unwrap();
    assert_eq!(error.code(), "unreachable");
}

#[tokio::test]
async fn a_self_signed_certificate_is_refused_without_the_test_authority() {
    let mock = Mock::with(Certificate::SelfSigned).await;
    let error = Client::connect(&mock.base).await.err().unwrap();
    assert_eq!(error.code(), "invalid_certificate");
    assert!(
        mock.seen().is_empty(),
        "a request was sent over a connection that was not trusted"
    );
}

#[tokio::test]
async fn the_test_authority_does_not_vouch_for_a_self_signed_certificate_or_another_name() {
    for certificate in [Certificate::SelfSigned, Certificate::WrongName] {
        let mock = Mock::with(certificate).await;
        let error = mock.try_client().await.err().unwrap();
        assert_eq!(error.code(), "invalid_certificate");
        assert!(mock.seen().is_empty());
    }
}

#[tokio::test]
async fn the_system_does_not_trust_the_test_authority() {
    let mock = Mock::start().await;
    let error = Client::connect(&mock.base).await.err().unwrap();
    assert_eq!(error.code(), "invalid_certificate");
    assert!(mock.seen().is_empty());
}

#[tokio::test]
async fn another_protocol_is_refused_before_anything_else_is_sent() {
    // The one before this one is another protocol too: its proofs were worth something at every server.
    for other in [1, 3] {
        let mock = Mock::start().await;
        mock.arm(
            "get-health",
            Reply::example("get-health", "success").with("/protocol", other),
        );
        assert!(matches!(
            mock.try_client().await.err().unwrap(),
            Error::IncompatibleServer { protocol: Some(said) } if said == other
        ));
    }
    let mock = Mock::start().await;
    mock.arm(
        "get-health",
        Reply::example("get-health", "success").with("/protocol", 3),
    );
    let error = mock.try_client().await.err().unwrap();
    assert_eq!(error.code(), "incompatible_server");
    let seen = mock.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (seen[0].method.as_str(), seen[0].path.as_str()),
        ("GET", "/v1/health")
    );
    assert!(seen[0].raw_body.is_empty() && seen[0].header("authorization").is_none());
    mock.finish();
}

#[tokio::test]
async fn something_that_does_not_answer_the_health_is_not_an_account_service() {
    let mock = Mock::start().await;
    // A proxy, a web server or another API answers like this; none of it may read as the account's own refusals.
    for reply in [
        Reply::json(200, "<html>welcome</html>"),
        Reply::json(200, r#"{"protocol":2,"server":null}"#),
        Reply::json(200, r#"{"protocol":"2","commit":null}"#),
        Reply::json(401, ""),
        Reply::json(401, "<html>login</html>"),
        Reply::json(401, r#"{"error":"unauthenticated"}"#),
        Reply::json(403, r#"{"error":"invalid_code"}"#),
        Reply::json(403, r#"{"error":"invalid_credentials"}"#),
        Reply::json(404, r#"{"error":"not_found"}"#),
        Reply::json(404, "<html>"),
        Reply::json(409, r#"{"error":"account_exists"}"#),
        Reply::json(412, r#"{"error":"revision_conflict"}"#),
        Reply::json(422, r#"{"error":"validation_failed"}"#),
        Reply::json(426, r#"{"error":"upgrade_required"}"#),
        Reply::json(400, "bad"),
        Reply::example("get-health", "success").without("/commit"),
    ] {
        mock.arm("get-health", reply);
        let error = mock.try_client().await.err().unwrap();
        assert!(
            matches!(error, Error::IncompatibleServer { protocol: None }),
            "{error:?}"
        );
    }
    mock.finish();
}

#[tokio::test]
async fn a_failing_or_busy_health_is_what_it_says() {
    let mock = Mock::start().await;
    for (status, body, code) in [
        (503, "<html>down</html>", "server_error"),
        (500, r#"{"error":"server_error"}"#, "server_error"),
        (429, r#"{"error":"too_many_attempts"}"#, "too_many_attempts"),
        (429, "", "too_many_attempts"),
    ] {
        mock.arm("get-health", Reply::json(status, body));
        assert_eq!(
            mock.try_client().await.err().unwrap().code(),
            code,
            "{status}"
        );
    }
}

#[tokio::test]
async fn a_redirect_to_http_is_refused() {
    let mock = Mock::start().await;
    mock.arm(
        "get-health",
        Reply::Redirect(302, "http://127.0.0.1:9/v1/health".to_owned()),
    );
    let error = mock.try_client().await.err().unwrap();
    assert_eq!(error.code(), "redirect_refused");
    assert_eq!(mock.seen().len(), 1);
    mock.finish();
}

#[tokio::test]
async fn a_redirect_to_another_host_is_refused_although_its_certificate_would_do() {
    let mock = Mock::start().await;
    // `localhost` is in the certificate and on the same port, so only the policy can be what refuses it.
    mock.arm(
        "get-health",
        Reply::Redirect(302, format!("https://localhost:{}/v1/health", mock.port)),
    );
    let error = mock.try_client().await.err().unwrap();
    assert_eq!(error.code(), "redirect_refused");
    assert_eq!(mock.seen().len(), 1);
    mock.finish();
}

#[tokio::test]
async fn a_redirect_to_another_port_of_the_same_host_is_refused() {
    let mock = Mock::start().await;
    mock.arm(
        "get-health",
        Reply::Redirect(
            302,
            format!("https://127.0.0.1:{}/v1/health", mock.port + 1),
        ),
    );
    assert_eq!(
        mock.try_client().await.err().unwrap().code(),
        "redirect_refused"
    );
    assert_eq!(mock.seen().len(), 1);
}

#[tokio::test]
async fn a_service_that_is_set_up_for_another_address_is_refused_before_anything_else_is_sent() {
    for said in [
        serde_json::Value::Null,
        "https://127.0.0.1".into(),
        "https://keep.example.test".into(),
        "".into(),
    ] {
        let mock = Mock::start().await;
        mock.arm(
            "get-health",
            Reply::example("get-health", "success").with("/server", said),
        );
        let error = mock.try_client().await.err().unwrap();
        assert!(matches!(error, Error::OtherAddress));
        assert_eq!(error.code(), "other_address");
        assert_eq!(mock.seen().len(), 1);
    }
    // A slash at its end is how the service never writes it, and the same address is not another spelling away.
    let mock = Mock::start().await;
    mock.arm(
        "get-health",
        Reply::example("get-health", "success").with("/server", format!("{}/", mock.base)),
    );
    assert!(mock.try_client().await.is_err());
}

#[tokio::test]
async fn a_name_with_a_dot_at_its_end_is_not_an_address_of_a_service() {
    for address in [
        "https://keep.example.test.",
        "https://keep.example.test.:8443",
    ] {
        let error = Client::connect(address).await.err().unwrap();
        assert_eq!(error.code(), "invalid_address", "{address}");
    }
}

#[tokio::test]
async fn a_redirect_within_the_same_host_is_followed() {
    for absolute in [false, true] {
        let mock = Mock::start().await;
        let location = if absolute {
            format!("https://127.0.0.1:{}/v1/health", mock.port)
        } else {
            "/v1/health".to_owned()
        };
        mock.arm("get-health", Reply::Redirect(301, location));
        let client = mock.try_client().await.unwrap();
        assert_eq!(client.health().protocol, 2);
        assert_eq!(mock.seen().len(), 2);
        mock.finish();
    }
}

#[tokio::test]
async fn a_redirect_loop_ends() {
    let mock = Mock::start().await;
    for _ in 0..5 {
        mock.arm("get-health", Reply::Redirect(302, "/v1/health".to_owned()));
    }
    assert_eq!(
        mock.try_client().await.err().unwrap().code(),
        "redirect_refused"
    );
    assert_eq!(mock.seen().len(), 4);
}

#[tokio::test]
async fn a_write_that_is_redirected_is_not_sent_again() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    for status in [301, 302, 307, 308] {
        mock.arm(
            "post-auth-params",
            Reply::Redirect(status, "/v1/auth/params".to_owned()),
        );
        assert_eq!(
            client.params("mac@example.test").await.unwrap_err().code(),
            "redirect_refused",
            "{status}"
        );
    }
    assert_eq!(mock.seen_for("post-auth-params").len(), 4);
    mock.finish();
}

/// A valid empty vault followed by spaces, `total` bytes in all: JSON that only the size cap can refuse.
fn padded(total: usize) -> Vec<u8> {
    let mut body =
        br#"{"account":{"email":"a@example.test","has_password":true,"google":false},"items":[]}"#
            .to_vec();
    body.resize(total, b' ');
    body
}

/// What the client accepts of an answer.
const LIMIT: usize = 1 << 20;

#[tokio::test]
async fn an_answer_is_taken_up_to_the_limit_and_refused_above_it() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    for (total, accepted) in [(LIMIT, true), (LIMIT + 1, false), (2 * LIMIT, false)] {
        let counted = Reply::Unbounded(padded(total));
        let declared = Reply::Raw {
            status: 200,
            headers: vec![],
            body: padded(total),
        };
        for reply in [counted, declared] {
            mock.arm("get-vault", reply);
            let result = client.vault(&token()).await;
            match (accepted, result) {
                (true, Ok(items)) => assert!(items.items.is_empty()),
                (false, Err(error)) => assert_eq!(error.code(), "malformed_answer", "{total}"),
                (accepted, result) => panic!("{total} bytes, accepted {accepted}: {result:?}"),
            }
        }
    }
    mock.finish();
}

#[tokio::test]
async fn no_answer_is_not_the_same_as_nobody_there_and_a_write_is_not_tried_again() {
    let mock = Mock::start().await;
    let client = mock
        .try_client_timing_out_after(Duration::from_millis(400))
        .await
        .unwrap();
    mock.arm("post-auth-logout", Reply::Silent);
    assert_eq!(
        client.logout(&token()).await.unwrap_err().code(),
        "no_answer"
    );
    mock.arm("post-auth-logout", Reply::Drop);
    assert_eq!(
        client.logout(&token()).await.unwrap_err().code(),
        "no_answer"
    );
    assert_eq!(mock.seen_for("post-auth-logout").len(), 2);
}

#[tokio::test]
async fn every_request_names_the_product_and_asks_for_json() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    mock.serve("post-auth-params", "success");
    client.params("mac@example.test").await.unwrap();
    for seen in mock.seen() {
        assert_eq!(seen.header("user-agent"), Some("Rckeep/0.3.0"));
        assert_eq!(seen.header("accept"), Some("application/json"));
        assert!(
            seen.header("authorization").is_none()
                && seen.header("referer").is_none()
                && seen.header("cookie").is_none()
        );
    }
    assert_eq!(
        mock.seen_for("post-auth-params")[0].header("content-type"),
        Some("application/json")
    );
}

#[tokio::test]
async fn a_session_is_sent_only_where_it_is_given() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let token = token();
    mock.serve("get-vault", "success");
    client.vault(&token).await.unwrap();
    let vault = mock.seen_for("get-vault");
    assert_eq!(
        vault[0].header("authorization"),
        Some(format!("Bearer {}", token.as_str()).as_str())
    );
}

#[tokio::test]
async fn a_refusal_that_is_not_in_a_contract_file_is_read_by_its_status() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let cases: [(u16, &str, &str); 15] = [
        (429, r#"{"error":"too_many_attempts"}"#, "too_many_attempts"),
        (403, r#"{"error":"something_new"}"#, "malformed_answer"),
        (403, "forbidden", "malformed_answer"),
        (500, "<html>boom</html>", "server_error"),
        (502, "", "server_error"),
        (401, "nope", "malformed_answer"),
        (401, "<html>login</html>", "malformed_answer"),
        (401, r#"{"error":"unauthenticated"}"#, "session_ended"),
        (404, "<html>", "malformed_answer"),
        (404, r#"{"error":"not_found"}"#, "not_found"),
        (426, "", "malformed_answer"),
        (426, r#"{"error":"upgrade_required"}"#, "upgrade_required"),
        (412, r#"{"error":"revision_conflict"}"#, "malformed_answer"),
        (422, r#"{"error":"http_error"}"#, "request_rejected"),
        (200, r#"{"challenge":""}"#, "malformed_answer"),
    ];
    for (status, body, code) in cases {
        mock.arm("post-auth-login", Reply::json(status, body));
        let error = client
            .login("mac@example.test", &super::endpoints::endpoints_key())
            .await
            .unwrap_err();
        assert_eq!(error.code(), code, "{status} {body}");
    }
    mock.arm(
        "post-auth-login",
        Reply::Raw {
            status: 429,
            headers: vec![],
            body: br#"{"error":"too_many_attempts"}"#.to_vec(),
        },
    );
    assert!(matches!(
        client
            .login("mac@example.test", &super::endpoints::endpoints_key())
            .await
            .unwrap_err(),
        Error::TooManyAttempts { retry_after: None }
    ));
    mock.arm(
        "post-auth-login",
        Reply::Raw {
            status: 429,
            headers: vec![("Retry-After".to_owned(), "120".to_owned())],
            body: br#"{"error":"too_many_attempts"}"#.to_vec(),
        },
    );
    assert!(matches!(
        client
            .login("mac@example.test", &super::endpoints::endpoints_key())
            .await
            .unwrap_err(),
        Error::TooManyAttempts {
            retry_after: Some(120)
        }
    ));
}

#[tokio::test]
async fn an_answer_with_an_unknown_word_or_a_missing_or_loose_member_is_refused() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    let key = super::endpoints::endpoints_key();
    let challenge = Challenge::new("c".repeat(43));
    let cases = [
        (
            "post-auth-login",
            "success",
            Reply::example("post-auth-login", "success").without("/challenge"),
        ),
        (
            "post-auth-login",
            "success",
            Reply::example("post-auth-login", "success").with("/challenge", ""),
        ),
        (
            "post-auth-login",
            "success",
            Reply::example("post-auth-login", "success").with("/challenge", 7),
        ),
    ];
    for (stem, _, reply) in cases {
        mock.arm(stem, reply);
        assert_eq!(
            client
                .login("mac@example.test", &key)
                .await
                .unwrap_err()
                .code(),
            "malformed_answer"
        );
    }
    let code = rckeep_lib::account::wire::OAuthCode::Google {
        code: "c",
        verifier: "v",
        redirect: "http://127.0.0.1:1/cb",
        nonce: "n",
        name: "Mac",
    };
    mock.arm(
        "post-auth-google",
        Reply::example("post-auth-google", "registration").with("/status", "galaxy"),
    );
    assert_eq!(
        client.oauth_exchange(&code).await.unwrap_err().code(),
        "malformed_answer"
    );
    mock.arm(
        "post-auth-google",
        Reply::example("post-auth-google", "registration").without("/email"),
    );
    assert_eq!(
        client.oauth_exchange(&code).await.unwrap_err().code(),
        "malformed_answer"
    );
    for (name, pointer, value) in [
        ("waiting", "/state", "teleported"),
        ("ended", "/reason", "bored"),
    ] {
        mock.arm(
            "post-auth-google-result",
            Reply::example("post-auth-google-result", name).with(pointer, value),
        );
        let error = client
            .oauth_result(
                Provider::Google,
                &challenge,
                &rckeep_lib::account::wire::ChallengeSecret::new("s".to_owned()),
                &key,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code(), "malformed_answer", "{pointer}");
    }
    for pointer in ["/approvals/0/tries_left", "/approvals/0/id"] {
        mock.arm(
            "get-auth-approvals",
            Reply::example("get-auth-approvals", "success").without(pointer),
        );
        assert_eq!(
            client.approvals(&token()).await.unwrap_err().code(),
            "malformed_answer",
            "{pointer}"
        );
    }
    mock.arm(
        "get-auth-google",
        Reply::example("get-auth-google", "success").without("/client_id"),
    );
    assert_eq!(
        client
            .oauth_client_id(Provider::Google)
            .await
            .unwrap_err()
            .code(),
        "malformed_answer"
    );
    for text in ["AAAA=", "AA+A", "A", "AB"] {
        mock.arm(
            "get-vault",
            Reply::example("get-vault", "success").with("/items/0/ciphertext", text),
        );
        assert_eq!(
            client.vault(&token()).await.unwrap_err().code(),
            "malformed_answer",
            "{text}"
        );
    }
    mock.arm(
        "get-vault",
        Reply::example("get-vault", "success").with("/items/0/kind", "bucket"),
    );
    assert_eq!(
        client.vault(&token()).await.unwrap_err().code(),
        "malformed_answer"
    );
}

#[test]
fn nothing_secret_is_printed_by_debug() {
    let token = Token::new("7|secretsecretsecretsecretsecret".to_owned());
    assert!(!format!("{token:?}").contains("secret"));
    let code = rckeep_lib::account::wire::OAuthCode::Google {
        code: "the-code",
        verifier: "the-verifier",
        redirect: "r",
        nonce: "n",
        name: "m",
    };
    assert!(!format!("{code:?}").contains("the-"));
}

#[tokio::test]
async fn the_address_kept_with_an_account_is_its_origin() {
    let mock = Mock::start().await;
    for typed in [
        mock.base.clone(),
        format!("{}/", mock.base),
        format!("  {}/  ", mock.base.to_uppercase()),
    ] {
        let client = Client::connect_trusting(
            &typed,
            mock.authority_pem.as_bytes(),
            "0.3.0",
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(client.server(), mock.base);
    }
}

#[tokio::test]
async fn a_401_that_is_not_the_services_is_not_an_ended_session() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    for body in [
        "<html>sign in</html>",
        "",
        r#"{"message":"Unauthenticated."}"#,
        r#"{"error":"nope"}"#,
    ] {
        mock.arm("get-vault", Reply::json(401, body));
        assert_eq!(
            client.vault(&token()).await.unwrap_err().code(),
            "malformed_answer",
            "{body:?}"
        );
        mock.arm("post-auth-logout", Reply::json(401, body));
        assert_eq!(
            client.logout(&token()).await.unwrap_err().code(),
            "malformed_answer",
            "{body:?}"
        );
        mock.arm("get-auth-approvals", Reply::json(401, body));
        assert_eq!(
            client.approvals(&token()).await.unwrap_err().code(),
            "malformed_answer",
            "{body:?}"
        );
    }
    mock.arm("get-vault", Reply::example("get-vault", "unauthenticated"));
    assert_eq!(
        client.vault(&token()).await.unwrap_err().code(),
        "session_ended"
    );
    mock.finish();
}

/// Connects to an HTTP/2 mock that faults every request, and says how many requests it was sent.
async fn requests_sent_to(fault: H2Fault) -> (Error, usize) {
    let mock = H2Mock::start(fault).await;
    let error = Client::connect_trusting(
        &mock.base,
        mock.authority_pem.as_bytes(),
        "0.3.0",
        Duration::from_secs(5),
    )
    .await
    .err()
    .unwrap();
    (error, mock.requests())
}

#[tokio::test]
async fn a_request_the_protocol_calls_unprocessed_is_still_not_sent_again() {
    // REFUSED_STREAM and GOAWAY with NO_ERROR are what the transport would retry by itself.
    for fault in [H2Fault::RefuseStream, H2Fault::GoAway] {
        let (error, requests) = requests_sent_to(fault).await;
        assert_eq!(requests, 1, "{error:?}");
        assert_eq!(error.code(), "no_answer");
    }
}

#[tokio::test]
async fn a_proxy_in_the_environment_is_never_used() {
    let mock = Mock::start().await;
    let (spy, port) = spy();
    let proxy = format!("http://127.0.0.1:{port}");
    let status = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "transport::proxy_child"])
        .env("RCKEEP_PROXY_CHILD", &mock.base)
        .env("RCKEEP_PROXY_CHILD_AUTHORITY", &mock.authority_pem)
        .env("HTTPS_PROXY", &proxy)
        .env("https_proxy", &proxy)
        .env("ALL_PROXY", &proxy)
        .env("all_proxy", &proxy)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .status()
        .await
        .unwrap();
    assert!(status.success(), "the child could not reach the service");
    assert_eq!(connections(&spy), 0, "the client went through the proxy");
    assert_eq!(mock.seen().len(), 1);
}

/// The other half of `a_proxy_in_the_environment_is_never_used`: it runs only in the child it starts, with the proxy variables set.
#[tokio::test]
async fn proxy_child() {
    let (Ok(base), Ok(authority)) = (
        std::env::var("RCKEEP_PROXY_CHILD"),
        std::env::var("RCKEEP_PROXY_CHILD_AUTHORITY"),
    ) else {
        return;
    };
    Client::connect_trusting(
        &base,
        authority.as_bytes(),
        "0.3.0",
        Duration::from_secs(10),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_retry_after_is_taken_only_as_a_whole_number_of_seconds() {
    let mock = Mock::start().await;
    let client = mock.client().await;
    for (header, expected) in [
        ("0", Some(0)),
        ("7", Some(7)),
        (" 7 ", Some(7)),
        ("9223372036854775807", Some(i64::MAX as u64)),
        ("18446744073709551615", Some(u64::MAX)),
        ("18446744073709551616", None),
        ("-1", None),
        ("1.5", None),
        ("abc", None),
        ("", None),
        ("Wed, 21 Oct 2015 07:28:00 GMT", None),
    ] {
        mock.arm(
            "post-auth-params",
            Reply::Raw {
                status: 429,
                headers: vec![("Retry-After".to_owned(), header.to_owned())],
                body: br#"{"error":"too_many_attempts"}"#.to_vec(),
            },
        );
        match client.params("mac@example.test").await.unwrap_err() {
            Error::TooManyAttempts { retry_after } => {
                assert_eq!(retry_after, expected, "{header:?}")
            }
            other => panic!("{header:?}: {other:?}"),
        }
    }
    mock.finish();
}
