//! Background jobs, may be shown in the UI while they run.
//!
//! Every job has an [`UpdateChannel`] for its progress and for the jobs it starts itself:
//!
//! ```ignore
//! jobs.for_account(account_id)
//!     .run(JobKind::Sync, "Sync mail", |updates| async move {
//!         updates.report(3, 10);
//!         updates.run(JobKind::Backfill, "Load emails", load_emails).await
//!     })
//!     .await
//! ```
//!
//! The frontend reads `subscribe_jobs` once and then follows the [`Job`] events (`src/lib/useJobs.ts`).
//! Every event carries the whole job, so a missed one is repaired by the next.

use std::{
    collections::BTreeMap,
    fmt::Display,
    future::Future,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_specta::Event;

/// Progress of one job reaches the UI at most this often. Starts, messages and results always do.
const EMIT_INTERVAL: Duration = Duration::from_millis(100);
/// Jobs kept for the list, running ones included.
pub const HISTORY: usize = 1 << 16;

#[derive(specta::Type, Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Fraction {
    completed: u32,
    total: u32,
}

#[derive(specta::Type, Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type")]
pub enum JobStatus {
    Running {
        /// latest step
        step: Option<String>,
        progress: Option<Fraction>,
    },
    Done {
        duration_ms: u32,
    },
    Failed {
        error_msg: String,
        duration_ms: u32,
    },
    Cancelled {
        duration_ms: u32,
    },
}

#[derive(specta::Type, Debug, Clone, Copy, PartialEq, Serialize)]
pub enum JobKind {
    Sync,
    Backfill,
    /// a model works on a chat
    Agent,
}

#[derive(specta::Type, Debug, Clone, Serialize, tauri_specta::Event)]
pub struct Job {
    id: u32,
    /// the job this one was started from
    parent: Option<u32>,
    account_id: Option<String>,
    kind: JobKind,
    title: String,
    status: JobStatus,
    /// unix time in milliseconds
    #[specta(type = specta_typescript::Number)]
    started_at: i64,
}

impl Job {
    fn is_running(&self) -> bool {
        matches!(self.status, JobStatus::Running { .. })
    }
}

struct Entry {
    job: Job,
    started: Instant,
    emitted: Instant,
}

#[derive(Clone, Default)]
pub struct Jobs(Arc<Registry>);

#[derive(Default)]
struct Registry {
    /// receives the [`Job`] events, `None` in tests
    app: Option<AppHandle>,
    next_id: AtomicU32,
    /// by id, so oldest first
    entries: Mutex<BTreeMap<u32, Entry>>,
}

impl Jobs {
    pub fn new(app: AppHandle) -> Self {
        Self(Arc::new(Registry {
            app: Some(app),
            ..Default::default()
        }))
    }

    pub fn for_account(&self, account_id: i64) -> UpdateChannel {
        UpdateChannel {
            jobs: self.clone(),
            job: None,
            account_id: Some(account_id),
        }
    }

    /// For work that does not belong to one account
    pub fn for_app(&self) -> UpdateChannel {
        UpdateChannel {
            jobs: self.clone(),
            ..Default::default()
        }
    }

    fn list(&self) -> Vec<Job> {
        let entries = self.0.entries.lock().unwrap();
        entries.values().map(|entry| entry.job.clone()).collect()
    }

    fn start(
        &self,
        kind: JobKind,
        title: String,
        parent: Option<u32>,
        account_id: Option<i64>,
    ) -> u32 {
        // take the id under the lock, so jobs are announced in the order of their ids
        let mut entries = self.0.entries.lock().unwrap();
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let entry = Entry {
            job: Job {
                id,
                parent,
                account_id: account_id.map(|id| id.to_string()),
                kind,
                title,
                status: JobStatus::Running {
                    step: None,
                    progress: None,
                },
                started_at: chrono::Utc::now().timestamp_millis(),
            },
            started: now,
            emitted: now,
        };

        if entries.len() >= HISTORY {
            let oldest_ended = entries.values().find(|e| !e.job.is_running());
            if let Some(id) = oldest_ended.map(|e| e.job.id) {
                entries.remove(&id);
            }
        }
        self.emit(&entry.job);
        entries.insert(id, entry);
        id
    }

    /// Changes the status of a job unless it has ended. `change` also gets the start of the job.
    /// Emits while holding the lock, so events stay in order.
    fn update(&self, id: u32, emit_now: bool, change: impl FnOnce(&mut JobStatus, Instant)) {
        let mut entries = self.0.entries.lock().unwrap();
        let Some(entry) = entries.get_mut(&id).filter(|e| e.job.is_running()) else {
            return;
        };
        change(&mut entry.job.status, entry.started);
        if emit_now || entry.emitted.elapsed() >= EMIT_INTERVAL {
            entry.emitted = Instant::now();
            self.emit(&entry.job);
        }
    }

