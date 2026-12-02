//! A stand-in for the account service built from the contract files: every example is served as written and every request is checked.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rckeep_lib::account::{Client, Error};
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use super::contract::{Received, contract, fill};

/// A change to a member of an example's answer.
pub enum Patch {
    /// Sets the member to this value.
    Set(Value),
    /// Removes the member.
    Remove,
    /// Copies the member of the request body at this JSON pointer, or the id the path ends with when it is `#id`; skipped where the answer has no such member.
    Echo(String),
}

/// What the mock does with the next request of an endpoint.
pub enum Reply {
    /// An example of the contract, with some members of its answer replaced or removed.
    Example {
        /// The contract file.
        stem: String,
        /// The example in it.
        name: String,
        /// Members of the answer to change, by JSON pointer.
        patches: Vec<(String, Patch)>,
    },
    /// A redirect to `location`.
    Redirect(u16, String),
    /// Any answer, for what no contract file shows.
    Raw {
        /// The status.
        status: u16,
        /// The headers besides the length and the type.
        headers: Vec<(String, String)>,
        /// The body.
        body: Vec<u8>,
    },
    /// A 200 answer with no length, whose body ends when the connection does.
    Unbounded(Vec<u8>),
    /// Takes the request and never answers.
    Silent,
    /// Closes the connection after reading the request.
    Drop,
    /// Closes the connection after reading the request, and stops listening until `reopen`.
    DropAndClose,
    /// Closes the connection after reading the request, and presents this certificate from then on.
    DropThenPresent(Certificate),
}

impl Reply {
    /// The example `name` of the contract file `stem`.
    pub fn example(stem: &str, name: &str) -> Self {
        Reply::Example {
            stem: stem.to_owned(),
            name: name.to_owned(),
            patches: Vec::new(),
        }
    }

    /// The same answer with the member at the JSON pointer `pointer` set to `value`.
    pub fn with(mut self, pointer: &str, value: impl Into<Value>) -> Self {
        if let Reply::Example { patches, .. } = &mut self {
            patches.push((pointer.to_owned(), Patch::Set(value.into())));
        }
        self
    }

    /// The same answer without the member at the JSON pointer `pointer`.
    pub fn without(mut self, pointer: &str) -> Self {
        if let Reply::Example { patches, .. } = &mut self {
            patches.push((pointer.to_owned(), Patch::Remove));
        }
        self
    }

    /// The same answer with the member at `pointer` copied from the request: `from` is a JSON pointer into its body, or `#id` for the id the path ends with.
    pub fn echoing(mut self, pointer: &str, from: &str) -> Self {
        if let Reply::Example { patches, .. } = &mut self {
            patches.push((pointer.to_owned(), Patch::Echo(from.to_owned())));
        }
        self
    }

