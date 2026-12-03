//! The HTTP client of the account service: one call per endpoint, each typed, over HTTPS only.

use std::collections::HashSet;
use std::error::Error as _;
use std::time::Duration;

use reqwest::header::{
    ACCEPT, HeaderMap, HeaderValue, IF_MATCH, IF_NONE_MATCH, LOCATION, RETRY_AFTER,
};
use reqwest::{Method, RequestBuilder, Response, Url, redirect, retry};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::PROTOCOL;
use super::error::Error;
use super::provider::Provider;
use super::wire::{
    Approval, Challenge, ChallengeSecret, Grant, Granted, Handle, Health, Item, Kdf, LoggedIn,
    OAuthCode, OAuthOutcome, OAuthRecovered, OAuthResult, Recovered, RegisterRequest, Registered,
    Token, Vault, b64u_text, key, present,
};
use crate::keys::{AuthKey, canonical_email};

/// The most an answer may weigh; the largest real one is a handful of sealed items.
const MAX_ANSWER: usize = 1 << 20;

/// How long a whole call may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the connection may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How many same-origin redirects a read follows.
const MAX_REDIRECTS: usize = 3;

/// What a write to an item must state about what it expects to find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// The item must not exist yet: `If-None-Match: *`.
    New,
    /// The item must be at this revision: `If-Match: <revision>`.
    Revision(u64),
}

/// A connection to one account service whose protocol was checked before anything else was sent to it.
#[derive(Clone)]
pub struct Client {
    /// The transport, built once with its policy.
    http: reqwest::Client,
    /// The service's origin, `https://host[:port]`.
    base: Url,
    /// What the service reported when this connection was made.
    health: Health,
}

/// Answers whose body only says that something happened; any other word in them is refused.
#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Done {
    /// A session ended.
    Ended,
    /// A provider's account was connected.
    Connected,
    /// A provider's account was disconnected.
    Disconnected,
}

/// The answer to answering or denying an approval.
#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Answered {
    /// The approval was answered.
    Answered,
    /// The approval was denied.
    Denied,
}

/// The answer that holds a session token and nothing else.
#[derive(Deserialize)]
struct NewSession {
    /// The session that replaces every one that ended.
    token: Token,
}

impl Client {
    /// Reaches the account service at `server`, an `https://host[:port]` address, and checks its protocol before anything else.
    pub async fn connect(server: &str) -> Result<Self, Error> {
        let builder = reqwest::Client::builder();
        Self::open(
            server,
            builder,
            &format!("Rckeep/{}", env!("CARGO_PKG_VERSION")),
            REQUEST_TIMEOUT,
        )
        .await
    }

    /// Like `connect`, but trusting only the authority in `authority_pem`, naming `version` and timing out after `timeout`.
    ///
    /// Compiled only with the `test-trust` feature, which this crate's own test targets switch on through a dev-dependency and an app build does not.
    #[cfg(feature = "test-trust")]
    pub async fn connect_trusting(
        server: &str,
        authority_pem: &[u8],
        version: &str,
        timeout: Duration,
    ) -> Result<Self, Error> {
        let authority =
            reqwest::Certificate::from_pem(authority_pem).map_err(|_| Error::Malformed)?;
        let builder = reqwest::Client::builder().tls_certs_only([authority]);
        Self::open(server, builder, &format!("Rckeep/{version}"), timeout).await
    }

    /// The service's origin as it is kept with the account.
    pub fn server(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    /// What the service said about itself when this connection was made.
    pub fn health(&self) -> &Health {
        &self.health
    }

    /// Builds the transport with its fixed policy, then asks for the health and refuses another protocol.
    async fn open(
        server: &str,
        builder: reqwest::ClientBuilder,
        user_agent: &str,
        timeout: Duration,
    ) -> Result<Self, Error> {
        let base = origin(server)?;
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        let http = builder
            .https_only(true)
            // Redirects are followed by hand, so that a write is never sent twice and no other origin is ever called.
            .redirect(redirect::Policy::none())
            // A proxy would be one more party between the app and the keys it sends.
            .no_proxy()
            // The transport would send a request again when the protocol says it was not processed; a write is only ever sent again by a flow that knows it may.
            .retry(retry::never())
            .referer(false)
            .user_agent(user_agent)
            .default_headers(headers)
            .timeout(timeout)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|_| Error::Malformed)?;
        let mut client = Self {
            http,
            base,
            health: Health {
                protocol: PROTOCOL,
                server: None,
                commit: None,
            },
        };
        client.health = match client.fetch::<Health>("health").await {
            Ok(health) => health,
            // A network failure, a busy or failing service is what it says; anything else that answers there is not an account service.
            Err(
                error @ (Error::Unreachable
                | Error::NoAnswer
                | Error::InvalidCertificate
                | Error::RedirectRefused
                | Error::Server
                | Error::TooManyAttempts { .. }),
            ) => return Err(error),
            Err(_) => return Err(Error::IncompatibleServer { protocol: None }),
        };
        if client.health.protocol != PROTOCOL {
            return Err(Error::IncompatibleServer {
                protocol: Some(client.health.protocol),
            });
        }
        // Its mails would name another server than the app does, and a Google sign-in made for this address would be refused there.
        if client.health.server.as_deref() != Some(client.server()) {
            return Err(Error::OtherAddress);
        }
        Ok(client)
    }

