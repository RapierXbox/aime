//! Runs models with LiteRT-LM (https://developers.google.com/edge/litert-lm)
//!
//! `litert-lm serve` is started for the first message and answers on this device only. It works on one
//! request at a time and does not notice when nobody listens anymore, so a run that is stopped takes
//! the process with it.
// ponytail: needs the command line tool of Google. Its C library would do without, but a crash in there
// takes the app down too.

use std::{
    env,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use log::{info, warn};
use reqwest::Client;
use serde_json::json;
use tokio::{sync::OwnedMutexGuard, time::sleep};

use super::{chat::Effort, provider::Model, AiError};

const BINARY: &str = "litert-lm";
/// Question and answer together
const CONTEXT: u32 = 16_384;
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// A model takes gigabytes of memory
const IDLE: Duration = Duration::from_secs(10 * 60);

type Result<T> = std::result::Result<T, AiError>;

#[derive(Default, Clone)]
pub struct LiteRt {
    /// held by the run that has its turn
    turn: Arc<tokio::sync::Mutex<()>>,
    process: Arc<Mutex<Option<Process>>>,
}

struct Process {
    /// the watcher, see [`spawn`]
    child: Child,
    url: String,
    config: PathBuf,
    used: Instant,
}

impl Drop for Process {
    fn drop(&mut self) {
        info!("stopping litert-lm");
        self.child.stdin = None;
        // takes its entry out of the process table
        self.child.wait().ok();
        std::fs::remove_file(&self.config).ok();
    }
}

/// Ends the server when its input is closed, which also happens when the app crashes. It would keep
/// gigabytes of memory otherwise.
const WATCHER: &str = "exec 3<&0
\"$@\" 3<&- & server=$!
(cat <&3 >/dev/null; kill -9 $server) & watcher=$!
wait $server
kill $watcher";

fn spawn(binary: &Path, port: u16, config: &Path) -> std::io::Result<Child> {
    Command::new("/bin/sh")
        .args(["-c", WATCHER, "sh"])
        .arg(binary)
        .args(["serve", "--host", "127.0.0.1", "--port"])
        .arg(port.to_string())
        .arg("--config")
        .arg(config)
        .stdin(Stdio::piped())
        // it prints the prompt when something goes wrong, and the prompt has mail in it
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// The server is ours until this is dropped
pub struct Turn {
    litert: LiteRt,
    url: String,
    finished: bool,
    _turn: OwnedMutexGuard<()>,
}

impl Turn {
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The answer ended by itself, so the process is free for the next one
    pub fn done(mut self) {
        self.finished = true;
        if let Some(process) = self.litert.process.lock().unwrap().as_mut() {
            process.used = Instant::now();
        }
        let litert = self.litert.clone();
        tokio::spawn(async move {
            sleep(IDLE).await;
            litert.stop_if_idle();
        });
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if !self.finished {
            self.litert.stop();
        }
    }
}

impl LiteRt {
    pub fn stop(&self) {
        *self.process.lock().unwrap() = None;
    }

    fn stop_if_idle(&self) {
        let Ok(_turn) = self.turn.try_lock() else {
            return;
        };
        let idle = self
            .process
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|it| it.used.elapsed() >= IDLE);
        if idle {
            self.stop();
        }
    }

    /// Reads the folder, since the server does not answer while it writes
    pub fn models(&self) -> Result<Vec<Model>> {
        find_binary().ok_or(AiError::LiteRtMissing)?;
        Ok(installed(
            &folder().ok_or(AiError::LiteRtMissing)?.join("models"),
        ))
    }

    /// Waits for other runs, then starts the server if it is not running
    pub async fn turn(&self, http: &Client) -> Result<Turn> {
        let guard = self.turn.clone().lock_owned().await;
        let running = {
            let mut process = self.process.lock().unwrap();
            // it can have crashed
            let alive = process
                .as_mut()
                .is_some_and(|it| matches!(it.child.try_wait(), Ok(None)));
            if !alive {
                *process = None;
            }
            process.as_ref().map(|it| it.url.clone())
        };
        // before the start, which leaves half of a server behind when it is stopped
        let mut turn = Turn {
            litert: self.clone(),
            url: String::new(),
            finished: false,
            _turn: guard,
        };
        turn.url = match running {
            Some(url) => url,
            None => self.start(http).await?,
        };
        Ok(turn)
    }

    async fn start(&self, http: &Client) -> Result<String> {
        let binary = find_binary().ok_or(AiError::LiteRtMissing)?;
        let failed = |e: std::io::Error| {
            warn!("could not start litert-lm: {e}");
            AiError::LiteRtFailed
        };
        // free again right away, so another program could take it. It would not answer like litert-lm
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|it| it.local_addr())
            .map_err(failed)?
            .port();
        let config = env::temp_dir().join(format!("aime-litert-{}.json", std::process::id()));
        // it would take the cpu by itself
        let settings = json!({ "default": { "backend": "gpu", "max_num_tokens": CONTEXT } });
        tokio::fs::write(&config, settings.to_string())
            .await
            .map_err(failed)?;

        info!("starting litert-lm on port {port}");
        let child = spawn(&binary, port, &config).map_err(failed)?;
        let url = format!("http://127.0.0.1:{port}/v1");
        // from here on `stop` finds it, also when this future is dropped
        *self.process.lock().unwrap() = Some(Process {
            child,
            url: url.clone(),
            config,
            used: Instant::now(),
        });

        let started = Instant::now();
        while started.elapsed() < START_TIMEOUT {
            let answer = http
                .get(format!("{url}/models"))
                .timeout(Duration::from_secs(2))
                .send()
                .await;
            if answer.is_ok_and(|it| it.status().is_success()) {
                return Ok(url);
            }
            let ended = match self.process.lock().unwrap().as_mut() {
                Some(process) => !matches!(process.child.try_wait(), Ok(None)),
                None => true,
            };
            if ended {
                break;
            }
            sleep(Duration::from_millis(200)).await;
        }
        self.stop();
        warn!("litert-lm did not start");
        Err(AiError::LiteRtFailed)
    }
}

