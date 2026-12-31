//! Queue depths and job rows, with job data reduced to field names and types.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use laravel::db::{self, col};
use laravel::queue::QueueManager;
use laravel::time::Timestamp;
use serde::Serialize;
use serde_json::Value;

use super::redact;

const KNOWN_QUEUES: [&str; 3] = ["default", "deploys", "workflows"];
const MAX_ROWS: u64 = 100;
/// The only job the inspector may delete from a queue.
const TEST_JOB: &str = "DevProbe";

#[derive(Serialize)]
pub struct Depth {
    pub queue: String,
    pub pending: u64,
    pub delayed: u64,
    pub reserved: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub queue: String,
    pub job: String,
    pub attempts: Option<i64>,
    pub running: bool,
    /// Unix seconds.
    pub at: i64,
    pub data: Value,
    /// The error's size only: its text can quote what the job was given.
    pub error_bytes: Option<usize>,
    pub test: bool,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub depths: Vec<Depth>,
    pub jobs: Vec<Job>,
    pub failed: Vec<Job>,
}

/// The job's name and the shape of its data.
fn describe(payload: &str) -> (String, Value) {
    let payload: Value = serde_json::from_str(payload).unwrap_or_default();
    let name = payload["display_name"]
        .as_str()
        .or_else(|| payload["job"].as_str())
        .unwrap_or("unknown");
    (redact::short_name(name).to_string(), redact::shape(&payload["data"]))
}

fn is_test(job: &str) -> bool {
    job.ends_with(TEST_JOB)
}

async fn pending() -> laravel::Result<Vec<Job>> {
    let rows = db::table("jobs")
        .select(["id", "queue", "payload", "attempts", "created_at"])
        .order_by(col("id").desc())
        .limit(MAX_ROWS)
        .get::<(i64, String, String, i64, Timestamp)>()
        .await?;
    // A reserved row is one a worker is running.
    let reserved: BTreeSet<i64> = db::table("jobs")
        .filter(col("reserved_at").is_not_null())
        .pluck::<i64>("id")
        .await?
        .into_iter()
        .collect();
    Ok(rows
        .into_iter()
        .map(|(id, queue, payload, attempts, created_at)| {
            let (job, data) = describe(&payload);
            Job {
                id: id.to_string(),
                queue,
                test: is_test(&job),
                job,
                attempts: Some(attempts),
                running: reserved.contains(&id),
                at: created_at.as_second(),
                data,
                error_bytes: None,
            }
        })
        .collect())
}

async fn failed() -> laravel::Result<Vec<Job>> {
    let rows = db::table("failed_jobs")
        .select(["job_id", "queue", "payload", "error", "failed_at"])
        .order_by(col("id").desc())
        .limit(MAX_ROWS)
        .get::<(String, String, String, String, Timestamp)>()
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, queue, payload, error, failed_at)| {
            let (job, data) = describe(&payload);
            Job {
                id,
                queue,
                test: is_test(&job),
                job,
                attempts: None,
                running: false,
                at: failed_at.as_second(),
                data,
                error_bytes: Some(error.len()),
            }
        })
        .collect())
}

pub async fn snapshot(manager: &QueueManager) -> laravel::Result<Snapshot> {
    let jobs = pending().await?;
    let mut queues: BTreeSet<String> = KNOWN_QUEUES.map(String::from).into();
    queues.extend(jobs.iter().map(|job| job.queue.clone()));
    let connection = laravel::config().queue.default.clone();
    let mut depths = Vec::with_capacity(queues.len());
    for queue in queues {
        if let Some(sizes) = manager.sizes(&connection, &queue).await? {
            depths.push(Depth {
                queue,
                pending: sizes.pending,
                delayed: sizes.delayed,
                reserved: sizes.reserved,
            });
        }
    }
    Ok(Snapshot {
        depths,
        jobs,
        failed: failed().await?,
    })
}

/// Deletes the test jobs no worker has taken, and returns how many.
pub async fn clear_tests() -> laravel::Result<u64> {
    let mut deleted = 0;
    for job in pending().await?.into_iter().filter(|job| job.test && !job.running) {
        if let Ok(id) = job.id.parse::<i64>() {
            deleted += db::table("jobs")
                .filter(col("id").eq(id) & col("reserved_at").is_null())
                .delete()
                .await?;
        }
    }
    Ok(deleted)
}

pub async fn forget(id: &str) -> laravel::Result<bool> {
    Ok(db::table("failed_jobs")
        .filter(col("job_id").eq(id.to_string()))
        .delete()
        .await?
        > 0)
}

pub async fn has_failed(id: &str) -> laravel::Result<bool> {
    db::table("failed_jobs")
        .filter(col("job_id").eq(id.to_string()))
        .exists()
        .await
}

/// Runs the framework's `queue:retry`, which only a console command can, so the job's unique lock
/// and attempt count are handled as by hand.
pub fn retry(executable: PathBuf, id: &str) -> Result<(), String> {
    let status = Command::new(executable)
        .args(["queue:retry", id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .map_err(|error| format!("`queue:retry` could not run: {error}"))?;
    match status.success() {
        true => Ok(()),
        false => Err("`queue:retry` failed; see the panel's log.".to_string()),
    }
}
