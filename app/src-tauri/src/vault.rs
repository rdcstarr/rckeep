//! The encrypted archive inside the bucket: recovery words, the crypt remote and the bucket layout.

use bip39::{Language, Mnemonic};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::connection::{Connection, STORE, is_network, quick};
use crate::engine::{Error, RcClient};
use crate::library::MANIFEST_DIR;

/// The rclone crypt remote every archive operation goes through.
pub const VAULT: &str = "vault";

/// The plain file at the bucket root that tells a Mac an archive exists here.
const MARKER: &str = "rckeep.json";

/// The name of the check file inside the vault.
const CHECK_NAME: &str = ".rckeep-check";

/// The fixed text of the check file, which only the right recovery words can read back.
const CHECK_TEXT: &str = "rckeep check v1";

/// The MD5 of `CHECK_TEXT`, which rclone computes after decrypting the check file.
const CHECK_MD5: &str = "e20827b02c29bf10eb26eb9c1b42cf0d";

/// The MD5 of nothing.
const EMPTY_MD5: &str = "d41d8cd98f00b204e9800998ecf8427e";

/// How many words the recovery text has.
const WORD_COUNT: usize = 24;

/// Where the app stands on this Mac, which decides the screen shown at launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// Not signed in, or signed in to an account this Mac holds no storage of.
    Connect,
    /// Connected, and the bucket holds no archive yet.
    Create,
    /// Connected, and the bucket holds an archive this Mac cannot open yet.
    Join,
    /// Connected and unlocked.
    Ready,
}

/// One answer when retyping the account's recovery words; `index` is 0-based among the 24.
#[derive(Deserialize)]
pub struct WordAnswer {
    /// Which word is being answered.
    pub index: usize,
    /// What the owner typed.
    pub word: String,
}

/// The outcome of pasting a recovery text on a joining Mac.
#[derive(Debug, PartialEq, Eq)]
pub enum JoinResult {
    /// The words opened the archive and are saved.
    Joined,
    /// The text is not 24 valid recovery words.
    Invalid,
    /// The words are valid but do not open this archive.
    Mismatch,
}

impl Serialize for JoinResult {
    /// Writes the `{ ok: true }` or `{ ok: false, reason }` union the frontend reads.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            JoinResult::Joined => json!({ "ok": true }),
            JoinResult::Invalid => json!({ "ok": false, "reason": "invalid" }),
            JoinResult::Mismatch => json!({ "ok": false, "reason": "mismatch" }),
        }
        .serialize(serializer)
    }
}

/// Reads a pasted recovery text: lowercases it, collapses its whitespace and validates it as BIP39.
pub fn parse_words(text: &str) -> Option<Vec<String>> {
    let normalised = text
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mnemonic = Mnemonic::parse_in_normalized(Language::English, &normalised).ok()?;
    let words: Vec<String> = mnemonic.words().map(str::to_string).collect();
    (words.len() == WORD_COUNT).then_some(words)
}

/// The rclone crypt options over the bucket's `vault/` folder, with every other option at its default.
pub fn params(bucket: &str, password: &str) -> Vec<(&'static str, String)> {
    vec![
        ("remote", format!("{STORE}:{bucket}/vault")),
        ("password", password.to_string()),
    ]
}

/// Defines the `vault` remote with the recovery text (words joined by spaces) as its password.
pub async fn define(client: &RcClient, bucket: &str, recovery: &str) -> Result<(), Error> {
    client
        .create_remote(VAULT, "crypt", &params(bucket, recovery))
        .await
}

/// Removes the `vault` remote, ignoring that it may not exist.
pub async fn forget(client: &RcClient) {
    let _ = client.delete_remote(VAULT).await;
}

/// Whether the bucket already holds a Rckeep archive, judged by its marker file.
pub async fn has_archive(client: &RcClient, connection: &Connection) -> Result<bool, Error> {
    let answer = client
        .call(
            "operations/stat",
            json!({
                "fs": format!("{STORE}:{}", connection.bucket),
                "remote": MARKER,
                "_config": quick(),
            }),
        )
        .await?;
    Ok(!answer["item"].is_null())
}

/// Writes the check file through the vault, then the plain marker, so the marker means "complete".
pub async fn initialise(client: &RcClient, bucket: &str) -> Result<(), Error> {
    client
        .upload_file(
            &format!("{VAULT}:"),
            "",
            CHECK_NAME,
            CHECK_TEXT.as_bytes().to_vec(),
        )
        .await?;
    client
        .upload_file(
            &format!("{STORE}:{bucket}"),
            "",
            MARKER,
            b"{\"format\":1}".to_vec(),
        )
        .await
}

/// What looking for a missing marker or check file found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restored {
    /// Both were there, or the bucket belongs to other words: nothing was written.
    Nothing,
    /// The missing file or files were written again.
    Written,
}

