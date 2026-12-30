//! Console and power actions against a real Docker, through a proxy that can cut
//! every connection to it. Needs Docker and the image from `tests/e2e/yolk`:
//!
//! ```sh
//! docker build -t ribbon-wings/yolk:test tests/e2e/yolk
//! cargo test -p ribbon-wings real_docker -- --ignored --test-threads=4
//! ```

use std::sync::atomic::AtomicBool;

use super::*;
use crate::config::SharedConfig;

/// A Docker socket whose connections can be cut, or refused for a while.
struct Cuttable {
    cut: Mutex<CancellationToken>,
    down: AtomicBool,
    addr: String,
}

impl Cuttable {
    async fn new() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let me = Arc::new(Self {
            cut: Mutex::new(CancellationToken::new()),
            down: AtomicBool::new(false),
            addr: listener.local_addr().unwrap().to_string(),
        });
        let proxy = me.clone();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                if proxy.down.load(Ordering::SeqCst) {
                    continue;
                }
                let cut = proxy.cut.lock().clone();
                tokio::spawn(async move {
                    let Ok(mut docker) =
                        tokio::net::UnixStream::connect("/var/run/docker.sock").await
                    else {
                        return;
                    };
                    tokio::select! {
                        _ = cut.cancelled() => {}
                        _ = tokio::io::copy_bidirectional(&mut client, &mut docker) => {}
                    }
                });
            }
        });
        me
    }

    fn cut(&self) {
        std::mem::take(&mut *self.cut.lock()).cancel();
    }

    fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
        if down {
            self.cut();
        }
    }
}

struct Game {
    env: Arc<DockerEnvironment>,
    proxy: Arc<Cuttable>,
    /// Straight to Docker, whatever the proxy does.
    docker: Docker,
    lines: Arc<Mutex<Vec<String>>>,
    states: Arc<Mutex<Vec<ProcessState>>>,
    stats: Arc<Mutex<Vec<Stats>>>,
    dir: std::path::PathBuf,
}

const SERVER: &str = r#"
trap 'echo got TERM; exit 0' TERM
echo "Server ready"
while read -r line; do
  case "$line" in
    stop) echo saving; sleep 3; echo saved > /home/container/saved; exit 0 ;;
    crash) exit 7 ;;
    later) (sleep 2; echo "All done") & ;;
    *) echo "said $line" ;;
  esac
done
"#;

