//! Background jobs, shown in the UI while they run.
//!
//! Every job has an [`UpdateChannel`] for its progress and for the jobs it starts itself:
//!
//! ```ignore
//! UpdateChannel::default()
//!     .run("embedding", "Embed new mail", |updates| async move {
//!         updates.report(Progress::Update { completed: 3, out_of: Some(10) });
//!         updates.run("model", "Load the model", load_model).await
//!     })
//!     .await
//! ```
//!
//! The frontend reads `list_jobs` once and then follows the [`Job`] events (`src/lib/useJobs.ts`).
//! Every event carries the whole job, so a missed one is repaired by the next.

use std::{
    fmt::Display,
    future::Future,
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use ecow::EcoString;
use serde::Serialize;
use tauri::{ipc::Channel, AppHandle};
use tauri_specta::Event;

use crate::{IpcEcoString, Progress, ProgressReporter};

/// Progress of one job reaches the UI at most this often. Starts, messages and results always do.
const EMIT_INTERVAL: Duration = Duration::from_millis(100);
/// Jobs kept for the list, running ones included.
const HISTORY: usize = 100;

#[derive(specta::Type, Debug, Clone, Copy, PartialEq, Serialize)]
pub enum JobStatus {
    Running,
    Done,
    Failed,
    /// dropped before it finished, e.g. because the task was aborted
    Cancelled,
}

#[derive(specta::Type, Debug, Clone, Serialize, tauri_specta::Event)]
pub struct Job {
    id: u32,
    /// the job this one was started from
    parent: Option<u32>,
    /// groups jobs of the same type, e.g. "sync"
    kind: &'static str,
    title: String,
    status: JobStatus,
    /// latest step, or the error of a failed job
    message: Option<String>,
    completed: u32,
    /// `None` while the amount of work is unknown
    total: Option<u32>,
    /// unix time in milliseconds
    #[specta(type = specta_typescript::Number)]
    started_at: i64,
    /// set once the job has ended
    duration_ms: Option<u32>,
}

struct Entry {
    job: Job,
    started: Instant,
    emitted: Instant,
}

/// Set once by the app. Without it (in tests) jobs are tracked but not sent anywhere.
static APP: OnceLock<AppHandle> = OnceLock::new();
static JOBS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// Reports the progress of a job. Clones belong to the same job, also in spawned tasks.
#[derive(Clone, Default)]
pub struct UpdateChannel {
    /// `None` outside of a job
    job: Option<u32>,
    /// channel of the command that started the work, it gets the updates of nested jobs too
    caller: Option<Channel<Progress>>,
}

impl From<Channel<Progress>> for UpdateChannel {
    fn from(caller: Channel<Progress>) -> Self {
        Self {
            job: None,
            caller: Some(caller),
        }
    }
}

impl UpdateChannel {
    /// Runs `work` as a job, nested below the job of this channel. Its `Err` marks it as failed.
    pub async fn run<T, E: Display, F: Future<Output = Result<T, E>>>(
        &self,
        kind: &'static str,
        title: impl Into<String>,
        work: impl FnOnce(Self) -> F,
    ) -> Result<T, E> {
        let job = Running::start(kind, title.into(), self.job);
        let updates = Self {
            job: Some(job.0),
            caller: self.caller.clone(),
        };
        let result = work(updates).await;
        match &result {
            Ok(_) => job.end(JobStatus::Done, None),
            Err(e) => job.end(JobStatus::Failed, Some(e.to_string())),
        }
        result
    }
}

impl ProgressReporter for UpdateChannel {
    fn report(&self, progress: Progress) {
        if let Some(id) = self.job {
            match &progress {
                Progress::Update { completed, out_of } => update(id, false, |job| {
                    job.completed = *completed as u32;
                    job.total = out_of.map(|n| n as u32);
                }),
                Progress::Message(message) => update(id, true, |job| {
                    job.message = Some(message.0.to_string());
                    // a message starts a new step, the count belongs to the previous one
                    (job.completed, job.total) = (0, None);
                }),
            }
        }
        if let Some(caller) = &self.caller {
            caller.report(progress);
        }
    }

    fn report_message(&self, message: EcoString) {
        self.report(Progress::Message(IpcEcoString(message)));
    }
}

#[tauri::command]
#[specta::specta]
/// running and recently ended jobs, oldest first
pub async fn list_jobs() -> Vec<Job> {
    let jobs = JOBS.lock().unwrap();
    jobs.iter().map(|entry| entry.job.clone()).collect()
}

/// Ends its job when dropped, so an aborted task can't leave it running forever.
struct Running(u32);

impl Running {
    fn start(kind: &'static str, title: String, parent: Option<u32>) -> Self {
        static NEXT_ID: AtomicU32 = AtomicU32::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let mut jobs = JOBS.lock().unwrap();
        if jobs.len() >= HISTORY {
            if let Some(i) = jobs.iter().position(|e| e.job.status != JobStatus::Running) {
                jobs.remove(i);
            }
        }
        jobs.push(Entry {
            job: Job {
                id,
                parent,
                kind,
                title,
                status: JobStatus::Running,
                message: None,
                completed: 0,
                total: None,
                started_at: chrono::Utc::now().timestamp_millis(),
                duration_ms: None,
            },
            started: now,
            emitted: now,
        });
        drop(jobs);
        update(id, true, |_| {});
        Self(id)
    }

    fn end(&self, status: JobStatus, error: Option<String>) {
        update(self.0, true, |job| {
            job.status = status;
            job.message = error.or(job.message.take());
        });
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.end(JobStatus::Cancelled, None);
    }
}

/// Changes a job unless it has ended. Emits while holding the lock, so events stay in order.
fn update(id: u32, emit_now: bool, change: impl FnOnce(&mut Job)) {
    let mut jobs = JOBS.lock().unwrap();
    let Some(entry) = jobs.iter_mut().rev().find(|e| e.job.id == id) else {
        return;
    };
    if entry.job.status != JobStatus::Running {
        return;
    }
    change(&mut entry.job);
    if entry.job.status != JobStatus::Running {
        entry.job.duration_ms = Some(entry.started.elapsed().as_millis() as u32);
    }
    if emit_now || entry.emitted.elapsed() >= EMIT_INTERVAL {
        entry.emitted = Instant::now();
        if let Some(app) = APP.get() {
            let _ = entry.job.emit(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(title: &str) -> Job {
        let jobs = JOBS.lock().unwrap();
        let entry = jobs.iter().find(|e| e.job.title == title);
        entry.expect("job is listed").job.clone()
    }

    #[tokio::test]
    async fn nested_jobs_keep_their_own_progress_and_share_the_caller() {
        let progress = |completed| Progress::Update {
            completed,
            out_of: Some(5),
        };
        let received = std::sync::Arc::new(AtomicU32::new(0));
        let counter = received.clone();
        let caller = Channel::new(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });

        let updates = UpdateChannel::from(caller);
        let outer = updates.run("test", "outer", |updates| async move {
            updates.report(progress(1));
            let inner = updates.run("test", "inner", |updates| async move {
                // spawned work still reports to its job
                let task = tokio::spawn(async move { updates.report(progress(4)) });
                task.await.unwrap();
                Err::<(), _>("broken")
            });
            let _ = inner.await;
            updates.report(progress(2));
            Ok::<_, String>(())
        });
        outer.await.unwrap();

        let (outer, inner) = (find("outer"), find("inner"));
        assert_eq!((outer.status, outer.completed), (JobStatus::Done, 2));
        assert_eq!((inner.status, inner.completed), (JobStatus::Failed, 4));
        assert_eq!(inner.parent, Some(outer.id));
        assert_eq!(inner.message.as_deref(), Some("broken"));
        assert_eq!(received.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn aborted_job_does_not_stay_running() {
        let updates = UpdateChannel::default();
        let work = updates.run("test", "aborted", |_| {
            std::future::pending::<Result<(), String>>()
        });
        let _ = tokio::time::timeout(Duration::from_millis(5), work).await;
        assert_eq!(find("aborted").status, JobStatus::Cancelled);
    }
}
