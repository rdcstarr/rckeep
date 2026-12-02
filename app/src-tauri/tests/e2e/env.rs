//! What the environment says about the service under test and the commands that reach what the tests cannot.

use std::path::PathBuf;
use std::process::Command;

/// Whether the Google flows run, and against what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Google {
    /// `RCKEEP_E2E_GOOGLE=0` or unset: the Google flows are left out.
    Skipped,
    /// `RCKEEP_E2E_GOOGLE=1`: the service has a Google client and the composed stand-in answers for Google.
    On,
    /// `RCKEEP_E2E_GOOGLE=off`: the service has no Google client, and the only check is that the app says so.
    NotSetUp,
}

/// The service under test and the commands that go with it.
#[derive(Clone, Debug)]
pub struct Env {
    /// The service's origin, `https://host[:port]`.
    pub url: String,
    /// The PEM of the authority that vouches for the service, when it is not a public one.
    pub ca: Option<Vec<u8>>,
    /// The command that prints the newest code mailed to an address after a time.
    pub mail_cmd: String,
    /// The address of a run, with `%s` where the run's id goes.
    pub email_pattern: String,
    /// Which Google flows run.
    pub google: Google,
    /// The command that runs the SQL it is given on the service's database, when there is one.
    pub db_cmd: Option<String>,
    /// The command that deletes the account of the address it is given, and succeeds when there is none.
    pub delete_cmd: String,
    /// The file that names every address of this run before it is first used, and drops it once its account is deleted.
    pub ledger: PathBuf,
    /// The id of the run, which makes its addresses; none means a random one for each test.
    pub run_id: Option<String>,
    /// What this run may leave out on purpose: `rollback`, `google`, `google-off`.
    pub allow_skip: Vec<String>,
}

/// The variable `name`, or a panic that names it and says what it is for.
fn required(name: &str, what: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("{name} is not set: {what}"))
}

/// The variable `name`, or nothing when it is unset or empty.
fn optional(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

impl Env {
    /// Reads the environment, naming the variable that is missing when one is.
    pub fn load() -> Self {
        let ca = optional("RCKEEP_E2E_CA").map(|path| {
            std::fs::read(&path)
                .unwrap_or_else(|_| panic!("RCKEEP_E2E_CA names {path}, which cannot be read"))
        });
        let google = match optional("RCKEEP_E2E_GOOGLE").as_deref() {
            None | Some("0") => Google::Skipped,
            Some("1") => Google::On,
            Some("off") => Google::NotSetUp,
            Some(_) => panic!("RCKEEP_E2E_GOOGLE is 0, 1 or off"),
        };
        let email_pattern = required(
            "RCKEEP_E2E_EMAIL_PATTERN",
            "an address with %s where a run's id goes",
        );
        assert!(
            email_pattern.matches("%s").count() == 1,
            "RCKEEP_E2E_EMAIL_PATTERN holds %s exactly once"
        );
        Self {
            url: required("RCKEEP_E2E_URL", "the service's https address"),
            ca,
            mail_cmd: required(
                "RCKEEP_E2E_MAIL_CMD",
                "a command that prints the newest code mailed to $1 after $2",
            ),
            email_pattern,
            google,
            db_cmd: optional("RCKEEP_E2E_DB_CMD"),
            delete_cmd: required(
                "RCKEEP_E2E_DELETE_CMD",
                "a command that deletes the account of the address it is given",
            ),
            ledger: PathBuf::from(required(
                "RCKEEP_E2E_LEDGER",
                "a file that names the addresses whose accounts are not deleted yet",
            )),
            run_id: optional("RCKEEP_E2E_RUN"),
            allow_skip: optional("RCKEEP_E2E_ALLOW_SKIP")
                .unwrap_or_default()
                .split(',')
                .map(str::to_string)
                .collect(),
        }
    }

    /// Says that a test leaves itself out when the run may do without it, and stops the run when it may not.
    pub fn skipped(&self, token: &str, why: &str) -> bool {
        assert!(
            self.allow_skip.iter().any(|allowed| allowed == token),
            "{why}: the run stops, because a test that is not run proves nothing; RCKEEP_E2E_ALLOW_SKIP={token} leaves it out on purpose"
        );
        eprintln!("SKIPPED {token}: {why}");
        true
    }

    /// Runs `command` through the shell with `arguments` as `$1`, `$2` and so on, and returns what it printed when it succeeded.
    pub fn run(command: &str, arguments: &[&str], stdin: Option<&str>) -> Result<String, String> {
        use std::io::Write as _;
        use std::process::Stdio;
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(format!("{command} \"$@\""))
            .arg("sh")
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("could not start: {error}"))?;
        let mut input = child.stdin.take().expect("piped");
        if let Some(text) = stdin {
            input
                .write_all(text.as_bytes())
                .map_err(|error| format!("could not be given its input: {error}"))?;
        }
        drop(input);
        let output = child
            .wait_with_output()
            .map_err(|error| format!("could not be waited for: {error}"))?;
        if !output.status.success() {
            return Err(format!("exited with {}", output.status));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}