fn home() -> Option<PathBuf> {
    env::home_dir().filter(|it| !it.as_os_str().is_empty())
}

/// An app that was started from the dock does not know the PATH of the shell
fn find_binary() -> Option<PathBuf> {
    let known = home()
        .map(|it| it.join(".local/bin"))
        .into_iter()
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    let path = env::var_os("PATH").unwrap_or_default();
    known
        .chain(env::split_paths(&path))
        .map(|it| it.join(BINARY))
        .find(|it| it.is_absolute() && it.is_file())
}

fn folder() -> Option<PathBuf> {
    env::var_os("LITERT_LM_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(home()?.join(".litert-lm")))
}

/// `models/<id>/model.litertlm`, where an id has "--" instead of slashes
fn installed(models: &Path) -> Vec<Model> {
    let entries = models.read_dir().into_iter().flatten().flatten();
    let mut found: Vec<_> = entries
        .filter(|it| it.path().join("model.litertlm").is_file())
        .filter_map(|it| Some(it.file_name().to_str()?.replace("--", "/")))
        .map(|id| Model {
            name: id.rsplit('/').next().unwrap_or(&id).to_owned(),
            id,
            tools: true,
            efforts: vec![Effort::Off, Effort::High],
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::tests::TestDir;

    #[cfg(unix)]
    #[test]
    fn the_server_ends_with_the_app() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let (binary, pid, config) = (dir.0.join("fake"), dir.0.join("pid"), dir.0.join("config"));
        let script = format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 60\n", pid.display());
        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(&config, "{}").unwrap();
        let process = Process {
            child: spawn(&binary, 1, &config).unwrap(),
            url: String::new(),
            config: config.clone(),
            used: Instant::now(),
        };
        let started = Instant::now();
        let pid = loop {
            match std::fs::read_to_string(&pid) {
                Ok(it) if it.ends_with('\n') => break it.trim().to_owned(),
                _ => assert!(started.elapsed() < Duration::from_secs(10)),
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let runs = || {
            let signal = Command::new("/bin/kill")
                .args(["-0", &pid])
                .stderr(Stdio::null())
                .status();
            signal.unwrap().success()
        };
        assert!(runs());
        drop(process);
        assert!(!runs());
        assert!(!config.exists());
    }

    #[test]
    fn models_are_found_in_the_folder() {
        let dir = TestDir::new();
        for name in ["gemma4-e4b", "org--other"] {
            std::fs::create_dir_all(dir.0.join(name)).unwrap();
            std::fs::write(dir.0.join(name).join("model.litertlm"), "").unwrap();
        }
        std::fs::create_dir_all(dir.0.join("half-loaded")).unwrap();
        let found = installed(&dir.0);
        let found: Vec<_> = found
            .iter()
            .map(|it| (it.id.as_str(), it.name.as_str()))
            .collect();
        assert_eq!(
            found,
            [("gemma4-e4b", "gemma4-e4b"), ("org/other", "other")]
        );
        assert_eq!(installed(&dir.0.join("missing")), []);
    }

    #[tokio::test]
    async fn a_stopped_run_ends_the_process() {
        let litert = LiteRt::default();
        let run = |litert: &LiteRt| {
            // ends with its input, like the watcher
            let child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
            *litert.process.lock().unwrap() = Some(Process {
                child,
                url: "http://127.0.0.1:1/v1".into(),
                config: PathBuf::new(),
                used: Instant::now(),
            });
        };
        run(&litert);
        let turn = litert.turn(&Client::new()).await.unwrap();
        // one at a time
        let http = Client::new();
        let second = tokio::time::timeout(Duration::from_millis(20), litert.turn(&http));
        assert!(second.await.is_err());
        turn.done();
        assert!(litert.process.lock().unwrap().is_some());

        drop(litert.turn(&Client::new()).await.unwrap());
        assert!(litert.process.lock().unwrap().is_none());
    }
}
