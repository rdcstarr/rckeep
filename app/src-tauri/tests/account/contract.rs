//! The API's contract files, read as they are, and the checks a request must pass against them.

use std::path::Path;
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value};
use uuid::Uuid;

/// One recorded exchange of an endpoint.
pub struct Example {
    /// What the example shows: `success`, or the refusal's code.
    pub name: String,
    /// The request headers that matter to the contract.
    pub request_headers: Map<String, Value>,
    /// The request body with placeholders, or none.
    pub request_body: Option<Value>,
    /// The answer's status.
    pub status: u16,
    /// The answer's headers that matter to the contract.
    pub response_headers: Map<String, Value>,
    /// The answer's body with placeholders, or none.
    pub response_body: Option<Value>,
}

/// One endpoint with everything its file records.
pub struct Endpoint {
    /// The file's name without its extension.
    pub stem: String,
    /// The HTTP method.
    pub method: String,
    /// The path's segments, those in braces standing for ids.
    pub segments: Vec<String>,
    /// Everything the file records.
    pub examples: Vec<Example>,
}

/// Every endpoint of `api/tests/contract`.
pub struct Contract {
    /// One per file.
    pub endpoints: Vec<Endpoint>,
}

/// The request as the mock read it off the wire.
pub struct Received {
    /// The HTTP method.
    pub method: String,
    /// The path without its query.
    pub path: String,
    /// The headers as sent.
    pub headers: Vec<(String, String)>,
    /// The body as JSON, or null when there is none or it is not JSON.
    pub body: Value,
    /// The body's bytes.
    pub raw_body: Vec<u8>,
}

impl Received {
    /// The value of a header, whatever the case of its name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Reads the contract files once.
pub fn contract() -> &'static Contract {
    static CONTRACT: OnceLock<Contract> = OnceLock::new();
    CONTRACT.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/tests/contract");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|error| panic!("the contract folder {dir:?} is unreadable: {error}"))
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "the contract folder holds no files");
        Contract {
            endpoints: files.iter().map(|path| endpoint(path)).collect(),
        }
    })
}

/// Reads one contract file.
fn endpoint(path: &Path) -> Endpoint {
    let file: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (method, target) = file["endpoint"].as_str().unwrap().split_once(' ').unwrap();
    let object = |value: &Value| value.as_object().cloned().unwrap_or_default();
    Endpoint {
        stem: path.file_stem().unwrap().to_str().unwrap().to_owned(),
        method: method.to_owned(),
        segments: target
            .trim_matches('/')
            .split('/')
            .map(str::to_owned)
            .collect(),
        examples: file["examples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|example| Example {
                name: example["name"].as_str().unwrap().to_owned(),
                request_headers: object(&example["request"]["headers"]),
                request_body: example["request"].get("body").cloned(),
                status: example["response"]["status"].as_u64().unwrap() as u16,
                response_headers: object(&example["response"]["headers"]),
                response_body: example["response"].get("body").cloned(),
            })
            .collect(),
    }
}

impl Contract {
    /// The endpoint a method and a path belong to.
    pub fn route(&self, method: &str, path: &str) -> Option<&Endpoint> {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        self.endpoints.iter().find(|endpoint| {
            endpoint.method == method
                && endpoint.segments.len() == parts.len()
                && endpoint.segments.iter().zip(&parts).all(|(want, got)| {
                    (want.starts_with('{') && Uuid::parse_str(got).is_ok()) || want == got
                })
        })
    }

    /// The endpoint of a file.
    pub fn endpoint(&self, stem: &str) -> &Endpoint {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.stem == stem)
            .unwrap_or_else(|| panic!("no contract file {stem}"))
    }
}

impl Endpoint {
    /// The example of this name.
    pub fn example(&self, name: &str) -> &Example {
        self.examples
            .iter()
            .find(|example| example.name == name)
            .unwrap_or_else(|| panic!("{} has no example {name}", self.stem))
    }

    /// Whether the request is one this endpoint takes: it fits one of the examples that succeed.
    pub fn accepts(&self, received: &Received) -> Result<(), String> {
        let mut reasons = Vec::new();
        for example in self.examples.iter().filter(|example| example.status < 300) {
            match example.fits(received) {
                Ok(()) => return Ok(()),
                Err(reason) => reasons.push(format!("{}: {reason}", example.name)),
            }
        }
        Err(reasons.join("; "))
    }
}

impl Example {
    /// Whether the request is what this example records, up to the values a placeholder stands for.
    pub fn fits(&self, received: &Received) -> Result<(), String> {
        let agent = received.header("user-agent").unwrap_or_default();
        let semver = agent.strip_prefix("Rckeep/").is_some_and(|version| {
            version.split('.').count() == 3
                && version.split('.').all(|part| part.parse::<u32>().is_ok())
        });
        if !semver {
            return Err(format!("User-Agent {agent:?} is not Rckeep/<semver>"));
        }
        if !received
            .header("accept")
            .is_some_and(|accept| accept.contains("application/json"))
        {
            return Err("no Accept: application/json".to_owned());
        }
        for (name, want) in &self.request_headers {
            if name.eq_ignore_ascii_case("user-agent") {
                continue;
            }
            let got = received
                .header(name)
                .ok_or_else(|| format!("no {name} header"))?;
            let want = want.as_str().unwrap();
            let fits = match want {
                "Bearer <token>" => is_bearer(got),
                _ if name.eq_ignore_ascii_case("if-match") => got.parse::<u64>().is_ok(),
                _ => got == want,
            };
            if !fits {
                return Err(format!("{name} is {got:?}"));
            }
        }
        if received.header("authorization").is_some()
            && !self
                .request_headers
                .keys()
                .any(|name| name.eq_ignore_ascii_case("authorization"))
        {
            return Err("an Authorization header where the example has none".to_owned());
        }
        match &self.request_body {
            Some(spec) => {
                if received.header("content-type") != Some("application/json") {
                    return Err("body without Content-Type: application/json".to_owned());
                }
                shape(spec, &received.body, "$")
            }
            None if received.raw_body.is_empty() => Ok(()),
            None => Err("a body where the example has none".to_owned()),
        }
    }
}

