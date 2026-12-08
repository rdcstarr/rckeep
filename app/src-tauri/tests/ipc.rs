//! Every command driven through Tauri's IPC layer with the payloads `src/lib/api.ts` sends.
//!
//! The mock runtime has no window or webview content, but the invoke handler, argument
//! deserialisation by camelCase name, the managed `Backend`, serialisation of the responses and the
//! `transfer://progress` event bus are the real ones.

mod common;

/// The account's stand-in service and the contract files it answers by, as the account tests use them.
#[allow(dead_code)]
mod account {
    use crate::common;
    #[path = "contract.rs"]
    pub mod contract;
    #[path = "fake.rs"]
    pub mod fake;
    #[path = "harness.rs"]
    pub mod harness;
    #[path = "mock.rs"]
    pub mod mock;
}

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rckeep_lib::awake::Awake;
use rckeep_lib::clipboard::SecretClipboard;
use rckeep_lib::keys::RecoveryPhrase;
use rckeep_lib::secrets::Secrets;
use rckeep_lib::transfers::{
    Step, TRANSFER_CLEARED_EVENT, TRANSFER_EVENT, TransferKind, TransferProgress,
};
use rckeep_lib::{new_backend, with_commands};
use serde_json::{Value, json};
use tauri::test::{INVOKE_KEY, MockRuntime, mock_builder, mock_context, noop_assets};
use tauri::webview::InvokeRequest;
use tauri::{App, Listener, Manager, WebviewWindow, WebviewWindowBuilder};
use tempfile::TempDir;

use account::fake::Fake;
use account::harness::{EMAIL, Mac, Owner};
use common::{RawKeychain, S3Harness, SECRET, mock_secrets, rclone};

/// An app on the mock runtime with the real commands and a backend over the given Keychain item.
struct Ipc {
    _app: App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
    events: Arc<Mutex<Vec<Value>>>,
    /// What the account emitted, by event name.
    account_events: Arc<Mutex<Vec<(String, Value)>>>,
    preview_root: TempDir,
}

impl Ipc {
    /// Builds the app, manages the backend and starts recording transfer events.
    fn new(secrets: &Secrets) -> Self {
        Self::configured(secrets, |backend| backend)
    }

    /// Like `new`, with the backend changed by `configure` before it is managed.
    fn configured(
        secrets: &Secrets,
        configure: impl FnOnce(rckeep_lib::backend::Backend) -> rckeep_lib::backend::Backend,
    ) -> Self {
        let app = with_commands(mock_builder())
            .build(mock_context(noop_assets()))
            .unwrap();
        let preview_root = TempDir::new().unwrap();
        app.manage(configure(
            new_backend(app.handle(), rclone(), secrets.clone(), Awake::none())
                .with_preview_root(preview_root.path().join("preview")),
        ));
        app.manage(SecretClipboard::system(app.handle()));
        let window = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let events: Arc<Mutex<Vec<Value>>> = Arc::default();
        let sink = events.clone();
        app.listen(TRANSFER_EVENT, move |event| {
            sink.lock()
                .unwrap()
                .push(serde_json::from_str(event.payload()).unwrap());
        });
        let account_events: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        for name in [
            rckeep_lib::account::ACCOUNT_EVENT,
            rckeep_lib::account::APPROVALS_EVENT,
            rckeep_lib::account::OAUTH_EVENT,
        ] {
            let sink = account_events.clone();
            app.listen(name, move |event| {
                sink.lock().unwrap().push((
                    name.to_string(),
                    serde_json::from_str(event.payload()).unwrap(),
                ));
            });
        }
        Self {
            _app: app,
            window,
            events,
            account_events,
            preview_root,
        }
    }

    /// Invokes `cmd` with `payload` as the frontend does and returns what resolves or rejects.
    async fn call(&self, cmd: &str, payload: Value) -> Result<Value, Value> {
        let window = self.window.clone();
        let request = InvokeRequest {
            cmd: cmd.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(any(windows, target_os = "android")) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(payload),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        };
        tokio::task::spawn_blocking(move || {
            tauri::test::get_ipc_response(&window, request)
                .map(|body| body.deserialize::<Value>().unwrap())
        })
        .await
        .unwrap()
    }

    /// Tests and then saves a connection over IPC, answering as the single command once did.
    async fn connect(&self, input: Value) -> Result<Value, Value> {
        let tested = self.call("test_connection", input.clone()).await?;
        if tested["ok"] != json!(true) {
            return Ok(tested);
        }
        let stage = self.call("save_connection", input).await?;
        Ok(json!({ "ok": true, "stage": stage }))
    }

    /// Waits for the transfer `id` to end and returns its events, last one being the closing one.
    async fn transfer(&self, id: &Value) -> Vec<Value> {
        for _ in 0..600 {
            let mine: Vec<Value> = self
                .events
                .lock()
                .unwrap()
                .iter()
                .filter(|event| event["id"] == *id)
                .cloned()
                .collect();
            if mine.iter().any(|event| {
                ["done", "failed", "cancelled"].contains(&event["step"].as_str().unwrap())
            }) {
                return mine;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("transfer {id} did not end");
    }
}

impl Drop for Ipc {
    /// Stops rclone: the global runtime behind the commands never shuts down, so nothing else would.
    fn drop(&mut self) {
        self._app.state::<rckeep_lib::backend::Backend>().shutdown();
    }
}

/// The sorted keys of a JSON object.
fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    keys
}

/// An IPC app whose account is reached through the stand-in service, and which opens no browser.
fn over_service(secrets: &Secrets, fake: &Fake) -> Ipc {
    let connect = fake.connect();
    Ipc::configured(secrets, |backend| {
        backend
            .with_account_connect(connect)
            .with_browser(Arc::new(|_| Ok(())))
            .with_mac_name("Test Mac")
    })
}

/// Another set of 24 words, which opens none of the archives made here.
fn other_words() -> String {
    RecoveryPhrase::generate().unwrap().text().to_string()
}

/// A Mac signed in to a new account of `email` on `fake` with nothing saved, and the account's owner.
async fn signed_in(fake: &Fake, email: &str) -> (RawKeychain, Owner) {
    let owner = fake.open_account(email).await;
    let mac = Mac::new(fake, "Mac").await;
    mac.sign_in_as(fake, &owner);
    mac.backend.shutdown();
    (mac.keychain, owner)
}

/// Like `signed_in`, with `bucket` of `harness` saved in the account and its archive made with the account's words.
async fn with_archive(
    fake: &Fake,
    harness: &S3Harness,
    email: &str,
    bucket: &str,
) -> (RawKeychain, Owner) {
    let owner = fake.open_account(email).await;
    let mac = Mac::new(fake, "Mac").await;
    mac.sign_in_as(fake, &owner);
    mac.add_storage(harness, bucket).await;
    mac.backend.shutdown();
    (mac.keychain, owner)
}

#[tokio::test(flavor = "multi_thread")]
async fn every_command_answers_in_the_shape_api_ts_expects() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let fake = Fake::start().await;
    let (keychain, owner) = signed_in(&fake, EMAIL).await;
    let ipc = over_service(&keychain.secrets(), &fake);
    let connection = |secret: &str| json!({ "plainHttpAgreed": false, "input": { "address": harness.address, "bucket": "shelf", "accessKeyId": common::KEY_ID, "secretKey": secret } });