    /// A JSON answer that no file shows.
    pub fn json(status: u16, body: &str) -> Self {
        Reply::Raw {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }
}

/// A request the mock took.
#[derive(Clone)]
pub struct Seen {
    /// The contract file the request belongs to, if it belongs to one.
    pub stem: Option<String>,
    /// The HTTP method.
    pub method: String,
    /// The path without its query.
    pub path: String,
    /// The headers as sent.
    pub headers: Vec<(String, String)>,
    /// The body as JSON, or null.
    pub body: Value,
    /// The body's bytes.
    pub raw_body: Vec<u8>,
}

impl Seen {
    /// The value of a header, whatever the case of its name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// What a stateful service answers to a request.
pub enum Served {
    /// A JSON answer with this status.
    Json(u16, Value),
    /// A JSON answer with headers besides the length and the type.
    JsonWith(u16, Vec<(String, String)>, Value),
    /// Closes the connection after reading the request.
    Drop,
    /// Holds the answer back until the gate is opened, while the request is in flight.
    Gated(Arc<Notify>, Box<Served>),
}

/// A service that decides each answer itself from the contract file's name and the request; armed replies still go first.
pub type Handler = Arc<dyn Fn(&str, &Received) -> Served + Send + Sync>;

/// The address a request was sent to.
pub fn reached_at(received: &Received) -> String {
    format!("https://{}", received.header("host").unwrap_or_default())
}

/// What the mock keeps between requests.
#[derive(Default)]
struct State {
    /// Answers every request that no reply was armed for.
    handler: Option<Handler>,
    /// What to answer next, by contract file.
    armed: HashMap<String, VecDeque<Reply>>,
    /// Every request taken.
    seen: Vec<Seen>,
    /// Everything that was not as the contract and the test said.
    problems: Vec<String>,
}

/// Which certificate the mock presents.
#[derive(Clone, Copy)]
pub enum Certificate {
    /// Signed by the test authority, valid for `127.0.0.1` and `localhost`.
    Trusted,
    /// Signed by nobody.
    SelfSigned,
    /// Signed by the test authority, but for another name.
    WrongName,
}

/// The test authority and the certificates it made, as DER.
struct Pki {
    /// The authority a client may be told to trust.
    authority_pem: String,
    /// Certificate and key for `127.0.0.1` and `localhost`, signed by the authority.
    trusted: (Vec<u8>, Vec<u8>),
    /// Certificate and key for another name, signed by the authority.
    wrong_name: (Vec<u8>, Vec<u8>),
    /// Certificate and key signed by nobody.
    self_signed: (Vec<u8>, Vec<u8>),
}

/// Makes the throwaway authority and the three certificates once.
fn pki() -> &'static Pki {
    static PKI: OnceLock<Pki> = OnceLock::new();
    PKI.get_or_init(|| {
        use rcgen::{
            BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair, SanType,
        };
        let mut authority = CertificateParams::new(Vec::<String>::new()).unwrap();
        authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        authority
            .distinguished_name
            .push(DnType::CommonName, "Rckeep test authority");
        let authority =
            CertifiedIssuer::self_signed(authority, KeyPair::generate().unwrap()).unwrap();
        let signed = |names: Vec<String>, address: bool| {
            let mut params = CertificateParams::new(names).unwrap();
            if address {
                params
                    .subject_alt_names
                    .push(SanType::IpAddress("127.0.0.1".parse().unwrap()));
            }
            let key = KeyPair::generate().unwrap();
            let cert = params.signed_by(&key, &authority).unwrap();
            (cert.der().to_vec(), key.serialize_der())
        };
        let own = {
            let params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
            let key = KeyPair::generate().unwrap();
            (
                params.self_signed(&key).unwrap().der().to_vec(),
                key.serialize_der(),
            )
        };
        Pki {
            authority_pem: authority.pem(),
            trusted: signed(vec!["localhost".to_owned()], true),
            wrong_name: signed(vec!["elsewhere.test".to_owned()], false),
            self_signed: own,
        }
    })
}

/// The TLS side of a mock, presenting this certificate and key.
fn server_config(cert: &[u8], key: &[u8]) -> ServerConfig {
    ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.to_vec())],
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.to_vec())),
        )
        .unwrap()
}

/// How connections are accepted when `certificate` is presented.
fn acceptor_for(certificate: Certificate) -> TlsAcceptor {
    let pki = pki();
    let (cert, key) = match certificate {
        Certificate::Trusted => &pki.trusted,
        Certificate::SelfSigned => &pki.self_signed,
        Certificate::WrongName => &pki.wrong_name,
    };
    TlsAcceptor::from(Arc::new(server_config(cert, key)))
}

/// A running mock service on a free local port.
pub struct Mock {
    /// The origin to connect to.
    pub base: String,
    /// The port it listens on.
    pub port: u16,
    /// The authority a client trusts to talk to it.
    pub authority_pem: String,
    /// What it keeps between requests.
    state: Arc<Mutex<State>>,
    /// How connections are accepted now, which a test may change.
    acceptor: Arc<Mutex<TlsAcceptor>>,
    /// Tells the accept loop to stop.
    stop: Arc<Notify>,
    /// The accept loop.
    task: Mutex<tokio::task::JoinHandle<()>>,
}

impl Drop for Mock {
    /// Stops serving.
    fn drop(&mut self) {
        self.task.lock().unwrap().abort();
    }
}

/// Accepts connections until told to stop, which also closes the port.
async fn accept_loop(
    listener: TcpListener,
    acceptor: Arc<Mutex<TlsAcceptor>>,
    state: Arc<Mutex<State>>,
    stop: Arc<Notify>,
) {
    loop {
        tokio::select! {
            () = stop.notified() => return,
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { return };
                tokio::spawn(serve(stream, acceptor.clone(), state.clone(), stop.clone()));
            }
        }
    }
}

impl Mock {
    /// Starts a mock with a certificate the test authority made.
    pub async fn start() -> Self {
        Self::with(Certificate::Trusted).await
    }

    /// Starts a mock presenting `certificate`.
    pub async fn with(certificate: Certificate) -> Self {
        let pki = pki();
        let acceptor = Arc::new(Mutex::new(acceptor_for(certificate)));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(Notify::new());
        let task = tokio::spawn(accept_loop(
            listener,
            acceptor.clone(),
            state.clone(),
            stop.clone(),
        ));
        Self {
            base: format!("https://127.0.0.1:{port}"),
            port,
            authority_pem: pki.authority_pem.clone(),
            state,
            acceptor,
            stop,
            task: Mutex::new(task),
        }
    }

