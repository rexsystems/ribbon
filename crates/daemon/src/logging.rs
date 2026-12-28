//! Logging to stdout and `{log_directory}/wings.log` (reopened on SIGHUP for logrotate).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

#[derive(Clone)]
pub struct ReopenableFile {
    path: Arc<PathBuf>,
    file: Arc<Mutex<Option<File>>>,
}

impl ReopenableFile {
    pub fn open(path: PathBuf) -> std::io::Result<Self> {
        let f = OpenOptions::new().create(true).append(true).open(&path)?;
        crate::config::set_mode(&path, 0o600);
        Ok(Self {
            path: Arc::new(path),
            file: Arc::new(Mutex::new(Some(f))),
        })
    }

    pub fn reopen(&self) {
        if let Ok(f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&*self.path)
        {
            *self.file.lock() = Some(f);
        }
    }
}

pub struct FileGuard<'a>(parking_lot::MutexGuard<'a, Option<File>>);

impl Write for FileGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self.0.as_mut() {
            Some(f) => f.write(buf),
            None => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self.0.as_mut() {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

impl<'a> MakeWriter<'a> for ReopenableFile {
    type Writer = FileGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        FileGuard(self.file.lock())
    }
}

fn filter(debug: bool) -> EnvFilter {
    let base = if debug { "debug" } else { "info" };
    EnvFilter::try_from_env("RIBBON_WINGS_LOG").unwrap_or_else(|_| {
        EnvFilter::new(format!(
            "{base},hyper=warn,hyper_util=warn,russh=warn,russh_sftp=warn,bollard=warn,reqwest=warn,h2=warn,rustls=warn,tower=warn,axum=warn,globset=warn,ignore=warn"
        ))
    })
}

/// Initialises stdout + file logging. Returns the file handle so SIGHUP can reopen it.
pub fn init(debug: bool, log_dir: Option<&str>) -> Option<ReopenableFile> {
    let stdout = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_filter(filter(debug));
    let file = log_dir.and_then(|d| {
        let _ = std::fs::create_dir_all(PathBuf::from(d).join("install"));
        ReopenableFile::open(PathBuf::from(d).join("wings.log")).ok()
    });
    let file_layer = file.clone().map(|f| {
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_target(false)
            .with_writer(f)
            .with_filter(filter(debug))
    });
    let _ = tracing_subscriber::registry()
        .with(stdout)
        .with(file_layer)
        .try_init();
    file
}
