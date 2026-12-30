//! What the node is busy with on each server: archives being made or unpacked,
//! files being downloaded or copied, backups, restores and moves to another node,
//! and how far each one is. Ribbon only. Wings has no such list, and the routes it
//! does have answer as they always did.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::task::JoinHandle;

use crate::filesystem::archive::Progress;
use crate::filesystem::{FsError, FsResult};

/// How long something that ended stays in the list, for a page that wasn't
/// looking at that moment.
const KEEP: Duration = Duration::from_secs(300);
const KEEP_PER_SERVER: usize = 20;
/// Enough to say what it is about; the count says how many there are.
const NAMES: usize = 5;

pub const FILES_IN_USE: &str = "One or more files this archive is attempting to overwrite are currently in use by another process. Please try again.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Compress,
    Decompress,
    Pull,
    Copy,
    Backup,
    Restore,
    Transfer,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Compress => "compress",
            Self::Decompress => "decompress",
            Self::Pull => "pull",
            Self::Copy => "copy",
            Self::Backup => "backup",
            Self::Restore => "restore",
            Self::Transfer => "transfer",
        }
    }

    /// What the Files page lists. A panel from before the others existed asks for
    /// that list too and wouldn't know them.
    pub fn of_files(self) -> bool {
        matches!(
            self,
            Self::Compress | Self::Decompress | Self::Pull | Self::Copy
        )
    }
}

struct End {
    at: Instant,
    /// The name of the file that was made, or why it failed.
    result: Result<Option<String>, String>,
}

pub struct Operation {
    pub id: String,
    server: String,
    pub kind: Kind,
    directory: String,
    files: Mutex<Vec<String>>,
    file_count: usize,
    pub progress: Arc<Progress>,
    end: Mutex<Option<End>>,
}

impl Operation {
    /// Only the first call counts.
    pub fn finish(&self, result: Result<Option<String>, String>) {
        self.end.lock().get_or_insert_with(|| End {
            at: Instant::now(),
            result,
        });
    }

    /// The name a download turned out to have.
    pub fn rename(&self, name: &str) {
        *self.files.lock() = vec![name.to_string()];
    }

    fn ended(&self) -> Option<Duration> {
        self.end.lock().as_ref().map(|e| e.at.elapsed())
    }

    pub fn to_json(&self) -> Value {
        let end = self.end.lock();
        let total = self.progress.total.load(Ordering::Relaxed);
        let done = self.progress.done.load(Ordering::Relaxed);
        let (state, result, error) = match end.as_ref().map(|e| &e.result) {
            None => ("running", None, None),
            Some(Ok(name)) => ("done", name.clone(), None),
            Some(Err(why)) => ("failed", None, Some(why.clone())),
        };
        json!({
            "id": self.id,
            "kind": self.kind.name(),
            "stage": *self.progress.stage.lock(),
            "state": state,
            "directory": self.directory,
            "files": *self.files.lock(),
            "file_count": self.file_count,
            "checking": self.progress.checking.load(Ordering::Relaxed),
            // A file can grow while it is read.
            "bytes": if total > 0 { done.min(total) } else { done },
            "total": (total > 0).then_some(total),
            "result": result,
            "error": error,
        })
    }
}

/// Oldest first.
static OPERATIONS: Mutex<Vec<Arc<Operation>>> = Mutex::new(Vec::new());

fn prune(ops: &mut Vec<Arc<Operation>>) {
    ops.retain(|o| o.ended().is_none_or(|t| t < KEEP));
}

pub fn by_server(server: &str) -> Vec<Arc<Operation>> {
    let mut ops = OPERATIONS.lock();
    prune(&mut ops);
    ops.iter().filter(|o| o.server == server).cloned().collect()
}

pub fn begin(
    server: &str,
    id: String,
    kind: Kind,
    directory: &str,
    files: &[String],
) -> Arc<Operation> {
    let op = Arc::new(Operation {
        id,
        server: server.to_string(),
        kind,
        directory: directory.to_string(),
        files: Mutex::new(files.iter().take(NAMES).cloned().collect()),
        file_count: files.len(),
        progress: Arc::default(),
        end: Mutex::new(None),
    });
    let mut ops = OPERATIONS.lock();
    prune(&mut ops);
    let mut extra = ops
        .iter()
        .filter(|o| o.server == server && o.ended().is_some())
        .count()
        .saturating_sub(KEEP_PER_SERVER - 1);
    ops.retain(|o| {
        let drop = extra > 0 && o.server == server && o.ended().is_some();
        extra -= usize::from(drop);
        !drop
    });
    ops.push(op.clone());
    op
}

