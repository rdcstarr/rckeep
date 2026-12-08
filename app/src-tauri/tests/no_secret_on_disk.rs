//! The whole connect-create-upload flow writes no rclone config file and no secret to disk.
//!
//! This is the only test of its binary, because it points `HOME` at a temporary directory for the
//! whole process, and the environment is shared between the threads of a test run.

mod common;

use rckeep_lib::vault::Stage;
use serde_json::json;
use tempfile::TempDir;

use common::{S3Harness, SECRET, files_under, ready};

#[tokio::test]
async fn no_rclone_config_and_no_secret_reach_the_disk() {
    let home = TempDir::new().unwrap();
    // SAFETY: nothing else runs in this process yet, and the only thread reading the environment is this one.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::remove_var("XDG_CONFIG_HOME");
        std::env::remove_var("XDG_CACHE_HOME");
    }

    let harness = S3Harness::start(false).await;
    let (secrets, backend, words) = ready(&harness, "shelf").await;
    assert_eq!(backend.stage().await.unwrap(), Stage::Ready);
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.txt"), "content").unwrap();
    let client = backend.engine().await.unwrap().client().clone();
    client
        .call(
            "operations/copyfile",
            json!({ "srcFs": source.path(), "srcRemote": "a.txt", "dstFs": "vault:x", "dstRemote": "a.txt" }),
        )
        .await
        .unwrap();
    backend
        .cryptcheck(
            source.path(),
            "x",
            rckeep_lib::library::Kind::Folder,
            |_| {},
        )
        .await
        .unwrap();

    // rclone never created its config directory, nor anything else, under HOME.
    let created: Vec<_> = std::fs::read_dir(home.path()).unwrap().collect();
    assert!(created.is_empty(), "{created:?}");

    // Neither the secret key nor the recovery words sit in any file of the bucket or under HOME.
    let needles = [
        SECRET.to_string(),
        words.join(" "),
        words[0].clone() + " " + &words[1],
    ];
    for file in files_under(&harness.create_bucket("shelf"))
        .into_iter()
        .chain(files_under(home.path()))
    {
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        assert!(
            needles.iter().all(|needle| !text.contains(needle)),
            "{file:?}"
        );
    }
    // The only place the secret lives is the Keychain item.
    assert_eq!(
        secrets.storage().unwrap().unwrap().connection.secret_key,
        SECRET
    );
}
