//! The Keychain item in its versioned shape, and the rules that keep an account service from rolling a Mac back.

use rand::Rng;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::{Builder, Uuid};

use crate::connection::Connection;

/// The only version of the item this app writes and reads.
const VERSION: u64 = 2;

/// Why the Keychain item could not be read.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ItemError {
    /// The item names a version this app does not know, so it must be left exactly as it is.
    #[error(
        "the Keychain item is in format {0}, which this version of Rckeep cannot read; update the app"
    )]
    Unsupported(u64),
    /// The item is not JSON of the shape this app writes.
    #[error("the Keychain item cannot be read: {0}")]
    Malformed(String),
}

/// Reads and writes a storage id as hyphenated lowercase text, whichever way the text spells the id.
mod text_id {
    use super::*;

    /// Writes `id` as its canonical text.
    pub fn serialize<S: Serializer>(id: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&id.hyphenated())
    }

    /// Reads any spelling of a UUID, and refuses text that is not one.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
        let text = String::deserialize(deserializer)?;
        Uuid::parse_str(&text).map_err(D::Error::custom)
    }
}

/// The account this Mac is signed in to; the token and keys never leave the Keychain item.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// The base address of the account service this Mac signed in to.
    pub server: String,
    /// The address the account was made with.
    pub email: String,
    /// The random id of the account, which is bound into every sealed item.
    pub account_id: String,
    /// This Mac's session token; missing once the session ended, until the owner signs in again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The account key as lowercase hex.
    pub ak: String,
    /// The account's 24 recovery words joined by single spaces.
    pub words: String,
    /// Whether the account opens with a password too, which the service never tells a Mac that signed in another way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_password: bool,
    /// Whether a Google account is connected to the account, as far as this Mac has seen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub google_connected: bool,
    /// Whether a GitHub account is connected to the account, as far as this Mac has seen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub github_connected: bool,
}

/// This Mac's copy of one storage of the account: its connection, its words and the version of it the account stored or served.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Storage {
    /// The random id the account knows this storage by.
    #[serde(with = "text_id")]
    pub id: Uuid,
    /// The highest revision the account stored or served of it.
    pub revision: u64,
    /// The hash of the sealed item at `revision`, as `content_hash` writes it.
    pub hash: String,
    /// The tested connection.
    pub connection: Connection,
    /// The recovery text: the 24 words joined by single spaces, once the archive is made or joined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    /// The words this storage had before others took their place, oldest first: they may be the ones that open the archive, and the owner is offered them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub former_words: Vec<String>,
}

impl Storage {
    /// Gives the storage other words and keeps the ones it had.
    pub fn replace_words(&mut self, words: String) {
        if let Some(had) = self.recovery.replace(words)
            && self.recovery.as_ref() != Some(&had)
            && !self.former_words.contains(&had)
        {
            self.former_words.push(had);
        }
    }

    /// A storage the account has not stored yet, under a new id.
    pub fn new(connection: Connection) -> Self {
        Self {
            id: new_id(),
            revision: 0,
            hash: String::new(),
            connection,
            recovery: None,
            former_words: Vec::new(),
        }
    }
}

/// The tombstone of a storage the account removed, kept as the highest revision seen for that id.
#[derive(Clone, Deserialize, Serialize)]
pub struct Removal {
    /// The id of the removed storage.
    #[serde(with = "text_id")]
    pub id: Uuid,
    /// The revision of the tombstone.
    pub revision: u64,
    /// The hash of the sealed tombstone, as `content_hash` writes it.
    pub hash: String,
}

/// Everything Rckeep keeps in the Keychain: the optional account, the server chosen for the next one, the storages and the removals.
#[derive(Clone, Default)]
pub struct Item {
    /// The account service the owner chose for signing in, while there is no account; none is the hosted one.
    pub server: Option<String>,
    /// The account this Mac is signed in to, if any.
    pub account: Option<Account>,
    /// The account's storages as this Mac keeps them, the one it opens first.
    pub storages: Vec<Storage>,
    /// The tombstones of removed storages, so an older copy of one is never taken back.
    pub removed: Vec<Removal>,
}

/// The item as version 2 writes it.
#[derive(Serialize)]
struct Written<'a> {
    version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<&'a Account>,
    storages: &'a [Storage],
    #[serde(skip_serializing_if = "<[Removal]>::is_empty")]
    removed: &'a [Removal],
}