/// Writes the archive marker and the encrypted check file again when the bucket has lost them.
///
/// Meant for a Mac that holds the recovery text, so Macs that join later still find an archive.
/// Neither file is overwritten when it exists. When the check file is missing but the vault holds
/// objects that these words cannot read, the bucket belongs to other words and nothing is written.
pub async fn restore_markers(
    client: &RcClient,
    connection: &Connection,
) -> Result<Restored, Error> {
    let marker = has_archive(client, connection).await?;
    let check = opens(client).await?;
    if marker && check {
        return Ok(Restored::Nothing);
    }
    if !check && !is_ours(client, &connection.bucket).await? {
        eprintln!(
            "rckeep: the bucket's check file is missing but its vault is not readable with these words; left alone"
        );
        return Ok(Restored::Nothing);
    }
    if !check {
        client
            .upload_file(
                &format!("{VAULT}:"),
                "",
                CHECK_NAME,
                CHECK_TEXT.as_bytes().to_vec(),
            )
            .await?;
        // `opens` above cached the check path as a folder that does not exist; the file must be seen next time.
        client.call("fscache/clear", json!({})).await?;
    }
    if !marker {
        client
            .upload_file(
                &format!("{STORE}:{}", connection.bucket),
                "",
                MARKER,
                b"{\"format\":1}".to_vec(),
            )
            .await?;
    }
    Ok(Restored::Written)
}

/// Whether `fs` lists anything at its top; a folder that does not exist lists nothing.
async fn lists_anything(client: &RcClient, fs: String) -> Result<bool, Error> {
    let answer = client
        .call(
            "operations/list",
            json!({ "fs": fs, "remote": "", "_config": quick() }),
        )
        .await;
    match answer {
        Ok(answer) => Ok(answer["list"]
            .as_array()
            .is_some_and(|list| !list.is_empty())),
        Err(error) if error.status() == Some(404) => Ok(false),
        Err(error) => Err(error),
    }
}

/// How many manifests are tried before words that decrypt none of them are taken not to fit.
const PROOFS: usize = 8;

/// The largest manifest that is tried, in bytes.
const PROOF_SIZE: u64 = 64 * 1024;

/// Whether these words decrypt a manifest of the vault `vault`.
///
/// It looks the manifest folder up by its encrypted name, which only the right words produce, and then reads: the storage decides
/// what is listed under a name, and only content that decrypts proves the words. Content that does not is an error and no verdict,
/// because rclone does not tell a file that cannot be decrypted from one that could not be fetched.
async fn reads_manifests(client: &RcClient, vault: &str) -> Result<bool, Error> {
    let listing = client
        .call(
            "operations/list",
            json!({ "fs": format!("{vault}:{MANIFEST_DIR}"), "remote": "", "_config": quick() }),
        )
        .await;
    let listing = match listing {
        Ok(listing) => listing,
        Err(error) if error.status() == Some(404) => return Ok(false),
        Err(error) => return Err(error),
    };
    let manifests = listing["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["Size"].as_u64().is_some_and(|size| size <= PROOF_SIZE))
        .filter_map(|item| item["Name"].as_str())
        .take(PROOFS);
    let mut listed = false;
    for name in manifests {
        listed = true;
        let md5 = md5_of(client, &format!("{vault}:{MANIFEST_DIR}/{name}")).await?;
        // A file of nothing but a header decrypts to nothing under any words.
        if md5.is_some_and(|md5| md5 != EMPTY_MD5) {
            return Ok(true);
        }
    }
    if listed {
        return Err(Error::Unproven);
    }
    Ok(false)
}

/// The MD5 that rclone computes of the file `fs` after decrypting it; `None` when it lists no such single file.
async fn md5_of(client: &RcClient, fs: &str) -> Result<Option<String>, Error> {
    let answer = client
        .call(
            "operations/hashsum",
            json!({ "fs": fs, "download": true, "hashType": "md5", "_config": quick() }),
        )
        .await?;
    Ok(match answer["hashsum"].as_array().map(Vec::as_slice) {
        Some([line]) => line
            .as_str()
            .and_then(|line| line.split_whitespace().next())
            .map(str::to_string),
        _ => None,
    })
}

/// Whether the bucket's `vault/` folder holds any object at all, under any words, read through the remote `store`.
async fn objects_through(client: &RcClient, store: &str, bucket: &str) -> Result<bool, Error> {
    lists_anything(client, format!("{store}:{bucket}/vault")).await
}

/// Whether the bucket's `vault/` folder holds any object at all, under any words.
pub async fn vault_has_objects(client: &RcClient, bucket: &str) -> Result<bool, Error> {
    objects_through(client, STORE, bucket).await
}

/// Whether the bucket already holds an archive: its marker, or encrypted data without one.
pub async fn archive_exists(client: &RcClient, connection: &Connection) -> Result<bool, Error> {
    Ok(has_archive(client, connection).await?
        || vault_has_objects(client, &connection.bucket).await?)
}

/// Whether the words that are defined as `vault` fit the bucket: the check file decrypts, or the vault
/// is empty or readable with them (a lost check file, which `restore_markers` writes again).
///
/// False means the vault holds objects these words cannot read: the archive belongs to other words.
pub async fn words_fit(client: &RcClient, bucket: &str) -> Result<bool, Error> {
    if opens(client).await? {
        return Ok(true);
    }
    is_ours(client, bucket).await
}

/// Whether these words open the vault: the check file decrypts, or, with the check file gone, they decrypt what the vault holds.
///
/// An empty vault does not count, and neither does one that only holds other words' data (a check
/// file that exists but does not decrypt is a mismatch). This is what joining asks.
pub async fn words_open_vault(client: &RcClient, bucket: &str) -> Result<bool, Error> {
    opens_through(client, STORE, VAULT, bucket).await
}

/// `words_open_vault` for the store and the vault named, which need not be the live ones.
async fn opens_through(
    client: &RcClient,
    store: &str,
    vault: &str,
    bucket: &str,
) -> Result<bool, Error> {
    if opens_at(client, vault).await? {
        return Ok(true);
    }
    Ok(objects_through(client, store, bucket).await? && reads_manifests(client, vault).await?)
}

/// The scratch remote that candidate values are tried on, which never touches the live ones.
const CANDIDATE: &str = "candidate";

/// The scratch crypt remote over `CANDIDATE`.
const CANDIDATE_VAULT: &str = "candidate-vault";

/// The scratch remotes are one pair, so the answers they give are asked one at a time.
static CANDIDATES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What a check of a connection and words against the bucket came to, which decides whether a copy may be called one that does not open it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The keys reach the bucket and the words open its archive.
    Opens,
    /// The storage refused the keys, or the archive is not there under these words: a verdict the storage itself gave.
    Closed,
    /// The storage failed, its clock or its network was off, or the answer is not one this knows: nothing is said, and it is tried again later.
    Unknown,
}