    /// Listens again on the same port.
    pub async fn reopen(&self) {
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await.unwrap();
        let task = tokio::spawn(accept_loop(
            listener,
            self.acceptor.clone(),
            self.state.clone(),
            self.stop.clone(),
        ));
        *self.task.lock().unwrap() = task;
    }

    /// Presents `certificate` to every connection from now on.
    pub fn present(&self, certificate: Certificate) {
        *self.acceptor.lock().unwrap() = acceptor_for(certificate);
    }

    /// Connects a client that trusts only the test authority and calls itself 0.3.0, as the contract files do.
    pub async fn client(&self) -> Client {
        self.try_client()
            .await
            .expect("the mock answers its health")
    }

    /// Like `client`, but returns the refusal.
    pub async fn try_client(&self) -> Result<Client, Error> {
        self.try_client_timing_out_after(Duration::from_secs(20))
            .await
    }

    /// Like `try_client`, with another timeout for every call.
    pub async fn try_client_timing_out_after(&self, timeout: Duration) -> Result<Client, Error> {
        Client::connect_trusting(&self.base, self.authority_pem.as_bytes(), "0.3.0", timeout).await
    }

    /// Lets `handler` answer every request that no reply was armed for; each request is still checked against the contract.
    pub fn serve_with(&self, handler: Handler) {
        self.state.lock().unwrap().handler = Some(handler);
    }

    /// Stops listening, which makes the service unreachable until `reopen`; it returns once the port refuses.
    pub async fn close(&self) {
        self.stop.notify_one();
        for _ in 0..500 {
            if tokio::net::TcpStream::connect(("127.0.0.1", self.port))
                .await
                .is_err()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the service kept listening");
    }

    /// Queues `reply` for the next request of the contract file `stem`.
    pub fn arm(&self, stem: &str, reply: Reply) {
        self.state
            .lock()
            .unwrap()
            .armed
            .entry(stem.to_owned())
            .or_default()
            .push_back(reply);
    }

    /// Queues the example `name` of `stem`.
    pub fn serve(&self, stem: &str, name: &str) {
        self.arm(stem, Reply::example(stem, name));
    }

    /// Every request taken so far, oldest first.
    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().unwrap().seen.clone()
    }

    /// The requests taken for one contract file.
    pub fn seen_for(&self, stem: &str) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|seen| seen.stem.as_deref() == Some(stem))
            .collect()
    }

    /// Fails when a request was not one the contract takes, or was not expected, or an armed answer was never asked for.
    pub fn finish(&self) {
        let state = self.state.lock().unwrap();
        assert!(
            state.problems.is_empty(),
            "the mock saw: {:#?}",
            state.problems
        );
        let unused: Vec<_> = state
            .armed
            .iter()
            .filter(|(_, queue)| !queue.is_empty())
            .map(|(stem, _)| stem)
            .collect();
        assert!(unused.is_empty(), "armed but never asked for: {unused:?}");
    }
}

/// What to do with a connection once its request is read.
enum Outcome {
    /// Answers once the gate is opened.
    Gated(Arc<Notify>, Vec<u8>),
    Respond(Vec<u8>),
    Silent,
    Drop,
    DropAndClose,
    DropThenPresent(Certificate),
}

/// Serves one connection: TLS, one request, one answer.
async fn serve(
    stream: tokio::net::TcpStream,
    acceptor: Arc<Mutex<TlsAcceptor>>,
    state: Arc<Mutex<State>>,
    stop: Arc<Notify>,
) {
    let current = acceptor.lock().unwrap().clone();
    let Ok(mut tls) = current.accept(stream).await else {
        return;
    };
    let Some(received) = read_request(&mut tls).await else {
        return;
    };
    match answer(&state, received) {
        Outcome::Respond(bytes) => {
            let _ = tls.write_all(&bytes).await;
            let _ = tls.shutdown().await;
        }
        Outcome::Gated(gate, bytes) => {
            gate.notified().await;
            let _ = tls.write_all(&bytes).await;
            let _ = tls.shutdown().await;
        }
        Outcome::Silent => tokio::time::sleep(Duration::from_secs(60)).await,
        Outcome::Drop => {}
        Outcome::DropAndClose => stop.notify_one(),
        Outcome::DropThenPresent(certificate) => {
            *acceptor.lock().unwrap() = acceptor_for(certificate)
        }
    }
}

