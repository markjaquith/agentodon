//! Snapshot-then-event Rex transport. No recurring Rex API polling.
use crate::{
    assets,
    model::{Agent, array, text},
    process, state,
};
use anyhow::{Context, Result, ensure};
use crossbeam_channel::{Receiver, Sender, bounded};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Clone)]
pub struct Rex {
    pub path: PathBuf,
}
impl Rex {
    pub fn discover() -> Result<Self> {
        let candidates = [env::var_os("AGENTODON_REX").map(PathBuf::from), env::var_os("REX_AGENTS_REX").map(PathBuf::from), env::var_os("REX_BIN_DIR").map(|p| PathBuf::from(p).join("rex")), process::which("rex"), Some(state::home().join("Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"))];
        Ok(Self {
            path: candidates
                .into_iter()
                .flatten()
                .find(|p| process::executable(p))
                .context("Rex CLI not found")?,
        })
    }
    pub fn run(&self, args: &[&str]) -> Result<Value> {
        let result = process::output(Command::new(&self.path).args(args), Duration::from_secs(15))?;
        ensure!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr).trim()
        );
        if result.stdout.iter().all(u8::is_ascii_whitespace) {
            Ok(Value::Null)
        } else {
            Ok(serde_json::from_slice(&result.stdout)?)
        }
    }
    pub fn api(&self, method: &str, session: Option<&str>, args: Value) -> Result<Value> {
        let encoded = serde_json::to_string(&args)?;
        let mut argv = vec!["api", "call"];
        if let Some(session) = session {
            argv.extend(["-s", session]);
        }
        argv.extend([method, &encoded]);
        self.run(&argv)
    }
    /// Returns the app's stable identity: its label, which survives app restarts, or its
    /// client ID when it has no label. Rex accepts either with `-C`.
    pub fn client(&self, target: Option<&str>) -> Result<String> {
        if let Some(label) = target.filter(|t| !t.is_empty() && !t.starts_with("client:")) {
            return Ok(label.into());
        }
        resolve_client(&self.run(&["client", "ls", "--json"])?["clients"], target)
    }
    /// Runs a command as the app. While a restarted app's predecessor is still waiting to
    /// reconnect, its label can be unusable, so retry with the connected app's live ID.
    pub fn as_client(&self, client: &str, args: &[&str]) -> Result<Value> {
        let run = |target: &str| {
            let mut argv = vec!["-C", target];
            argv.extend_from_slice(args);
            self.run(&argv)
        };
        let error = match run(client) {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let live = self
            .run(&["client", "ls", "--json"])
            .ok()
            .map(|clients| {
                array(&clients["clients"])
                    .iter()
                    .filter(|c| {
                        c["info"]["kind"] == "app"
                            && connected(c)
                            && (c["info"]["label"] == client || c["client_id"] == client)
                    })
                    .map(|c| text(&c["client_id"]).to_owned())
                    .collect::<Vec<_>>()
            })
            .and_then(|matches| (matches.len() == 1).then(|| matches[0].clone()))
            .filter(|id| id != client);
        match live {
            Some(id) => run(&id),
            None => Err(error),
        }
    }
    pub fn focus(&self, agent: &Agent, client: &str) -> Result<()> {
        self.as_client(
            client,
            &[
                "do",
                "session.select",
                &format!("session_id={}", agent.session_id),
                &format!("window_id={}", agent.window_id),
                "--json",
            ],
        )?;
        self.api(
            "session.focus_block",
            Some(&agent.session_id),
            json!({"block_id":agent.block_id}),
        )?;
        Ok(())
    }
    /// PTY input carries no Rex client identity. Only infer a device when exactly
    /// one app is attached; block ownership describes sizing, not input origin.
    pub fn input_client(&self, session: &str) -> Result<String> {
        let clients = self.api("session.list_clients", Some(session), json!({}))?;
        resolve_client(&clients["clients"], None).map_err(|_| {
            anyhow::anyhow!(
                "Shared sidebar: use Cmd-O or Option-J/K on your device; terminal input cannot identify the device"
            )
        })
    }
}
fn connected(client: &Value) -> bool {
    client["connection_state"]
        .as_str()
        .is_none_or(|state| state == "connected")
}
pub fn resolve_client(clients: &Value, target: Option<&str>) -> Result<String> {
    let caller = target.and_then(|target| array(clients).iter().find(|c| c["client_id"] == target));
    let cli = caller.is_some_and(|c| matches!(text(&c["info"]["kind"]), "cli" | "agent"));
    let apps: Vec<_> = array(clients)
        .iter()
        .filter(|c| {
            c["info"]["kind"] == "app"
                && connected(c)
                && (target.is_none()
                    || cli
                    || c["client_id"] == target.unwrap_or("")
                    || c["info"]["label"] == target.unwrap_or(""))
        })
        .collect();
    ensure!(apps.len() == 1, "Choose a unique Rex app with --client");
    let label = text(&apps[0]["info"]["label"]);
    let unique = array(clients)
        .iter()
        .filter(|c| c["info"]["kind"] == "app" && connected(c) && c["info"]["label"] == label)
        .count()
        == 1;
    Ok(if label.is_empty() || !unique {
        text(&apps[0]["client_id"])
    } else {
        label
    }
    .into())
}

