//! Names and records the storage serves: paths that climb out, records that are too large, damaged or of another archive, words.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rckeep_lib::awake::Awake;
use rckeep_lib::keys::RecoveryPhrase;
use rckeep_lib::library::{self, Kind};
use rckeep_lib::rename;
use rckeep_lib::vault;
use serde_json::json;
use tempfile::TempDir;

use crate::common::{S3Harness, backend_logging, files_under, manifest_of, rclone, ready, started};
use crate::support::{
    archived, client_of, damaged, listed, proxied, put_record, put_rename, rename_record, source,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_path_stays_inside_the_file_system_it_is_read_from() {
    let harness = S3Harness::start(false).await;
    let (backend, _, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    let place = outside.path().display();
    let slashed = place.to_string().replace('/', "\\");

    for path in [
        format!("../[:local:{place}]/secret.txt"),
        format!("..\\[:local:{place}]\\secret.txt"),
        format!("..\\[:local:{slashed}]\\secret.txt"),
        format!("%2e%2e/[:local:{place}]/secret.txt"),
        format!("a/../../[:local:{place}]/secret.txt"),
        format!("./../[:local:{place}]/secret.txt"),
    ] {
        let read = client.get_file("vault:.rckeep", &path).await;
        assert!(
            !matches!(&read, Ok(Some(bytes)) if bytes == b"secret"),
            "{path}"
        );
        let read = client.get_range("vault:.rckeep", &path, 0, 5).await;
        assert!(!matches!(&read, Ok(bytes) if bytes == b"secret"), "{path}");
    }
    // Refused, and not read as the file it would be without the part that climbs out.
    client
        .upload_file("vault:.rckeep", "", "x.json", b"a record".to_vec())
        .await
        .unwrap();
    for path in ["../x.json", "./x.json", "/x.json", "a/../x.json", ""] {
        assert!(
            client.get_file("vault:.rckeep", path).await.is_err(),
            "{path}"
        );
        assert!(
            client.get_range("vault:.rckeep", path, 0, 1).await.is_err(),
            "{path}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_is_read_whatever_characters_its_name_holds() {
    let harness = S3Harness::start(false).await;
    let (backend, _, _) = started(&harness).await;
    let client = client_of(&backend).await;
    for name in [
        "plain.json",
        "a b#c?d%e+f&g.txt",
        "[x].txt",
        "%2e%2e",
        "è.txt",
    ] {
        client
            .upload_file("vault:odd", "", name, name.as_bytes().to_vec())
            .await
            .unwrap();
        assert_eq!(
            client.get_file("vault:odd", name).await.unwrap().as_deref(),
            Some(name.as_bytes()),
            "{name}"
        );
        assert_eq!(
            client
                .get_range("vault:", &format!("odd/{name}"), 1, 2)
                .await
                .unwrap(),
            name.as_bytes()[1..=2],
            "{name}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_of_one_archive_under_the_name_of_another_is_no_record_of_it() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    archived(&backend, &log, &source(Kind::File, 1), "alpha").await;
    archived(&backend, &log, &source(Kind::File, 7), "beta").await;
    client
        .call(
            "operations/copyfile",
            json!({ "srcFs": "vault:.rckeep", "srcRemote": "alpha.json", "dstFs": "vault:.rckeep", "dstRemote": "beta.json" }),
        )
        .await
        .unwrap();
    assert_eq!(library::read(&client, "beta").await.unwrap(), None);
    assert_eq!(listed(&backend).await, ["alpha"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_without_the_name_or_the_digest_every_archive_has_is_no_record_and_hides_no_other_archive()
 {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let archive = archived(&backend, &log, &source(Kind::File, 1), "alpha").await;
    for missing in ["name", "sha256"] {
        let mut record = serde_json::to_value(&archive).unwrap();
        record["name"] = json!("beta");
        record.as_object_mut().unwrap().remove(missing);
        put_record(&client, "beta.json", &record).await;
        assert_eq!(
            library::read(&client, "beta").await.unwrap(),
            None,
            "{missing}"
        );
        assert_eq!(listed(&backend).await, ["alpha"], "{missing}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_object_far_larger_than_a_record_is_not_read_as_one_and_hides_no_other_archive() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let archive = archived(&backend, &log, &source(Kind::File, 1), "alpha").await;
    // Whole and valid, only far too long.
    let mut long = serde_json::to_value(manifest_of("beta", Kind::File, 1)).unwrap();
    long["note"] = json!("x".repeat(70_000));
    put_record(&client, "beta.json", &long).await;
    let mut marker = rename_record("alpha", "beta", "forward", &archive);
    marker["note"] = json!("x".repeat(70_000));
    put_rename(&client, &marker).await;

    assert_eq!(
        client.get_file("vault:.rckeep", "beta.json").await.unwrap(),
        None
    );
    assert_eq!(listed(&backend).await, ["alpha"]);
    assert!(rename::list_pending(&client).await.unwrap().is_empty());
    // One of a size no record reaches either, yet under the limit, is read.
    long["note"] = json!("x".repeat(60_000));
    put_record(&client, "beta.json", &long).await;
    assert_eq!(listed(&backend).await, ["alpha", "beta"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn words_are_proven_by_content_they_decrypt_and_never_by_a_listing() {
    let harness = S3Harness::start(false).await;
    let (secrets, _, _) = ready(&harness, "shelf").await;
    let connection = secrets.storage().unwrap().unwrap().connection;
    let bucket = harness.create_bucket("shelf");
    let engine = rckeep_lib::engine::Engine::start(&rclone()).await.unwrap();
    let client = engine.client();
    connection.define_as(client, "store").await.unwrap();
    let words = RecoveryPhrase::generate().unwrap().text().to_string();
    let others = RecoveryPhrase::generate().unwrap().text().to_string();
    vault::define(client, "shelf", &words).await.unwrap();
    let opens = async |words: &str| {
        let answer = vault::candidate_answer(client, &connection, words).await;
        vault::define(client, "shelf", words).await.unwrap();
        let joins = vault::words_open_vault(client, "shelf").await.ok();
        let fits = vault::words_fit(client, "shelf").await.ok();
        (answer, joins, fits)
    };
    let closed = (vault::Answer::Closed, Some(false), Some(false));
    let open = (vault::Answer::Opens, Some(true), Some(true));
    // Neither a proof nor a verdict: rclone does not say why a file could not be read.
    let unproven = (vault::Answer::Unknown, None, None);

    // No check file of these words, and nothing listed under them.
    assert_eq!(opens(&words).await, closed);
    // A record these words made, and no check file.
    let before = files_under(&bucket);
    let manifest = manifest_of("alpha", Kind::File, 1);
    vault::define(client, "shelf", &words).await.unwrap();
    library::write(client, "alpha", &manifest).await.unwrap();
    assert_eq!(opens(&words).await, open);
    assert_eq!(opens(&others).await, closed);

    // The same names, with content that the words do not decrypt.
    let record = files_under(&bucket)
        .into_iter()
        .find(|path| !before.contains(path))
        .unwrap();
    let whole = std::fs::read(&record).unwrap();
    let mut changed = whole.clone();
    *changed.last_mut().unwrap() ^= 0xff;
    for (what, content) in [
        ("changed", changed),
        // A header and nothing after it, which decrypts to nothing under any words.
        ("only a header", whole[..32].to_vec()),
        ("nothing", Vec::new()),
        (
            "no header",
            b"not encrypted at all, and longer than one".to_vec(),
        ),
    ] {
        std::fs::write(&record, content).unwrap();
        assert_eq!(opens(&words).await, unproven, "{what}");
    }
    std::fs::write(&record, whole).unwrap();
    assert_eq!(opens(&words).await, open);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_record_hides_no_other_archive_and_comes_back_when_it_is_whole() {
    let harness = S3Harness::start(false).await;
    let (backend, log, _) = started(&harness).await;
    let client = client_of(&backend).await;
    archived(&backend, &log, &source(Kind::File, 1), "alpha").await;
    let record = damaged(&harness, async {
        library::write(&client, "beta", &manifest_of("beta", Kind::File, 1))
            .await
            .unwrap();
    })
    .await;
    assert_eq!(listed(&backend).await, ["alpha"]);
    let mut bytes = std::fs::read(&record).unwrap();
    *bytes.last_mut().unwrap() ^= 0xff;
    let when = std::fs::metadata(&record).unwrap().modified().unwrap();
    std::fs::write(&record, bytes).unwrap();
    std::fs::File::open(&record)
        .unwrap()
        .set_modified(when)
        .unwrap();
    assert_eq!(listed(&backend).await, ["alpha", "beta"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_with_a_tab_or_a_line_break_is_refused() {
    let harness = S3Harness::start(false).await;
    let (backend, _, _) = started(&harness).await;
    let client = client_of(&backend).await;
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    for part in [".\t.", ".\n.", "\r..", "a\tb", "\t"] {
        let path = format!("{part}/[:local:{}]/secret.txt", outside.path().display());
        assert!(
            client.get_file("vault:.rckeep", &path).await.is_err(),
            "{part:?}"
        );
        assert!(
            client.get_file("vault:.rckeep", part).await.is_err(),
            "{part:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn looking_at_what_is_stored_of_a_folder_makes_no_request_for_each_file() {
    let harness = S3Harness::start(false).await;
    let (backend, log, secrets) = started(&harness).await;
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("item")).unwrap();
    for number in 0..60 {
        std::fs::write(dir.path().join(format!("item/{number}")), "x").unwrap();
    }
    archived(&backend, &log, &dir, "alpha").await;
    let heads: Arc<AtomicUsize> = Arc::default();
    let address = proxied(&harness.address, {
        let heads = heads.clone();
        move |part| {
            let found = part.windows(6).filter(|at| at == b"HEAD /").count();
            heads.fetch_add(found, Ordering::SeqCst);
            Duration::ZERO
        }
    });
    secrets
        .update_storage(|storage| storage.connection.address = address)
        .unwrap();
    let (counted, _) = backend_logging(&secrets, Awake::none(), |_| {});
    let client = client_of(&counted).await;
    let before = heads.load(Ordering::SeqCst);
    let objects = library::objects(&client, "alpha", Kind::Folder)
        .await
        .unwrap();
    assert_eq!(objects.len(), 60);
    let asked = heads.load(Ordering::SeqCst) - before;
    assert!(asked < 5, "{asked} requests for 60 files");
    // The counter counts: asked one by one, every file is a request.
    let each = json!({ "fs": "vault:alpha", "remote": "", "opt": { "recurse": true } });
    client.call("operations/list", each).await.unwrap();
    assert!(heads.load(Ordering::SeqCst) - before >= 60);
}
