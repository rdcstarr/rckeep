//! The four-field storage connection: its values, its automatic test and the failures it names.

use std::net::IpAddr;

use rand::RngExt;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::engine::{Error, RcClient};

/// The rclone remote every archive operation reads and writes through.
pub const STORE: &str = "store";

/// The scratch remote candidate values are tested on, so a failed test never touches `store`.
pub(crate) const PROBE: &str = "probe";

/// The region signed for first; storages that expect another one name it in their refusal.
const DEFAULT_REGION: &str = "us-east-1";

/// What a call that must not hang on a dead storage sends to rclone: a short connect timeout and one retry.
pub fn quick() -> Value {
    json!({ "ConnectTimeout": "5s", "LowLevelRetries": 1 })
}

/// The four values the owner types.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInput {
    /// The S3 endpoint, possibly pasted with spaces or a trailing slash.
    pub address: String,
    /// The bucket name.
    pub bucket: String,
    /// The access key id.
    pub access_key_id: String,
    /// The secret key.
    pub secret_key: String,
}

/// A tested connection: the four values, cleaned, plus the region found for them.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    /// The S3 endpoint without spaces or a trailing slash.
    pub address: String,
    /// The bucket name.
    pub bucket: String,
    /// The access key id.
    pub access_key_id: String,
    /// The secret key.
    pub secret_key: String,
    /// The region the storage signs for.
    pub region: String,
}

impl Connection {
    /// Cleans the typed values and pairs them with `region`.
    fn from_input(input: &ConnectionInput, region: &str) -> Self {
        Self {
            address: input
                .address
                .trim()
                .trim_end_matches('/')
                .trim()
                .to_string(),
            bucket: input.bucket.trim().to_string(),
            access_key_id: input.access_key_id.trim().to_string(),
            secret_key: input.secret_key.trim().to_string(),
            region: region.to_string(),
        }
    }

    /// Whether `input`, once cleaned, holds the four values this connection was tested with.
    pub fn tested_with(&self, input: &ConnectionInput) -> bool {
        let cleaned = Self::from_input(input, &self.region);
        cleaned.address == self.address
            && cleaned.bucket == self.bucket
            && cleaned.access_key_id == self.access_key_id
            && cleaned.secret_key == self.secret_key
    }

    /// Whether the address is plain http to somewhere other than this Mac, which the owner must agree to.
    ///
    /// An address without a scheme is not: rclone reaches it over https.
    pub fn plain_http(&self) -> bool {
        let Ok(url) = Url::parse(&self.address) else {
            // Such as an address with a zone, which rclone may still reach.
            return self.address.to_lowercase().starts_with("http:");
        };
        let Some(host) = url.host_str() else {
            return false;
        };
        // The parser already lowercases a name and writes an IPv4 address in its dotted form.
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let this_mac = match host.parse::<IpAddr>() {
            Ok(ip) => ip.is_loopback(),
            Err(_) => host.trim_end_matches('.') == "localhost",
        };
        url.scheme() == "http" && !this_mac
    }

    /// The rclone S3 options for this connection, the same for an rc remote and for environment variables.
    pub fn params(&self) -> Vec<(&'static str, String)> {
        vec![
            ("provider", "Other".into()),
            ("endpoint", self.address.clone()),
            ("region", self.region.clone()),
            ("access_key_id", self.access_key_id.clone()),
            ("secret_access_key", self.secret_key.clone()),
            ("force_path_style", "true".into()),
            // Rckeep never creates buckets: a missing one must stay a "not found".
            ("no_check_bucket", "true".into()),
            // Big archives go up as 64 MiB parts, eight at a time.
            ("upload_concurrency", "8".into()),
            ("chunk_size", "64M".into()),
        ]
    }

    /// Defines this connection as the rclone remote `name`.
    pub async fn define_as(&self, client: &RcClient, name: &str) -> Result<(), Error> {
        client.create_remote(name, "s3", &self.params()).await
    }
}

