//! Processes environment events for a server: console output (startup detection and
//! throttling), state changes, resource stats and image pull progress.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use regex::bytes::Regex;
use tokio::sync::mpsc;

use super::Server;
use crate::environment::{EnvEvent, ProcessState};
use crate::events;

fn strip_ansi_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            "[\u{001B}\u{009B}][\\[\\]()#;?]*(?:(?:(?:[a-zA-Z\\d]*(?:;[a-zA-Z\\d]*)*)?\u{0007})|(?:(?:\\d{1,4}(?:;\\d{0,4})*)?[\\dA-PRZcf-ntqry=><~]))",
        )
        .unwrap()
    })
}

pub fn spawn(server: Weak<Server>, mut rx: mpsc::UnboundedReceiver<EnvEvent>) {
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let Some(s) = server.upgrade() else { break };
            if s.context().is_cancelled() {
                break;
            }
            match ev {
                EnvEvent::Console(line) => s.process_console_line(&line),
                EnvEvent::Stats(st) => {
                    s.update_stats(st);
                    let fs = s.fs.clone();
                    let has_space =
                        tokio::task::spawn_blocking(move || fs.has_space_available(true))
                            .await
                            .unwrap_or(true);
                    if !has_space && !s.disk_limiter_triggered.swap(true, Ordering::SeqCst) {
                        let me = s.clone();
                        tokio::spawn(async move {
                            me.publish_console("Server is exceeding the assigned disk space limit, stopping process now.");
                            if let Err(e) =
                                me.env.wait_for_stop(Duration::from_secs(60), true).await
                            {
                                tracing::error!(server = %me.id(), error = %e, "failed to stop server after exceeding space limit!");
                            }
                        });
                    }
                    s.events.publish_json(
                        events::STATS,
                        serde_json::to_value(s.proc()).unwrap_or_default(),
                    );
                }
                EnvEvent::State(st) => {
                    if st == ProcessState::Starting {
                        s.disk_limiter_triggered.store(false, Ordering::SeqCst);
                        s.throttle.reset();
                    }
                    s.problems.state(st);
                    s.on_state_change();
                }
                EnvEvent::PullStatus(msg) => s.events.publish_str(events::INSTALL_OUTPUT, msg),
                EnvEvent::PullStarted => s.publish_console(
                    "Pulling Docker container image, this could take a few minutes to complete...",
                ),
                EnvEvent::PullCompleted => {
                    s.publish_console("Finished pulling Docker container image")
                }
            }
        }
    });
}

impl Server {
    fn process_console_line(self: &Arc<Self>, line: &[u8]) {
        self.on_console_output(line);
        let (allowed, first_strike) = self.throttle.allow();
        if !allowed {
            if first_strike {
                self.publish_console(
                    "Server is outputting console data too quickly -- throttling...",
                );
            }
            return;
        }
        self.problems.line(line);
        self.log_sink.push(line);
    }

    /// Detects the "done" line while starting and marks the server as running.
    fn on_console_output(&self, data: &[u8]) {
        let state = self.env.state();
        if state != ProcessState::Starting {
            return;
        }
        let pc = self.process_configuration();
        let stripped;
        let v: &[u8] = if pc.startup.strip_ansi {
            stripped = strip_ansi_regex().replace_all(data, &b""[..]).to_vec();
            &stripped
        } else {
            data
        };
        for m in &pc.startup.done {
            if m.matches(v) {
                tracing::debug!(server = %self.id(), r#match = m.raw(), "detected server in running state based on console line output");
                self.env.set_state(ProcessState::Running);
                break;
            }
        }
    }

    /// Wings `OnStateChange`.
    pub(crate) fn on_state_change(self: &Arc<Self>) {
        let st = self.env.state();
        let prev = self.set_resource_state(st);
        if prev != st {
            tracing::debug!(server = %self.id(), status = st.as_str(), "saw server status change event");
            self.events.publish_str(events::STATUS, st.as_str());
        }
        if st == ProcessState::Offline {
            self.reset_resources();
            self.events.publish_json(
                events::STATS,
                serde_json::to_value(self.proc()).unwrap_or_default(),
            );
        }
        if matches!(prev, ProcessState::Starting | ProcessState::Running)
            && st == ProcessState::Offline
        {
            tracing::info!(server = %self.id(), "detected server as entering a crashed state; running crash handler");
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(e) = me.handle_crash().await {
                    match e {
                        super::power::CrashError::TooFrequent => {
                            tracing::info!(server = %me.id(), "did not restart server after crash; occurred too soon after the last")
                        }
                        super::power::CrashError::Other(e) => {
                            me.publish_console("Server crash was detected but an error occurred while handling it.");
                            tracing::error!(server = %me.id(), error = %e, "failed to handle server crash");
                        }
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_sequences() {
        let out = strip_ansi_regex().replace_all(b"\x1b[32mDone\x1b[0m (1s)!", &b""[..]);
        assert_eq!(&out[..], b"Done (1s)!");
    }
}