    /// Looks up the parameters the password of `email` is stretched with; an unknown email gets stable fake ones.
    pub async fn params(&self, email: &str) -> Result<Kdf, Error> {
        /// The password parameters.
        #[derive(Deserialize)]
        struct Answer {
            /// The parameters.
            kdf: Kdf,
        }
        let answer: Answer = self
            .send(
                self.post("auth/params")
                    .json(&json!({ "email": canonical_email(email) })),
            )
            .await?;
        Ok(answer.kdf)
    }

    /// Asks for a handle to prove `email` with a mailed code; the answer is the same for every address.
    pub async fn register_start(&self, email: &str) -> Result<Handle, Error> {
        /// The handle of a registration code.
        #[derive(Deserialize)]
        struct Answer {
            /// The handle.
            handle: Handle,
        }
        let answer: Answer = self
            .send(
                self.post("auth/register/start")
                    .json(&json!({ "email": canonical_email(email) })),
            )
            .await?;
        Ok(answer.handle)
    }

    /// Turns a handle and the mailed code into a registration grant.
    pub async fn register_verify(&self, handle: &Handle, code: &str) -> Result<Granted, Error> {
        self.send(
            self.post("auth/register/verify")
                .json(&json!({ "handle": handle, "code": code.trim() })),
        )
        .await
    }

    /// Creates the account; sent again unchanged after a lost answer, it succeeds again.
    pub async fn register(&self, request: &RegisterRequest<'_>) -> Result<Registered, Error> {
        self.send(self.post("auth/register").json(request)).await
    }