/// Whether a header value is a bearer token of the shape the API issues.
fn is_bearer(value: &str) -> bool {
    value.strip_prefix("Bearer ").is_some_and(|token| {
        token.split_once('|').is_some_and(|(id, secret)| {
            !id.is_empty()
                && id.chars().all(|c| c.is_ascii_digit())
                && (20..=100).contains(&secret.len())
                && secret.chars().all(|c| c.is_ascii_alphanumeric())
        })
    })
}

/// Compares a request body with an example's: the same members, and each value of the kind its placeholder names.
fn shape(spec: &Value, actual: &Value, at: &str) -> Result<(), String> {
    match (spec, actual) {
        (Value::Object(spec), Value::Object(actual)) => {
            for key in spec.keys() {
                if !actual.contains_key(key) {
                    return Err(format!("{at}.{key} is missing"));
                }
            }
            for key in actual.keys() {
                if !spec.contains_key(key) {
                    return Err(format!("{at}.{key} is not in the contract"));
                }
            }
            spec.iter()
                .try_for_each(|(key, spec)| shape(spec, &actual[key], &format!("{at}.{key}")))
        }
        (Value::String(spec), Value::String(actual)) => {
            placeholder(spec, actual).map_err(|why| format!("{at}: {why}"))
        }
        (Value::Number(_), Value::Number(_))
        | (Value::Bool(_), Value::Bool(_))
        | (Value::Null, Value::Null) => Ok(()),
        _ => Err(format!("{at} has another type than the contract's")),
    }
}

/// Checks a string against what a placeholder of the contract promises, or only that it is text when the example holds a literal.
fn placeholder(spec: &str, actual: &str) -> Result<(), String> {
    if let Some(length) = spec
        .strip_prefix("<b64u:")
        .and_then(|rest| rest.strip_suffix('>'))
    {
        let length: usize = length.parse().unwrap();
        let bytes = URL_SAFE_NO_PAD
            .decode(actual)
            .map_err(|_| "not base64url without padding".to_owned())?;
        return if bytes.len() == length {
            Ok(())
        } else {
            Err(format!("{} bytes, not {length}", bytes.len()))
        };
    }
    match spec {
        "<uuid>"
            if Uuid::parse_str(actual).is_ok_and(|id| id.hyphenated().to_string() == actual) =>
        {
            Ok(())
        }
        "<uuid>" => Err("not a lower-case hyphenated UUID".to_owned()),
        "<code:8 digits>" if actual.len() == 8 && actual.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(())
        }
        "<code:8 digits>" => Err("not eight digits".to_owned()),
        "<token>" | "<time>" if !actual.is_empty() => Ok(()),
        _ if spec.starts_with('<') && spec.ends_with('>') => {
            Err(format!("{spec} is a placeholder the mock cannot check"))
        }
        _ => Ok(()),
    }
}

/// Fills the placeholders of an example's answer with values that are valid for their kind.
pub fn fill(value: &mut Value) {
    match value {
        Value::String(text) => {
            if let Some(filled) = filled(text) {
                *text = filled;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(fill),
        Value::Object(members) => members.values_mut().for_each(fill),
        _ => {}
    }
}

/// The text a placeholder stands for, or `None` for a literal.
pub fn filled(spec: &str) -> Option<String> {
    use rand::Rng as _;
    let random = |count: usize| {
        let mut bytes = vec![0u8; count];
        rand::rng().fill_bytes(&mut bytes);
        bytes
    };
    if let Some(length) = spec
        .strip_prefix("<b64u:")
        .and_then(|rest| rest.strip_suffix('>'))
    {
        return Some(URL_SAFE_NO_PAD.encode(random(length.parse().unwrap())));
    }
    match spec {
        "<uuid>" => Some(rckeep_lib::storages::new_id().hyphenated().to_string()),
        "<token>" => Some(fake_token()),
        "<time>" => Some("2026-11-29T12:00:00+00:00".to_owned()),
        "<int>" => Some("7".to_owned()),
        _ => None,
    }
}

/// A session token shaped like the API's, `<id>|<secret>`.
pub fn fake_token() -> String {
    use rand::Rng as _;
    let mut bytes = [0u8; 40];
    rand::rng().fill_bytes(&mut bytes);
    let secret: String = bytes
        .iter()
        .map(|byte| {
            b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
                [usize::from(*byte) % 62] as char
        })
        .collect();
    format!("7|{secret}")
}
