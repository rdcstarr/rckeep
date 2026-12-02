//! A small client for rclone's remote-control HTTP API.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};

use super::names::Names;

/// How long a replaced definition stays in rclone's config for a call that has not built its file system from it yet.
const GRACE: Duration = Duration::from_secs(60);

/// The most bytes `get_file` reads: the records the app keeps in the vault are a few hundred, and what the storage puts in their place is not read whole.
const SMALL_FILE: usize = 64 * 1024;

/// The host that requests name, because HTTP needs one; the socket is all that is ever connected to.
const BASE: &str = "http://localhost";

/// Why a call to rclone failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// rclone could not be started or never became ready.
    #[error("rclone could not be started: {0}")]
    Start(String),
    /// A path that could leave the file system it is asked in.
    #[error("this path is not read: {0}")]
    Path(String),
    /// The storage lists something under the names that the words give, and nothing of it could be decrypted.
    #[error("the storage lists this archive and none of it could be read")]
    Unproven,
    /// The HTTP call to rclone itself failed.
    #[error("rclone did not answer: {0}")]
    Transport(String),
    /// rclone answered with an error, usually relaying the storage's own.
    #[error("{message}")]
    Rc {
        /// The HTTP status rclone answered with.
        status: u16,
        /// The error text rclone reports.
        message: String,
    },
}

impl Error {
    /// The text a classifier reads: rclone's own message, or the transport failure.
    pub fn message(&self) -> &str {
        match self {
            Error::Start(text) | Error::Path(text) | Error::Transport(text) => text,
            Error::Unproven => "",
            Error::Rc { message, .. } => message,
        }
    }

    /// The HTTP status rclone answered with, when it answered at all.
    pub fn status(&self) -> Option<u16> {
        match self {
            Error::Rc { status, .. } => Some(*status),
            _ => None,
        }
    }
}

/// An authenticated handle to one running `rclone rcd`.
#[derive(Clone)]
pub struct RcClient {
    http: reqwest::Client,
    user: String,
    pass: String,
    names: Arc<Names>,
    grace: Duration,
}

impl RcClient {
    /// Builds a client for the rcd listening on the Unix socket `socket` with the given credentials.
    pub fn new(socket: &Path, user: String, pass: String) -> Self {
        // A system proxy must never see these calls, which carry the storage keys.
        let http = reqwest::Client::builder()
            .unix_socket(socket)
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("a client without custom TLS settings always builds");
        Self {
            http,
            user,
            pass,
            names: Arc::default(),
            grace: GRACE,
        }
    }

    /// Calls one rc method with JSON parameters and returns its JSON answer; the remotes named in them are the current ones.
    pub async fn call(&self, method: &str, mut params: Value) -> Result<Value, Error> {
        self.names.parameters(method, &mut params);
        self.ask(method, params).await
    }

    /// Sends one rc method with JSON parameters as they are.
    async fn ask(&self, method: &str, params: Value) -> Result<Value, Error> {
        let response = self
            .http
            .post(format!("{BASE}/{method}"))
            .basic_auth(&self.user, Some(&self.pass))
            .json(&params)
            .send()
            .await
            .map_err(|error| Error::Transport(error.without_url().to_string()))?;
        Self::answer(response).await
    }

    /// Writes `content` as the object `name` inside the directory `remote` of the file system `fs`.
    pub async fn upload_file(
        &self,
        fs: &str,
        remote: &str,
        name: &str,
        content: Vec<u8>,
    ) -> Result<(), Error> {
        let form = Form::new().part("file", Part::bytes(content).file_name(name.to_string()));
        let response = self
            .http
            .post(format!("{BASE}/operations/uploadfile"))
            .query(&[
                ("fs", self.names.file_system(fs).as_str()),
                ("remote", remote),
            ])
            .basic_auth(&self.user, Some(&self.pass))
            .multipart(form)
            .send()
            .await
            .map_err(|error| Error::Transport(error.without_url().to_string()))?;
        Self::answer(response).await.map(|_| ())
    }