    // Launch: nothing saved yet.
    assert_eq!(
        ipc.call("stage", json!({})).await.unwrap(),
        json!("connect")
    );
    assert_eq!(
        ipc.call("saved_connection", json!({})).await.unwrap(),
        Value::Null
    );

    // The connection test saves nothing: a refusal names its field, a pass says only that it passed.
    let refused = ipc
        .call("test_connection", connection("wrong-secret"))
        .await
        .unwrap();
    assert_eq!(keys(&refused), ["detail", "field", "ok", "reason"]);
    assert_eq!(
        (
            refused["ok"].clone(),
            refused["field"].clone(),
            refused["reason"].clone()
        ),
        (json!(false), json!("keys"), json!("refused"))
    );
    assert_eq!(
        ipc.call("test_connection", connection(SECRET))
            .await
            .unwrap(),
        json!({ "ok": true })
    );
    assert_eq!(
        ipc.call("saved_connection", json!({})).await.unwrap(),
        Value::Null
    );
    // The save carries the next stage.
    assert_eq!(
        ipc.call("save_connection", connection(SECRET))
            .await
            .unwrap(),
        json!("create")
    );
    assert_eq!(
        ipc.call("saved_connection", json!({})).await.unwrap(),
        json!({ "address": harness.address, "bucket": "shelf", "accessKeyId": common::KEY_ID, "plainHttp": false, "formerWords": false })
    );

    // Creating answers with nothing: the archive is made with the account's words.
    assert_eq!(
        ipc.call("create_archive", json!({})).await.unwrap(),
        Value::Null
    );
    assert_eq!(ipc.call("stage", json!({})).await.unwrap(), json!("ready"));

