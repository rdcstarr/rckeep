//! The rclone sidecar: its process, its HTTP control client, its jobs and its one-shot checks.

pub mod check;
pub mod jobs;
mod names;
pub mod rc;

use std::ffi::OsString;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use rand::RngExt;
use rand::distr::Alphanumeric;
use serde_json::json;
use tempfile::TempDir;
use tokio::process::{Child, Command};

pub use rc::{Error, RcClient};

/// One running `rclone rcd` behind a Unix socket of its own, killed when the engine is dropped or shut down.
pub struct Engine {
    client: RcClient,
    binary: PathBuf,
    child: Mutex<Child>,
    folder: TempDir,
}

impl Engine {
    /// Starts rcd from `binary` on a socket in a new private folder, with random credentials and an in-memory config.
    pub async fn start(binary: &Path) -> Result<Self, Error> {
        let folder = private_folder().map_err(|error| Error::Start(error.to_string()))?;
        let socket = folder.path().join("rc");
        let user = random_token();
        let pass = random_token();
        let mut child = rcd(binary, &socket, &user, &pass)
            .spawn()
            .map_err(|error| Error::Start(error.to_string()))?;
        let client = RcClient::new(&socket, user, pass);
        for _ in 0..100 {
            if let Some(status) = child
                .try_wait()
                .map_err(|error| Error::Start(error.to_string()))?
            {
                return Err(Error::Start(format!("rclone exited with {status}")));
            }
            if client.call("core/version", json!({})).await.is_ok() {
                return Ok(Self {
                    client,
                    binary: binary.to_path_buf(),
                    child: Mutex::new(child),
                    folder,
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(Error::Start("rclone did not answer in time".into()))
    }

    /// The client that talks to this engine's rcd.
    pub fn client(&self) -> &RcClient {
        &self.client
    }

    /// The rclone binary this engine runs, for the one-shot commands that need their own process.
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    /// The process id of rcd, or `None` once the process has been reaped.
    pub fn pid(&self) -> Option<u32> {
        self.child.lock().ok()?.id()
    }

    /// Kills the rcd process and removes its folder; the app calls it on exit, when destructors do not run.
    pub fn shutdown(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.start_kill();
        }
        let _ = std::fs::remove_dir_all(self.folder.path());
    }
}

/// A new folder that only this account can enter, which is what keeps every other one from rcd's socket.
///
/// Its name is short and it sits in the temp folder itself, because a Mac takes no more than 103 bytes for the path of a socket.
fn private_folder() -> std::io::Result<TempDir> {
    tempfile::Builder::new()
        .prefix("rckeep-rc-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
}

/// The command that runs rcd from `binary` on `socket`, with the given credentials.
fn rcd(binary: &Path, socket: &Path, user: &str, pass: &str) -> Command {
    let mut address = OsString::from("unix://");
    address.push(socket);
    let mut command = Command::new(binary);
    command
        .args(["rcd", "--rc-addr"])
        .arg(address)
        // `--rc-serve` lets `get_file` read a small object without a process per read.
        .args(["--rc-serve", "--config", ""])
        // rclone would listen there as well: its arguments do not replace this one.
        .env_remove("RCLONE_RC_ADDR")
        // Credentials go through the environment: arguments are visible to every local user in `ps`.
        .env("RCLONE_RC_USER", user)
        .env("RCLONE_RC_PASS", pass)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

/// A random 32-character alphanumeric secret.
fn random_token() -> String {
    rand::rng()
        .sample_iter(Alphanumeric)
        .take(32)
        .map(char::from)
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The pinned rclone, started, and the client that talks to it.
    pub(crate) async fn started() -> (Engine, RcClient) {
        let triple = if cfg!(target_os = "macos") {
            if cfg!(target_arch = "aarch64") {
                "aarch64-apple-darwin"
            } else {
                "x86_64-apple-darwin"
            }
        } else {
            "x86_64-unknown-linux-gnu"
        };
        let binary =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("binaries/rclone-{triple}"));
        let engine = Engine::start(&binary).await.unwrap();
        let client = engine.client().clone();
        (engine, client)
    }

    #[test]
    fn rcd_is_told_of_its_socket_and_of_nothing_else_to_listen_on() {
        let command = rcd(Path::new("rclone"), Path::new("/a b/rc"), "name", "secret");
        let command = command.as_std();
        let arguments: Vec<_> = command.get_args().collect();
        assert_eq!(
            arguments,
            [
                "rcd",
                "--rc-addr",
                "unix:///a b/rc",
                "--rc-serve",
                "--config",
                ""
            ]
        );
        let environment: Vec<_> = command.get_envs().collect();
        assert_eq!(
            environment,
            [
                ("RCLONE_RC_ADDR".as_ref(), None),
                ("RCLONE_RC_PASS".as_ref(), Some("secret".as_ref())),
                ("RCLONE_RC_USER".as_ref(), Some("name".as_ref())),
            ]
        );
    }
}
