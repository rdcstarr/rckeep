//! A storage of one test's own: the app's rclone serving a folder over S3 with keys made for this run.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rand::Rng as _;
use rckeep_lib::connection::ConnectionInput;
use tempfile::TempDir;

use super::common::{free_port, rclone};

/// An access key and its secret, made for one run and never reused.
#[derive(Clone)]
pub struct Keys {
    /// The access key id.
    pub id: String,
    /// The secret key.
    pub secret: String,
}

impl Keys {
    /// A key pair of random characters.
    fn make() -> Self {
        let mut bytes = [0u8; 20];
        rand::rng().fill_bytes(&mut bytes);
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Self {
            id: format!("e2e{}", &hex[..12]),
            secret: hex[12..].to_string(),
        }
    }

    /// The pair as `--auth-key` takes it.
    fn pair(&self) -> String {
        format!("{},{}", self.id, self.secret)
    }
}

/// An S3 endpoint over a temporary folder whose subfolders are buckets; it ends with the value.
pub struct Storage {
    /// What is served.
    dir: TempDir,
    /// The running server.
    child: Child,
    /// The loopback port it listens on.
    port: u16,
    /// The keys it accepts.
    pub keys: Vec<Keys>,
}

impl Storage {
    /// Starts a storage that accepts one fresh key pair and holds `bucket`.
    pub async fn start(bucket: &str) -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join(bucket)).unwrap();
        let keys = vec![Keys::make()];
        let (child, port) = serve(dir.path(), &keys, None).await;
        Self {
            dir,
            child,
            port,
            keys,
        }
    }

    /// The address clients reach it at.
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The four values that connect to `bucket` with the key at `which`.
    pub fn input(&self, bucket: &str, which: usize) -> ConnectionInput {
        ConnectionInput {
            address: self.address(),
            bucket: bucket.to_string(),
            access_key_id: self.keys[which].id.clone(),
            secret_key: self.keys[which].secret.clone(),
        }
    }

    /// Makes a second key pair that is accepted from now on, as the owner makes one at his provider.
    pub async fn add_key(&mut self) {
        self.keys.push(Keys::make());
        self.restart().await;
    }

    /// Stops accepting the first key pair, as the owner deletes the old key at his provider.
    pub async fn revoke_first_key(&mut self) {
        self.keys.remove(0);
        self.restart().await;
    }

    /// Starts the server again on the same port with the keys it has now.
    async fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let (child, port) = serve(self.dir.path(), &self.keys, Some(self.port)).await;
        self.child = child;
        self.port = port;
    }
}

impl Drop for Storage {
    /// Stops the served endpoint.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts `rclone serve s3` over `dir`, on `port` when it is given and on a free one otherwise, and waits until it listens.
async fn serve(dir: &std::path::Path, keys: &[Keys], port: Option<u16>) -> (Child, u16) {
    for _ in 0..20 {
        let port = port.unwrap_or_else(free_port);
        let mut command = Command::new(rclone());
        command
            .args(["serve", "s3"])
            .arg(dir)
            .args(["--addr", &format!("127.0.0.1:{port}")])
            .args(["--config", ""])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Through the environment, so that no secret is on the command line for `ps` to show; each pair is one quoted field of the list.
        let pairs: Vec<String> = keys
            .iter()
            .map(|key| format!("\"{}\"", key.pair()))
            .collect();
        command.env("RCLONE_AUTH_KEY", pairs.join(","));
        let mut child = command.spawn().unwrap();
        for _ in 0..100 {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                // Somebody else's server answers on that port too, so one that fails to bind must have the time to say so.
                tokio::time::sleep(Duration::from_millis(150)).await;
                if child.try_wait().unwrap().is_none() {
                    return (child, port);
                }
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = child.kill();
        let _ = child.wait();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("rclone serve s3 could not be started");
}