    /// Proves the password and gets a challenge; the service then mails the code.
    pub async fn login(&self, email: &str, auth_key: &AuthKey) -> Result<Challenge, Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The address.
            email: String,
            /// The key that proves the password.
            #[serde(serialize_with = "key")]
            auth_key: &'a AuthKey,
        }
        self.challenge(self.post("auth/login").json(&Request {
            email: canonical_email(email),
            auth_key,
        }))
        .await
    }

    /// Gives the mailed code and the Mac's name, and gets the session and the password slot.
    pub async fn login_verify(
        &self,
        challenge: &Challenge,
        code: &str,
        name: &str,
    ) -> Result<LoggedIn, Error> {
        self.send(
            self.post("auth/login/verify")
                .json(&json!({ "challenge": challenge, "code": code.trim(), "name": name })),
        )
        .await
    }

    /// Proves the 24 words and gets a challenge; the service then mails the code.
    pub async fn recover(&self, email: &str, rec_auth: &AuthKey) -> Result<Challenge, Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The address.
            email: String,
            /// The key that proves the 24 words.
            #[serde(serialize_with = "key")]
            rec_auth: &'a AuthKey,
        }
        self.challenge(self.post("auth/recover").json(&Request {
            email: canonical_email(email),
            rec_auth,
        }))
        .await
    }

    /// Gives the mailed code and gets the recovery slot and the grant that sets a new password.
    pub async fn recover_verify(
        &self,
        challenge: &Challenge,
        code: &str,
    ) -> Result<Recovered, Error> {
        self.send(
            self.post("auth/recover/verify")
                .json(&json!({ "challenge": challenge, "code": code.trim() })),
        )
        .await
    }

    /// Ends this Mac's session.
    pub async fn logout(&self, token: &Token) -> Result<(), Error> {
        let done: Done = self
            .send(self.post("auth/logout").bearer_auth(token.as_str()))
            .await?;
        expect_done(done, |done| matches!(done, Done::Ended))
    }

    /// Ends every session but this Mac's.
    pub async fn logout_others(&self, token: &Token) -> Result<(), Error> {
        let done: Done = self
            .send(self.post("auth/logout-others").bearer_auth(token.as_str()))
            .await?;
        expect_done(done, |done| matches!(done, Done::Ended))
    }

    /// Replaces the password with a grant from recovery, which also ends every other session, and returns the new session.
    pub async fn reset_password(
        &self,
        grant: &Grant,
        new: &NewPassword<'_>,
        name: &str,
    ) -> Result<Token, Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The grant from recovery.
            grant: &'a Grant,
            /// The new password's parts.
            #[serde(flatten)]
            new: &'a NewPassword<'a>,
            /// This Mac's name.
            name: &'a str,
        }
        let answer: NewSession = self
            .send(
                self.put("account/password")
                    .json(&Request { grant, new, name }),
            )
            .await?;
        Ok(answer.token)
    }

    /// Replaces the password for a session that also proves the current one, and returns the new session.
    pub async fn change_password(
        &self,
        token: &Token,
        current: &AuthKey,
        new: &NewPassword<'_>,
        name: &str,
    ) -> Result<Token, Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The key that proves the current password.
            #[serde(serialize_with = "key")]
            current_auth_key: &'a AuthKey,
            /// The new password's parts.
            #[serde(flatten)]
            new: &'a NewPassword<'a>,
            /// This Mac's name.
            name: &'a str,
        }
        let answer: NewSession = self
            .send(
                self.put("account/password")
                    .bearer_auth(token.as_str())
                    .json(&Request {
                        current_auth_key: current,
                        new,
                        name,
                    }),
            )
            .await?;
        Ok(answer.token)
    }

    /// Lists the account's items, removals included, with what the service says of the account.
    ///
    /// A listing that names one id twice says two things of one storage, so nothing of it can be relied on.
    pub async fn vault(&self, token: &Token) -> Result<Vault, Error> {
        let vault: Vault = self
            .send(self.get("vault").bearer_auth(token.as_str()))
            .await?;
        let ids: HashSet<Uuid> = vault.items.iter().map(|item| item.id).collect();
        if ids.len() != vault.items.len() {
            return Err(Error::Malformed);
        }
        Ok(vault)
    }

    /// Writes an item if it is as `expect` says; another Mac's newer copy comes back as `Error::Conflict`.
    pub async fn put_item(
        &self,
        token: &Token,
        item: &Item,
        expect: Expect,
    ) -> Result<Item, Error> {
        /// The item as the service holds it.
        #[derive(Deserialize)]
        struct Answer {
            /// The item.
            item: Item,
        }
        let (name, value) = match expect {
            Expect::New => (IF_NONE_MATCH, HeaderValue::from_static("*")),
            Expect::Revision(revision) => (IF_MATCH, HeaderValue::from(revision)),
        };
        let body = json!({
            "kind": item.kind,
            "revision": item.revision,
            "deleted": item.deleted,
            "ciphertext": b64u_text(&item.ciphertext),
        });
        let request = self
            .put(&format!("vault/items/{}", item.id.hyphenated()))
            .bearer_auth(token.as_str())
            .header(name, value)
            .json(&body);
        let stored = match self.send::<Answer>(request).await {
            Ok(answer) => answer.item,
            // A conflict must be about the item that was written, or it says nothing about it.
            Err(Error::Conflict(current)) if current.id != item.id || current.kind != item.kind => {
                return Err(Error::Malformed);
            }
            Err(error) => return Err(error),
        };
        if stored != *item {
            return Err(Error::Malformed);
        }
        Ok(stored)
    }

    /// Lists the new Macs waiting for an answer.
    pub async fn approvals(&self, token: &Token) -> Result<Vec<Approval>, Error> {
        /// The approvals waiting for an answer.
        #[derive(Deserialize)]
        struct Answer {
            /// The approvals.
            approvals: Vec<Approval>,
        }
        let answer: Answer = self
            .send(self.get("auth/approvals").bearer_auth(token.as_str()))
            .await?;
        Ok(answer.approvals)
    }

    /// Answers a waiting approval with the account key wrapped under its six words and the hash of their proof.
    pub async fn answer_approval(
        &self,
        token: &Token,
        approval: &Approval,
        ciphertext: &[u8],
        proof_hash: &[u8; 32],
    ) -> Result<(), Error> {
        let body = json!({
            "ciphertext": b64u_text(ciphertext),
            "proof_hash": b64u_text(proof_hash),
        });
        let answer: Answered = self
            .send(
                self.put(&format!("auth/approvals/{}", approval_id(approval)?))
                    .bearer_auth(token.as_str())
                    .json(&body),
            )
            .await?;
        match answer {
            Answered::Answered => Ok(()),
            Answered::Denied => Err(Error::Malformed),
        }
    }

    /// Denies a waiting approval.
    pub async fn deny_approval(&self, token: &Token, approval: &Approval) -> Result<(), Error> {
        let answer: Answered = self
            .send(
                self.request(
                    Method::DELETE,
                    &format!("auth/approvals/{}", approval_id(approval)?),
                )
                .bearer_auth(token.as_str()),
            )
            .await?;
        match answer {
            Answered::Denied => Ok(()),
            Answered::Answered => Err(Error::Malformed),
        }
    }

    /// Asks which client the service has for `provider`, or `None` when it is not set up.
    pub async fn oauth_client_id(&self, provider: Provider) -> Result<Option<String>, Error> {
        /// The provider's client, or null when there is none.
        #[derive(Deserialize)]
        struct Answer {
            /// The client id.
            #[serde(deserialize_with = "present")]
            client_id: Option<String>,
        }
        let answer: Answer = self.fetch(provider.exchange_path()).await?;
        Ok(answer.client_id)
    }

    /// Gives the service the browser part's result to redeem, and learns who the identity is.
    pub async fn oauth_exchange(&self, exchange: &OAuthCode<'_>) -> Result<OAuthOutcome, Error> {
        self.send(
            self.post(exchange.provider().exchange_path())
                .json(exchange),
        )
        .await
    }

    /// Asks what became of a challenge, proving the six words shown; asking while it waits costs nothing.
    pub async fn oauth_result(
        &self,
        provider: Provider,
        challenge: &Challenge,
        secret: &ChallengeSecret,
        appr_auth: &AuthKey,
    ) -> Result<OAuthResult, Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The sign-in attempt.
            challenge: &'a Challenge,
            /// What proves that this Mac started it.
            secret: &'a ChallengeSecret,
            /// The key that proves the six words.
            #[serde(serialize_with = "key")]
            appr_auth: &'a AuthKey,
        }
        self.send(self.post(provider.result_path()).json(&Request {
            challenge,
            secret,
            appr_auth,
        }))
        .await
    }

    /// Opens a challenge with the 24 words, without a mailed code.
    pub async fn oauth_recover(
        &self,
        provider: Provider,
        challenge: &Challenge,
        secret: &ChallengeSecret,
        rec_auth: &AuthKey,
    ) -> Result<OAuthRecovered, Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The sign-in attempt.
            challenge: &'a Challenge,
            /// What proves that this Mac started it.
            secret: &'a ChallengeSecret,
            /// The key that proves the 24 words.
            #[serde(serialize_with = "key")]
            rec_auth: &'a AuthKey,
        }
        self.send(self.post(provider.recover_path()).json(&Request {
            challenge,
            secret,
            rec_auth,
        }))
        .await
    }

    /// Connects the provider account of `exchange` to this account, proving the current password.
    pub async fn connect_oauth(
        &self,
        token: &Token,
        current: &AuthKey,
        exchange: &OAuthCode<'_>,
    ) -> Result<(), Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The key that proves the current password.
            #[serde(serialize_with = "key")]
            current_auth_key: &'a AuthKey,
            /// What the browser part gave.
            #[serde(flatten)]
            exchange: &'a OAuthCode<'a>,
        }
        let done: Done = self
            .send(
                self.put(exchange.provider().account_path())
                    .bearer_auth(token.as_str())
                    .json(&Request {
                        current_auth_key: current,
                        exchange,
                    }),
            )
            .await?;
        expect_done(done, |done| matches!(done, Done::Connected))
    }

    /// Disconnects the provider account, proving the current password.
    pub async fn disconnect_oauth(
        &self,
        provider: Provider,
        token: &Token,
        current: &AuthKey,
    ) -> Result<(), Error> {
        /// The body of the request.
        #[derive(Serialize)]
        struct Request<'a> {
            /// The key that proves the current password.
            #[serde(serialize_with = "key")]
            current_auth_key: &'a AuthKey,
        }
        let done: Done = self
            .send(
                self.request(Method::DELETE, provider.account_path())
                    .bearer_auth(token.as_str())
                    .json(&Request {
                        current_auth_key: current,
                    }),
            )
            .await?;
        expect_done(done, |done| matches!(done, Done::Disconnected))
    }

    /// Reads the challenge of a sign-in or recovery start.
    async fn challenge(&self, request: RequestBuilder) -> Result<Challenge, Error> {
        /// The id of the sign-in attempt.
        #[derive(Deserialize)]
        struct Answer {
            /// The challenge.
            challenge: Challenge,
        }
        let answer: Answer = self.send(request).await?;
        Ok(answer.challenge)
    }

    /// Starts a request of `method` to `path` under `/v1`.
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let url = self
            .base
            .join(&format!("v1/{path}"))
            .expect("a path of ours always joins an origin");
        self.http.request(method, url)
    }

    /// Starts a POST.
    fn post(&self, path: &str) -> RequestBuilder {
        self.request(Method::POST, path)
    }

    /// Starts a PUT.
    fn put(&self, path: &str) -> RequestBuilder {
        self.request(Method::PUT, path)
    }

    /// Starts a GET.
    fn get(&self, path: &str) -> RequestBuilder {
        self.request(Method::GET, path)
    }

    /// Reads `path` without a session.
    async fn fetch<R: DeserializeOwned>(&self, path: &str) -> Result<R, Error> {
        self.send(self.get(path)).await
    }

    /// Sends a request and reads the answer: a success as `R`, a refusal as the error it stands for.
    async fn send<R: DeserializeOwned>(&self, builder: RequestBuilder) -> Result<R, Error> {
        let mut request = builder.build().map_err(|_| Error::Malformed)?;
        let mut hops = 0;
        let response = loop {
            // Only a read may be followed: a write that was redirected is never sent again.
            let again = request
                .try_clone()
                .filter(|_| request.method() == Method::GET);
            let response = self.http.execute(request).await.map_err(transport_error)?;
            if !response.status().is_redirection() {
                break response;
            }
            let target = response
                .headers()
                .get(LOCATION)
                .and_then(|location| location.to_str().ok())
                .and_then(|location| response.url().join(location).ok());
            match (again, target) {
                (Some(mut next), Some(url))
                    if hops < MAX_REDIRECTS && url.origin() == self.base.origin() =>
                {
                    *next.url_mut() = url;
                    request = next;
                    hops += 1;
                }
                _ => return Err(Error::RedirectRefused),
            }
        };
        let status = response.status();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        let body = read_capped(response).await?;
        if status.is_success() {
            serde_json::from_slice(&body).map_err(|_| Error::Malformed)
        } else {
            Err(Error::from_refusal(status.as_u16(), retry_after, &body))
        }
    }
}