    fn emit(&self, job: &Job) {
        if let Some(app) = &self.0.app {
            let _ = job.emit(app);
        }
    }
}

/// Reports the progress of a job. Clones belong to the same job, also in spawned tasks.
#[derive(Clone, Default)]
pub struct UpdateChannel {
    jobs: Jobs,
    /// `None` outside of a job
    job: Option<u32>,
    account_id: Option<i64>,
}

impl UpdateChannel {
    pub fn report(&self, completed: u64, total: u64) {
        self.update(false, |_, progress| {
            *progress = Some(Fraction {
                completed: completed as u32,
                total: total as u32,
            });
        });
    }

    /// Starts a new step. The progress belonged to the previous one, so it is reset.
    pub fn report_message(&self, message: &str) {
        self.update(true, |step, progress| {
            *step = Some(message.to_string());
            *progress = None;
        });
    }

    fn update(
        &self,
        emit_now: bool,
        change: impl FnOnce(&mut Option<String>, &mut Option<Fraction>),
    ) {
        let Some(id) = self.job else { return };
        self.jobs.update(id, emit_now, |status, _| {
            if let JobStatus::Running { step, progress } = status {
                change(step, progress);
            }
        });
    }

    /// Runs `work` as a job, nested below the job of this channel. Its `Err` marks it as failed.
    pub async fn run<T, E: Display, F: Future<Output = Result<T, E>>>(
        &self,
        kind: JobKind,
        title: impl Into<String>,
        work: impl FnOnce(Self) -> F,
    ) -> Result<T, E> {
        let id = self
            .jobs
            .start(kind, title.into(), self.job, self.account_id);
        let job = Running {
            jobs: self.jobs.clone(),
            id,
        };
        let updates = Self {
            job: Some(id),
            ..self.clone()
        };
        let result = work(updates).await;
        match &result {
            Ok(_) => job.end(|duration_ms| JobStatus::Done { duration_ms }),
            Err(e) => job.end(|duration_ms| JobStatus::Failed {
                error_msg: e.to_string(),
                duration_ms,
            }),
        }
        result
    }
}

#[tauri::command(async)]
#[specta::specta]
/// running and recently ended jobs, oldest first
pub fn subscribe_jobs(jobs: State<'_, Jobs>) -> Vec<Job> {
    jobs.list()
}

/// Ends its job when dropped, so an aborted task can't leave it running forever.
struct Running {
    jobs: Jobs,
    id: u32,
}

impl Running {
    /// `status` gets the duration in milliseconds.
    fn end(&self, status: impl FnOnce(u32) -> JobStatus) {
        self.jobs.update(self.id, true, |current, started| {
            *current = status(started.elapsed().as_millis() as u32);
        });
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.end(|duration_ms| JobStatus::Cancelled { duration_ms });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(jobs: &Jobs, title: &str) -> Job {
        let job = jobs.list().into_iter().find(|job| job.title == title);
        job.expect("job is listed")
    }

    #[tokio::test]
    async fn nested_jobs_keep_their_own_progress_and_share_the_account() {
        let jobs = &Jobs::default();
        let updates = jobs.for_account(7);
        let outer = updates.run(JobKind::Sync, "outer", |updates| async move {
            updates.report(1, 5);
            let inner = updates.run(JobKind::Backfill, "inner", |updates| async move {
                // spawned work still reports to its job
                let task = tokio::spawn(async move { updates.report(4, 5) });
                task.await.unwrap();
                assert!(matches!(
                    find(jobs, "inner").status,
                    JobStatus::Running {
                        progress: Some(Fraction { completed: 4, .. }),
                        ..
                    }
                ));
                Err::<(), _>("broken")
            });
            let _ = inner.await;
            updates.report(2, 5);
            assert_eq!(
                find(jobs, "outer").status,
                JobStatus::Running {
                    step: None,
                    progress: Some(Fraction {
                        completed: 2,
                        total: 5
                    })
                }
            );
            Ok::<_, String>(())
        });
        outer.await.unwrap();

        let (outer, inner) = (find(jobs, "outer"), find(jobs, "inner"));
        assert!(matches!(outer.status, JobStatus::Done { .. }));
        assert!(
            matches!(inner.status, JobStatus::Failed { error_msg, .. } if error_msg == "broken")
        );
        assert_eq!(inner.parent, Some(outer.id));
        assert_eq!(outer.account_id.as_deref(), Some("7"));
        assert_eq!(inner.account_id, outer.account_id);
    }

    #[tokio::test]
    async fn aborted_job_does_not_stay_running() {
        let jobs = &Jobs::default();
        let updates = jobs.for_account(7);
        let work = updates.run(JobKind::Sync, "aborted", |_| {
            std::future::pending::<Result<(), String>>()
        });
        let _ = tokio::time::timeout(Duration::from_millis(5), work).await;
        assert!(matches!(
            find(jobs, "aborted").status,
            JobStatus::Cancelled { .. }
        ));
    }
}
