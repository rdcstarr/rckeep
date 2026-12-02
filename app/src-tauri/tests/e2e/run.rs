//! One test's own accounts: the addresses it uses, the codes mailed to them, and their deletion when the test ends.

use std::io::Write as _;
use std::sync::Mutex;
use std::time::Duration;

use rand::Rng as _;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::env::Env;

/// How long a mailed code is waited for before the test says it never came.
const MAIL_PATIENCE: Duration = Duration::from_secs(90);

/// The labels of every address a test uses. A run that is given an id makes every one of them, so that a service that lets only
/// listed addresses register can be given the list first: `app/scripts/e2e/addresses.sh` prints it from here.
pub const LABELS: [&str; 9] = [
    "create", "share", "others", "password", "recover", "wrong", "weak", "nobody", "rollback",
];

/// The labels of the Google identities, which are Gmail addresses and exist only against the composed service.
pub const GOOGLE_LABELS: [&str; 3] = ["approve", "answers", "settings"];

/// Serialises the writes to the ledger file, which the tests of one process share.
static LEDGER: Mutex<()> = Mutex::new(());

/// The accounts one test made, which are deleted when it ends, whether it passed or not.
pub struct Run {
    /// The service and its commands.
    pub env: Env,
    /// The id of this run, which makes its addresses.
    id: String,
    /// The addresses handed out, which may have an account.
    addresses: Mutex<Vec<String>>,
}

impl Run {
    /// A run with the id the environment gives, or a fresh one.
    pub fn new(env: Env) -> Self {
        let id = env.run_id.clone().unwrap_or_else(|| {
            let mut bytes = [0u8; 4];
            rand::rng().fill_bytes(&mut bytes);
            bytes.iter().map(|byte| format!("{byte:02x}")).collect()
        });
        assert!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()),
            "RCKEEP_E2E_RUN is lower-case letters and digits"
        );
        Self {
            env,
            id,
            addresses: Mutex::new(Vec::new()),
        }
    }

    /// Hands out `address`, which is written to the ledger before anything is sent to it.
    fn issue(&self, label: &str, address: String) -> String {
        assert!(
            LABELS.contains(&label) || GOOGLE_LABELS.contains(&label),
            "{label} is in neither list of labels"
        );
        let _guard = LEDGER.lock().unwrap();
        let mut ledger = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.env.ledger)
            .unwrap_or_else(|error| panic!("the ledger cannot be written: {error}"));
        writeln!(ledger, "{address}").expect("the ledger is written");
        ledger.sync_all().expect("the ledger is on disk");
        self.addresses.lock().unwrap().push(address.clone());
        address
    }

    /// Drops `address` from the ledger once its account is gone.
    fn forget(&self, address: &str) {
        let _guard = LEDGER.lock().unwrap();
        let kept: String = std::fs::read_to_string(&self.env.ledger)
            .unwrap_or_default()
            .lines()
            .filter(|line| *line != address)
            .map(|line| format!("{line}\n"))
            .collect();
        // Written beside it and renamed over it, so that an interruption leaves the old ledger or the new one, never half of one.
        let next = self.env.ledger.with_extension("next");
        std::fs::write(&next, kept).expect("the ledger is written");
        std::fs::rename(&next, &self.env.ledger).expect("the ledger is replaced");
    }

    /// An address for this run and `label`, to be mailed to and deleted afterwards.
    pub fn address(&self, label: &str) -> String {
        let address = self
            .env
            .email_pattern
            .replace("%s", &format!("{}-{label}", self.id));
        self.issue(label, address)
    }

    /// A Google identity of this run: a Gmail address and the subject Google would know it by.
    pub fn google_identity(&self, label: &str) -> (String, String) {
        let address = self.issue(label, format!("rckeep-e2e-{}-{label}@gmail.com", self.id));
        (address, format!("e2e-{}-{label}", self.id))
    }

    /// The time now as the mail command is told it, so that only a code mailed after it counts.
    pub fn now() -> String {
        OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .expect("a time is always writable")
    }

    /// The newest eight-digit code mailed to `address` after `since`, waiting for it to arrive.
    pub async fn code(&self, address: &str, since: &str) -> String {
        let deadline = std::time::Instant::now() + MAIL_PATIENCE;
        loop {
            let command = self.env.mail_cmd.clone();
            let (to, from) = (address.to_string(), since.to_string());
            let said = tokio::task::spawn_blocking(move || Env::run(&command, &[&to, &from], None))
                .await
                .expect("the mail command ran");
            match said {
                Ok(code) if code.len() == 8 && code.bytes().all(|byte| byte.is_ascii_digit()) => {
                    return code;
                }
                other if std::time::Instant::now() > deadline => panic!(
                    "no code was mailed to {address} within {} seconds: the mail command {}",
                    MAIL_PATIENCE.as_secs(),
                    match other {
                        Ok(_) => "printed something that is not eight digits".to_string(),
                        Err(why) => why,
                    }
                ),
                _ => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    }

    /// Runs `sql` on the service's database, or says that this run has no way to.
    pub fn sql(&self, sql: &str) -> Option<String> {
        let command = self.env.db_cmd.as_deref()?;
        Some(
            Env::run(command, &[], Some(sql))
                .unwrap_or_else(|why| panic!("the database command {why}")),
        )
    }
}

impl Drop for Run {
    /// Deletes every account this run may have made, and fails the test when one stays: its address is still in the ledger.
    fn drop(&mut self) {
        let mut stayed = Vec::new();
        for address in self.addresses.lock().unwrap().iter() {
            match Env::run(&self.env.delete_cmd, &[address], None) {
                Ok(_) => self.forget(address),
                Err(why) => stayed.push(format!("{address} ({why})")),
            }
        }
        if stayed.is_empty() {
            return;
        }
        let message = format!(
            "the accounts of these addresses were not deleted and are still in the ledger: {}",
            stayed.join(", ")
        );
        // A test that is already failing says so itself; a second panic would abort the whole run.
        if std::thread::panicking() {
            eprintln!("{message}");
        } else {
            panic!("{message}");
        }
    }
}