impl Game {
    async fn new(name: &str) -> Self {
        let proxy = Cuttable::new().await;
        let docker = Docker::connect_with_defaults().unwrap();
        let id = format!("ribbon-test-{name}");
        let dir = std::env::temp_dir().join(&id);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.sh"), SERVER).unwrap();
        crate::config::set_mode(&dir, 0o777);
        let mut cfg = Configuration::default();
        cfg.docker.network.network_mode = "bridge".into();
        cfg.system.user.uid = 1000;
        cfg.system.user.gid = 1000;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let env = DockerEnvironment::new(
            id,
            // Like the daemon's own client it names no API version, so any Docker will do.
            Docker::connect_with_host(&format!("tcp://{}", proxy.addr)).unwrap(),
            SharedConfig::new(cfg, Default::default(), "config.yml".into()),
            EnvSettings {
                mounts: vec![MountSpec {
                    target: "/home/container".into(),
                    source: dir.to_string_lossy().into(),
                    read_only: false,
                }],
                limits: Limits {
                    memory_limit: 128,
                    io_weight: 500,
                    ..Default::default()
                },
                env_vars: vec!["STARTUP=exec sh /home/container/server.sh".into()],
                image: "~ribbon-wings/yolk:test".into(),
                stop: StopConfig {
                    kind: "command".into(),
                    value: "stop".into(),
                },
                ..Default::default()
            },
            tx,
        );
        let lines = Arc::new(Mutex::new(vec![]));
        let states = Arc::new(Mutex::new(vec![]));
        let stats = Arc::new(Mutex::new(vec![]));
        let (l, s, n, e) = (lines.clone(), states.clone(), stats.clone(), env.clone());
        // What the server does with these events, in short.
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    EnvEvent::Console(line) => {
                        let line = String::from_utf8_lossy(&line).trim().to_string();
                        if e.state() == ProcessState::Starting && line.contains("Server ready") {
                            e.set_state(ProcessState::Running);
                        }
                        l.lock().push(line);
                    }
                    EnvEvent::State(st) => s.lock().push(st),
                    EnvEvent::Stats(st) => n.lock().push(st),
                    _ => {}
                }
            }
        });
        Self {
            env,
            proxy,
            docker,
            lines,
            states,
            stats,
            dir,
        }
    }

    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        for _ in 0..400 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "never happened: {what} (state {:?}, attached {}, lines {:?}, states {:?})",
            self.env.state(),
            self.env.is_attached(),
            self.lines.lock(),
            self.states.lock()
        );
    }

    async fn start(&self) {
        self.env.start().await.unwrap();
        self.ready().await;
    }

    async fn ready(&self) {
        self.until("running with a console", || {
            self.env.state() == ProcessState::Running && self.env.is_attached()
        })
        .await;
    }

    /// The console works both ways.
    async fn talk(&self, word: &str) {
        self.env.send_command(word).await.unwrap();
        self.until(word, || self.said(&format!("said {word}")))
            .await;
    }

    fn said(&self, text: &str) -> bool {
        self.lines.lock().iter().any(|l| l == text)
    }

    /// Whether the container runs, its exit code and when it started.
    async fn container(&self) -> (bool, i64, String) {
        let s = self
            .docker
            .inspect_container(&self.env.id, None)
            .await
            .unwrap()
            .state
            .unwrap();
        (
            s.running.unwrap(),
            s.exit_code.unwrap(),
            s.started_at.unwrap().to_string(),
        )
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", &self.env.id])
            .output();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[ignore = "needs Docker"]
#[tokio::test(flavor = "multi_thread")]
async fn real_docker_console_comes_back_every_time() {
    let g = Game::new("cuts").await;
    g.start().await;
    let started = g.container().await.2;
    for i in 0..6 {
        let stream = g.env.streams.load(Ordering::SeqCst);
        g.proxy.cut();
        g.until("a new console", || {
            g.env.streams.load(Ordering::SeqCst) > stream
        })
        .await;
        g.ready().await;
        g.talk(&format!("word{i}")).await;
    }
    assert_eq!(
        g.container().await,
        (true, 0, started),
        "the same process as before"
    );
    assert!(!g.states.lock().contains(&ProcessState::Offline));
    let before = g.stats.lock().len();
    g.until("statistics", || g.stats.lock().len() > before + 1)
        .await;
}

/// The first statistics come right after the start, and already say how long it runs.
#[ignore = "needs Docker"]
#[tokio::test(flavor = "multi_thread")]
async fn real_docker_uptime_from_the_first_statistics() {
    let g = Game::new("uptime").await;
    for _ in 0..3 {
        g.stats.lock().clear();
        g.start().await;
        let used = |s: &Stats| s.memory_bytes > 0;
        g.until("statistics", || {
            g.stats.lock().iter().filter(|s| used(s)).count() >= 3
        })
        .await;
        let started = chrono::DateTime::parse_from_rfc3339(&g.container().await.2).unwrap();
        let real = (chrono::Utc::now() - started.to_utc()).num_milliseconds();
        let said: Vec<i64> = g
            .stats
            .lock()
            .iter()
            .filter(|s| used(s))
            .map(|s| s.uptime)
            .collect();
        assert!(said.iter().all(|&ms| ms > 0), "{said:?}, really {real}");
        assert!(said.is_sorted(), "{said:?}");
        let last = *said.last().unwrap();
        assert!((real - last).abs() < 2500, "{said:?}, really {real}");
        g.env.terminate("SIGKILL").await.unwrap();
    }
}

#[ignore = "needs Docker"]
#[tokio::test(flavor = "multi_thread")]
async fn real_docker_restart_and_kill_after_cuts() {
    let g = Game::new("power").await;
    g.start().await;
    for i in 0..5 {
        g.proxy.cut();
        g.env
            .wait_for_stop(Duration::from_secs(60), true)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(g.dir.join("saved"))
                .unwrap_or_default()
                .trim(),
            "saved",
            "it had time to save (restart {i})"
        );
        std::fs::remove_file(g.dir.join("saved")).unwrap();
        g.start().await;
        g.talk(&format!("restart{i}")).await;
        g.proxy.cut();
        g.env.terminate("SIGKILL").await.unwrap();
        g.start().await;
        g.talk(&format!("kill{i}")).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(g.env.state(), ProcessState::Running);
        assert!(g.env.is_attached());
    }
}