/// The item as version 2 is read, once its version has been checked.
#[derive(Deserialize)]
struct Read {
    server: Option<String>,
    account: Option<Account>,
    storages: Vec<Storage>,
    #[serde(default)]
    removed: Vec<Removal>,
}

impl Item {
    /// Reads an item of version 2, and refuses every other version.
    pub fn parse(json: &str) -> Result<Self, ItemError> {
        let malformed = |error: serde_json::Error| ItemError::Malformed(error.to_string());
        let value: Value = serde_json::from_str(json).map_err(malformed)?;
        let Some(version) = value.get("version") else {
            return Err(ItemError::Malformed("it names no version".into()));
        };
        match version.as_u64() {
            Some(VERSION) => {
                let read: Read = serde_json::from_value(value).map_err(malformed)?;
                Ok(Self {
                    server: read.server,
                    account: read.account,
                    storages: read.storages,
                    removed: read.removed,
                })
            }
            Some(other) => Err(ItemError::Unsupported(other)),
            None => Err(ItemError::Malformed(format!(
                "version {version} is not a number"
            ))),
        }
    }

    /// Whether there is nothing in it to keep.
    pub fn is_empty(&self) -> bool {
        self.server.is_none()
            && self.account.is_none()
            && self.storages.is_empty()
            && self.removed.is_empty()
    }

    /// Writes the item as version 2.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(&Written {
            version: VERSION,
            server: self.server.as_deref(),
            account: self.account.as_ref(),
            storages: &self.storages,
            removed: &self.removed,
        })
        .map_err(|error| error.to_string())
    }
}

/// A new random id for a storage: a version 4 UUID.
pub fn new_id() -> Uuid {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    Builder::from_random_bytes(bytes).into_uuid()
}