    // The library: empty, then names and drops.
    assert_eq!(
        ipc.call("list_archives", json!({})).await.unwrap(),
        json!([])
    );
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("Proiecte Vechi 2019");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("a.txt"), "alpha").unwrap();
    std::fs::write(folder.join("sub/b.txt"), "beta").unwrap();
    let dropped = ipc
        .call("inspect_drop", json!({ "paths": [folder] }))
        .await
        .unwrap();
    assert_eq!(
        keys(&dropped[0]),
        ["canZip", "kind", "path", "proposedName", "size"]
    );
    assert_eq!(
        (
            dropped[0]["kind"].clone(),
            dropped[0]["proposedName"].clone(),
            dropped[0]["size"].clone(),
            dropped[0]["canZip"].clone()
        ),
        (
            json!("folder"),
            json!("proiecte-vechi-2019"),
            json!(9),
            json!(true)
        )
    );
    assert_eq!(
        ipc.call(
            "check_name",
            json!({ "name": "proiecte-vechi-2019", "zip": false })
        )
        .await
        .unwrap(),
        json!({ "valid": true, "exists": false, "takenBy": null, "replaceable": false })
    );
    assert_eq!(
        ipc.call(
            "check_name",
            json!({ "name": "Proiecte Vechi", "zip": false })
        )
        .await
        .unwrap(),
        json!({ "valid": false, "exists": false, "takenBy": null, "replaceable": false })
    );

    // Uploads: a folder as it is, then zipped; each resolves to a transfer id and ends on the event bus.
    for (name, zip) in [("proiecte-vechi-2019", false), ("bundle", true)] {
        let request =
            json!({ "request": { "path": folder, "name": name, "zip": zip, "replace": false } });
        let id = ipc.call("start_upload", request).await.unwrap();
        assert!(id.is_string());
        let events = ipc.transfer(&id).await;
        assert_eq!(
            keys(&events[0]),
            [
                "bytes",
                "cancelling",
                "error",
                "etaSeconds",
                "finishedAt",
                "id",
                "kind",
                "measured",
                "name",
                "percent",
                "savedTo",
                "seq",
                "size",
                "step",
                "totalBytes"
            ]
        );
        assert_eq!(events.last().unwrap()["step"], "done", "{events:?}");
        assert_eq!(events.last().unwrap()["percent"], 100);
        assert_eq!(events.last().unwrap()["kind"], "upload");
    }
    let listed = ipc.call("list_archives", json!({})).await.unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 2);
    assert_eq!(keys(&listed[0]), ["kind", "name", "size", "uploaded"]);
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|archive| archive["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"proiecte-vechi-2019") && names.contains(&"bundle.zip"),
        "{names:?}"
    );
    assert_eq!(
        ipc.call("check_name", json!({ "name": "bundle", "zip": false }))
            .await
            .unwrap(),
        json!({ "valid": true, "exists": true, "takenBy": "bundle.zip", "replaceable": false })
    );
    let clash =
        json!({ "request": { "path": folder, "name": "bundle", "zip": true, "replace": false } });
    assert_eq!(
        ipc.call("start_upload", clash).await.unwrap_err(),
        json!("name exists")
    );

    // Downloads and unpacking: the saved path comes back on the closing event.
    let destination = TempDir::new().unwrap();
    let id = ipc
        .call(
            "start_download",
            json!({ "name": "bundle.zip", "destination": destination.path() }),
        )
        .await
        .unwrap();
    let downloaded = ipc.transfer(&id).await;
    let zip = downloaded.last().unwrap();
    assert_eq!(
        (
            zip["step"].clone(),
            zip["kind"].clone(),
            zip["name"].clone()
        ),
        (json!("done"), json!("download"), json!("bundle.zip"))
    );
    let saved = zip["savedTo"].as_str().unwrap();
    let id = ipc
        .call("start_unzip", json!({ "path": saved }))
        .await
        .unwrap();
    let unpacked = ipc.transfer(&id).await;
    let unpacked = unpacked.last().unwrap();
    assert_eq!(
        (unpacked["step"].clone(), unpacked["kind"].clone()),
        (json!("done"), json!("unzip"))
    );
    assert_eq!(
        std::fs::read_to_string(
            std::path::Path::new(unpacked["savedTo"].as_str().unwrap()).join("sub/b.txt")
        )
        .unwrap(),
        "beta"
    );
    // Cancelling something that already ended resolves quietly.
    assert_eq!(
        ipc.call("cancel_transfer", json!({ "id": id }))
            .await
            .unwrap(),
        Value::Null
    );

    // Deleting resolves to nothing and the list follows.
    assert_eq!(
        ipc.call("delete_archive", json!({ "name": "bundle.zip" }))
            .await
            .unwrap(),
        Value::Null
    );
    assert_eq!(
        ipc.call("list_archives", json!({}))
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Another account's Mac joins with the words.
    let (other_keychain, _) = signed_in(&fake, "second@example.test").await;
    let other = over_service(&other_keychain.secrets(), &fake);
    assert_eq!(
        other.connect(connection(SECRET)).await.unwrap(),
        json!({ "ok": true, "stage": "join" })
    );
    // Words this Mac never had are none to open it with.
    assert_eq!(
        ipc.call("join_former_words", json!({})).await.unwrap(),
        json!({ "ok": false, "reason": "mismatch" })
    );
    assert_eq!(
        other
            .call("join_archive", json!({ "text": "not words" }))
            .await
            .unwrap(),
        json!({ "ok": false, "reason": "invalid" })
    );
    assert_eq!(
        other
            .call("join_archive", json!({ "text": other_words() }))
            .await
            .unwrap(),
        json!({ "ok": false, "reason": "mismatch" })
    );
    assert_eq!(
        other
            .call("join_archive", json!({ "text": owner.words }))
            .await
            .unwrap(),
        json!({ "ok": true })
    );
    assert_eq!(
        other
            .call("list_archives", json!({}))
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // A storage that goes away rejects with the shared code.
    drop(harness);
    assert_eq!(
        ipc.call("list_archives", json!({})).await.unwrap_err(),
        json!("unreachable")
    );
    assert_eq!(
        ipc.call("check_name", json!({ "name": "anything", "zip": false }))
            .await
            .unwrap_err(),
        json!("unreachable")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn save_connection_refuses_plain_http_until_plain_http_agreed_says_yes() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    let fake = Fake::start().await;
    let (keychain, _) = signed_in(&fake, EMAIL).await;
    let ipc = over_service(&keychain.secrets(), &fake);
    let address = harness.address.replace("127.0.0.1", "0.0.0.0");
    let payload = |agreed: bool| json!({ "plainHttpAgreed": agreed, "input": { "address": address, "bucket": "shelf", "accessKeyId": common::KEY_ID, "secretKey": SECRET } });
    assert_eq!(
        ipc.call("test_connection", payload(false)).await.unwrap(),
        json!({ "ok": true })
    );

    assert_eq!(
        ipc.call("save_connection", payload(false))
            .await
            .unwrap_err(),
        json!("plain http")
    );
    assert_eq!(
        ipc.call("save_connection", payload(true)).await.unwrap(),
        json!("create")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_misspelt_argument_is_rejected_not_ignored() {
    let ipc = Ipc::new(&mock_secrets());
    let snake = json!({ "plainHttpAgreed": false, "input": { "address": "x", "bucket": "b", "access_key_id": "i", "secret_key": "s" } });
    for command in ["test_connection", "save_connection"] {
        let error = ipc.call(command, snake.clone()).await.unwrap_err();
        assert_eq!(
            error,
            json!(format!(
                "invalid args `input` for command `{command}`: missing field `accessKeyId`"
            ))
        );
    }
    assert!(
        ipc.call("start_download", json!({ "name": "a", "dest": "/tmp" }))
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_preview_commands_answer_in_the_shape_api_ts_expects() {
    let harness = S3Harness::start(false).await;
    let (secrets, backend, _) = common::ready(&harness, "shelf").await;
    backend.shutdown();
    let ipc = Ipc::new(&secrets);

    let source = TempDir::new().unwrap();
    let album = source.path().join("album");
    std::fs::create_dir_all(album.join("sub")).unwrap();
    std::fs::write(album.join("sub/pic.png"), "png bytes").unwrap();
    std::fs::write(album.join("top.txt"), "top").unwrap();
    let id = ipc.call("start_upload", json!({ "request": { "path": album, "name": "album", "zip": false, "replace": false } })).await.unwrap();
    assert_eq!(ipc.transfer(&id).await.last().unwrap()["step"], "done");

    // Browsing: one level at a time, folders first.
    let top = ipc
        .call("list_contents", json!({ "name": "album", "path": "" }))
        .await
        .unwrap();
    assert_eq!(
        top,
        json!([{ "name": "sub", "kind": "folder", "size": 0 }, { "name": "top.txt", "kind": "file", "size": 3 }])
    );
    assert_eq!(
        ipc.call("list_contents", json!({ "name": "album", "path": "sub" }))
            .await
            .unwrap(),
        json!([{ "name": "pic.png", "kind": "file", "size": 9 }])
    );

    // Preparing: the id the frontend chose comes back, by which the copy is asked for, and no path of it.
    let ready = ipc
        .call(
            "prepare_preview",
            json!({ "id": "preview-1", "name": "album", "path": "sub/pic.png" }),
        )
        .await
        .unwrap();
    assert_eq!(keys(&ready), ["fileName", "id", "kind", "ok", "size"]);
    assert_eq!(
        (
            ready["ok"].clone(),
            ready["id"].clone(),
            ready["kind"].clone(),
            ready["fileName"].clone(),
            ready["size"].clone()
        ),
        (
            json!(true),
            json!("preview-1"),
            json!("image"),
            json!("pic.png"),
            json!(9)
        )
    );
    let copy = ipc.preview_root.path().join("preview/preview-1/pic.png");
    assert_eq!(std::fs::read(&copy).unwrap(), b"png bytes");
    let missing = ipc
        .call(
            "prepare_preview",
            json!({ "id": "preview-2", "name": "album", "path": "nope.txt" }),
        )
        .await
        .unwrap();
    assert_eq!(keys(&missing), ["detail", "ok", "reason"]);
    assert_eq!(
        (missing["ok"].clone(), missing["reason"].clone()),
        (json!(false), json!("notFound"))
    );
    let whole = ipc
        .call(
            "prepare_preview",
            json!({ "id": "preview-3", "name": "album", "path": null }),
        )
        .await
        .unwrap();
    assert_eq!(
        whole["reason"], "other",
        "a folder cannot be previewed as one file"
    );

    // Closing deletes the copy; opening an id that is not open is rejected.
    assert_eq!(
        ipc.call("close_preview", json!({ "id": "preview-1" }))
            .await
            .unwrap(),
        Value::Null
    );
    assert!(!copy.exists());
    assert_eq!(
        ipc.call("open_preview_externally", json!({ "id": "preview-1" }))
            .await
            .unwrap_err(),
        json!("this preview is not open")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_update_lock_commands_answer_and_block_transfers_over_ipc() {
    let harness = S3Harness::start(false).await;
    let (secrets, backend, _) = common::ready(&harness, "shelf").await;
    backend.shutdown();
    let ipc = Ipc::new(&secrets);
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.txt"), "a").unwrap();

    assert_eq!(
        ipc.call("begin_update", json!({})).await.unwrap(),
        json!(true)
    );
    let upload = json!({ "request": { "path": source.path(), "name": "docs", "zip": false, "replace": false } });
    assert_eq!(
        ipc.call("start_upload", upload.clone()).await.unwrap_err(),
        json!("updating")
    );
    assert_eq!(
        ipc.call(
            "start_download",
            json!({ "name": "docs", "destination": source.path() })
        )
        .await
        .unwrap_err(),
        json!("updating")
    );
    assert_eq!(
        ipc.call(
            "start_unzip",
            json!({ "path": source.path().join("a.txt") })
        )
        .await
        .unwrap_err(),
        json!("updating")
    );
    assert_eq!(
        ipc.call("end_update", json!({})).await.unwrap(),
        Value::Null
    );
    let id = ipc.call("start_upload", upload).await.unwrap();
    assert_eq!(ipc.transfer(&id).await.last().unwrap()["step"], "done");
    assert_eq!(
        ipc.call("begin_update", json!({})).await.unwrap(),
        json!(true),
        "idle again"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_transfer_list_commands_answer_with_the_stamped_list_and_announce_a_clear() {
    let ipc = Ipc::new(&mock_secrets());
    let cleared: Arc<Mutex<Vec<Value>>> = Arc::default();
    let sink = cleared.clone();
    ipc._app.listen(TRANSFER_CLEARED_EVENT, move |event| {
        sink.lock()
            .unwrap()
            .push(serde_json::from_str(event.payload()).unwrap());
    });
    assert_eq!(ipc.call("transfers", json!({})).await.unwrap(), json!([]));
    assert_eq!(ipc.call("quitting", json!({})).await.unwrap(), Value::Null);

    let list = ipc
        ._app
        .state::<rckeep_lib::backend::Backend>()
        .transfer_list
        .clone();
    for (id, step) in [("a", Step::Uploading), ("b", Step::Done)] {
        list.observe(&mut TransferProgress {
            id: id.into(),
            kind: TransferKind::Upload,
            name: "x".into(),
            step,
            bytes: 1,
            total_bytes: 2,
            percent: 50,
            measured: true,
            cancelling: false,
            size: 2,
            eta_seconds: None,
            error: None,
            saved_to: None,
            seq: 0,
            finished_at: None,
        });
    }
    let listed = ipc.call("transfers", json!({})).await.unwrap();
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(
        (listed[0]["seq"].clone(), listed[0]["finishedAt"].clone()),
        (json!(1), Value::Null)
    );
    assert_eq!(listed[1]["seq"], json!(2));
    assert!(listed[1]["finishedAt"].is_u64());

    assert_eq!(
        ipc.call("clear_finished_transfers", json!({}))
            .await
            .unwrap(),
        Value::Null
    );
    assert_eq!(*cleared.lock().unwrap(), [json!({ "seq": 2 })]);
    let left = ipc.call("transfers", json!({})).await.unwrap();
    assert_eq!(left[0]["id"], json!("a"));
    assert_eq!(left.as_array().unwrap().len(), 1);
}

/// Off macOS the app has no pasteboard of its own, so the command says so and the screen copies as usual.
#[cfg(not(target_os = "macos"))]
#[tokio::test(flavor = "multi_thread")]
async fn copying_a_secret_says_there_is_no_pasteboard_off_macos() {
    let ipc = Ipc::new(&mock_secrets());
    assert_eq!(
        ipc.call("copy_secret", json!({ "text": "alpha beta" }))
            .await
            .unwrap(),
        json!(false)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_native_artwork_commands_answer_with_a_data_url_or_null() {
    let ipc = Ipc::new(&mock_secrets());
    let answers = [
        ipc.call("file_icon", json!({ "kind": "pdf", "size": 16 }))
            .await
            .unwrap(),
        ipc.call("file_icon", json!({ "kind": "folder", "size": 16 }))
            .await
            .unwrap(),
        ipc.call(
            "symbol",
            json!({ "name": "trash", "size": 17, "weight": "regular" }),
        )
        .await
        .unwrap(),
    ];
    for answer in &answers {
        // Off macOS there is nothing to draw with; on macOS the answer is a PNG data URL (or null off the main thread of a mock).
        assert!(
            answer.is_null()
                || answer
                    .as_str()
                    .unwrap()
                    .starts_with("data:image/png;base64,"),
            "{answer}"
        );
        #[cfg(not(target_os = "macos"))]
        assert!(answer.is_null());
    }
    // Bad arguments are answered with null, never an error or a picture.
    assert_eq!(
        ipc.call(
            "symbol",
            json!({ "name": "trash", "size": 17, "weight": "bold" })
        )
        .await
        .unwrap(),
        Value::Null
    );
    assert_eq!(
        ipc.call("file_icon", json!({ "kind": "../x", "size": 16 }))
            .await
            .unwrap(),
        Value::Null
    );
    assert_eq!(
        ipc.call("file_icon", json!({ "kind": "pdf", "size": 0 }))
            .await
            .unwrap(),
        Value::Null
    );
    // The names the frontend sends are camelCase; a misspelt one is rejected.
    assert!(
        ipc.call(
            "symbol",
            json!({ "name": "trash", "pointSize": 17, "weight": "regular" })
        )
        .await
        .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_and_convert_answer_with_transfer_ids_and_the_new_kinds() {
    let harness = S3Harness::start(false).await;
    let (secrets, backend, _) = common::ready(&harness, "shelf").await;
    backend.shutdown();
    let ipc = Ipc::new(&secrets);
    let source = TempDir::new().unwrap();
    std::fs::write(source.path().join("a.txt"), "alpha").unwrap();
    for name in ["docs", "other"] {
        let upload = json!({ "request": { "path": source.path(), "name": name, "zip": false, "replace": false } });
        let id = ipc.call("start_upload", upload).await.unwrap();
        assert_eq!(ipc.transfer(&id).await.last().unwrap()["step"], "done");
    }

    let id = ipc
        .call(
            "start_rename",
            json!({ "name": "docs", "newName": "docs-2" }),
        )
        .await
        .unwrap();
    let events = ipc.transfer(&id).await;
    assert_eq!(events.last().unwrap()["step"], "done");
    assert!(events.iter().all(|event| event["kind"] == "rename"));
    assert!(
        events.iter().any(|event| event["step"] == "moving"),
        "{events:?}"
    );

    let id = ipc
        .call("start_convert", json!({ "name": "docs-2" }))
        .await
        .unwrap();
    let events = ipc.transfer(&id).await;
    assert_eq!(events.last().unwrap()["step"], "done");
    assert!(
        events
            .iter()
            .all(|event| event["kind"] == "convert" && event["name"] == "docs-2")
    );
    let names: Vec<String> = ipc
        .call("list_archives", json!({}))
        .await
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|archive| archive["name"].as_str().unwrap().to_string())
        .collect();
    assert!(
        names.contains(&"docs-2.zip".to_string()) && !names.contains(&"docs-2".to_string()),
        "{names:?}"
    );

    assert_eq!(
        ipc.call(
            "start_rename",
            json!({ "name": "docs-2.zip", "newName": "other" })
        )
        .await
        .unwrap_err(),
        json!("name exists")
    );
    assert!(
        ipc.call(
            "start_rename",
            json!({ "name": "docs-2.zip", "new_name": "x" })
        )
        .await
        .is_err(),
        "a misspelt argument is rejected"
    );
    assert_eq!(
        ipc.call("start_convert", json!({ "name": "absent" }))
            .await
            .unwrap_err(),
        json!("this archive is not in the library")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_words_that_do_not_open_the_archive_are_rejected_over_ipc() {
    let harness = S3Harness::start(false).await;
    let fake = Fake::start().await;
    // This Mac holds the account's words, which open the archive.
    let (keychain, _) = with_archive(&fake, &harness, EMAIL, "shelf").await;
    let ipc = over_service(&keychain.secrets(), &fake);
    assert_eq!(ipc.call("stage", json!({})).await.unwrap(), json!("ready"));

    // Another Mac empties the bucket and makes an archive with other words in it.
    let other = common::backend(&keychain.secrets());
    let client = other.engine().await.unwrap().client().clone();
    client
        .call(
            "operations/deletefile",
            json!({ "fs": "store:shelf", "remote": "rckeep.json" }),
        )
        .await
        .unwrap();
    client
        .call(
            "operations/purge",
            json!({ "fs": "store:shelf", "remote": "vault" }),
        )
        .await
        .unwrap();
    let new_words = other_words();
    rckeep_lib::vault::define(&client, "shelf", &new_words)
        .await
        .unwrap();
    rckeep_lib::vault::initialise(&client, "shelf")
        .await
        .unwrap();
    other.shutdown();

    // Launching is local: it still says ready. The first listing carries the news.
    assert_eq!(ipc.call("stage", json!({})).await.unwrap(), json!("ready"));
    assert_eq!(
        ipc.call("list_archives", json!({})).await.unwrap_err(),
        json!("wrong words")
    );
    let upload =
        json!({ "request": { "path": "/tmp", "name": "x", "zip": false, "replace": false } });
    assert_eq!(
        ipc.call("start_upload", upload).await.unwrap_err(),
        json!("wrong words")
    );
    assert_eq!(
        ipc.call("list_contents", json!({ "name": "x", "path": "" }))
            .await
            .unwrap_err(),
        json!("wrong words")
    );
    assert_eq!(
        ipc.call(
            "prepare_preview",
            json!({ "id": "p", "name": "x", "path": null })
        )
        .await
        .unwrap_err(),
        json!("wrong words")
    );
    assert_eq!(
        ipc.call("delete_archive", json!({ "name": "x" }))
            .await
            .unwrap_err(),
        json!("wrong words")
    );
    assert_eq!(
        ipc.call(
            "start_download",
            json!({ "name": "x", "destination": "/tmp" })
        )
        .await
        .unwrap_err(),
        json!("wrong words")
    );

    // The right words open it.
    let joined = ipc
        .call("join_archive", json!({ "text": new_words }))
        .await
        .unwrap();
    assert_eq!(joined, json!({ "ok": true }));
    assert_eq!(
        ipc.call("list_archives", json!({})).await.unwrap(),
        json!([])
    );
}

/// The members of an account state, as `accountApi.ts` names them.
const STATE: [&str; 12] = [
    "email",
    "githubAvailable",
    "githubConnected",
    "googleAvailable",
    "googleConnected",
    "hasPassword",
    "hostedServer",
    "notices",
    "offline",
    "server",
    "signInAgain",
    "signedIn",
];

#[tokio::test(flavor = "multi_thread")]
async fn every_account_command_answers_in_the_shape_account_api_ts_expects() {
    let fake = Fake::start().await;
    let secrets = mock_secrets();
    let ipc = over_service(&secrets, &fake);
    let email = "owner@example.test";
    let password = "correct-horse-battery-staple-9047";

    // The state of a Mac with nothing: the keys the screens read, and no notice.
    let state = ipc.call("account_state", json!({})).await.unwrap();
    let mut wanted: Vec<&str> = STATE.to_vec();
    wanted.push("upgradeRequired");
    wanted.sort_unstable();
    assert_eq!(keys(&state), wanted);
    assert_eq!(state["signedIn"], false);
    assert_eq!(state["hostedServer"], true);
    assert_eq!(state["notices"], json!([]));

    // Choosing the service: a string uses it, null is the hosted one, and anything else is refused as an address.
    let chosen = ipc
        .call("account_set_server", json!({ "address": fake.base() }))
        .await
        .unwrap();
    assert_eq!(chosen["server"], fake.base());
    assert_eq!(chosen["googleAvailable"], true);
    assert_eq!(chosen["githubAvailable"], true);
    assert_eq!(chosen["hostedServer"], false);
    assert_eq!(
        ipc.call("account_set_server", json!({ "address": 7 }))
            .await
            .unwrap_err(),
        json!({ "code": "invalid_address" })
    );
    assert_eq!(
        ipc.call(
            "account_set_server",
            json!({ "address": "http://plain.example" })
        )
        .await
        .unwrap_err(),
        json!({ "code": "not_https" })
    );

    // The password floor and the passphrase.
    assert_eq!(
        ipc.call(
            "account_check_password",
            json!({ "password": "short", "email": email })
        )
        .await
        .unwrap(),
        json!("password_too_short")
    );
    assert_eq!(
        ipc.call(
            "account_check_password",
            json!({ "password": password, "email": email })
        )
        .await
        .unwrap(),
        Value::Null
    );
    let passphrase = ipc
        .call("account_generate_passphrase", json!({ "email": email }))
        .await
        .unwrap();
    assert!(passphrase.as_str().unwrap().len() > 20);

    // Creating the account: a code, the words, three retyped, and where the app goes next.
    assert_eq!(
        ipc.call(
            "account_register",
            json!({ "email": email, "password": "short" })
        )
        .await
        .unwrap_err(),
        json!({ "code": "password_too_short" })
    );
    assert_eq!(
        ipc.call(
            "account_register",
            json!({ "email": email, "password": password })
        )
        .await
        .unwrap(),
        json!({ "step": "code", "email": email, "server": fake.base(), "purpose": "register", "canResend": true })
    );
    assert_eq!(
        ipc.call("account_resend_code", json!({})).await.unwrap()["step"],
        "code"
    );
    assert_eq!(
        ipc.call("account_submit_code", json!({ "code": "00000000" }))
            .await
            .unwrap_err(),
        json!({ "code": "invalid_code" })
    );
    let words = ipc
        .call(
            "account_submit_code",
            json!({ "code": fake.code(email, "register") }),
        )
        .await
        .unwrap();
    assert_eq!(keys(&words), ["step", "words"]);
    assert_eq!(words["step"], "words");
    let shown: Vec<String> = serde_json::from_value(words["words"].clone()).unwrap();
    assert_eq!(shown.len(), 24);
    let answer = |index: usize, word: &str| json!({ "index": index, "word": word });
    assert_eq!(
        ipc.call(
            "account_confirm_words",
            json!({ "answers": [answer(1, "zoo"), answer(2, &shown[2]), answer(3, &shown[3])] })
        )
        .await
        .unwrap(),
        json!({ "ok": false, "wrong": [1] })
    );
    assert_eq!(
        ipc.call(
            "account_confirm_words",
            json!({ "answers": [answer(1, &shown[1]), answer(2, &shown[2]), answer(3, &shown[3])] })
        )
        .await
        .unwrap(),
        json!({ "ok": true, "next": { "step": "done", "stage": "connect" } })
    );

    // Signed in: what the state says, and what was emitted on the way.
    let state = ipc.call("account_state", json!({})).await.unwrap();
    assert_eq!(state["signedIn"], true);
    assert_eq!(state["email"], email);
    assert_eq!(state["hasPassword"], true);
    assert_eq!(state["signInAgain"], false);
    assert!(
        ipc.account_events
            .lock()
            .unwrap()
            .iter()
            .any(|(name, payload)| name == "account://changed" && payload["signedIn"] == true)
    );
    assert_eq!(
        ipc.call("account_sync", json!({})).await.unwrap()["signedIn"],
        true
    );
    assert_eq!(
        ipc.call("account_dismiss_notice", json!({ "noticeId": "nothing" }))
            .await
            .unwrap()["signedIn"],
        true
    );
    assert_eq!(
        ipc.call("account_save_again", json!({ "noticeId": "nothing" }))
            .await
            .unwrap_err(),
        json!({ "code": "conflict" })
    );
    assert_eq!(
        ipc.call("account_approvals", json!({})).await.unwrap(),
        json!([])
    );
    assert_eq!(
        ipc.call("account_deny", json!({ "id": "not-an-id" }))
            .await
            .unwrap_err(),
        json!({ "code": "approval_ended" })
    );
    assert_eq!(
        ipc.call(
            "account_approve",
            json!({ "id": "not-an-id", "words": "one two" })
        )
        .await
        .unwrap_err()["code"],
        "invalid_words"
    );

    // Password change and the other Macs.
    let state = ipc
        .call(
            "account_change_password",
            json!({ "current": password, "next": "another-long-passphrase-with-words-3821" }),
        )
        .await
        .unwrap();
    assert_eq!(keys(&state), wanted);
    assert_eq!(
        ipc.call("account_log_out_others", json!({})).await.unwrap(),
        Value::Null
    );
    // Logging out says whether the service was told and where the app goes.
    assert_eq!(
        ipc.call("account_log_out", json!({})).await.unwrap(),
        json!({ "sessionEnded": true, "stage": "connect" })
    );
    // Nothing of the account is left but the server to sign in with again.
    let left = secrets.load().unwrap().unwrap();
    assert!(left.account.is_none() && left.storages.is_empty());
    assert_eq!(left.server, Some(fake.base()));
    assert_eq!(
        ipc.call("account_cancel", json!({})).await.unwrap(),
        Value::Null
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_recovery_and_google_commands_answer_in_the_shape_account_api_ts_expects() {
    let fake = Fake::start().await;
    let email = "owner@example.test";
    let password = "correct-horse-battery-staple-9047";
    // An account with a password, whose owner also connected Google, made by a first Mac.
    let first_secrets = mock_secrets();
    let first_opened: Arc<Mutex<Vec<String>>> = Arc::default();
    let first_seen = first_opened.clone();
    let first_connect = fake.connect();
    let first = Ipc::configured(&first_secrets, |backend| {
        backend
            .with_account_connect(first_connect)
            .with_browser(Arc::new(move |address| {
                first_seen.lock().unwrap().push(address.to_string());
                Ok(())
            }))
            .with_mac_name("First Mac")
    });
    first
        .call("account_set_server", json!({ "address": fake.base() }))
        .await
        .unwrap();
    first
        .call(
            "account_register",
            json!({ "email": email, "password": password }),
        )
        .await
        .unwrap();
    let step = first
        .call(
            "account_submit_code",
            json!({ "code": fake.code(email, "register") }),
        )
        .await
        .unwrap();
    let shown: Vec<String> = serde_json::from_value(step["words"].clone()).unwrap();
    let answers: Vec<Value> = [4, 9, 14]
        .iter()
        .map(|&index| json!({ "index": index, "word": shown[index] }))
        .collect();
    first
        .call("account_confirm_words", json!({ "answers": answers }))
        .await
        .unwrap();
    // Connecting Google in Settings, with the current password, answers with the state.
    fake.google_identity("code-0", "sub-1", email, true);
    let (connected, _) = tokio::join!(
        first.call(
            "account_oauth_connect",
            json!({ "provider": "google", "password": password })
        ),
        come_back(&first_opened, "code-0")
    );
    assert_eq!(connected.unwrap()["googleConnected"], true);
    // GitHub is connected and disconnected through the same two commands, with the provider named.
    fake.github_identity("code-gh", "4242", email);
    first_opened.lock().unwrap().clear();
    let (connected, _) = tokio::join!(
        first.call(
            "account_oauth_connect",
            json!({ "provider": "github", "password": password })
        ),
        come_back(&first_opened, "code-gh")
    );
    let connected = connected.unwrap();
    assert_eq!(connected["githubConnected"], true);
    assert_eq!(connected["googleConnected"], true);
    let disconnected = first
        .call(
            "account_oauth_disconnect",
            json!({ "provider": "github", "password": password }),
        )
        .await
        .unwrap();
    assert_eq!(disconnected["githubConnected"], false);
    assert_eq!(disconnected["googleConnected"], true);
    fake.google_identity("code-1", "sub-1", email, true);

    // Sign in on a second Mac, with the code.
    let second = over_service(&mock_secrets(), &fake);
    second
        .call("account_set_server", json!({ "address": fake.base() }))
        .await
        .unwrap();
    assert_eq!(
        second
            .call(
                "account_sign_in",
                json!({ "email": email, "password": password })
            )
            .await
            .unwrap(),
        json!({ "step": "code", "email": email, "server": fake.base(), "purpose": "login", "canResend": true })
    );
    assert_eq!(
        second
            .call(
                "account_submit_code",
                json!({ "code": fake.code(email, "login") })
            )
            .await
            .unwrap(),
        json!({ "step": "done", "stage": "connect" })
    );

    // Google on a fourth: the browser opens, and the wait ends by itself through the event.
    let fourth_secrets = mock_secrets();
    let opened: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = opened.clone();
    let connect = fake.connect();
    let fourth = Ipc::configured(&fourth_secrets, |backend| {
        backend
            .with_account_connect(connect)
            .with_browser(Arc::new(move |address| {
                seen.lock().unwrap().push(address.to_string());
                Ok(())
            }))
            .with_mac_name("Fourth Mac")
    });
    fourth
        .call("account_set_server", json!({ "address": fake.base() }))
        .await
        .unwrap();
    let browser = come_back(&opened, "code-1");
    let (started, _) = tokio::join!(
        fourth.call("account_oauth_start", json!({ "provider": "google" })),
        browser
    );
    let started = started.unwrap();
    assert_eq!(keys(&started), ["expiresInSeconds", "step", "words"]);
    assert_eq!(started["step"], "approval");
    assert_eq!(started["words"].as_array().unwrap().len(), 6);

    // The second Mac sees the request in the shape the screen reads, and answers it.
    let waiting = second.call("account_approvals", json!({})).await.unwrap();
    assert_eq!(
        keys(&waiting[0]),
        [
            "answeredHere",
            "createdAt",
            "expiresAt",
            "failedTries",
            "id",
            "mismatch",
            "name",
            "state"
        ]
    );
    assert_eq!(waiting[0]["name"], "Fourth Mac");
    assert_eq!(waiting[0]["failedTries"], 0);
    second
        .call(
            "account_approve",
            json!({ "id": waiting[0]["id"], "words": started["words"].as_array().unwrap().iter().map(|word| word.as_str().unwrap()).collect::<Vec<_>>().join(" ") }),
        )
        .await
        .unwrap();
    for _ in 0..500 {
        if fourth
            .account_events
            .lock()
            .unwrap()
            .iter()
            .any(|(name, payload)| {
                name == "account://oauth"
                    && payload == &json!({ "step": "done", "stage": "connect" })
            })
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        fourth
            .account_events
            .lock()
            .unwrap()
            .iter()
            .any(|(name, payload)| name == "account://oauth" && payload["step"] == "done")
    );
    assert_eq!(
        second
            .call("account_deny", json!({ "id": waiting[0]["id"] }))
            .await
            .unwrap_err()["code"],
        "approval_ended"
    );
    // The 24 words after Google, a connection and a disconnection, on the first Mac, in their shapes.
    assert_eq!(
        fourth
            .call("account_oauth_use_words", json!({ "words": other_words() }))
            .await
            .unwrap_err()["code"],
        "code_expired"
    );
    assert_eq!(
        first
            .call(
                "account_oauth_disconnect",
                json!({ "provider": "google", "password": password })
            )
            .await
            .unwrap()["googleConnected"],
        false
    );
    // Recovery on a third.
    let third = over_service(&mock_secrets(), &fake);
    third
        .call("account_set_server", json!({ "address": fake.base() }))
        .await
        .unwrap();
    assert_eq!(
        third
            .call(
                "account_recover",
                json!({ "email": email, "words": shown.join(" ") })
            )
            .await
            .unwrap(),
        json!({ "step": "code", "email": email, "server": fake.base(), "purpose": "recover", "canResend": true })
    );
    assert_eq!(
        third
            .call(
                "account_submit_code",
                json!({ "code": fake.code(email, "recover") })
            )
            .await
            .unwrap(),
        json!({ "step": "newPassword" })
    );
    assert_eq!(
        third
            .call("account_finish_recovery", json!({ "password": "short" }))
            .await
            .unwrap_err(),
        json!({ "code": "password_too_short" })
    );
    assert_eq!(
        third
            .call(
                "account_finish_recovery",
                json!({ "password": "another-long-passphrase-with-words-3821" })
            )
            .await
            .unwrap(),
        json!({ "step": "done", "stage": "connect" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_misspelt_argument_is_refused_by_the_command_and_nothing_reaches_the_service() {
    let fake = Fake::start().await;
    let ipc = over_service(&mock_secrets(), &fake);
    let asked = fake.mock.seen().len();
    for (command, payload) in [
        ("account_set_server", json!({ "adress": fake.base() })),
        ("account_set_server", json!({})),
        (
            "account_check_password",
            json!({ "pasword": "x", "email": "a@b.c" }),
        ),
        ("account_generate_passphrase", json!({ "mail": "a@b.c" })),
        (
            "account_register",
            json!({ "emial": "a@b.c", "password": "x" }),
        ),
        (
            "account_register",
            json!({ "email": "a@b.c", "pasword": "x" }),
        ),
        ("account_sign_in", json!({ "email": "a@b.c" })),
        ("account_recover", json!({ "email": "a@b.c", "word": "x" })),
        ("account_submit_code", json!({ "cod": "12345678" })),
        ("account_confirm_words", json!({ "answer": [] })),
        ("account_finish_recovery", json!({ "pasword": "x" })),
        ("account_oauth_use_words", json!({ "word": "x" })),
        (
            "account_oauth_connect",
            json!({ "provider": "google", "pasword": "x" }),
        ),
        (
            "account_oauth_disconnect",
            json!({ "provider": "google", "pasword": "x" }),
        ),
        (
            "account_oauth_connect",
            json!({ "provider": "github", "pasword": "x" }),
        ),
        ("account_oauth_start", json!({ "provider": "gitlab" })),
        ("account_approve", json!({ "id": "x", "word": "y" })),
        ("account_deny", json!({ "ids": "x" })),
        (
            "account_change_password",
            json!({ "current": "x", "new": "y" }),
        ),
        ("account_save_again", json!({ "notice_id": "x" })),
        ("account_dismiss_notice", json!({ "noticeid": "x" })),
    ] {
        let refused = ipc.call(command, payload).await.unwrap_err();
        // Tauri's own refusal is text, so it is never mistaken for an account failure, and nothing ran.
        assert!(refused.is_string(), "{command} answered {refused}");
    }
    assert_eq!(fake.mock.seen().len(), asked);
    assert!(ipc.account_events.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn too_many_attempts_rejects_with_the_time_to_wait() {
    let fake = Fake::start().await;
    let ipc = over_service(&mock_secrets(), &fake);
    ipc.call("account_set_server", json!({ "address": fake.base() }))
        .await
        .unwrap();
    fake.mock.arm(
        "post-auth-register-start",
        account::mock::Reply::Raw {
            status: 429,
            headers: vec![("Retry-After".into(), "42".into())],
            body: br#"{"error":"too_many_attempts"}"#.to_vec(),
        },
    );
    assert_eq!(
        ipc.call(
            "account_register",
            json!({ "email": "owner@example.test", "password": "correct-horse-battery-staple-9047" })
        )
        .await
        .unwrap_err(),
        json!({ "code": "too_many_attempts", "retryAfter": 42 })
    );
}

/// Plays the browser: brings `code` to the listener of the address that was opened last.
async fn come_back(opened: &Arc<Mutex<Vec<String>>>, code: &str) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for _ in 0..500 {
        let last = opened.lock().unwrap().last().cloned();
        if let Some(address) = last {
            let url = reqwest::Url::parse(&address).unwrap();
            let query = |name: &str| {
                url.query_pairs()
                    .find(|(key, _)| key == name)
                    .unwrap()
                    .1
                    .into_owned()
            };
            let port = reqwest::Url::parse(&query("redirect_uri"))
                .unwrap()
                .port()
                .unwrap();
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            let request = format!(
                "GET /callback?code={code}&state={} HTTP/1.1\r\n\r\n",
                query("state")
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_connection_rejects_with_a_code_for_the_account_and_with_text_for_the_storage() {
    let harness = S3Harness::start(false).await;
    harness.create_bucket("shelf");
    harness.create_bucket("other");
    let fake = Fake::start().await;
    let owner = fake.open_account("owner@example.test").await;
    let keychain = RawKeychain::default();
    let token = fake.open_session("owner@example.test", "Mac");
    let storage = json!({
        "id": "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1", "revision": 1, "hash": "hash",
        "connection": { "address": harness.address, "bucket": "shelf", "accessKeyId": common::KEY_ID, "secretKey": "old-secret", "region": "us-east-1" },
        "recovery": owner.words,
    });
    keychain.put(
        &json!({ "version": 2, "account": owner.account_part(&fake, &token), "storages": [storage] })
            .to_string(),
    );
    let ipc = over_service(&keychain.secrets(), &fake);
    let input = |bucket: &str| json!({ "plainHttpAgreed": false, "input": { "address": harness.address, "bucket": bucket, "accessKeyId": common::KEY_ID, "secretKey": SECRET } });

    // Text for the storage, as the screens read it: not tested.
    assert_eq!(
        ipc.call("save_connection", input("shelf"))
            .await
            .unwrap_err(),
        json!("not tested")
    );
    assert_eq!(
        ipc.call("test_connection", input("other")).await.unwrap(),
        json!({ "ok": true })
    );

    // An object, for what the account says: another bucket, unreachable, and too many attempts with the time to wait.
    assert_eq!(
        ipc.call("save_connection", input("other"))
            .await
            .unwrap_err(),
        json!({ "code": "conflict" })
    );
    assert_eq!(
        ipc.call("test_connection", input("shelf")).await.unwrap(),
        json!({ "ok": true })
    );
    fake.mock.close().await;
    assert_eq!(
        ipc.call("save_connection", input("shelf"))
            .await
            .unwrap_err(),
        json!({ "code": "unreachable" })
    );
    fake.mock.reopen().await;
    fake.mock.arm(
        "put-vault-items-uuid",
        account::mock::Reply::Raw {
            status: 429,
            headers: vec![("Retry-After".into(), "9".into())],
            body: br#"{"error":"too_many_attempts"}"#.to_vec(),
        },
    );
    assert_eq!(
        ipc.call("save_connection", input("shelf"))
            .await
            .unwrap_err(),
        json!({ "code": "too_many_attempts", "retryAfter": 9 })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn joining_and_creating_inside_an_account_reject_like_saving_does() {
    let harness = S3Harness::start(false).await;
    // A bucket whose archive has words of its own, to be joined.
    let (_, owner_mac, words) = common::ready(&harness, "shelf").await;
    owner_mac.shutdown();
    let fake = Fake::start().await;
    let owner = fake.open_account("owner@example.test").await;
    let keychain = RawKeychain::default();
    let token = fake.open_session("owner@example.test", "Mac");
    keychain.put(
        &json!({
            "version": 2,
            "account": owner.account_part(&fake, &token),
            "storages": [{
                "id": "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1", "revision": 1, "hash": "hash",
                "connection": { "address": harness.address, "bucket": "shelf", "accessKeyId": common::KEY_ID, "secretKey": SECRET, "region": "us-east-1" },
                "recovery": "words that do not open it",
            }],
        })
        .to_string(),
    );
    let ipc = over_service(&keychain.secrets(), &fake);
    let (nothing, _) = signed_in(&fake, "empty@example.test").await;
    let empty = over_service(&nothing.secrets(), &fake);

    // The account cannot be reached: an object, and the words of the storage are not kept.
    fake.mock.close().await;
    assert_eq!(
        ipc.call("join_archive", json!({ "text": words.join(" ") }))
            .await
            .unwrap_err(),
        json!({ "code": "unreachable" })
    );
    // Not words at all is an answer, and no connection is text.
    assert_eq!(
        ipc.call("join_archive", json!({ "text": "not words" }))
            .await
            .unwrap(),
        json!({ "ok": false, "reason": "invalid" })
    );
    assert_eq!(
        empty.call("create_archive", json!({})).await.unwrap_err(),
        json!("no connection")
    );
    assert_eq!(
        empty
            .call("join_archive", json!({ "text": words.join(" ") }))
            .await
            .unwrap_err(),
        json!("no connection")
    );
}

/// Every command that reads or saves a storage, with a payload that is well formed for it.
fn storage_commands(
    harness: &S3Harness,
    work: &std::path::Path,
    words: &str,
) -> Vec<(&'static str, Value)> {
    let connection = json!({ "plainHttpAgreed": false, "input": {
        "address": harness.address, "bucket": "shelf", "accessKeyId": common::KEY_ID, "secretKey": SECRET,
    } });
    let upload =
        json!({ "request": { "path": work, "name": "gate", "zip": false, "replace": false } });
    vec![
        ("saved_connection", json!({})),
        ("test_connection", connection.clone()),
        ("save_connection", connection),
        ("create_archive", json!({})),
        ("join_archive", json!({ "text": words })),
        ("join_former_words", json!({})),
        ("list_archives", json!({})),
        ("delete_archive", json!({ "name": "gate" })),
        ("inspect_drop", json!({ "paths": [work] })),
        ("check_name", json!({ "name": "gate", "zip": false })),
        ("start_upload", upload),
        (
            "start_download",
            json!({ "name": "gate", "destination": work }),
        ),
        ("start_unzip", json!({ "path": work.join("gate.zip") })),
        ("list_contents", json!({ "name": "gate", "path": "" })),
        (
            "prepare_preview",
            json!({ "id": "preview-1", "name": "gate", "path": "a.txt" }),
        ),
        ("open_preview_externally", json!({ "id": "preview-1" })),
        (
            "start_rename",
            json!({ "name": "gate", "newName": "gate-2" }),
        ),
        ("start_convert", json!({ "name": "gate" })),
    ]
}

/// The commands that did not answer as `refused` says (rejected with `account required` or not), each with what it answered.
async fn answered_otherwise(
    keychain: &RawKeychain,
    commands: Vec<(&'static str, Value)>,
    refused: bool,
) -> Vec<String> {
    let ipc = Ipc::new(&keychain.secrets());
    let mut other = Vec::new();
    for (command, payload) in commands {
        let answer = ipc.call(command, payload).await;
        if (answer == Err(json!("account required"))) != refused {
            other.push(format!("{command}: {answer:?}"));
        }
    }
    other
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_without_an_account_refuses_every_storage_command_and_one_with_an_account_does_not() {
    let harness = S3Harness::start(false).await;
    let (secrets, backend, _) = common::ready(&harness, "shelf").await;
    backend.shutdown();
    let work = TempDir::new().unwrap();
    std::fs::write(work.path().join("a.txt"), "alpha").unwrap();
    let words = other_words();
    let commands = || storage_commands(&harness, work.path(), &words);

    let without = common::keychain_like(&secrets, false);
    let before = without.text();
    assert_eq!(
        answered_otherwise(&without, commands(), true).await,
        Vec::<String>::new(),
        "not refused with `account required`"
    );
    assert_eq!(without.text(), before, "the refusals saved nothing");

    // A session that ended has no token, so no service is asked and nothing but the account part is missing.
    let with = common::keychain_like(&secrets, true);
    assert_eq!(
        answered_otherwise(&with, commands(), false).await,
        Vec::<String>::new(),
        "refused with `account required` though signed in"
    );
}