/// Reads one HTTP/1.1 request: its line, its headers and a body of the length it says.
async fn read_request<S: AsyncReadExt + Unpin>(stream: &mut S) -> Option<Received> {
    let mut buffer = Vec::new();
    let head_end = loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut line = lines.next()?.split(' ');
    let (method, target) = (line.next()?.to_owned(), line.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Some(Received {
        method,
        path: target.split('?').next().unwrap().to_owned(),
        headers,
        body: if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        },
        raw_body: body,
    })
}

/// Decides the answer to one request and notes what was seen.
fn answer(state: &Mutex<State>, received: Received) -> Outcome {
    let mut state = state.lock().unwrap();
    let Some(endpoint) = contract().route(&received.method, &received.path) else {
        state.problems.push(format!(
            "no contract file for {} {}",
            received.method, received.path
        ));
        state.seen.push(seen(&received, None));
        return Outcome::Respond(response(404, &[], br#"{"error":"not_found"}"#));
    };
    let reply = state
        .armed
        .get_mut(&endpoint.stem)
        .and_then(VecDeque::pop_front)
        .or_else(|| {
            // Every client asks the health first, so it answers itself unless a test says otherwise.
            (endpoint.stem == "get-health" && state.handler.is_none())
                .then(|| Reply::example("get-health", "success"))
        });
    if reply.is_none()
        && let Some(handler) = state.handler.clone()
    {
        if let Err(reason) = endpoint.accepts(&received) {
            state.problems.push(format!(
                "{} is not a request the contract takes: {reason}",
                endpoint.stem
            ));
        }
        state.seen.push(seen(&received, Some(&endpoint.stem)));
        // The handler may take its time or wait at a gate, so nothing else is held up meanwhile.
        drop(state);
        return outcome_of(handler(&endpoint.stem, &received));
    }
    let Some(reply) = reply else {
        state
            .problems
            .push(format!("nothing was armed for {}", endpoint.stem));
        state.seen.push(seen(&received, Some(&endpoint.stem)));
        return Outcome::Respond(response(500, &[], br#"{"error":"server_error"}"#));
    };
    if let Err(reason) = endpoint.accepts(&received) {
        state.problems.push(format!(
            "{} is not a request the contract takes: {reason}",
            endpoint.stem
        ));
    }
    let outcome = match reply {
        Reply::Example {
            stem,
            name,
            patches,
        } => {
            let example = contract().endpoint(&stem).example(&name);
            let mut body = example.response_body.clone().unwrap_or(Value::Null);
            fill(&mut body);
            // The service names the address it was reached at, as one that is set up well does.
            if let Some(server) = body.pointer_mut("/server") {
                *server = Value::String(reached_at(&received));
            }
            for (pointer, value) in patches {
                match value {
                    Patch::Set(value) => {
                        *body
                            .pointer_mut(&pointer)
                            .unwrap_or_else(|| panic!("{pointer} is not in {stem}/{name}")) = value
                    }
                    Patch::Remove => remove(&mut body, &pointer),
                    Patch::Echo(from) => {
                        let copied = if from == "#id" {
                            Some(Value::String(
                                received.path.rsplit('/').next().unwrap().to_owned(),
                            ))
                        } else {
                            received.body.pointer(&from).cloned()
                        };
                        if let (Some(copied), Some(member)) = (copied, body.pointer_mut(&pointer)) {
                            *member = copied;
                        }
                    }
                }
            }
            let headers: Vec<(String, String)> = example
                .response_headers
                .iter()
                .map(|(name, value)| {
                    (
                        name.clone(),
                        super::contract::filled(value.as_str().unwrap())
                            .unwrap_or_else(|| value.as_str().unwrap().to_owned()),
                    )
                })
                .collect();
            Outcome::Respond(response(
                example.status,
                &headers,
                body.to_string().as_bytes(),
            ))
        }
        Reply::Redirect(status, location) => {
            Outcome::Respond(response(status, &[("Location".to_owned(), location)], b""))
        }
        Reply::Raw {
            status,
            headers,
            body,
        } => Outcome::Respond(response(status, &headers, &body)),
        Reply::Unbounded(body) => {
            let mut bytes =
                b"HTTP/1.1 200 X\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n"
                    .to_vec();
            bytes.extend_from_slice(&body);
            Outcome::Respond(bytes)
        }
        Reply::Silent => Outcome::Silent,
        Reply::Drop => Outcome::Drop,
        Reply::DropAndClose => Outcome::DropAndClose,
        Reply::DropThenPresent(certificate) => Outcome::DropThenPresent(certificate),
    };
    state.seen.push(seen(&received, Some(&endpoint.stem)));
    outcome
}

/// Turns what a stateful service served into what to do with the connection.
fn outcome_of(served: Served) -> Outcome {
    match served {
        Served::Json(status, body) => {
            Outcome::Respond(response(status, &[], body.to_string().as_bytes()))
        }
        Served::JsonWith(status, headers, body) => {
            Outcome::Respond(response(status, &headers, body.to_string().as_bytes()))
        }
        Served::Drop => Outcome::Drop,
        Served::Gated(gate, behind) => match outcome_of(*behind) {
            Outcome::Respond(bytes) => Outcome::Gated(gate, bytes),
            other => other,
        },
    }
}

/// Notes a request.
fn seen(received: &Received, stem: Option<&str>) -> Seen {
    Seen {
        stem: stem.map(str::to_owned),
        method: received.method.clone(),
        path: received.path.clone(),
        headers: received.headers.clone(),
        body: received.body.clone(),
        raw_body: received.raw_body.clone(),
    }
}

/// Removes the member at a JSON pointer.
fn remove(body: &mut Value, pointer: &str) {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    body.pointer_mut(parent)
        .and_then(Value::as_object_mut)
        .unwrap_or_else(|| panic!("{pointer} has no parent"))
        .remove(key)
        .unwrap_or_else(|| panic!("{pointer} is not there"));
}

/// Writes an HTTP/1.1 answer that closes the connection.
fn response(status: u16, headers: &[(String, String)], body: &[u8]) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// What a mock that speaks HTTP/2 does with every request it is sent.
#[derive(Clone, Copy)]
pub enum H2Fault {
    /// Resets the stream with REFUSED_STREAM, which says it was not processed.
    RefuseStream,
    /// Sends GOAWAY with NO_ERROR and a last stream of 0, which says nothing was processed, and closes.
    GoAway,
}

/// A service that speaks HTTP/2 only and counts the requests it is sent.
pub struct H2Mock {
    /// The origin to connect to.
    pub base: String,
    /// The authority a client trusts to talk to it.
    pub authority_pem: String,
    /// How many requests arrived, over every connection.
    requests: Arc<AtomicUsize>,
    /// The accept loop.
    task: tokio::task::JoinHandle<()>,
}

impl Drop for H2Mock {
    /// Stops serving.
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl H2Mock {
    /// Starts a service that answers every request with `fault`.
    pub async fn start(fault: H2Fault) -> Self {
        let pki = pki();
        let mut config = server_config(&pki.trusted.0, &pki.trusted.1);
        config.alpn_protocols = vec![b"h2".to_vec()];
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn({
            let requests = requests.clone();
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serve_h2(stream, acceptor.clone(), fault, requests.clone()));
                }
            }
        });
        Self {
            base: format!("https://127.0.0.1:{port}"),
            authority_pem: pki.authority_pem.clone(),
            requests,
            task,
        }
    }

    /// How many requests arrived.
    pub fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

/// Serves one HTTP/2 connection by hand: settings, then `fault` for every HEADERS frame.
async fn serve_h2(
    stream: tokio::net::TcpStream,
    acceptor: TlsAcceptor,
    fault: H2Fault,
    requests: Arc<AtomicUsize>,
) {
    let Ok(mut tls) = acceptor.accept(stream).await else {
        return;
    };
    let mut preface = [0u8; 24];
    if tls.read_exact(&mut preface).await.is_err() || !preface.starts_with(b"PRI * HTTP/2.0") {
        return;
    }
    let _ = tls.write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0]).await;
    loop {
        let mut head = [0u8; 9];
        if tls.read_exact(&mut head).await.is_err() {
            return;
        }
        let length = usize::from(head[0]) << 16 | usize::from(head[1]) << 8 | usize::from(head[2]);
        let mut payload = vec![0u8; length];
        if tls.read_exact(&mut payload).await.is_err() {
            return;
        }
        match (head[3], head[4] & 1) {
            // SETTINGS that are not an acknowledgement are acknowledged.
            (4, 0) => {
                let _ = tls.write_all(&[0, 0, 0, 4, 1, 0, 0, 0, 0]).await;
            }
            (1, _) => {
                requests.fetch_add(1, Ordering::SeqCst);
                let mut frame = Vec::new();
                match fault {
                    H2Fault::RefuseStream => {
                        frame.extend_from_slice(&[0, 0, 4, 3, 0]);
                        frame.extend_from_slice(&head[5..9]);
                        frame.extend_from_slice(&7u32.to_be_bytes());
                    }
                    H2Fault::GoAway => frame
                        .extend_from_slice(&[0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                }
                let _ = tls.write_all(&frame).await;
                if matches!(fault, H2Fault::GoAway) {
                    let _ = tls.shutdown().await;
                    return;
                }
            }
            _ => {}
        }
    }
}