// Keep the real Rex label in the snapshot, but let each agent in an
// automatically named split tab keep its own conversation title.
fn mark_auto_titles(view: &mut Value, labels: &Value) {
    if let Some(windows) = view["windows"].as_array_mut() {
        for window in windows {
            let id = text(&window["window_id"]);
            if !text(&window["label"]).is_empty() && labels[id] == window["label"] {
                window["agentodon_auto_title"] = json!(true);
            }
        }
    }
}

pub struct Stream {
    stopped: Arc<AtomicBool>,
    process: Arc<Mutex<Option<Child>>>,
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}
impl Stream {
    pub fn start(rex: Rex, events: Sender<Value>) -> Result<Self> {
        let script = assets::directory()?.join("stream.lua");
        let stopped = Arc::new(AtomicBool::new(false));
        let process = Arc::new(Mutex::new(None));
        let (stop, stop_rx) = bounded(1);
        let flag = stopped.clone();
        let child_ref = process.clone();
        let thread = thread::spawn(move || {
            let mut delay = Duration::from_millis(500);
            while !flag.load(Ordering::Acquire) {
                let result = (|| -> Result<()> {
                    let errors = tempfile::tempfile()?;
                    let mut child = Command::new(&rex.path)
                        .args(["do"])
                        .arg(&script)
                        .arg("--all")
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(errors)
                        .spawn()?;
                    let stdout = child.stdout.take().context("Missing Rex event stream")?;
                    {
                        let mut guard = child_ref.lock().unwrap();
                        if flag.load(Ordering::Acquire) {
                            process::terminate(&mut child);
                            return Ok(());
                        }
                        *guard = Some(child);
                    }
                    for line in BufReader::new(stdout).lines() {
                        if flag.load(Ordering::Acquire) {
                            break;
                        }
                        if let Ok(mut event) = serde_json::from_str::<Value>(&line?) {
                            if event["type"] == "session" {
                                let view = &mut event["view"];
                                if let Ok(labels) =
                                    state::window_titles_path(text(&view["session_id"]))
                                        .and_then(|path| state::read_json(&path))
                                {
                                    mark_auto_titles(view, &labels);
                                }
                            }
                            if event["type"] == "ready" {
                                delay = Duration::from_millis(500);
                            }
                            if events.send(event).is_err() {
                                return Ok(());
                            }
                        }
                    }
                    if let Some(mut child) = child_ref.lock().unwrap().take() {
                        process::terminate(&mut child);
                    }
                    Ok(())
                })();
                let _ = events.send(json!({"type":"disconnected","error":result.err().map(|e|e.to_string()).unwrap_or_default()}));
                if wait_stop(&stop_rx, delay) {
                    break;
                }
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        });
        Ok(Self {
            stopped,
            process,
            stop,
            thread: Some(thread),
        })
    }
}
pub fn wait_stop(stop: &Receiver<()>, delay: Duration) -> bool {
    !matches!(
        stop.recv_timeout(delay),
        Err(crossbeam_channel::RecvTimeoutError::Timeout)
    )
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.stop.try_send(());
        if let Some(child) = self.process.lock().unwrap().as_mut() {
            process::terminate(child);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