    /// The address of the object `path` of the file system `fs` at rcd's file server, every part of it encoded.
    ///
    /// The server takes `[file system]/path` from the address and opens any file system named there, so a part that climbs out is refused.
    fn address(&self, fs: &str, path: &str) -> Result<Url, Error> {
        let mut address = Url::parse(BASE).expect("a constant address always parses");
        let mut parts = address
            .path_segments_mut()
            .expect("an http address has a path");
        parts.push(&format!("[{}]", self.names.file_system(fs)));
        for part in path.split('/') {
            parts.push(part);
        }
        drop(parts);
        // Judged by what came of it: an address drops tabs and line breaks, and with them a part can turn into one that climbs out.
        let asked = path.split('/').count() + 1;
        let made = address.path_segments().map_or(0, Iterator::count);
        let climbs = path
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.contains(['\t', '\n', '\r']));
        if climbs || made != asked {
            return Err(Error::Path(path.to_string()));
        }
        Ok(address)
    }

    /// Reads the object `path` of the file system `fs` through rcd's file server, or `None` when there is none or it is larger than `SMALL_FILE`.
    pub async fn get_file(&self, fs: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let mut response = self
            .http
            .get(self.address(fs, path)?)
            .basic_auth(&self.user, Some(&self.pass))
            .send()
            .await
            .map_err(|error| Error::Transport(error.without_url().to_string()))?;
        match response.status().as_u16() {
            404 => Ok(None),
            200 => {
                let mut content = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|error| Error::Transport(error.without_url().to_string()))?
                {
                    if content.len() + chunk.len() > SMALL_FILE {
                        return Ok(None);
                    }
                    content.extend_from_slice(&chunk);
                }
                Ok(Some(content))
            }
            status => Err(Error::Rc {
                status,
                message: response.text().await.unwrap_or_default(),
            }),
        }
    }

    /// Reads bytes `start` to `end` (inclusive) of the object `path` of `fs` with an HTTP range request.
    pub async fn get_range(
        &self,
        fs: &str,
        path: &str,
        start: u64,
        end: u64,
    ) -> Result<Vec<u8>, Error> {
        let response = self
            .http
            .get(self.address(fs, path)?)
            .basic_auth(&self.user, Some(&self.pass))
            .header("Range", format!("bytes={start}-{end}"))
            .send()
            .await
            .map_err(|error| Error::Transport(error.without_url().to_string()))?;
        let status = response.status().as_u16();
        if status != 206 {
            // A server that ignores Range would answer 200 with the whole object: never accept that silently.
            return Err(Error::Rc {
                status,
                message: format!(
                    "range request not honoured: {}",
                    response.text().await.unwrap_or_default()
                ),
            });
        }
        response
            .bytes()
            .await
            .map(|bytes| bytes.to_vec())
            .map_err(|error| Error::Transport(error.without_url().to_string()))
    }

    /// Defines (or replaces) the remote `name` of type `kind`; password options are obscured by rclone.
    ///
    /// rclone gets a name nobody used, so nothing it kept of the old definition is ever used for the new one. The definition that was
    /// replaced stays in its config for `grace`, for the calls that began with it.
    pub async fn create_remote(
        &self,
        name: &str,
        kind: &str,
        parameters: &[(&str, String)],
    ) -> Result<(), Error> {
        // A remote inside another is named as it is now, so the two belong together.
        let parameters: serde_json::Map<String, Value> = parameters
            .iter()
            .map(|(key, value)| {
                let value = match *key {
                    "remote" => self.names.file_system(value),
                    _ => value.clone(),
                };
                (key.to_string(), Value::String(value))
            })
            .collect();
        let unused = self.names.unused(name);
        self.ask(
            "config/create",
            json!({
                "name": unused,
                "type": kind,
                "parameters": parameters,
                "opt": { "obscure": true },
            }),
        )
        .await?;
        if let Some(replaced) = self.names.define(name, unused) {
            let (client, name) = (self.clone(), name.to_string());
            tokio::spawn(async move {
                tokio::time::sleep(client.grace).await;
                // One that was deleted with the remote meanwhile is not there any more.
                if client.names.retire(&name, &replaced) {
                    let _ = client
                        .ask("config/delete", json!({ "name": replaced }))
                        .await;
                }
            });
        }
        Ok(())
    }

    /// Removes the remote `name` from the in-memory config, with every definition of it there was.
    pub async fn delete_remote(&self, name: &str) -> Result<(), Error> {
        let mut result = Ok(());
        for definition in self.names.forget(name) {
            result = result.and(
                self.ask("config/delete", json!({ "name": definition }))
                    .await
                    .map(|_| ()),
            );
        }
        // The file systems of a remote that is gone are dropped too, with the keys they hold.
        result.and(self.ask("fscache/clear", json!({})).await.map(|_| ()))
    }

    /// Returns `clear` in rclone's obscured form, the one environment-variable remotes expect.
    pub async fn obscure(&self, clear: &str) -> Result<String, Error> {
        let answer = self.call("core/obscure", json!({ "clear": clear })).await?;
        Ok(answer["obscured"].as_str().unwrap_or_default().to_string())
    }

    /// Turns an rc HTTP response into its JSON body or the error rclone reported.
    async fn answer(response: reqwest::Response) -> Result<Value, Error> {
        let status = response.status();
        let body: Value = response
            .json()
            .await
            .map_err(|error| Error::Transport(error.without_url().to_string()))?;
        if status.is_success() {
            return Ok(body);
        }
        Err(Error::Rc {
            status: status.as_u16(),
            message: body["error"]
                .as_str()
                .unwrap_or("unknown rclone error")
                .to_string(),
        })
    }
}