/// The hash a Mac keeps of a sealed item, as lowercase hex, to tell two contents of one revision apart.
pub fn content_hash(sealed: &[u8]) -> String {
    Sha256::digest(sealed)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What an opened item holds.
#[derive(Clone)]
pub enum Body {
    /// A storage: its connection and its recovery words.
    Storage {
        /// The connection the owner saved.
        connection: Connection,
        /// The storage's words, once its archive is made or joined.
        recovery: Option<String>,
    },
    /// An authenticated removal of the storage.
    Removed,
    /// The item did not open under this account's key.
    Unreadable,
}

/// One item as the account served it, after this Mac tried to open it.
#[derive(Clone)]
pub struct Offer {
    /// The id of the storage the item belongs to.
    pub id: Uuid,
    /// The revision the item carries.
    pub revision: u64,
    /// The hash of the sealed item, as `content_hash` writes it.
    pub hash: String,
    /// What opening it gave.
    pub body: Body,
}

/// Something the owner must be told after merging what the account served.
#[derive(Debug, PartialEq, Eq)]
pub enum Notice {
    /// The account served an older revision than this Mac has accepted.
    OldData {
        /// The storage concerned.
        id: Uuid,
        /// The revision the account served.
        served: u64,
    },
    /// The account served other content for the revision this Mac has accepted.
    ConflictingData {
        /// The storage concerned.
        id: Uuid,
    },
    /// The account served a newer item that does not open, so the copy on this Mac stays.
    Unreadable {
        /// The storage concerned.
        id: Uuid,
    },
    /// The account no longer lists a storage this Mac has, and sent no removal for it.
    MissingFromAccount {
        /// The storage concerned.
        id: Uuid,
    },
}

/// The storages after merging an answer of the account, and what the owner is told about it.
#[derive(Default)]
pub struct Merged {
    /// The storages this Mac keeps from now on.
    pub storages: Vec<Storage>,
    /// The tombstones this Mac keeps from now on.
    pub removed: Vec<Removal>,
    /// The warnings to show, in the order they were found.
    pub notices: Vec<Notice>,
}

/// The highest revision and hash this Mac has authenticated for one id, from the storage's own record and the removal's; on a tie the storage's own hash is kept.
fn mark(storages: &[Storage], removed: &[Removal], id: Uuid) -> Option<(u64, String)> {
    let storage = storages
        .iter()
        .find(|storage| storage.id == id)
        .map(|storage| (storage.revision, storage.hash.clone()));
    let removal = removed
        .iter()
        .find(|removal| removal.id == id)
        .map(|removal| (removal.revision, removal.hash.clone()));
    [storage, removal]
        .into_iter()
        .flatten()
        .reduce(|best, mark| if mark.0 > best.0 { mark } else { best })
}

/// Merges the account's answer into this Mac's storages without ever going back or losing one.
///
/// A lower revision, and another content for the revision held, are refused, whether the id is a storage or a
/// removal; an item that does not open never replaces a copy; a storage the account does not list stays; only an
/// authenticated removal drops one, and only a newer live item takes a removed id back.
pub fn merge(held: Vec<Storage>, removed: Vec<Removal>, offered: &[Offer]) -> Merged {
    let mut storages = held;
    let mut removals = removed;
    let mut notices = Vec::new();
    for offer in offered {
        if let Some((revision, hash)) = mark(&storages, &removals, offer.id) {
            if offer.revision < revision {
                notices.push(Notice::OldData {
                    id: offer.id,
                    served: offer.revision,
                });
                continue;
            }
            if offer.revision == revision {
                if offer.hash != hash {
                    notices.push(Notice::ConflictingData { id: offer.id });
                }
                continue;
            }
        }
        let at = storages.iter().position(|storage| storage.id == offer.id);
        match (&offer.body, at) {
            (Body::Unreadable, _) => notices.push(Notice::Unreadable { id: offer.id }),
            (Body::Removed, at) => {
                if let Some(at) = at {
                    storages.remove(at);
                }
                removals.retain(|removal| removal.id != offer.id);
                removals.push(Removal {
                    id: offer.id,
                    revision: offer.revision,
                    hash: offer.hash.clone(),
                });
            }
            (
                Body::Storage {
                    connection,
                    recovery,
                },
                Some(at),
            ) => {
                let storage = &mut storages[at];
                storage.connection = connection.clone();
                // The words of a storage are never dropped because an item carries none.
                if let Some(words) = recovery {
                    storage.replace_words(words.clone());
                }
                storage.revision = offer.revision;
                storage.hash = offer.hash.clone();
                removals.retain(|removal| removal.id != offer.id);
            }
            (
                Body::Storage {
                    connection,
                    recovery,
                },
                None,
            ) => {
                // Newer than the removal: the owner may have added the storage again on another Mac.
                removals.retain(|removal| removal.id != offer.id);
                storages.push(Storage {
                    id: offer.id,
                    revision: offer.revision,
                    hash: offer.hash.clone(),
                    connection: connection.clone(),
                    recovery: recovery.clone(),
                    former_words: Vec::new(),
                });
            }
        }
    }
    // A mark that its storage has caught up with is behind it and holds nothing more.
    removals.retain(|removal| {
        !storages
            .iter()
            .any(|storage| storage.id == removal.id && storage.revision >= removal.revision)
    });
    for storage in &storages {
        if !offered.iter().any(|offer| offer.id == storage.id) {
            notices.push(Notice::MissingFromAccount { id: storage.id });
        }
    }
    Merged {
        storages,
        removed: removals,
        notices,
    }
}

/// The revision this Mac's copy of `id` is stored under: above its mark, and above `served`, what the account holds of it.
pub fn next_revision(storages: &[Storage], removed: &[Removal], id: Uuid, served: u64) -> u64 {
    mark(storages, removed, id)
        .map_or(0, |(revision, _)| revision)
        .max(served)
        .saturating_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Uuid = Uuid::from_bytes([0xa1; 16]);
    const B: Uuid = Uuid::from_bytes([0xb2; 16]);

    /// A connection to `bucket` at a fixed address.
    fn connection(bucket: &str) -> Connection {
        Connection {
            address: "http://s3.example".into(),
            bucket: bucket.into(),
            access_key_id: "id".into(),
            secret_key: "secret".into(),
            region: "garage".into(),
        }
    }

    /// A storage this Mac accepted at `revision`, whose hash is the one of `"sealed-<revision>"`.
    fn held(id: Uuid, revision: u64) -> Storage {
        Storage {
            id,
            revision,
            hash: content_hash(format!("sealed-{revision}").as_bytes()),
            recovery: Some("words".into()),
            ..Storage::new(connection("held"))
        }
    }

    /// The mark of a storage removed by a tombstone at `revision`, sealed as `"sealed-<revision>"`.
    fn removal(id: Uuid, revision: u64) -> Removal {
        Removal {
            id,
            revision,
            hash: content_hash(format!("sealed-{revision}").as_bytes()),
        }
    }

    /// An item the account serves for `id` at `revision`, sealed as `"sealed-<revision>"` unless `sealed` says otherwise.
    fn offer(id: Uuid, revision: u64, sealed: Option<&str>, body: Body) -> Offer {
        let sealed = sealed.map_or_else(|| format!("sealed-{revision}"), str::to_string);
        Offer {
            id,
            revision,
            hash: content_hash(sealed.as_bytes()),
            body,
        }
    }

    /// A storage item pointing at `bucket`, carrying words of its own.
    fn storage_body(bucket: &str) -> Body {
        Body::Storage {
            connection: connection(bucket),
            recovery: Some("served words".into()),
        }
    }

    #[test]
    fn a_version_2_item_round_trips() {
        let item = Item {
            server: None,
            account: Some(Account {
                server: "https://api.example".into(),
                email: "me@example.com".into(),
                account_id: "11111111-2222-4333-8444-555555555555".into(),
                token: Some("token".into()),
                ak: "ab".repeat(32),
                words: "w ".repeat(24).trim().into(),
                has_password: true,
                google_connected: false,
                github_connected: false,
            }),
            storages: vec![Storage {
                former_words: vec!["older words".into()],
                ..held(A, 3)
            }],
            removed: vec![removal(B, 4)],
        };
        let json = item.to_json().unwrap();
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(
            value["account"]["accountId"],
            "11111111-2222-4333-8444-555555555555"
        );
        assert_eq!(value["storages"][0]["formerWords"][0], "older words");
        assert_eq!(value["storages"][0]["connection"]["bucket"], "held");
        assert_eq!(value["removed"][0]["id"], B.to_string());
        assert_eq!(value["removed"][0]["revision"], 4);

        let back = Item::parse(&json).unwrap();
        assert_eq!(back.to_json().unwrap(), json);
        let account = back.account.unwrap();
        assert_eq!(
            (account.email.as_str(), account.ak.len()),
            ("me@example.com", 64)
        );
        assert_eq!(back.storages[0].revision, 3);
        assert_eq!(back.storages[0].former_words, ["older words"]);
        assert_eq!(back.removed.len(), 1);
        assert_eq!(back.removed[0].hash, content_hash(b"sealed-4"));
    }

    #[test]
    fn a_version_2_item_without_the_removed_field_reads_and_writes_without_it() {
        let item = Item::parse(r#"{"version":2,"storages":[]}"#).unwrap();
        assert!(item.removed.is_empty());
        let value: Value = serde_json::from_str(&item.to_json().unwrap()).unwrap();
        assert!(value.get("removed").is_none());
    }

    #[test]
    fn an_account_written_before_github_reads_and_writes_without_its_flag() {
        let item = Item::parse(
            r#"{"version":2,"account":{"server":"https://api.example","email":"me@example.com","accountId":"11111111-2222-4333-8444-555555555555","ak":"ab","words":"w","googleConnected":true},"storages":[]}"#,
        )
        .unwrap();
        let account = item.account.as_ref().unwrap();
        assert!(account.google_connected && !account.github_connected);
        let value: Value = serde_json::from_str(&item.to_json().unwrap()).unwrap();
        assert!(value["account"].get("githubConnected").is_none());
        assert_eq!(value["account"]["googleConnected"], true);
    }

    #[test]
    fn a_version_2_item_without_an_account_or_former_words_writes_neither() {
        let item = Item {
            server: None,
            account: None,
            storages: vec![held(A, 1)],
            removed: Vec::new(),
        };
        let value: Value = serde_json::from_str(&item.to_json().unwrap()).unwrap();
        assert!(value.get("account").is_none());
        assert!(value["storages"][0].get("formerWords").is_none());
    }

    #[test]
    fn an_unknown_version_is_an_error_and_not_a_guess() {
        for version in [0, 1, 3, 99] {
            let json = format!(r#"{{"version":{version},"storages":[]}}"#);
            assert_eq!(
                Item::parse(&json).err(),
                Some(ItemError::Unsupported(version))
            );
        }
        assert!(matches!(
            Item::parse(r#"{"version":"2","storages":[]}"#),
            Err(ItemError::Malformed(_))
        ));
        assert!(matches!(
            Item::parse("nonsense"),
            Err(ItemError::Malformed(_))
        ));
    }

    #[test]
    fn an_item_without_a_version_is_not_read() {
        let json = r#"{"address":"http://s3.example","bucket":"shelf","accessKeyId":"id","secretKey":"secret","region":"garage","recovery":"one two"}"#;
        assert!(matches!(Item::parse(json), Err(ItemError::Malformed(_))));
    }

    #[test]
    fn two_spellings_of_one_id_are_one_storage() {
        let json = r#"{"version":2,"storages":[{"id":"AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA","revision":1,"hash":"h","connection":{"address":"a","bucket":"b","accessKeyId":"i","secretKey":"s","region":"r"}}],"removed":[{"id":"bbbbbbbbbbbb4bbb8bbbbbbbbbbbbbbb","revision":2,"hash":"h"}]}"#;
        let item = Item::parse(json).unwrap();
        let canonical = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
        assert_eq!(item.storages[0].id, canonical);
        let written: Value = serde_json::from_str(&item.to_json().unwrap()).unwrap();
        assert_eq!(
            written["storages"][0]["id"],
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        );
        assert_eq!(
            written["removed"][0]["id"],
            "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
        );

        let served = offer(canonical, 2, None, storage_body("served"));
        let merged = merge(item.storages, item.removed, &[served]);
        assert_eq!(merged.storages.len(), 1);
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn an_id_that_is_not_a_uuid_is_malformed() {
        let json = r#"{"version":2,"storages":[{"id":"not-an-id","revision":1,"hash":"h","connection":{"address":"a","bucket":"b","accessKeyId":"i","secretKey":"s","region":"r"}}]}"#;
        assert!(matches!(Item::parse(json), Err(ItemError::Malformed(_))));
    }

    #[test]
    fn the_hash_detects_a_changed_content() {
        let first = content_hash(b"sealed item");
        assert_eq!(first, content_hash(b"sealed item"));
        assert_ne!(first, content_hash(b"sealed itel"));
        assert_ne!(first, content_hash(b"sealed item "));
        assert_eq!(first.len(), 64);
        assert_eq!(
            content_hash(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn new_ids_are_distinct_version_4_uuids() {
        let (first, second) = (new_id(), new_id());
        assert_ne!(first, second);
        assert_eq!(first.get_version_num(), 4);
    }

    #[test]
    fn a_newer_revision_is_accepted() {
        let served = offer(A, 5, None, storage_body("served"));
        let merged = merge(vec![held(A, 4)], vec![], &[served]);
        let storage = &merged.storages[0];
        assert_eq!(storage.connection.bucket, "served");
        assert_eq!(storage.recovery.as_deref(), Some("served words"));
        assert_eq!(storage.revision, 5);
        assert_eq!(storage.hash, content_hash(b"sealed-5"));
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn a_storage_new_to_this_mac_is_added() {
        let merged = merge(vec![], vec![], &[offer(A, 2, None, storage_body("served"))]);
        let storage = &merged.storages[0];
        assert_eq!((storage.id, storage.revision), (A, 2));
        assert_eq!(storage.hash, content_hash(b"sealed-2"));
        assert!(storage.connection == connection("served"));
        assert_eq!(storage.recovery.as_deref(), Some("served words"));
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn old_version_served_is_refused_and_warned_about() {
        let served = offer(A, 3, None, storage_body("served"));
        let merged = merge(vec![held(A, 5)], vec![], &[served]);
        assert_eq!(merged.storages[0].revision, 5);
        assert_eq!(merged.storages[0].connection.bucket, "held");
        assert_eq!(merged.notices, [Notice::OldData { id: A, served: 3 }]);
    }

    #[test]
    fn two_contents_for_one_version_keep_this_macs_copy_and_warn() {
        let served = offer(A, 5, Some("another sealed item"), storage_body("served"));
        let merged = merge(vec![held(A, 5)], vec![], &[served]);
        assert_eq!(merged.storages[0].connection.bucket, "held");
        assert_eq!(merged.storages[0].hash, content_hash(b"sealed-5"));
        assert_eq!(merged.notices, [Notice::ConflictingData { id: A }]);
    }

    #[test]
    fn the_same_content_for_the_same_version_changes_nothing_and_says_nothing() {
        let served = offer(A, 5, None, storage_body("served"));
        let merged = merge(vec![held(A, 5)], vec![], &[served]);
        assert_eq!(merged.storages[0].connection.bucket, "held");
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn an_item_that_does_not_decrypt_never_replaces_the_cached_copy() {
        let served = offer(A, 9, None, Body::Unreadable);
        let merged = merge(vec![held(A, 5)], vec![], &[served]);
        let storage = &merged.storages[0];
        assert_eq!(
            (storage.revision, storage.connection.bucket.as_str()),
            (5, "held")
        );
        assert_eq!(storage.hash, content_hash(b"sealed-5"));
        assert_eq!(merged.notices, [Notice::Unreadable { id: A }]);
    }

    #[test]
    fn an_unreadable_item_for_an_unknown_storage_adds_nothing() {
        let merged = merge(vec![], vec![], &[offer(A, 1, None, Body::Unreadable)]);
        assert!(merged.storages.is_empty());
        assert_eq!(merged.notices, [Notice::Unreadable { id: A }]);
    }

    #[test]
    fn a_storage_missing_without_a_removal_is_kept_and_reported() {
        let merged = merge(
            vec![held(A, 5), held(B, 2)],
            vec![],
            &[offer(B, 2, None, storage_body("served"))],
        );
        let ids: Vec<_> = merged.storages.iter().map(|storage| storage.id).collect();
        assert_eq!(ids, [A, B]);
        assert_eq!(merged.notices, [Notice::MissingFromAccount { id: A }]);
    }

    #[test]
    fn an_empty_answer_never_empties_this_mac() {
        let merged = merge(vec![held(A, 5), held(B, 2)], vec![], &[]);
        assert_eq!(merged.storages.len(), 2);
        assert_eq!(merged.notices.len(), 2);
    }

    #[test]
    fn an_authenticated_removal_drops_the_storage() {
        let merged = merge(
            vec![held(A, 5), held(B, 2)],
            vec![],
            &[
                offer(A, 6, None, Body::Removed),
                offer(B, 2, None, storage_body("served")),
            ],
        );
        let ids: Vec<_> = merged.storages.iter().map(|storage| storage.id).collect();
        assert_eq!(ids, [B]);
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn a_removal_older_than_the_copy_is_refused() {
        let merged = merge(
            vec![held(A, 5)],
            vec![],
            &[offer(A, 4, None, Body::Removed)],
        );
        assert_eq!(merged.storages.len(), 1);
        assert_eq!(merged.notices, [Notice::OldData { id: A, served: 4 }]);
    }

    #[test]
    fn a_storage_without_words_in_the_item_keeps_the_words_on_this_mac() {
        let served = Body::Storage {
            connection: connection("served"),
            recovery: None,
        };
        let merged = merge(vec![held(A, 4)], vec![], &[offer(A, 5, None, served)]);
        assert_eq!(merged.storages[0].recovery.as_deref(), Some("words"));
    }

    #[test]
    fn two_items_for_one_storage_in_one_answer_cannot_both_win() {
        let merged = merge(
            vec![held(A, 1)],
            vec![],
            &[
                offer(A, 5, None, storage_body("first")),
                offer(A, 5, Some("another"), storage_body("second")),
            ],
        );
        assert_eq!(merged.storages[0].connection.bucket, "first");
        assert_eq!(merged.notices, [Notice::ConflictingData { id: A }]);
    }

    #[test]
    fn an_applied_removal_leaves_its_mark_behind() {
        let merged = merge(
            vec![held(A, 5)],
            vec![],
            &[offer(A, 6, None, Body::Removed)],
        );
        assert!(merged.storages.is_empty());
        assert_eq!(merged.removed.len(), 1);
        assert_eq!(merged.removed[0].id, A);
        assert_eq!(merged.removed[0].revision, 6);
        assert_eq!(merged.removed[0].hash, content_hash(b"sealed-6"));
    }

    #[test]
    fn after_a_removal_an_older_live_copy_is_refused() {
        let first = merge(
            vec![held(A, 5)],
            vec![],
            &[offer(A, 6, None, Body::Removed)],
        );
        let replay = merge(
            first.storages,
            first.removed,
            &[offer(A, 5, None, storage_body("served"))],
        );
        assert!(replay.storages.is_empty());
        assert_eq!(replay.removed.len(), 1);
        assert_eq!(replay.notices, [Notice::OldData { id: A, served: 5 }]);
    }

    #[test]
    fn after_a_removal_another_content_for_its_revision_is_refused() {
        let served = offer(A, 6, Some("another sealed item"), storage_body("served"));
        let merged = merge(vec![], vec![removal(A, 6)], &[served]);
        assert!(merged.storages.is_empty());
        assert_eq!(merged.notices, [Notice::ConflictingData { id: A }]);
    }

    #[test]
    fn the_same_removal_served_again_changes_nothing() {
        let merged = merge(
            vec![],
            vec![removal(A, 6)],
            &[offer(A, 6, None, Body::Removed)],
        );
        assert_eq!(merged.removed.len(), 1);
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn a_newer_live_item_takes_a_removed_storage_back_and_drops_the_mark() {
        let merged = merge(
            vec![],
            vec![removal(A, 6)],
            &[offer(A, 7, None, storage_body("again"))],
        );
        assert_eq!(merged.storages[0].connection.bucket, "again");
        assert_eq!(merged.storages[0].revision, 7);
        assert!(merged.removed.is_empty());
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn a_newer_removal_raises_the_mark() {
        let merged = merge(
            vec![],
            vec![removal(A, 6)],
            &[offer(A, 8, None, Body::Removed)],
        );
        assert_eq!(merged.removed.len(), 1);
        assert_eq!(merged.removed[0].revision, 8);
    }

    #[test]
    fn a_removal_of_a_storage_this_mac_never_had_is_remembered() {
        let merged = merge(vec![], vec![], &[offer(A, 6, None, Body::Removed)]);
        assert_eq!(merged.removed[0].revision, 6);
        let replay = merge(
            merged.storages,
            merged.removed,
            &[offer(A, 5, None, storage_body("old"))],
        );
        assert!(replay.storages.is_empty());
    }

    #[test]
    fn a_removal_that_does_not_decrypt_keeps_the_storage_and_leaves_no_mark() {
        let merged = merge(
            vec![held(A, 5)],
            vec![],
            &[offer(A, 6, None, Body::Unreadable)],
        );
        assert_eq!(merged.storages.len(), 1);
        assert!(merged.removed.is_empty());
        assert_eq!(merged.notices, [Notice::Unreadable { id: A }]);
    }

    #[test]
    fn a_removed_storage_is_not_reported_missing() {
        let merged = merge(vec![], vec![removal(A, 6)], &[]);
        assert!(merged.notices.is_empty());
        assert_eq!(merged.removed.len(), 1);
    }

    #[test]
    fn an_old_removal_mark_does_not_lower_the_bar_of_a_settled_storage() {
        let cases = [
            (
                offer(A, 7, None, Body::Removed),
                Notice::OldData { id: A, served: 7 },
            ),
            (
                offer(A, 7, None, storage_body("served")),
                Notice::OldData { id: A, served: 7 },
            ),
            (
                offer(A, 9, Some("another sealed item"), storage_body("served")),
                Notice::ConflictingData { id: A },
            ),
        ];
        for (served, notice) in cases {
            let merged = merge(vec![held(A, 9)], vec![removal(A, 6)], &[served]);
            assert_eq!(merged.storages.len(), 1);
            assert_eq!(merged.storages[0].revision, 9);
            assert_eq!(merged.storages[0].connection.bucket, "held");
            assert_eq!(merged.notices, [notice]);
            assert!(
                merged.removed.is_empty(),
                "the mark behind a settled storage goes"
            );
        }
    }

    #[test]
    fn a_settled_storage_at_the_mark_keeps_its_own_hash_for_the_comparison() {
        let mut settled = held(A, 6);
        settled.hash = content_hash(b"its own item");
        let served = offer(A, 6, Some("its own item"), storage_body("served"));
        let merged = merge(vec![settled], vec![removal(A, 6)], &[served]);
        assert!(merged.notices.is_empty());
    }

    #[test]
    fn a_mark_above_its_storage_is_kept_and_only_one_behind_it_goes() {
        let above = merge(vec![held(A, 5)], vec![removal(A, 9)], &[]);
        assert_eq!(above.removed.len(), 1);
        assert_eq!(above.storages[0].revision, 5);
        let behind = merge(vec![held(A, 9)], vec![removal(A, 9)], &[]);
        assert!(behind.removed.is_empty());
    }

    /// The highest revision this Mac has authenticated, over its storages and its removals.
    fn bar(storages: &[Storage], removed: &[Removal]) -> u64 {
        storages
            .iter()
            .map(|storage| storage.revision)
            .chain(removed.iter().map(|removal| removal.revision))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn every_short_answer_against_every_record_keeps_the_bar_and_loses_no_storage() {
        let hashes = ["x", "y"];
        // What this Mac may hold of `A`: its storage or nothing, and a removal mark or none.
        let mut owns = vec![None];
        let mut marks = vec![None];
        for revision in [1, 2] {
            for hash in hashes {
                owns.push(Some((revision, hash)));
                marks.push(Some((revision, hash)));
            }
        }
        // What the account may answer: any revision, hash and kind of item.
        let mut answers: Vec<(u64, &str, u8)> = vec![];
        for revision in [1, 2, 3] {
            for hash in hashes {
                for kind in 0..3 {
                    answers.push((revision, hash, kind));
                }
            }
        }
        let body = |kind: u8| match kind {
            0 => storage_body("another"),
            1 => Body::Removed,
            _ => Body::Unreadable,
        };

        let mut merges = 0;
        for own in &owns {
            for mark in &marks {
                let kept: Vec<Storage> = own
                    .iter()
                    .map(|&(revision, hash)| Storage {
                        hash: hash.into(),
                        ..held(A, revision)
                    })
                    .collect();
                let removed: Vec<Removal> = mark
                    .iter()
                    .map(|&(revision, hash)| Removal {
                        id: A,
                        revision,
                        hash: hash.into(),
                    })
                    .collect();
                let before = bar(&kept, &removed);
                let at_bar: Vec<&str> = kept
                    .iter()
                    .filter(|storage| storage.revision == before)
                    .map(|storage| storage.hash.as_str())
                    .chain(
                        removed
                            .iter()
                            .filter(|removal| removal.revision == before)
                            .map(|removal| removal.hash.as_str()),
                    )
                    .collect();
                for first in &answers {
                    for second in &answers {
                        for third in &answers {
                            let served: Vec<Offer> = [first, second, third]
                                .iter()
                                .map(|&&(revision, hash, kind)| Offer {
                                    id: A,
                                    revision,
                                    hash: hash.into(),
                                    body: body(kind),
                                })
                                .collect();
                            let merged = merge(kept.clone(), removed.clone(), &served);
                            merges += 1;

                            assert!(
                                bar(&merged.storages, &merged.removed) >= before,
                                "the bar went down"
                            );
                            let refusable = served.iter().all(|offer| {
                                offer.revision < before
                                    || (offer.revision == before
                                        && !at_bar.contains(&offer.hash.as_str()))
                            });
                            if refusable && let Some(own) = kept.first() {
                                assert_eq!(
                                    merged.storages.len(),
                                    1,
                                    "an old answer lost the storage"
                                );
                                assert_eq!(
                                    serde_json::to_string(&merged.storages[0]).unwrap(),
                                    serde_json::to_string(own).unwrap(),
                                    "an old answer changed the storage"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(merges > 100_000);
    }

    #[test]
    fn a_copy_is_stored_above_everything_this_mac_has_and_above_what_is_served() {
        assert_eq!(next_revision(&[], &[], A, 0), 1);
        assert_eq!(next_revision(&[held(A, 7)], &[], A, 3), 8);
        assert_eq!(next_revision(&[held(A, 3)], &[], A, 7), 8);
        assert_eq!(next_revision(&[held(A, 5)], &[], A, 5), 6);
        assert_eq!(next_revision(&[held(A, 2)], &[removal(A, 9)], A, 3), 10);
        assert_eq!(next_revision(&[], &[removal(A, 9)], A, 0), 10);
        // What was seen of another storage says nothing about this one.
        assert_eq!(next_revision(&[held(B, 7)], &[removal(B, 9)], A, 3), 4);
        assert_eq!(next_revision(&[held(A, u64::MAX)], &[], A, 1), u64::MAX);
    }

    #[test]
    fn words_that_are_replaced_are_kept_once_and_the_same_words_replace_nothing() {
        let mut storage = held(A, 1);
        storage.replace_words("words".into());
        assert!(storage.former_words.is_empty());
        storage.replace_words("second".into());
        storage.replace_words("words".into());
        storage.replace_words("second".into());
        assert_eq!(storage.recovery.as_deref(), Some("second"));
        assert_eq!(storage.former_words, ["words", "second"]);
    }

    #[test]
    fn words_kept_are_written_and_an_item_without_them_is_read() {
        let mut storage = held(A, 1);
        storage.replace_words("second".into());
        let item = Item {
            storages: vec![storage],
            ..Item::default()
        };
        let json = item.to_json().unwrap();
        assert!(json.contains(r#""formerWords":["words"]"#));
        let read = Item::parse(&json).unwrap();
        assert_eq!(read.storages[0].former_words, ["words"]);
        let without = json.replace(r#","formerWords":["words"]"#, "");
        assert!(
            Item::parse(&without).unwrap().storages[0]
                .former_words
                .is_empty()
        );
    }
}
