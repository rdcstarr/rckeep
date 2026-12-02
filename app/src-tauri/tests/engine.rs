//! The rclone engine: the rcd process and its asynchronous jobs.

mod common;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rckeep_lib::engine::Engine;
use rckeep_lib::engine::jobs::JobOutcome;
use serde_json::json;
use tempfile::TempDir;

use common::{S3Harness, SECRET, rclone};

/// Writes `size` bytes of non-compressible data to `name` in a new temporary directory.
fn source_file(name: &str, size: usize) -> TempDir {
    let dir = TempDir::new().unwrap();
    let data: Vec<u8> = (0..size)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    std::fs::write(dir.path().join(name), data).unwrap();
    dir
}

#[tokio::test]
async fn rcd_starts_and_answers_core_version() {
    let engine = Engine::start(&rclone()).await.unwrap();
    let version = engine
        .client()
        .call("core/version", json!({}))
        .await
        .unwrap();
    assert_eq!(version["version"], "v1.76.0");
}

#[tokio::test]
async fn a_harness_bucket_can_be_created_and_listed_through_the_sidecar() {
    let harness = S3Harness::start(false).await;
    let bucket = harness.create_bucket("shelf");
    std::fs::write(bucket.join("hello.txt"), "hi").unwrap();
    let (_, backend) = common::connected(&harness, "shelf");
    let listed = backend
        .engine()
        .await
        .unwrap()
        .client()
        .call(
            "operations/list",
            json!({ "fs": "store:shelf", "remote": "" }),
        )
        .await
        .unwrap();
    assert_eq!(listed["list"][0]["Name"], "hello.txt");
}

#[tokio::test]
async fn a_copy_job_reports_progress_up_to_one_hundred_percent() {
    let harness = S3Harness::start(false).await;
    let (_, backend) = common::connected(&harness, "shelf");
    let client = backend.engine().await.unwrap().client().clone();
    let source = source_file("big.bin", 3_000_000);
    // Throttled so the job lives long enough to be polled several times.
    client
        .call("core/bwlimit", json!({ "rate": "1M" }))
        .await
        .unwrap();
    let job = client
        .start_job(
            "operations/copyfile",
            json!({
                "srcFs": source.path(),
                "srcRemote": "big.bin",
                "dstFs": "store:shelf",
                "dstRemote": "big.bin",
            }),
        )
        .await
        .unwrap();
    let mut seen = Vec::new();
    let outcome = job.wait(|progress| seen.push(progress)).await.unwrap();
    client
        .call("core/bwlimit", json!({ "rate": "off" }))
        .await
        .unwrap();

    assert!(matches!(outcome, JobOutcome::Done(_)), "{outcome:?}");
    let last = seen.last().unwrap();
    assert_eq!(last.total_bytes, 3_000_000);
    assert_eq!(last.bytes, last.total_bytes);
    assert!(
        seen.len() >= 3,
        "expected several polls, got {}",
        seen.len()
    );
    assert!(
        seen.iter()
            .any(|progress| progress.bytes < progress.total_bytes)
    );
    assert!(seen.windows(2).all(|pair| pair[0].bytes <= pair[1].bytes));
}

#[tokio::test]
async fn a_stopped_job_ends_cancelled() {
    let harness = S3Harness::start(false).await;
    let (_, backend) = common::connected(&harness, "shelf");
    let client = backend.engine().await.unwrap().client().clone();
    let source = source_file("big.bin", 6_000_000);
    client
        .call("core/bwlimit", json!({ "rate": "512k" }))
        .await
        .unwrap();
    let job = client
        .start_job(
            "operations/copyfile",
            json!({
                "srcFs": source.path(),
                "srcRemote": "big.bin",
                "dstFs": "store:shelf",
                "dstRemote": "big.bin",
            }),
        )
        .await
        .unwrap();
    let waiting = tokio::spawn({
        let job = job.clone();
        async move { job.wait(|_| {}).await }
    });
    tokio::time::sleep(Duration::from_millis(700)).await;
    job.stop().await.unwrap();
    let outcome = waiting.await.unwrap().unwrap();
    client
        .call("core/bwlimit", json!({ "rate": "off" }))
        .await
        .unwrap();
    assert_eq!(outcome, JobOutcome::Cancelled);
}

#[tokio::test]
async fn a_failing_job_ends_failed_with_rclones_error() {
    let engine = Engine::start(&rclone()).await.unwrap();
    let job = engine
        .client()
        .start_job(
            "operations/copyfile",
            json!({
                "srcFs": "/nonexistent-rckeep-dir",
                "srcRemote": "x",
                "dstFs": "/tmp",
                "dstRemote": "x",
            }),
        )
        .await
        .unwrap();
    assert!(matches!(
        job.wait(|_| {}).await.unwrap(),
        JobOutcome::Failed(_)
    ));
}

/// Answers everybody who connects to `address` as an rclone with nothing to say, and keeps what it was sent; where that is not a network port there is nothing to take.
fn impostor(address: &str) -> Arc<Mutex<String>> {
    let heard = Arc::new(Mutex::new(String::new()));
    if let Ok(address) = address.parse::<SocketAddr>() {
        let listener = TcpListener::bind(address).unwrap();
        let heard = heard.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 8192];
                let length = stream.read(&mut request).unwrap_or_default();
                heard
                    .lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&request[..length]));
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            }
        });
    }
    heard
}

