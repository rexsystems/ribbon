//! Installs that outlive a request: one at a time per server, kept in memory
//! so the page can show how far it is and what went wrong.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub id: String,
    /// content, modpack or version
    pub kind: &'static str,
    pub title: String,
    pub status: Status,
    pub step: String,
    pub done: usize,
    pub total: usize,
    pub error: Option<String>,
    pub notes: Vec<String>,
    pub cancellable: bool,
}

pub struct Job {
    snap: Mutex<Snapshot>,
    cancel: AtomicBool,
    ended: Mutex<Option<Instant>>,
}

static JOBS: Lazy<DashMap<String, Arc<Job>>> = Lazy::new(DashMap::new);
const KEEP: Duration = Duration::from_secs(600);

impl Job {
    pub fn step(&self, text: impl Into<String>, done: usize, total: usize) {
        let mut s = self.snap.lock();
        s.step = text.into();
        s.done = done;
        s.total = total;
    }
    pub fn advance(&self, text: impl Into<String>) {
        let mut s = self.snap.lock();
        s.step = text.into();
        s.done = (s.done + 1).min(s.total);
    }
    pub fn note(&self, text: impl Into<String>) {
        self.snap.lock().notes.push(text.into());
    }
    /// From here on stopping halfway would leave a mess.
    pub fn no_way_back(&self) -> ApiResult<()> {
        self.check()?;
        self.snap.lock().cancellable = false;
        Ok(())
    }
    pub fn check(&self) -> ApiResult<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ApiError::display("Cancelled."));
        }
        Ok(())
    }
    fn end(&self, res: ApiResult<()>) {
        let mut s = self.snap.lock();
        match res {
            Ok(()) => {
                s.status = Status::Done;
                s.done = s.total;
            }
            Err(_) if self.cancel.load(Ordering::Relaxed) => s.status = Status::Cancelled,
            Err(e) => {
                s.status = Status::Failed;
                s.error = Some(message(e));
            }
        }
        s.cancellable = false;
        *self.ended.lock() = Some(Instant::now());
    }
}

fn message(e: ApiError) -> String {
    match e {
        ApiError::Http { detail, .. } => detail,
        ApiError::Validation(v) => v.first().map(|f| f.detail.clone()).unwrap_or_default(),
        ApiError::Internal(e) => {
            tracing::error!(error = ?e, "extension install failed");
            "Something went wrong on the panel. The details are in its log.".into()
        }
    }
}

pub fn current(server: &str) -> Option<Snapshot> {
    JOBS.remove_if(server, |_, j| {
        j.ended.lock().is_some_and(|t| t.elapsed() > KEEP)
    });
    JOBS.get(server).map(|j| j.snap.lock().clone())
}

pub fn cancel(server: &str) -> bool {
    match JOBS.get(server) {
        Some(j) if j.snap.lock().cancellable => {
            j.cancel.store(true, Ordering::Relaxed);
            true
        }
        _ => false,
    }
}

/// Start `work` in the background, unless something is already being installed.
pub fn start<F, Fut>(
    server: &str,
    kind: &'static str,
    title: String,
    cancellable: bool,
    work: F,
) -> ApiResult<Snapshot>
where
    F: FnOnce(Arc<Job>) -> Fut,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    let job = Arc::new(Job {
        snap: Mutex::new(Snapshot {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            title,
            status: Status::Running,
            step: "Starting".into(),
            done: 0,
            total: 0,
            error: None,
            notes: vec![],
            cancellable,
        }),
        cancel: AtomicBool::new(false),
        ended: Mutex::new(None),
    });
    {
        let mut slot = JOBS
            .entry(server.to_string())
            .or_insert_with(|| job.clone());
        if !Arc::ptr_eq(&slot, &job) {
            if slot.snap.lock().status == Status::Running {
                return Err(ApiError::conflict(
                    "Something is already being installed on this server. Wait for it to finish.",
                ));
            }
            *slot = job.clone();
        }
    }
    let snap = job.snap.lock().clone();
    let fut = work(job.clone());
    tokio::spawn(async move {
        // A panic must not leave the server locked behind a job that never ends.
        let res = match tokio::spawn(fut).await {
            Ok(r) => r,
            Err(e) => Err(ApiError::Internal(e.into())),
        };
        job.end(res);
    });
    Ok(snap)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn wait(server: &str) -> Snapshot {
        for _ in 0..200 {
            let s = current(server).unwrap();
            if s.status != Status::Running {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("job never ended");
    }

    #[tokio::test]
    async fn one_job_per_server() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        start("a", "content", "First".into(), false, |j| async move {
            j.step("Working", 1, 2);
            rx.await.ok();
            Ok(())
        })
        .unwrap();
        assert!(start("a", "content", "Second".into(), false, |_| async { Ok(()) }).is_err());
        assert!(!cancel("a"));
        tx.send(()).unwrap();
        let s = wait("a").await;
        assert_eq!((s.status, s.done), (Status::Done, 2));
        start("a", "content", "Third".into(), false, |_| async {
            Err(ApiError::display("No."))
        })
        .unwrap();
        assert_eq!(wait("a").await.error.as_deref(), Some("No."));
    }

    #[tokio::test]
    async fn cancel_and_panic() {
        start("b", "modpack", "Pack".into(), true, |j| async move {
            loop {
                j.check()?;
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .unwrap();
        assert!(cancel("b"));
        assert_eq!(wait("b").await.status, Status::Cancelled);
        start("b", "modpack", "Pack".into(), true, |_| async {
            panic!("boom")
        })
        .unwrap();
        assert_eq!(wait("b").await.status, Status::Failed);
    }
}