/// What a storage's failure to answer a check says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    /// Nothing that can be relied on.
    Unsure,
    /// The storage denied the keys.
    Denied,
    /// The file or folder is not there under these words, or the words cannot decrypt it.
    Missing,
}

/// Reads a storage's failure: only a denial of the keys and a file that is not there are verdicts; a failing storage, a clock that is off and anything unknown are not.
fn refusal(message: &str) -> Refusal {
    const UNSURE: [&str; 11] = [
        "RequestTimeTooSkewed",
        "RequestExpired",
        "StatusCode: 5",
        "InternalError",
        "ServiceUnavailable",
        "SlowDown",
        "RequestTimeout",
        "Throttl",
        "NoSuchBucket",
        "context deadline",
        "timeout",
    ];
    const DENIED: [&str; 6] = [
        "SignatureDoesNotMatch",
        "InvalidAccessKeyId",
        "AccessDenied",
        "InvalidToken",
        "StatusCode: 401",
        "StatusCode: 403",
    ];
    const MISSING: [&str; 6] = [
        "NoSuchKey",
        "StatusCode: 404",
        "object not found",
        "directory not found",
        "failed to decrypt",
        "bad decrypt",
    ];
    let has = |markers: &[&str]| markers.iter().any(|marker| message.contains(marker));
    if is_network(message) || has(&UNSURE) {
        Refusal::Unsure
    } else if has(&DENIED) {
        Refusal::Denied
    } else if has(&MISSING) {
        Refusal::Missing
    } else {
        Refusal::Unsure
    }
}

/// What a listing that failed says: a denial or a missing folder closes, anything else is not said.
fn listing_answer(error: &Error) -> Answer {
    match refusal(error.message()) {
        Refusal::Unsure => Answer::Unknown,
        Refusal::Denied | Refusal::Missing => Answer::Closed,
    }
}

/// Whether these values reach the bucket and these words open its archive, tried on scratch remotes and not on the live ones.
///
/// Only what the storage itself says closes it: keys it denies, an archive that is not there under these words.
pub async fn candidate_answer(client: &RcClient, connection: &Connection, words: &str) -> Answer {
    let _scratch = CANDIDATES.lock().await;
    if connection.define_as(client, CANDIDATE).await.is_err() {
        return Answer::Unknown;
    }
    let made = client
        .create_remote(
            CANDIDATE_VAULT,
            "crypt",
            &[
                ("remote", format!("{CANDIDATE}:{}/vault", connection.bucket)),
                ("password", words.to_string()),
            ],
        )
        .await;
    let answer = match made {
        Ok(()) => probe(client, CANDIDATE, CANDIDATE_VAULT, &connection.bucket).await,
        Err(_) => Answer::Unknown,
    };
    let _ = client.delete_remote(CANDIDATE_VAULT).await;
    let _ = client.delete_remote(CANDIDATE).await;
    answer
}