/// The value of `--rc-addr` among `arguments`, which every account of the machine can read in the process list.
fn control_address<'a>(mut arguments: impl Iterator<Item = &'a str>) -> String {
    arguments.find(|argument| *argument == "--rc-addr").unwrap();
    arguments.next().unwrap().to_string()
}

/// The process of the running `engine` and the address it was told to listen on.
async fn process_and_address(engine: &Engine) -> (String, String) {
    let answer = engine.client().call("core/pid", json!({})).await.unwrap();
    let process = answer["pid"].to_string();
    let listed = Command::new("ps")
        .args(["-ww", "-o", "args=", "-p", &process])
        .output()
        .unwrap();
    let arguments = String::from_utf8(listed.stdout).unwrap();
    let address = control_address(arguments.split_whitespace());
    (process, address)
}

/// The socket behind a control address, in a folder that only this account can enter.
fn private_socket(address: &str) -> PathBuf {
    let socket = address
        .strip_prefix("unix://")
        .unwrap_or_else(|| panic!("{address} can be taken by anybody"));
    let folder = std::fs::symlink_metadata(Path::new(socket).parent().unwrap()).unwrap();
    assert!(folder.is_dir());
    assert_eq!(folder.permissions().mode() & 0o777, 0o700);
    let mine = std::fs::metadata(env!("CARGO_MANIFEST_DIR")).unwrap().uid();
    assert_eq!(folder.uid(), mine);
    socket.into()
}

/// Waits until the process ended.
async fn wait_for_end(process: &str) {
    // One that ended and that nobody has asked about yet is still listed, as a zombie.
    let runs = || {
        let listed = Command::new("ps")
            .args(["-o", "stat=", "-p", process])
            .output();
        let state = String::from_utf8(listed.unwrap().stdout).unwrap();
        !state.trim().is_empty() && !state.trim().starts_with('Z')
    };
    let ended = async {
        while runs() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(5), ended).await;
    assert!(waited.is_ok(), "rclone still runs");
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_can_answer_before_rclone_does() {
    // Stands in for an rclone that is slow to listen: it says what it was told and ends without doing it.
    let folder = TempDir::new().unwrap();
    let text = folder.path().join("text");
    std::fs::write(
        &text,
        "#!/bin/sh\ncd \"${0%/*}\" || exit\nprintf '%s\\n' \"$@\" > told\nmv told arguments\nsleep 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&text, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Copied by a process of its own: what another test starts could hold a file written here open, and a file being written cannot be run.
    let slow = folder.path().join("rclone");
    let copied = Command::new("cp").arg("-p").args([&text, &slow]).status();
    assert!(copied.unwrap().success());
    let starting = tokio::spawn({
        let slow = slow.clone();
        async move { Engine::start(&slow).await }
    });
    let told = async {
        loop {
            match std::fs::read_to_string(folder.path().join("arguments")) {
                Ok(arguments) => break arguments,
                Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
    };
    let arguments = tokio::time::timeout(Duration::from_secs(5), told)
        .await
        .unwrap();
    let address = control_address(arguments.lines());
    let heard = impostor(&address);

    let started = starting.await.unwrap();
    if let Ok(engine) = &started {
        let keys = [("secret_access_key", SECRET.to_string())];
        let _ = engine.client().create_remote("store", "s3", &keys).await;
    }
    assert!(!heard.lock().unwrap().contains(SECRET));
    // Told at once, not after the time an rclone has to answer in.
    let told = started.err().map(|error| error.to_string());
    assert!(told.is_some_and(|told| told.contains("rclone exited with")));
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_can_answer_once_rclone_is_gone() {
    let engine = Engine::start(&rclone()).await.unwrap();
    let (process, address) = process_and_address(&engine).await;
    let killed = Command::new("kill").args(["-9", &process]).status();
    assert!(killed.unwrap().success());
    while engine.client().call("core/pid", json!({})).await.is_ok() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let heard = impostor(&address);

    let answer = engine.client().obscure(SECRET).await;
    assert!(!heard.lock().unwrap().contains(SECRET));
    assert!(answer.is_err());
    // Whoever waits for rclone to end still finds no way in.
    private_socket(&address);
}

#[tokio::test]
async fn every_start_has_a_private_folder_of_its_own_until_it_ends() {
    let first = Engine::start(&rclone()).await.unwrap();
    let second = Engine::start(&rclone()).await.unwrap();
    let (one, address) = process_and_address(&first).await;
    let here = private_socket(&address);
    let (other, address) = process_and_address(&second).await;
    let there = private_socket(&address);
    assert!(here.exists() && there.exists());
    assert_ne!(here.parent(), there.parent());

    // A Mac's temp folder takes 49 bytes of the 103 that the path of a socket can have there.
    let room = 103 - 49;
    let temp = std::env::temp_dir().join("");
    let below = here.strip_prefix(&temp).unwrap();
    assert!(below.as_os_str().len() <= room, "{below:?}");

    drop(first);
    assert!(!here.parent().unwrap().exists());
    wait_for_end(&one).await;
    // The app ends without destructors, so `shutdown` does the same.
    second.shutdown();
    assert!(!there.parent().unwrap().exists());
    wait_for_end(&other).await;
}