/// Docker drops the connection while the server is saving: no reason to kill it.
#[ignore = "needs Docker"]
#[tokio::test(flavor = "multi_thread")]
async fn real_docker_cut_while_stopping_is_no_kill() {
    let g = Game::new("saving").await;
    g.start().await;
    let env = g.env.clone();
    let stop = tokio::spawn(async move { env.wait_for_stop(Duration::from_secs(60), true).await });
    g.until("saving", || g.said("saving")).await;
    g.proxy.cut();
    stop.await.unwrap().unwrap();
    assert_eq!(g.container().await.1, 0, "it ended by itself");
    assert!(g.dir.join("saved").exists());
    g.until("offline", || g.env.state() == ProcessState::Offline)
        .await;
}

/// While Docker can't be reached the server ends: that shows right after Docker is
/// back, not after the longest wait. Lines from meanwhile show up too.
#[ignore = "needs Docker"]
#[tokio::test(flavor = "multi_thread")]
async fn real_docker_unreachable_for_a_while() {
    let g = Game::new("down").await;
    g.start().await;
    g.env.set_state(ProcessState::Starting);
    g.env.send_command("later").await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    g.proxy.set_down(true);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(g.env.state(), ProcessState::Starting);
    assert!(g
        .env
        .wait_for_stop(Duration::from_secs(2), false)
        .await
        .is_err());
    assert_eq!(g.env.state(), ProcessState::Starting, "it wasn't stopped");
    g.proxy.set_down(false);
    g.until("the line said meanwhile", || g.said("All done"))
        .await;
    assert_eq!(
        g.lines.lock().iter().filter(|l| *l == "All done").count(),
        1
    );
    g.until("console", || g.env.is_attached()).await;
    g.talk("back").await;

    // The console can't come back, but Docker answers: the end shows at once.
    g.env.set_state(ProcessState::Running);
    for _ in 0..8 {
        g.proxy.cut();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    g.docker
        .kill_container(&g.env.id, None::<KillContainerOptions>)
        .await
        .unwrap();
    let from = Instant::now();
    g.until("offline", || g.env.state() == ProcessState::Offline)
        .await;
    assert!(
        from.elapsed() < Duration::from_secs(5),
        "{:?}",
        from.elapsed()
    );
}

/// A start that fails, here because its port is taken, must not leave the next one
/// without a console.
#[ignore = "needs Docker"]
#[tokio::test(flavor = "multi_thread")]
async fn real_docker_console_after_a_failed_start() {
    let g = Game::new("port").await;
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port() as i64;
    g.env.update_settings(|s| {
        s.allocations.mappings = HashMap::from([("0.0.0.0".to_string(), vec![port])]);
    });
    g.env.start().await.unwrap_err();
    assert_eq!(g.env.state(), ProcessState::Offline);
    drop(taken);
    g.start().await;
    g.talk("hello").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(g.env.state(), ProcessState::Running);
}

/// Cuts at random moments through many starts, stops and kills. Whatever happens in
/// between, the state must end up matching the container.
#[ignore = "needs Docker"]
#[tokio::test(flavor = "multi_thread")]
async fn real_docker_random_cuts() {
    let g = Game::new("random").await;
    let done = CancellationToken::new();
    let (proxy, over) = (g.proxy.clone(), done.clone());
    let cutter = tokio::spawn(async move {
        while !over.is_cancelled() {
            let ms = uuid::Uuid::new_v4().as_bytes()[0] as u64 * 6;
            tokio::time::sleep(Duration::from_millis(ms)).await;
            proxy.cut();
        }
    });
    for i in 0..12 {
        // A cut can make any of these fail. The next one has to work with what's left.
        if g.env.state() == ProcessState::Offline {
            let _ = g.env.start().await;
        } else if i % 3 == 0 {
            let _ = g.env.terminate("SIGKILL").await;
        } else {
            let _ = g.env.wait_for_stop(Duration::from_secs(30), true).await;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    done.cancel();
    cutter.await.unwrap();
    for _ in 0..100 {
        let running = g.container().await.0;
        let state = g.env.state();
        if running
            && matches!(state, ProcessState::Starting | ProcessState::Running)
            && g.env.is_attached()
            || !running && state == ProcessState::Offline
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let running = g.container().await.0;
    assert_eq!(
        running,
        g.env.state() != ProcessState::Offline,
        "container running: {running}, state {:?}",
        g.env.state()
    );
    if running {
        g.env
            .wait_for_stop(Duration::from_secs(30), true)
            .await
            .unwrap();
        g.until("offline", || g.env.state() == ProcessState::Offline)
            .await;
    }
    g.start().await;
    g.talk("fine").await;
}