/// Asks the check file, and when it is not there what the vault holds, through the store and the crypt remote named.
async fn probe(client: &RcClient, store: &str, vault: &str, bucket: &str) -> Answer {
    match md5_of(client, &format!("{vault}:{CHECK_NAME}")).await {
        Ok(md5) if md5.as_deref() == Some(CHECK_MD5) => return Answer::Opens,
        Ok(_) => {}
        Err(error) => match refusal(error.message()) {
            Refusal::Unsure => return Answer::Unknown,
            Refusal::Denied => return Answer::Closed,
            // The check file may be lost: the vault is then asked what it holds.
            Refusal::Missing => {}
        },
    }
    match lists_anything(client, format!("{store}:{bucket}/vault")).await {
        Err(error) => listing_answer(&error),
        Ok(false) => Answer::Closed,
        Ok(true) => match reads_manifests(client, vault).await {
            Ok(true) => Answer::Opens,
            Ok(false) => Answer::Closed,
            Err(error) => listing_answer(&error),
        },
    }
}

/// Whether the vault is empty or holds something these words can read, as opposed to only other words' data.
async fn is_ours(client: &RcClient, bucket: &str) -> Result<bool, Error> {
    // Raw names first: an empty (or missing) vault belongs to whoever writes to it.
    if !vault_has_objects(client, bucket).await? {
        return Ok(true);
    }
    reads_manifests(client, VAULT).await
}

/// Whether the current `vault` remote decrypts the check file; a storage that cannot be reached is an error.
pub async fn opens(client: &RcClient) -> Result<bool, Error> {
    opens_at(client, VAULT).await
}

/// Whether the crypt remote `vault` decrypts the check file.
async fn opens_at(client: &RcClient, vault: &str) -> Result<bool, Error> {
    match md5_of(client, &format!("{vault}:{CHECK_NAME}")).await {
        Ok(md5) => Ok(md5.as_deref() == Some(CHECK_MD5)),
        // A wrong password or a missing vault folder is simply "does not open".
        Err(error) if !is_network(error.message()) => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_denial_of_the_keys_and_a_missing_file_are_a_verdict_of_the_storage() {
        let denied = "operation error S3: ListObjects, https response error StatusCode: 403, api error SignatureDoesNotMatch: x";
        assert_eq!(refusal(denied), Refusal::Denied);
        assert_eq!(
            refusal("StatusCode: 403 api error AccessDenied"),
            Refusal::Denied
        );
        assert_eq!(refusal("api error InvalidAccessKeyId"), Refusal::Denied);
        assert_eq!(refusal("directory not found"), Refusal::Missing);
        assert_eq!(refusal("object not found"), Refusal::Missing);
        assert_eq!(refusal("failed to decrypt"), Refusal::Missing);
        // A failing storage, a clock that is off, a bucket that is not there, the network and anything unknown say nothing.
        for unsure in [
            "StatusCode: 503, api error ServiceUnavailable",
            "StatusCode: 500, api error InternalError",
            "StatusCode: 403, api error RequestTimeTooSkewed: The difference is too large",
            "StatusCode: 404, api error NoSuchBucket",
            "StatusCode: 0 dial tcp 127.0.0.1:9: connection refused",
            "something rclone has never said",
            "",
        ] {
            assert_eq!(refusal(unsure), Refusal::Unsure, "{unsure}");
        }
    }

    #[test]
    fn parse_words_normalises_and_rejects() {
        let mut words = vec!["zoo".to_string(); 23];
        words.push("vote".to_string());
        assert_eq!(parse_words(&words.join(" ")), Some(words.clone()));
        let messy = format!(
            "  {}\n{} ",
            words[..12].join("  ").to_uppercase(),
            words[12..].join("\t")
        );
        assert_eq!(parse_words(&messy), Some(words.clone()));
        assert_eq!(parse_words("not even words"), None);
        assert_eq!(parse_words(&words[..23].join(" ")), None);
        // Valid BIP39 but only 12 words: not a Rckeep recovery text.
        let twelve = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        assert_eq!(parse_words(twelve), None);
        // 24 words from the list whose checksum is wrong.
        assert_eq!(parse_words(&["abandon"; 24].join(" ")), None);
    }

    #[test]
    fn serialises_to_the_unions_the_frontend_reads() {
        assert_eq!(
            serde_json::to_value(JoinResult::Joined).unwrap(),
            json!({ "ok": true })
        );
        assert_eq!(
            serde_json::to_value(JoinResult::Mismatch).unwrap(),
            json!({ "ok": false, "reason": "mismatch" })
        );
    }
}