/// Runs `work` on a thread of its own, listed until some time after it ends. It goes
/// on when nobody waits for the handle any more. `made` names the file it made.
pub fn run<T, F>(
    server: &str,
    kind: Kind,
    directory: &str,
    files: &[String],
    work: F,
    made: fn(&T) -> Option<String>,
) -> (String, JoinHandle<FsResult<T>>)
where
    T: Send + 'static,
    F: FnOnce(&Arc<Progress>) -> FsResult<T> + Send + 'static,
{
    let id = uuid::Uuid::new_v4().to_string();
    let op = begin(server, id.clone(), kind, directory, files);
    let handle = tokio::spawn(async move {
        let progress = op.progress.clone();
        let res = tokio::task::spawn_blocking(move || work(&progress))
            .await
            .unwrap_or_else(|e| Err(FsError::Other(format!("file operation stopped: {e}"))));
        op.finish(match &res {
            Ok(v) => Ok(made(v)),
            Err(e) => {
                tracing::warn!(server = %op.server, operation_id = %op.id, error = %e, "file operation failed");
                Err(reason(kind, e))
            }
        });
        res
    });
    (id, handle)
}

/// The same for an error from further up. Only what the filesystem said is passed
/// on: the rest can hold addresses that are signed.
pub fn reason_of(kind: Kind, e: &anyhow::Error) -> String {
    match e.downcast_ref::<FsError>() {
        Some(e) => reason(kind, e),
        None => "The node ran into a problem. Its log says more.".to_string(),
    }
}

/// Why it failed, for the person who asked for it.
fn reason(kind: Kind, e: &FsError) -> String {
    use std::io::ErrorKind::{InvalidData, InvalidInput, UnexpectedEof};
    match e {
        FsError::UnknownArchive => "The node can't open this kind of archive.",
        FsError::Io(io) if io.raw_os_error() == Some(libc::ETXTBSY) => FILES_IN_USE,
        FsError::Io(io)
            if kind == Kind::Decompress
                && matches!(io.kind(), InvalidData | InvalidInput | UnexpectedEof) =>
        {
            "The archive is damaged or incomplete."
        }
        _ => e
            .message()
            .unwrap_or("The node ran into a problem. Its log says more."),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(server: &str) -> Vec<Value> {
        by_server(server).iter().map(|o| o.to_json()).collect()
    }

    #[tokio::test]
    async fn listed_while_it_runs_and_after_it_ends() {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (id, work) = run(
            "ops-a",
            Kind::Compress,
            "/plugins",
            &["a".to_string(), "b".to_string()],
            move |p| {
                p.start(100, false);
                p.done.store(40, Ordering::Relaxed);
                let _ = wait.recv();
                Ok("made.tar.gz".to_string())
            },
            |n| Some(n.clone()),
        );
        while list("ops-a")[0]["bytes"] != 40 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let op = list("ops-a").remove(0);
        assert_eq!(op["id"], id.as_str());
        assert_eq!(
            (&op["state"], &op["total"]),
            (&json!("running"), &json!(100))
        );
        assert_eq!(op["files"], json!(["a", "b"]));
        assert!(list("ops-b").is_empty());
        go.send(()).unwrap();
        work.await.unwrap().unwrap();
        let op = list("ops-a").remove(0);
        assert_eq!(
            (&op["state"], &op["result"]),
            (&json!("done"), &json!("made.tar.gz"))
        );
    }

    #[tokio::test]
    async fn failures_say_why_even_a_panic() {
        let (_, work) = run(
            "ops-c",
            Kind::Decompress,
            "/",
            &["x.zip".to_string()],
            |_| Err::<(), _>(FsError::DiskSpace),
            |_| None,
        );
        assert!(work.await.unwrap().is_err());
        assert_eq!(list("ops-c")[0]["state"], "failed");
        assert_eq!(
            list("ops-c")[0]["error"],
            FsError::DiskSpace.message().unwrap()
        );
        let (_, work) = run::<(), _>(
            "ops-c",
            Kind::Decompress,
            "/",
            &[],
            |_| panic!("on purpose"),
            |_| None,
        );
        assert!(work.await.unwrap().is_err());
        assert_eq!(list("ops-c")[1]["state"], "failed");
    }

    #[test]
    fn backups_are_not_work_on_files() {
        let op = begin("ops-e", "x".into(), Kind::Backup, "/", &["uuid".into()]);
        op.progress.stage("archiving", 10);
        let v = op.to_json();
        assert_eq!(
            (&v["kind"], &v["stage"], &v["total"]),
            (&json!("backup"), &json!("archiving"), &json!(10))
        );
        assert!(!op.kind.of_files() && Kind::Copy.of_files());
        let signed = anyhow::anyhow!("put https://bucket/x?X-Amz-Signature=abc failed");
        assert!(!reason_of(Kind::Backup, &signed).contains("Signature"));
        assert_eq!(
            reason_of(Kind::Restore, &FsError::DiskSpace.into()),
            FsError::DiskSpace.message().unwrap()
        );
    }

    #[test]
    fn keeps_the_newest_ended_ones_and_all_that_run() {
        let running = begin("ops-d", "first".into(), Kind::Pull, "/", &[]);
        for i in 0..40 {
            begin("ops-d", format!("{i}"), Kind::Pull, "/", &[]).finish(Ok(None));
        }
        let ids: Vec<String> = by_server("ops-d").iter().map(|o| o.id.clone()).collect();
        assert_eq!(ids.len(), KEEP_PER_SERVER + 1);
        assert_eq!(ids[0], running.id);
        assert_eq!(ids.last().unwrap(), "39");
    }
}