/// The saved connection without its secret, for pre-filling the settings.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedConnection {
    /// The S3 endpoint.
    pub address: String,
    /// The bucket name.
    pub bucket: String,
    /// The access key id.
    pub access_key_id: String,
    /// Whether the address is plain http to somewhere other than this Mac.
    pub plain_http: bool,
    /// Whether this Mac keeps words the storage had before others took their place.
    pub former_words: bool,
}

/// The field a failed test points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Field {
    /// The S3 address.
    Address,
    /// The access key id and secret key together.
    Keys,
    /// The bucket name.
    Bucket,
}

/// Why a test failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// The address cannot be reached.
    Unreachable,
    /// The key id or secret was rejected.
    Refused,
    /// The key may read but not write.
    ReadOnly,
    /// The bucket does not exist.
    NotFound,
    /// Anything else; the detail says what.
    Other,
}

/// One failed test: the field to mark, the reason, and rclone's own text for the details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The field to mark.
    pub field: Field,
    /// Why it is marked.
    pub reason: Reason,
    /// The error text the storage or rclone gave.
    pub detail: String,
}

/// The outcome of testing a connection, which saves nothing.
pub enum TestResult {
    /// The connection works and can be saved.
    Passed,
    /// The test failed.
    Failed(Failure),
}

impl Serialize for TestResult {
    /// Writes the `{ ok: true }` or `{ ok: false, field, reason, detail }` union the frontend reads.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            TestResult::Passed => json!({ "ok": true }),
            TestResult::Failed(failure) => json!({
                "ok": false,
                "field": failure.field,
                "reason": failure.reason,
                "detail": failure.detail,
            }),
        }
        .serialize(serializer)
    }
}

/// Where in the test a failure happened, which decides what a 403 means.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Defining the scratch remote.
    Define,
    /// Listing the bucket.
    List,
    /// Writing or deleting the probe object.
    Write,
}

/// Tests the typed values; on success returns them cleaned and with the detected region.
pub async fn test(client: &RcClient, input: &ConnectionInput) -> Result<Connection, Failure> {
    let mut connection = Connection::from_input(input, DEFAULT_REGION);
    let failure = match probe(client, &connection).await {
        Ok(()) => return Ok(connection),
        Err(failure) => failure,
    };
    match expected_region(&failure.detail) {
        Some(region) if region != connection.region => {
            connection.region = region;
            probe(client, &connection).await.map(|()| connection)
        }
        _ => Err(failure),
    }
}

/// Lists the bucket, then writes and deletes a tiny object, on the scratch remote.
async fn probe(client: &RcClient, connection: &Connection) -> Result<(), Failure> {
    connection
        .define_as(client, PROBE)
        .await
        .map_err(|error| classify(Step::Define, &error))?;
    let fs = format!("{PROBE}:{}", connection.bucket);
    client
        .call(
            "operations/list",
            json!({ "fs": fs, "remote": "", "_config": quick() }),
        )
        .await
        .map_err(|error| classify(Step::List, &error))?;
    let name = format!(".rckeep-probe-{:08x}", rand::rng().random::<u32>());
    client
        .upload_file(&fs, "", &name, b"rckeep".to_vec())
        .await
        .map_err(|error| classify(Step::Write, &error))?;
    client
        .call("operations/deletefile", json!({ "fs": fs, "remote": name }))
        .await
        .map_err(|error| classify(Step::Write, &error))?;
    Ok(())
}

/// Whether an error text says the storage could not be reached at all.
pub fn is_network(message: &str) -> bool {
    // rclone reports a request that never got an HTTP answer as "StatusCode: 0".
    [
        "StatusCode: 0",
        "dial tcp",
        "no such host",
        "x509",
        "tls:",
        "connection refused",
        "i/o timeout",
    ]
    .iter()
    .any(|marker| message.contains(marker))
}

/// Maps one rclone failure at `step` to the field and reason the owner sees.
fn classify(step: Step, error: &Error) -> Failure {
    let message = error.message();
    let (field, reason) = if is_network(message) {
        (Field::Address, Reason::Unreachable)
    } else if step == Step::List && is_key_refusal(message) {
        (Field::Keys, Reason::Refused)
    } else if step == Step::List && is_missing_bucket(message, error.status()) {
        (Field::Bucket, Reason::NotFound)
    } else if step == Step::Write && is_key_refusal(message) {
        (Field::Keys, Reason::ReadOnly)
    } else {
        (Field::Address, Reason::Other)
    };
    Failure {
        field,
        reason,
        detail: message.to_string(),
    }
}