/// The parts of a new password the service takes: the parameters, the key that proves it and the account key wrapped under it.
#[derive(Serialize)]
pub struct NewPassword<'a> {
    /// The parameters the new password is stretched with.
    pub kdf: Kdf,
    /// The key that proves the new password.
    #[serde(serialize_with = "key")]
    pub auth_key: &'a AuthKey,
    /// The account key wrapped under the new password.
    #[serde(with = "super::wire::b64u")]
    pub password_slot: &'a [u8],
}

/// Checks that an answer that only reports a state reports the one that was asked for.
fn expect_done(done: Done, wanted: impl Fn(&Done) -> bool) -> Result<(), Error> {
    if wanted(&done) {
        Ok(())
    } else {
        Err(Error::Malformed)
    }
}

/// The approval's id as a path segment, which is safe to send because it was read as a UUID.
fn approval_id(approval: &Approval) -> Result<String, Error> {
    Uuid::parse_str(&approval.id)
        .map(|id| id.hyphenated().to_string())
        .map_err(|_| Error::NotFound)
}

/// Reads an address typed or kept for an account service and keeps only its origin, which must be HTTPS.
fn origin(server: &str) -> Result<Url, Error> {
    let url = Url::parse(server.trim()).map_err(|_| Error::InvalidAddress)?;
    if url.scheme() != "https" {
        return Err(if url.has_host() {
            Error::NotHttps
        } else {
            Error::InvalidAddress
        });
    }
    // A name with a dot at its end is the same host and another origin, which would be another server to every proof.
    let plain = url.host_str().is_some_and(|host| !host.ends_with('.'))
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none();
    if !plain {
        return Err(Error::InvalidAddress);
    }
    Url::parse(&url.origin().ascii_serialization()).map_err(|_| Error::InvalidAddress)
}

/// Reads an answer, refusing one that is longer than `MAX_ANSWER`.
async fn read_capped(mut response: Response) -> Result<Vec<u8>, Error> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_ANSWER as u64)
    {
        return Err(Error::Malformed);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(Error::Malformed);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Names a failed exchange: a bad certificate, a service that could not be reached, or one that did not answer.
fn transport_error(error: reqwest::Error) -> Error {
    let mut cause = error.source();
    while let Some(inner) = cause {
        if inner.to_string().to_lowercase().contains("certificate") {
            return Error::InvalidCertificate;
        }
        cause = inner.source();
    }
    if error.is_connect() {
        Error::Unreachable
    } else {
        Error::NoAnswer
    }
}
