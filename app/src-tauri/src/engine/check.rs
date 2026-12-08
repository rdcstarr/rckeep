//! Verification of an encrypted copy with `rclone cryptcheck`, run as its own short-lived process.
//!
//! The rc `operations/check` compares sizes only on a crypt remote (its hash type is `none`), and
//! `core/command` starts a subprocess that cannot see rcd's in-memory remotes, so the check
//! gets its own `rclone` whose remotes are defined through environment variables.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::file_position;

/// How often the check is asked how far it has read.
const FOLLOW_EVERY: Duration = Duration::from_millis(250);

/// The environment variables that define the remote `name` of type `kind` with the given options.
pub fn remote_env(name: &str, kind: &str, parameters: &[(&str, String)]) -> Vec<(String, String)> {
    let prefix = format!("RCLONE_CONFIG_{}", name.to_uppercase());
    let mut env = vec![(format!("{prefix}_TYPE"), kind.to_string())];
    env.extend(
        parameters
            .iter()
            .map(|(key, value)| (format!("{prefix}_{}", key.to_uppercase()), value.clone())),
    );
    env
}

/// What rclone's log holds when the storage reported no hash for a file: the file then counts as a match, whatever it holds.
const NOT_COMPARED: &str = "hashes could not be checked";

/// Re-encrypts `local` with each stored file's nonce and compares hashes against `remote`.
///
/// Of a whole folder, `.DS_Store` and `._*` files are left out on both sides.
/// A storage that reports no hash is read back and compared whole. With `only`, just that one file of `local` is compared, found by name in `remote` without
/// listing it (rclone cannot check a single file against a crypt remote any other way). With `watched`, `progress` hears how far the check has read into that file
/// whenever that can be learned, and `None` once it reads what it cannot follow. Dropping
/// the returned future kills the process, which is how a cancel stops it. Success means every
/// file matched; the error carries the tail of rclone's log otherwise.
pub async fn cryptcheck(
    binary: &Path,
    env: &[(String, String)],
    local: &Path,
    remote: &str,
    only: Option<&str>,
    watched: Option<&Path>,
    mut progress: impl FnMut(Option<u64>),
) -> Result<(), String> {
    let log = run(
        binary,
        env,
        &["cryptcheck"],
        local,
        remote,
        only,
        watched,
        &mut progress,
    )
    .await?;
    if log.contains(NOT_COMPARED) {
        // Reading the copy back is not a read of the original that can be followed.
        progress(None);
        run(
            binary,
            env,
            &["check", "--download"],
            local,
            remote,
            only,
            None,
            &mut progress,
        )
        .await?;
    }
    Ok(())
}

/// Runs one rclone check of `local` against `remote` and returns its log, telling `progress` how far it has read into `watched`; a
/// difference is an error.
#[allow(clippy::too_many_arguments)]
async fn run(
    binary: &Path,
    env: &[(String, String)],
    check: &[&str],
    local: &Path,
    remote: &str,
    only: Option<&str>,
    watched: Option<&Path>,
    progress: &mut impl FnMut(Option<u64>),
) -> Result<String, String> {
    let mut command = Command::new(binary);
    // The log says what was not compared, so nothing in the environment may make it quieter.
    command
        .args(check)
        .args(["--config", "", "--log-level", "NOTICE"]);
    if only.is_some() {
        // `-L` because the caller points at the original through a symlink named like the archive.
        command.args(["-L", "--files-from", "-"]);
    } else {
        // A folder archive keeps its symlinks as links, so they are compared as links. The Mac's own files are stored as they are but not
        // compared: Finder rewrites them while the check runs. A pattern with no leading slash matches in every folder.
        command
            .arg("--links")
            .args(["--exclude", ".DS_Store", "--exclude", "._*"]);
    }
    let mut child = command
        .arg(local)
        .arg(remote)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdin = child.stdin.take().expect("stdin was piped");
    if let Some(name) = only {
        stdin
            .write_all(format!("{name}\n").as_bytes())
            .await
            .map_err(|error| error.to_string())?;
    }
    drop(stdin);
    let pid = child.id();
    let output = child.wait_with_output();
    tokio::pin!(output);
    let output = loop {
        tokio::select! {
            output = &mut output => break output.map_err(|error| error.to_string())?,
            () = tokio::time::sleep(FOLLOW_EVERY), if watched.is_some() => {
                // Before rclone opens the file and after it closes it there is nothing to read, which is not news.
                if let Some(read) = pid.zip(watched).and_then(|(pid, file)| file_position::read_so_far(pid, file)) {
                    progress(Some(read));
                }
            }
        }
    };
    let log = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        return Ok(log.into_owned());
    }
    let tail: Vec<&str> = log.lines().rev().take(5).collect();
    Err(tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
}
