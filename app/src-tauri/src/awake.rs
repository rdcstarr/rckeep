//! Keeps the Mac from sleeping while transfers run, with `caffeinate` held for as long as the queue is busy.

use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// A command to hold while work is in progress, and the child currently holding it.
pub struct Awake {
    command: Option<(String, Vec<String>)>,
    held: Mutex<Option<Child>>,
}

impl Awake {
    /// `caffeinate -i -w <this app's pid>` on macOS, nothing anywhere else.
    pub fn system() -> Self {
        let command = cfg!(target_os = "macos").then(|| {
            (
                "caffeinate".to_string(),
                vec!["-i".into(), "-w".into(), std::process::id().to_string()],
            )
        });
        Self {
            command,
            held: Mutex::new(None),
        }
    }

    /// Holds `program` with `args` instead of `caffeinate`, which is how tests watch the start and stop.
    pub fn with_command(program: &str, args: &[&str]) -> Self {
        Self {
            command: Some((
                program.to_string(),
                args.iter().map(|arg| arg.to_string()).collect(),
            )),
            held: Mutex::new(None),
        }
    }

    /// Does nothing at all.
    pub fn none() -> Self {
        Self {
            command: None,
            held: Mutex::new(None),
        }
    }

    /// Starts holding, if the command exists and is not already running.
    pub fn hold(&self) {
        let (Some((program, args)), Ok(mut held)) = (&self.command, self.held.lock()) else {
            return;
        };
        if held.is_none() {
            *held = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
        }
    }

    /// Stops holding.
    pub fn release(&self) {
        if let Ok(mut held) = self.held.lock()
            && let Some(mut child) = held.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Whether the held command is running right now.
    pub fn is_holding(&self) -> bool {
        self.held.lock().is_ok_and(|held| held.is_some())
    }
}

impl Drop for Awake {
    /// Never leaves a held command behind.
    fn drop(&mut self) {
        self.release();
    }
}
