//! Private local command socket and latest-value subscriptions.
use crate::{state, transport::wait_stop};
use anyhow::{Context, Result, ensure};
use crossbeam_channel::{Receiver, Sender, bounded};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

fn read_line(reader: &mut impl BufRead) -> Result<Value> {
    let mut bytes = Vec::new();
    let count = reader.take(65536).read_until(b'\n', &mut bytes)?;
    ensure!(
        count > 0 && bytes.last() == Some(&b'\n'),
        "Agentodon disconnected or message exceeds 64 KiB"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
pub fn request(client: &str, command: Value) -> Result<Value> {
    request_at(&state::socket_path(client)?, command)
}
pub fn request_at(path: &Path, command: Value) -> Result<Value> {
    let mut stream = UnixStream::connect(path)
        .context("Agentodon is not running; use agentodon start or Cmd-B")?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    writeln!(stream, "{}", command)?;
    let value = read_line(&mut BufReader::new(stream))?;
    ensure!(
        value["ok"] == true,
        "{}",
        value["error"].as_str().unwrap_or("Sidebar command failed")
    );
    Ok(value["result"].clone())
}
pub struct CommandRequest {
    pub command: Value,
    pub response: Sender<Value>,
}
struct Subscriber {
    sender: Sender<Value>,
    drain: Receiver<Value>,
    alive: Arc<AtomicBool>,
}
struct SubscriberGuard(Arc<AtomicBool>);
impl Drop for SubscriberGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
#[derive(Default)]
struct Published {
    latest: Option<Value>,
    subscribers: Vec<Subscriber>,
}
pub struct Server {
    path: PathBuf,
    stopped: Arc<AtomicBool>,
    published: Arc<Mutex<Published>>,
    thread: Option<JoinHandle<()>>,
}
impl Server {
    pub fn start(client: &str, commands: Sender<CommandRequest>) -> Result<Self> {
        Self::at(state::socket_path(client)?, commands)
    }
    pub fn at(path: PathBuf, commands: Sender<CommandRequest>) -> Result<Self> {
        if path.exists() {
            ensure!(
                request_at(&path, json!({"command":"inspect"})).is_err(),
                "An Agentodon service is already running for this Rex app"
            );
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let stopped = Arc::new(AtomicBool::new(false));
        let published = Arc::new(Mutex::new(Published::default()));
        let stop = stopped.clone();
        let state = published.clone();
        // Accept blocks so every request is served at once; Drop wakes it to stop.
        let thread = thread::spawn(move || {
            loop {
                match listener.accept() {
                    Ok(_) if stop.load(Ordering::Acquire) => break,
                    Ok((stream, _)) => {
                        let commands = commands.clone();
                        let stop = stop.clone();
                        let state = state.clone();
                        thread::spawn(move || {
                            let _ = handle(stream, commands, stop, state);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            path,
            stopped,
            published,
            thread: Some(thread),
        })
    }
    pub fn publish(&self, snapshot: Value) {
        let mut state = self.published.lock().unwrap();
        state.latest = Some(snapshot.clone());
        state.subscribers.retain(|subscriber| {
            if !subscriber.alive.load(Ordering::Acquire) {
                return false;
            }
            let _ = subscriber.drain.try_recv();
            subscriber.sender.try_send(snapshot.clone()).is_ok()
        });
    }
}
fn handle(
    mut stream: UnixStream,
    commands: Sender<CommandRequest>,
    stopped: Arc<AtomicBool>,
    published: Arc<Mutex<Published>>,
) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let command = read_line(&mut BufReader::new(stream.try_clone()?))?;
    if command["command"] == "subscribe" {
        let (sender, receiver) = bounded(1);
        let guard = SubscriberGuard(Arc::new(AtomicBool::new(true)));
        {
            let mut state = published.lock().unwrap();
            if let Some(latest) = &state.latest {
                sender.send(latest.clone())?;
            }
            state.subscribers.push(Subscriber {
                sender,
                drain: receiver.clone(),
                alive: guard.0.clone(),
            });
        }
        while !stopped.load(Ordering::Acquire) {
            if let Ok(snapshot) = receiver.recv_timeout(Duration::from_millis(100)) {
                writeln!(stream, "{}", snapshot)?;
            }
        }
    } else {
        let (response, receive) = bounded(1);
        commands.send(CommandRequest { command, response })?;
        let result = receive.recv_timeout(Duration::from_secs(9))?;
        writeln!(stream, "{}", result)?;
    }
    Ok(())
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // Wake the blocking accept. If the socket can't be reached, don't wait on a
            // listener that may never return; the thread ends with the process.
            if UnixStream::connect(&self.path).is_ok() {
                let _ = thread.join();
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

pub struct Subscription {
    stopped: Arc<AtomicBool>,
    connection: Arc<Mutex<Option<UnixStream>>>,
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}
impl Subscription {
    pub fn start(client: &str, events: Sender<Value>) -> Result<Self> {
        Self::at(state::socket_path(client)?, events)
    }
    pub fn at(path: PathBuf, events: Sender<Value>) -> Result<Self> {
        let stopped = Arc::new(AtomicBool::new(false));
        let connection = Arc::new(Mutex::new(None));
        let (stop, receive) = bounded(1);
        let flag = stopped.clone();
        let connection_ref = connection.clone();
        let thread = thread::spawn(move || {
            while !flag.load(Ordering::Acquire) {
                let result = (|| -> Result<()> {
                    let mut stream = UnixStream::connect(&path)?;
                    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
                    {
                        let mut guard = connection_ref.lock().unwrap();
                        if flag.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        *guard = Some(stream.try_clone()?);
                    }
                    writeln!(stream, "{{\"command\":\"subscribe\"}}")?;
                    for line in BufReader::new(stream).lines() {
                        if flag.load(Ordering::Acquire) {
                            break;
                        }
                        events.send(serde_json::from_str(&line?)?)?;
                    }
                    Ok(())
                })();
                let _ = result;
                let _ = events.send(json!({"connected":false}));
                if wait_stop(&receive, Duration::from_millis(500)) {
                    break;
                }
            }
        });
        Ok(Self {
            stopped,
            connection,
            stop,
            thread: Some(thread),
        })
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = self.stop.try_send(());
        if let Some(connection) = self.connection.lock().unwrap().as_ref() {
            let _ = connection.shutdown(Shutdown::Both);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
