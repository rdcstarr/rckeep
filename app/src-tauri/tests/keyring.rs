//! The Keychain item against the real platform store (the kernel keyring on Linux), under a throwaway name.

use keyring::Entry;
use rckeep_lib::connection::Connection;
use rckeep_lib::secrets::Secrets;
use rckeep_lib::storages::{Item, Storage};

#[test]
fn the_item_round_trips_through_the_platform_store() {
    let account = format!("test-{}", std::process::id());
    let entry = Entry::new("Rckeep-test", &account).unwrap();
    let secrets = Secrets::with_entry(Entry::new("Rckeep-test", &account).unwrap());
    assert!(secrets.load().unwrap().is_none());

    let storage = Storage {
        recovery: Some(vec!["abandon"; 24].join(" ")),
        ..Storage::new(Connection {
            address: "http://s3.example".into(),
            bucket: "shelf".into(),
            access_key_id: "id".into(),
            secret_key: "secret".into(),
            region: "garage".into(),
        })
    };
    secrets
        .save(&Item {
            storages: vec![storage],
            ..Item::default()
        })
        .unwrap();
    let loaded = secrets.storage().unwrap().unwrap();
    assert_eq!(loaded.connection.secret_key, "secret");
    assert_eq!(loaded.recovery.unwrap().split(' ').count(), 24);
    entry.delete_credential().unwrap();
}