/// Whether an error text is the storage refusing the key (Garage answers a wrong key with `AccessDenied`).
fn is_key_refusal(message: &str) -> bool {
    [
        "InvalidAccessKeyId",
        "SignatureDoesNotMatch",
        "AccessDenied",
        "StatusCode: 403",
    ]
    .iter()
    .any(|marker| message.contains(marker))
}

/// Whether an error text says the bucket does not exist (rclone words a missing bucket "directory not found").
fn is_missing_bucket(message: &str, status: Option<u16>) -> bool {
    status == Some(404)
        || message.contains("NoSuchBucket")
        || message.contains("directory not found")
}

/// Reads the region a storage names in its `AuthorizationHeaderMalformed` refusal.
fn expected_region(message: &str) -> Option<String> {
    if !message.contains("AuthorizationHeaderMalformed") {
        return None;
    }
    // Garage: "... expected: '20261126/garage/s3/aws4_request'"
    if let Some(scope) = quoted_after(message, "expected: '") {
        return scope.split('/').nth(1).map(str::to_string);
    }
    // AWS: "the region 'us-east-1' is wrong; expecting 'eu-west-1'"
    quoted_after(message, "expecting '").map(str::to_string)
}

/// The text between `marker` and the next single quote.
fn quoted_after<'a>(message: &'a str, marker: &str) -> Option<&'a str> {
    let rest = message.split_once(marker)?.1;
    rest.split_once('\'').map(|(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rc(status: u16, message: &str) -> Error {
        Error::Rc {
            status,
            message: message.to_string(),
        }
    }

    #[test]
    fn trims_spaces_and_trailing_slashes_from_every_value() {
        let input = ConnectionInput {
            address: "  http://s3.example:9000/ \n".into(),
            bucket: " archive ".into(),
            access_key_id: " id ".into(),
            secret_key: "secret\n".into(),
        };
        let connection = Connection::from_input(&input, "us-east-1");
        assert_eq!(connection.address, "http://s3.example:9000");
        assert_eq!(connection.bucket, "archive");
        assert_eq!(connection.access_key_id, "id");
        assert_eq!(connection.secret_key, "secret");
    }

    #[test]
    fn a_tested_connection_matches_its_typed_values_with_or_without_stray_spaces() {
        let input = ConnectionInput {
            address: " http://s3.example:9000/ ".into(),
            bucket: "archive".into(),
            access_key_id: "id".into(),
            secret_key: "secret".into(),
        };
        let connection = Connection::from_input(&input, "garage");
        assert!(connection.tested_with(&input));
    }

    #[test]
    fn a_tested_connection_matches_no_input_that_differs_in_one_field() {
        let input = ConnectionInput {
            address: "http://s3.example:9000".into(),
            bucket: "archive".into(),
            access_key_id: "id".into(),
            secret_key: "secret".into(),
        };
        let connection = Connection::from_input(&input, "garage");
        let changed = [
            ConnectionInput {
                address: "http://s3.example:9001".into(),
                ..input.clone()
            },
            ConnectionInput {
                bucket: "other".into(),
                ..input.clone()
            },
            ConnectionInput {
                access_key_id: "other".into(),
                ..input.clone()
            },
            ConnectionInput {
                secret_key: "other".into(),
                ..input.clone()
            },
        ];
        for other in changed {
            assert!(!connection.tested_with(&other));
        }
    }

    #[test]
    fn only_an_address_that_is_http_and_not_this_mac_is_plain_http() {
        let cases = [
            ("http://s3.example", true),
            ("HTTP://s3.example", true),
            ("http://s3.example:9000", true),
            ("http://s3.example:9000/prefix", true),
            ("http://user:secret@s3.example:9000", true),
            ("http://[2001:db8::1]:9000", true),
            ("http://128.0.0.1:9000", true),
            ("http://[fe80::1%25en0]:9000", true),
            ("https://[fe80::1%25en0]:9000", false),
            ("http://0.0.0.0:9000", true),
            ("http://localhost.evil.example", true),
            ("http://127.evil.example", true),
            ("http://127.0.0.1@s3.example", true),
            ("https://s3.example", false),
            ("HTTPS://s3.example:9000", false),
            ("s3.example", false),
            ("s3.example:9000", false),
            ("http-s3.example:9000", false),
            ("", false),
            ("http://127.0.0.1:9000", false),
            ("http://127.255.0.1:9000", false),
            ("http://[::1]:9000", false),
            ("http://localhost", false),
            ("http://LOCALHOST:9000", false),
            ("http://localhost.:9000", false),
            ("http://user:secret@localhost:9000", false),
        ];
        for (address, plain) in cases {
            let input = ConnectionInput {
                address: address.into(),
                bucket: "archive".into(),
                access_key_id: "id".into(),
                secret_key: "secret".into(),
            };
            let connection = Connection::from_input(&input, "us-east-1");
            assert_eq!(connection.plain_http(), plain, "{address}");
        }
    }

    #[test]
    fn reads_the_region_from_garage_and_aws_refusals() {
        let garage = "ListObjects, https response error StatusCode: 400, api error AuthorizationHeaderMalformed: Authorization header malformed, unexpected scope: '20261126/us-east-1/s3/aws4_request', expected: '20261126/garage/s3/aws4_request'";
        assert_eq!(expected_region(garage).as_deref(), Some("garage"));
        let aws = "api error AuthorizationHeaderMalformed: the region 'us-east-1' is wrong; expecting 'eu-west-1'";
        assert_eq!(expected_region(aws).as_deref(), Some("eu-west-1"));
        assert_eq!(expected_region("api error AccessDenied"), None);
    }

    #[test]
    fn maps_each_failure_to_one_field() {
        let cases = [
            (
                Step::List,
                rc(500, "request send failed, dial tcp 10.0.0.1:9: i/o timeout"),
                Field::Address,
                Reason::Unreachable,
            ),
            (
                Step::List,
                rc(500, "api error InvalidAccessKeyId: nope"),
                Field::Keys,
                Reason::Refused,
            ),
            (
                Step::List,
                rc(500, "StatusCode: 403, api error SignatureDoesNotMatch"),
                Field::Keys,
                Reason::Refused,
            ),
            (
                Step::List,
                rc(
                    500,
                    "StatusCode: 403, api error AccessDenied: Forbidden: Invalid signature",
                ),
                Field::Keys,
                Reason::Refused,
            ),
            (
                Step::List,
                rc(404, "error in ListJSON: directory not found"),
                Field::Bucket,
                Reason::NotFound,
            ),
            (
                Step::List,
                rc(500, "StatusCode: 404, api error NoSuchBucket"),
                Field::Bucket,
                Reason::NotFound,
            ),
            (
                Step::Write,
                rc(500, "StatusCode: 403, api error AccessDenied: Forbidden"),
                Field::Keys,
                Reason::ReadOnly,
            ),
            (
                Step::Write,
                rc(500, "something odd"),
                Field::Address,
                Reason::Other,
            ),
        ];
        for (step, error, field, reason) in cases {
            let failure = classify(step, &error);
            assert_eq!((failure.field, failure.reason), (field, reason), "{error}");
            assert_eq!(failure.detail, error.message());
        }
    }

    #[test]
    fn serialises_to_the_union_the_frontend_reads() {
        let passed = serde_json::to_value(TestResult::Passed).unwrap();
        assert_eq!(passed, json!({ "ok": true }));
        let failed = serde_json::to_value(TestResult::Failed(Failure {
            field: Field::Keys,
            reason: Reason::ReadOnly,
            detail: "why".into(),
        }))
        .unwrap();
        assert_eq!(
            failed,
            json!({ "ok": false, "field": "keys", "reason": "readOnly", "detail": "why" })
        );
    }
}
