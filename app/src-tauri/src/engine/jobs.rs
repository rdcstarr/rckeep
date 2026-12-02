//! Asynchronous rc jobs: start one, follow its progress, stop it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::rc::{Error, RcClient};

/// How often a running job is asked for its status and byte counters.
const POLL: Duration = Duration::from_millis(250);

/// A snapshot of how far a job has got.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    /// Bytes moved so far.
    pub bytes: u64,
    /// Bytes expected in total, as far as rclone knows yet.
    pub total_bytes: u64,
    /// Seconds left, when rclone can estimate them.
    pub eta_seconds: Option<u64>,
}

/// How a job ended.
#[derive(Debug, PartialEq)]
pub enum JobOutcome {
    /// The job finished; carries the output of its rc method.
    Done(Value),
    /// The job failed with rclone's error text.
    Failed(String),
    /// The job was stopped on request.
    Cancelled,
}

/// A running rc job that can be followed and stopped from different tasks.
#[derive(Clone)]
pub struct Job {
    client: RcClient,
    id: i64,
    group: String,
    stopped: Arc<AtomicBool>,
}

impl RcClient {
    /// Starts `method` as an asynchronous job and returns its handle.
    pub async fn start_job(&self, method: &str, mut params: Value) -> Result<Job, Error> {
        params["_async"] = json!(true);
        let started = self.call(method, params).await?;
        let id = started["jobid"].as_i64().unwrap_or_default();
        // rclone names the stats group of an async job after its id.
        Ok(Job {
            client: self.clone(),
            id,
            group: format!("job/{id}"),
            stopped: Arc::new(AtomicBool::new(false)),
        })
    }
}

impl Job {
    /// Asks rclone to stop the job; `wait` then reports it as cancelled.
    pub async fn stop(&self) -> Result<(), Error> {
        self.stopped.store(true, Ordering::SeqCst);
        self.client
            .call("job/stop", json!({ "jobid": self.id }))
            .await
            .map(|_| ())
    }

    /// Follows the job to its end, reporting progress on every poll including the last one.
    pub async fn wait(&self, mut on_progress: impl FnMut(Progress)) -> Result<JobOutcome, Error> {
        loop {
            let status = self
                .client
                .call("job/status", json!({ "jobid": self.id }))
                .await?;
            // Read after the status so the counters of a finished job are final.
            on_progress(self.progress().await?);
            if status["finished"].as_bool().unwrap_or(false) {
                let _ = self
                    .client
                    .call("core/stats-delete", json!({ "group": self.group }))
                    .await;
                return Ok(self.outcome(&status));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Reads the byte counters of this job's stats group.
    async fn progress(&self) -> Result<Progress, Error> {
        let stats = self
            .client
            .call("core/stats", json!({ "group": self.group }))
            .await?;
        Ok(Progress {
            bytes: stats["bytes"].as_u64().unwrap_or_default(),
            total_bytes: stats["totalBytes"].as_u64().unwrap_or_default(),
            eta_seconds: stats["eta"].as_f64().map(|eta| eta.round() as u64),
        })
    }

    /// Classifies a finished job's status as done, failed or cancelled.
    fn outcome(&self, status: &Value) -> JobOutcome {
        if self.stopped.load(Ordering::SeqCst) && status["success"] != json!(true) {
            return JobOutcome::Cancelled;
        }
        if status["success"].as_bool().unwrap_or(false) {
            return JobOutcome::Done(status["output"].clone());
        }
        JobOutcome::Failed(status["error"].as_str().unwrap_or_default().to_string())
    }
}
