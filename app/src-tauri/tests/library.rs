//! The library: listing from manifests, deleting, and checking names against the vault.

mod common;

use rckeep_lib::library::{self, Kind, Manifest};
use serde_json::json;

use common::{S3Harness, files_under, put, ready};

/// A manifest with a fixed upload time.
fn manifest(kind: Kind, size: u64, uploaded: &str) -> Manifest {
    Manifest {
        kind,
        size,
        uploaded: uploaded.to_string(),
        name: String::new(),
        sha256: "ab".repeat(32),
    }
}

#[tokio::test]
async fn archives_are_listed_newest_first_and_data_without_a_manifest_is_hidden() {
    let harness = S3Harness::start(false).await;
    let (_, backend, _) = ready(&harness, "shelf").await;
    let client = backend.engine().await.unwrap().client().clone();
    assert!(backend.list_archives().await.unwrap().is_empty());

    for name in ["oldest", "newest", "middle", "half-uploaded"] {
        put(&backend, name, "a.txt", "data").await;
    }
    library::write(
        &client,
        "oldest",
        &manifest(Kind::Folder, 4, "2026-01-01T00:00:00Z"),
    )
    .await
    .unwrap();
    library::write(
        &client,
        "newest",
        &manifest(Kind::Folder, 9, "2026-03-01T00:00:00Z"),
    )
    .await
    .unwrap();
    library::write(
        &client,
        "middle",
        &manifest(Kind::File, 5, "2026-02-01T00:00:00Z"),
    )
    .await
    .unwrap();

    let listed = backend.list_archives().await.unwrap();
    let names: Vec<_> = listed.iter().map(|archive| archive.name.as_str()).collect();
    assert_eq!(names, ["newest", "middle", "oldest"]);
    let json = serde_json::to_value(&listed[1]).unwrap();
    assert_eq!(
        json,
        json!({ "name": "middle", "kind": "file", "size": 5, "uploaded": "2026-02-01T00:00:00Z" })
    );
}

#[tokio::test]
async fn deleting_removes_the_data_and_the_manifest() {
    let harness = S3Harness::start(false).await;
    let (_, backend, _) = ready(&harness, "shelf").await;
    let client = backend.engine().await.unwrap().client().clone();
    for name in ["keep", "drop"] {
        put(&backend, name, "a.txt", "data").await;
        library::write(
            &client,
            name,
            &manifest(Kind::Folder, 4, "2026-01-01T00:00:00Z"),
        )
        .await
        .unwrap();
    }
    let before = files_under(&harness.create_bucket("shelf")).len();

    backend.delete_archive("drop".into()).await.unwrap();

    let listed = backend.list_archives().await.unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|archive| archive.name.as_str())
            .collect::<Vec<_>>(),
        ["keep"]
    );
    // One data object and one manifest are gone from the bucket, nothing else.
    assert_eq!(
        files_under(&harness.create_bucket("shelf")).len(),
        before - 2
    );
    let vault = client
        .call("operations/list", json!({ "fs": "vault:", "remote": "" }))
        .await
        .unwrap();
    assert!(
        vault["list"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["Name"] != "drop")
    );
    // Deleting what is already gone is not an error; a name that breaks the rule never reaches the bucket.
    backend.delete_archive("drop".into()).await.unwrap();
    assert!(backend.delete_archive("../keep".into()).await.is_err());
}

#[tokio::test]
async fn a_name_is_taken_by_data_a_manifest_or_the_same_name_as_a_zip() {
    let harness = S3Harness::start(false).await;
    let (_, backend, _) = ready(&harness, "shelf").await;
    let client = backend.engine().await.unwrap().client().clone();
    let check = |name: &'static str| {
        let backend = backend.clone();
        async move { backend.check_name(name.into(), false).await.unwrap() }
    };
    assert_eq!(
        (check("free").await.valid, check("free").await.exists),
        (true, false)
    );
    assert!(!check("Not Valid").await.valid);
    assert!(!check("Not Valid").await.exists);

    put(&backend, "data-only", "a.txt", "x").await;
    assert!(check("data-only").await.exists);
    library::write(
        &client,
        "manifest-only",
        &manifest(Kind::File, 1, "2026-01-01T00:00:00Z"),
    )
    .await
    .unwrap();
    assert!(check("manifest-only").await.exists);
    library::write(
        &client,
        "bundle.zip",
        &manifest(Kind::File, 1, "2026-01-01T00:00:00Z"),
    )
    .await
    .unwrap();
    assert!(
        check("bundle").await.exists,
        "the bare name clashes with its zip"
    );
    assert!(check("bundle.zip").await.exists);
}

#[tokio::test(flavor = "multi_thread")]
async fn listing_again_reads_only_the_manifests_that_changed() {
    let harness = S3Harness::start(false).await;
    let (_, backend, _) = ready(&harness, "shelf").await;
    let client = backend.engine().await.unwrap().client().clone();
    for (name, when) in [
        ("one", "2026-01-01T00:00:00Z"),
        ("two", "2026-02-01T00:00:00Z"),
        ("three", "2026-03-01T00:00:00Z"),
    ] {
        library::write(&client, name, &manifest(Kind::Folder, 4, when))
            .await
            .unwrap();
    }
    let reads = || {
        backend
            .manifests
            .reads
            .load(std::sync::atomic::Ordering::SeqCst)
    };

    let first = backend.list_archives().await.unwrap();
    assert_eq!(
        (first.len(), reads()),
        (3, 3),
        "the first listing reads every manifest"
    );

    let second = backend.list_archives().await.unwrap();
    assert_eq!(
        second, first,
        "the same answer as the listing that read everything"
    );
    assert_eq!(reads(), 3, "nothing changed, so nothing was read");

    // Another Mac rewrites one manifest and deletes another.
    library::write(
        &client,
        "two",
        &manifest(Kind::File, 99, "2026-04-01T00:00:00Z"),
    )
    .await
    .unwrap();
    client
        .call(
            "operations/deletefile",
            json!({ "fs": "vault:.rckeep", "remote": "three.json" }),
        )
        .await
        .unwrap();

    let third = backend.list_archives().await.unwrap();
    assert_eq!(reads(), 4, "exactly the rewritten manifest was read");
    let names: Vec<(&str, u64)> = third
        .iter()
        .map(|archive| (archive.name.as_str(), archive.size))
        .collect();
    assert_eq!(
        names,
        [("two", 99), ("one", 4)],
        "the rewrite shows and the deleted archive is gone"
    );

    // This Mac's own delete drops its entry too, and a manifest that comes back is read afresh.
    backend.delete_archive("one".into()).await.unwrap();
    library::write(
        &client,
        "one",
        &manifest(Kind::Folder, 5, "2026-05-01T00:00:00Z"),
    )
    .await
    .unwrap();
    let fourth = backend.list_archives().await.unwrap();
    assert_eq!(reads(), 5);
    assert_eq!(fourth[0].name, "one");
}
