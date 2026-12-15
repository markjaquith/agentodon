//! fzf chooser, fed exclusively by the shared event service and a private cache.
use crate::{
    control::{self, Subscription},
    launcher,
    model::{State, array, clean, text},
    process,
    service::require_session,
    signals::Signals,
    state::{self, Lock},
    transport::Rex,
    ui::{self, Palette},
};
use anyhow::{Context, Result, bail, ensure};
use crossbeam_channel::{Receiver, unbounded};
use serde_json::{Value, json};
use std::{
    env,
    fs::File,
    io::{IsTerminal, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

pub const LABEL: &str = "Agents";
pub const VIEWS: [&str; 3] = ["attention", "working", "all"];
fn picker_label(value: &Value) -> bool {
    matches!(text(value), "Agents" | "Agentodon picker")
}
/// Resolves fzf, reusing the last discovered path because discovery can cost hundreds of
/// milliseconds on every picker launch.
pub fn fzf_executable() -> Result<PathBuf> {
    if let Some(path) = env::var_os("AGENTODON_FZF") {
        return checked_fzf(Path::new(&path));
    }
    cached_fzf(&state::root()?.join("fzf-path"), discover_fzf)
}
fn cached_fzf(cache: &Path, discover: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
    if let Ok(cached) = std::fs::read_to_string(cache) {
        let cached = PathBuf::from(cached.trim());
        if cached.is_absolute() && process::executable(&cached) {
            return Ok(cached);
        }
    }
    let found = discover()?;
    let _ = state::atomic_write(cache, found.as_os_str().as_encoded_bytes(), 0o600);
    Ok(found)
}
/// Finds and version-checks fzf without consulting or updating the cache.
pub fn discover_fzf() -> Result<PathBuf> {
    // A mise shim re-dispatches through mise on every launch, so prefer the real binary.
    let mut shim = None;
    for candidate in [
        process::which("fzf"),
        Some("/opt/homebrew/bin/fzf".into()),
        Some("/usr/local/bin/fzf".into()),
    ]
    .into_iter()
    .flatten()
    .filter(|p| process::executable(p))
    {
        if mise_shim(&candidate) {
            shim.get_or_insert(candidate);
        } else {
            return checked_fzf(&candidate);
        }
    }
    if let Some(candidate) = mise_fzf().or(shim) {
        return checked_fzf(&candidate);
    }
    bail!("Install fzf 0.74+ (brew install fzf), or set AGENTODON_FZF")
}
fn mise_shim(path: &Path) -> bool {
    std::fs::read_link(path).is_ok_and(|target| target.file_name() == Some("mise".as_ref()))
}
fn mise_fzf() -> Option<PathBuf> {
    // Rex runs actions with a minimal PATH, so look for mise where it is usually installed.
    let mise = [
        process::which("mise"),
        Some("/opt/homebrew/bin/mise".into()),
        Some("/usr/local/bin/mise".into()),
        Some(state::home().join(".local/bin/mise")),
    ]
    .into_iter()
    .flatten()
    .find(|p| process::executable(p))?;
    let output = process::output(
        Command::new(mise)
            .arg("-C")
            .arg(state::home())
            .args(["which", "fzf"]),
        Duration::from_secs(10),
    )
    .ok()?;
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    (output.status.success() && process::executable(&path)).then_some(path)
}
fn checked_fzf(candidate: &Path) -> Result<PathBuf> {
    let output = process::output(
        Command::new(candidate).arg("--version"),
        Duration::from_secs(5),
    )?;
    let version: Vec<u32> = String::from_utf8_lossy(&output.stdout)
        .split('.')
        .take(2)
        .filter_map(|p| p.parse().ok())
        .collect();
    ensure!(
        output.status.success() && version.len() == 2 && (version[0], version[1]) >= (0, 74),
        "Agentodon picker requires fzf 0.74 or newer"
    );
    // Dispatchers such as mise select the tool by argv[0]. Canonicalizing their
    // fzf symlink changes that name to mise, which then rejects fzf's arguments.
    // Make the path cwd-independent without resolving its symlinks.
    Ok(if candidate.is_absolute() {
        candidate.to_owned()
    } else {
        env::current_dir()?.join(candidate)
    })
}

/// Lists agents from every session. The picker's own session comes first; agents in
/// other sessions are tagged with their workspace, which typing can also match.
pub fn rows(
    snapshot: &Value,
    view: &str,
    colors: &Palette,
    session: Option<&str>,
) -> Result<String> {
    ensure!(VIEWS.contains(&view), "Unknown picker view");
    let mut agents = ui::agents(snapshot);
    agents.sort_by_key(|a| session.is_some_and(|sid| a.session_id != sid));
    if view == "attention" {
        agents.retain(|a| matches!(a.state, State::Done | State::Blocked));
        agents.sort_by_key(|a| {
            std::cmp::Reverse(snapshot["state_changes"][&a.block_id].as_u64().unwrap_or(0))
        });
    } else if view == "working" {
        agents.retain(|a| a.state == State::Working);
    }
    let mut result = String::new();
    for agent in agents {
        let seq = snapshot["state_changes"][&agent.block_id]
            .as_u64()
            .unwrap_or(0);
        let elsewhere = if session.is_some_and(|sid| agent.session_id != sid) {
            format!("\x1b[2m · {}\x1b[0m", clean(&agent.workspace))
        } else {
            String::new()
        };
        result.push_str(&format!(
            "{}\t{}{}\x1b[0m  \x1b[1m{}\x1b[0m\x1b[2m · \x1b[0m{}{}\t{}\t{}\n",
            agent.state.name(),
            ui::color(&colors[agent.state.name()], false),
            agent.state.icon(),
            clean(&agent.title()),
            clean(&agent.process),
            elsewhere,
            seq,
            clean(&agent.block_id)
        ));
    }
    Ok(result)
}
pub fn initial_view(snapshot: &Value) -> &'static str {
    let agents = ui::agents(snapshot);
    if agents
        .iter()
        .any(|a| matches!(a.state, State::Done | State::Blocked))
    {
        "attention"
    } else if agents.iter().any(|a| a.state == State::Working) {
        "working"
    } else {
        "all"
    }
}
pub fn header(view: &str, connected: bool) -> String {
    let labels = ["Attention", "Working", "All"]
        .iter()
        .zip(VIEWS)
        .map(|(label, name)| {
            format!(
                "{} {label} \x1b[0m",
                if name == view {
                    "\x1b[1;38;2;30;32;48;48;2;138;173;244m"
                } else {
                    "\x1b[38;2;128;135;162m"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{labels}{}\n ",
        if connected {
            ""
        } else {
            "\nAgentodon disconnected · waiting to reconnect"
        }
    )
}
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
pub struct Cache {
    pub directory: PathBuf,
}
impl Cache {
    fn lock(&self) -> Result<Lock> {
        Lock::acquire(&self.directory.join("lock"))
    }
    fn write(&self, name: &str, value: &str) -> Result<()> {
        // A per-picker temporary cache: fzf's actions read it concurrently, but it never
        // needs to survive a crash.
        state::replace_file(&self.directory.join(name), value.as_bytes(), 0o600)
    }
    pub fn read(&self, name: &str) -> Result<Value> {
        state::read_json(&self.directory.join(name))
    }
    /// `session` is the picker's own session, listed first; agents from every session appear.
    pub fn initialize(&self, snapshot: Value, client: &str, session: Option<&str>) -> Result<()> {
        {
            let _lock = self.lock()?;
            self.write("meta",&json!({"client":client,"session":session,"active":initial_view(&snapshot),"version":0,"shown":0}).to_string())?;
        }
        self.update(&snapshot, false)
    }
    pub fn update(&self, snapshot: &Value, force: bool) -> Result<()> {
        let _lock = self.lock()?;
        let mut meta = self.read("meta")?;
        let previous = if self.directory.join("snapshot").exists() {
            self.read("snapshot")?
        } else {
            json!({})
        };
        let mut data = json!({});
        for (key, default) in [
            ("agents", json!([])),
            ("state_changes", json!({})),
            ("connected", json!(false)),
        ] {
            data[key] = snapshot
                .get(key)
                .or_else(|| previous.get(key))
                .cloned()
                .unwrap_or(default);
        }
        if data == previous && !force {
            return Ok(());
        }
        let colors = ui::palette();
        for view in VIEWS {
            self.write(view, &rows(&data, view, &colors, meta["session"].as_str())?)?;
            self.write(
                &format!("header-{view}"),
                &header(view, data["connected"] == true),
            )?;
        }
        self.write("snapshot", &data.to_string())?;
        meta["version"] = json!(meta["version"].as_u64().unwrap_or(0) + 1);
        self.write("meta", &meta.to_string())
    }
    pub fn action(&self, action: &str, idle_ms: u64) -> Result<String> {
        if action == "refresh" {
            let meta = {
                let _lock = self.lock()?;
                self.read("meta")?
            };
            let command = json!({"command":"inspect"});
            self.update(&control::request(text(&meta["client"]), command)?, true)?;
        }
        let _lock = self.lock()?;
        let mut meta = self.read("meta")?;
        match action {
            "next" | "previous" => {
                let index = VIEWS
                    .iter()
                    .position(|v| *v == text(&meta["active"]))
                    .context("Invalid picker view")?;
                meta["active"] = json!(VIEWS[(index + if action == "next" { 1 } else { 2 }) % 3]);
            }
            "periodic" => {
                if idle_ms < 1000 || meta["shown"] == meta["version"] {
                    return Ok(String::new());
                }
            }
            "refresh" => {}
            _ => bail!("Unknown picker action"),
        }
        meta["shown"] = meta["version"].clone();
        self.write("meta", &meta.to_string())?;
        let view = text(&meta["active"]);
        ensure!(VIEWS.contains(&view), "Invalid picker view");
        Ok(format!(
            "transform-header(cat {})+reload(cat {})",
            shell_quote(
                &self
                    .directory
                    .join(format!("header-{view}"))
                    .to_string_lossy()
            ),
            shell_quote(&self.directory.join(view).to_string_lossy())
        ))
    }
}
pub fn fzf_arguments(directory: &Path, active: &str, connected: bool) -> Result<Vec<String>> {
    let runtime = launcher::binary()?;
    let colors = ui::palette();
    let command = |action| {
        format!(
            "{} picker-action --directory {} --picker-action {action}",
            shell_quote(&runtime.to_string_lossy()),
            shell_quote(&directory.to_string_lossy())
        )
    };
    let theme = [
        ("bg", colors["background"].as_str()),
        ("bg+", &colors["selected"]),
        ("fg", &colors["subtext"]),
        ("fg+", &colors["text"]),
        ("hl", "#8aadf4"),
        ("hl+", "#8aadf4"),
        ("pointer", "#8aadf4"),
        ("prompt", &colors["subtext"]),
        ("border", &colors["muted"]),
    ]
    .iter()
    .map(|(k, v)| format!("{k}:{v}"))
    .collect::<Vec<_>>()
    .join(",");
    let mut args: Vec<String> = [
        "--ansi",
        "--delimiter=\t",
        "--with-nth=2",
        "--id-nth=4",
        "--track",
        "--highlight-line",
        "--layout=reverse",
        "--info=hidden",
        "--no-multi",
        "--border=rounded",
        "--border-label=",
        "--prompt=  ",
    ]
    .iter()
    .map(|s| (*s).into())
    .collect();
    args.extend([format!("--color={theme}"),format!("--header={}",header(active,connected)),format!("--bind=tab:transform:{}",command("next")),format!("--bind=btab:transform:{}",command("previous")),format!("--bind=ctrl-r:bg-transform:{}",command("refresh")),format!("--bind=every(1):bg-transform:{}",command("periodic")),"--bind=ctrl-n:down,ctrl-p:up,ctrl-a:beginning-of-line,ctrl-e:end-of-line,ctrl-b:backward-char,ctrl-f:forward-char,alt-b:backward-word,alt-f:forward-word,ctrl-u:unix-line-discard,ctrl-k:kill-line,ctrl-w:backward-kill-word,ctrl-y:yank,home:beginning-of-line,end:end-of-line,delete:delete-char,ctrl-c:abort,esc:abort".into()]);
    Ok(args)
}
pub fn popup_bounds(count: usize, columns: f64, rows: f64) -> [f64; 4] {
    let width = 0.94f64.min(60.0 / columns.max(1.0));
    let height = 0.92f64.min((count + 9).max(10) as f64 / rows.max(1.0));
    [(1.0 - width) / 2.0, (1.0 - height) / 2.0, width, height]
}
pub fn window_for<'a>(view: &'a Value, block: Option<&str>) -> Option<&'a Value> {
    array(&view["windows"]).iter().find(|w| {
        if let Some(block) = block {
            array(&w["layers"])
                .iter()
                .flat_map(|l| array(&l["blocks"]))
                .any(|b| b["block_id"] == block)
        } else {
            w["window_id"] == view["active_window_id"]
        }
    })
}
pub fn layout_rect(node: &Value, block: &str) -> Option<[f64; 4]> {
    if node["block_id"] == block {
        return Some(
            node["rect"]
                .as_array()
                .filter(|a| a.len() == 4)
                .map(|a| {
                    std::array::from_fn(|i| a[i].as_f64().unwrap_or(if i < 2 { 0.0 } else { 1.0 }))
                })
                .unwrap_or([0.0, 0.0, 1.0, 1.0]),
        );
    }
    if node.get("split").is_some() {
        return layout_rect(&node["split"]["before"], block)
            .or_else(|| layout_rect(&node["split"]["after"], block));
    }
    None
}
/// The tab's size in terminal cells, measured from a tiled terminal. A floating pane's
/// own size can't be used: its title bar and padding are a large share of a small popup.
fn tab_size<'a>(
    rex: &Rex,
    session: &str,
    window: &'a Value,
) -> Result<Option<(f64, f64, &'a str)>> {
    let tiled = &window["layers"][0];
    let terminals: Vec<_> = array(&tiled["blocks"])
        .iter()
        .filter(|b| b["creator_name"] == "com.superlogical.terminal")
        .collect();
    let Some(anchor) = terminals
        .iter()
        .find(|b| b["block_id"] == window["focused_block_id"])
        .copied()
        .or_else(|| terminals.first().copied())
    else {
        return Ok(None);
    };
    let bid = text(&anchor["block_id"]);
    let size = rex.run(&["block", "call", "-s", session, "-b", bid, "size"])?;
    let area = layout_rect(&tiled["layout"], bid).unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let columns = size["columns"].as_f64().context("Invalid terminal width")? / area[2].max(0.01);
    let rows = size["rows"].as_f64().context("Invalid terminal height")? / area[3].max(0.01);
    Ok(Some((columns, rows, bid)))
}
pub fn picker_context(rex: &Rex, session: &str, window: &Value) -> Result<(f64, f64, PathBuf)> {
    let Some((columns, rows, bid)) = tab_size(rex, session, window)? else {
        return Ok((100.0, 30.0, state::home()));
    };
    let focused = array(&window["layers"])
        .iter()
        .flat_map(|l| array(&l["blocks"]))
        .find(|b| {
            b["block_id"] == window["focused_block_id"]
                && b["creator_name"] == "com.superlogical.terminal"
        })
        .map(|b| text(&b["block_id"]))
        .unwrap_or(bid);
    let process = rex.run(&["block", "call", "-s", session, "-b", focused, "process"])?;
    let cwd = PathBuf::from(text(&process["foreground"]["cwd"]));
    Ok((
        columns,
        rows,
        if cwd.is_dir() { cwd } else { state::home() },
    ))
}
pub fn picker_layout(
    session: &str,
    client: &str,
    window: &str,
    fzf: &Path,
    cwd: &Path,
) -> Result<Value> {
    Ok(
        json!({"block":{"flavor":"com.superlogical.terminal.shell","label":LABEL,"options":{"shell":"none","cwd":cwd,"exit":{"on_completion":false},"command":[launcher::binary()?,"picker-ui","--session",session,"--client",client,"--window",window,"--fzf",fzf]}}}),
    )
}
/// Floating layers belong to one tab, so a picker left open on a tab the user switched
/// away from is dismissed. Only a change counts: the first snapshot can predate the switch
/// to the picker's own tab.
pub fn left_picker_tab(
    snapshot: &Value,
    session: &str,
    window: &str,
    last_active: &mut Option<String>,
) -> bool {
    let Some(active) = snapshot["active_windows"][session].as_str() else {
        return false;
    };
    let changed = last_active.as_deref().is_some_and(|last| last != active);
    *last_active = Some(active.to_owned());
    changed && active != window
}
pub fn ready_snapshot(client: &str, events: Option<&Receiver<Value>>) -> Result<Value> {
    let mut snapshot = control::request(client, json!({"command":"inspect"}))?;
    if snapshot["connected"] == true {
        return Ok(snapshot);
    }
    let (send, receive) = unbounded();
    let _stream = if events.is_none() {
        Some(Subscription::start(client, send)?)
    } else {
        None
    };
    let events = events.unwrap_or(&receive);
    let deadline = Instant::now() + Duration::from_secs(15);
    while snapshot["connected"] != true {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "Timed out waiting for Agentodon's initial agent snapshot"
        );
        snapshot = events
            .recv_timeout(remaining)
            .context("Timed out waiting for Agentodon's initial agent snapshot")?;
    }
    Ok(snapshot)
}
pub fn open_picker(
    rex: &Rex,
    session: Option<&str>,
    client: &str,
    block: Option<&str>,
) -> Result<Value> {
    let session = require_session(session)?;
    let fzf = fzf_executable()?;
    let _lock = state::lifecycle_lock(client)?;
    let (mut active, _) = launcher::boot_service(session, client)?;
    if active["connected"] != true {
        active = ready_snapshot(client, None)?;
    }
    let view = rex.api("session.view", Some(session), json!({}))?;
    let window = window_for(&view, block).context("The picker target tab no longer exists")?;
    for layer in array(&window["layers"]) {
        for b in array(&layer["blocks"]) {
            if layer["kind"] == "floating" && picker_label(&b["label"]) {
                let mut registry = state::load_registry(client)?;
                if registry["pickers"][text(&layer["layer_id"])]["block_id"] != b["block_id"] {
                    continue;
                }
                registry["service_pid"] = active["pid"].clone();
                if !registry["pickers"].is_object() {
                    registry["pickers"] = json!({});
                }
                registry["pickers"][text(&layer["layer_id"])] = json!({"session_id":session,"block_id":b["block_id"],"revision":view["revision"]});
                state::save_registry(client, &registry)?;
                rex.api(
                    "session.raise_layer",
                    Some(session),
                    json!({"layer_id":layer["layer_id"]}),
                )?;
                rex.api(
                    "session.focus_block",
                    Some(session),
                    json!({"block_id":b["block_id"]}),
                )?;
                return Ok(
                    json!({"layer_id":layer["layer_id"],"block_id":b["block_id"],"existing":true}),
                );
            }
        }
    }
    let (columns, lines, cwd) = picker_context(rex, session, window)?;
    let created = rex.api("session.new_layer",Some(session),json!({"window_id":window["window_id"],"bounds":popup_bounds(array(&active["agents"]).len(),columns,lines),"focus":true,"layout":picker_layout(session,client,text(&window["window_id"]),&fzf,&cwd)?}))?;
    let mut registry = state::load_registry(client)?;
    registry["service_pid"] = active["pid"].clone();
    if !registry["pickers"].is_object() {
        registry["pickers"] = json!({});
    }
    registry["pickers"][text(&created["layer_id"])] = json!({"session_id":session,"block_id":created["block_ids"][0],"revision":created["revision"]});
    state::save_registry(client, &registry)?;
    Ok(json!({"layer_id":created["layer_id"],"block_id":created["block_ids"][0]}))
}
pub fn finish_picker(
    rex: &Rex,
    session: &str,
    client: &str,
    layer: &str,
    selected: Option<&str>,
) -> Result<Value> {
    let _lock = state::lifecycle_lock(client)?;
    let mut registry = state::load_registry(client)?;
    let entry = &registry["pickers"][layer];
    if entry.is_null() || entry["session_id"] != session {
        return Ok(Value::Null);
    }
    let view = rex
        .api("session.view", Some(session), json!({}))
        .unwrap_or(json!({"windows":[]}));
    let exists = array(&view["windows"])
        .iter()
        .flat_map(|w| array(&w["layers"]))
        .any(|l| {
            l["layer_id"] == layer
                && array(&l["blocks"])
                    .iter()
                    .any(|b| b["block_id"] == entry["block_id"] && picker_label(&b["label"]))
        });
    if exists {
        rex.api(
            "session.close_layer",
            Some(session),
            json!({"layer_id":layer}),
        )?;
    }
    if let Some(pickers) = registry["pickers"].as_object_mut() {
        pickers.remove(layer);
    }
    state::save_registry(client, &registry)?;
    if exists {
        if let Some(selected) = selected {
            control::request(
                client,
                json!({"command":"focus","session":session,"block":selected}),
            )?;
        }
    }
    Ok(Value::Null)
}
/// Records this picker's layer, which the Lua launcher cannot know in advance, and
/// corrects its provisional height now that the agent count is known.
fn register_picker(
    rex: &Rex,
    session: &str,
    client: &str,
    block: &str,
    agents: usize,
) -> Result<()> {
    let view = rex.api("session.view", Some(session), json!({}))?;
    let (window, layer) = array(&view["windows"])
        .iter()
        .flat_map(|w| array(&w["layers"]).iter().map(move |l| (w, l)))
        .find(|(_, l)| {
            l["kind"] == "floating" && array(&l["blocks"]).iter().any(|b| b["block_id"] == block)
        })
        .context("The picker terminal is no longer in its floating layer")?;
    let layer_id = text(&layer["layer_id"]);
    {
        let _lock = state::lifecycle_lock(client)?;
        let mut registry = state::load_registry(client)?;
        if !registry["pickers"].is_object() {
            registry["pickers"] = json!({});
        }
        registry["pickers"][layer_id] =
            json!({"session_id":session,"block_id":block,"revision":view["revision"]});
        state::save_registry(client, &registry)?;
    }
    let bounds: Vec<f64> = array(&layer["bounds"])
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    if let ([_, _, _, height], Some((columns, rows, _))) =
        (bounds.as_slice(), tab_size(rex, session, window)?)
    {
        let desired = popup_bounds(agents, columns, rows);
        if ((desired[3] - height) * rows).abs() >= 1.0 {
            rex.api(
                "session.resize_layer",
                Some(session),
                json!({"layer_id":layer_id,"bounds":desired}),
            )?;
        }
    }
    Ok(())
}
/// Prefers the registry entry written when the picker opened, avoiding a Rex call.
fn picker_layer(rex: &Rex, session: &str, client: &str, block: &str) -> Option<String> {
    let registry = state::load_registry(client).ok()?;
    let registered = registry["pickers"].as_object().and_then(|pickers| {
        pickers
            .iter()
            .find(|(_, p)| p["session_id"] == session && p["block_id"] == block)
            .map(|(layer, _)| layer.clone())
    });
    if registered.is_some() {
        return registered;
    }
    let view = rex.api("session.view", Some(session), json!({})).ok()?;
    array(&view["windows"])
        .iter()
        .flat_map(|w| array(&w["layers"]))
        .find(|l| {
            l["kind"] == "floating"
                && array(&l["blocks"])
                    .iter()
                    .any(|b| b["block_id"] == block && picker_label(&b["label"]))
        })
        .map(|l| text(&l["layer_id"]).to_owned())
}
pub fn run_picker(
    rex: &Rex,
    session: &str,
    client: &str,
    window: Option<&str>,
    fzf: Option<&Path>,
) -> Result<()> {
    ensure!(
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
        "The picker needs a terminal; use agentodon picker"
    );
    let block = env::var("REX_BLOCK").unwrap_or_default();
    let signals = Signals::new()?;
    let mut child: Option<Child> = None;
    let mut selected = None;
    let result = (|| -> Result<()> {
        let (send, events) = unbounded();
        let _stream = Subscription::start(client, send)?;
        let directory = tempfile::Builder::new()
            .prefix("agentodon-picker-")
            .tempdir()?;
        let cache = Cache {
            directory: directory.path().into(),
        };
        // The Lua launcher opens the popup without starting the service.
        let snapshot = match ready_snapshot(client, Some(&events)) {
            Err(_) if launcher::inspect(client).is_none() => {
                {
                    let _lock = state::lifecycle_lock(client)?;
                    launcher::boot_service(session, client)?;
                }
                ready_snapshot(client, Some(&events))?
            }
            result => result?,
        };
        let mut last_active = None;
        if let Some(window) = window {
            left_picker_tab(&snapshot, session, window, &mut last_active);
        }
        cache.initialize(snapshot.clone(), client, Some(session))?;
        let active = initial_view(&snapshot);
        let mut output = tempfile::tempfile()?;
        let executable = if let Some(path) = fzf {
            path.to_owned()
        } else {
            fzf_executable()?
        };
        let mut command = Command::new(executable);
        command
            .args(fzf_arguments(
                directory.path(),
                active,
                snapshot["connected"] == true,
            )?)
            .stdin(File::open(directory.path().join(active))?)
            .stdout(output.try_clone()?);
        for key in [
            "FZF_DEFAULT_OPTS",
            "FZF_DEFAULT_OPTS_FILE",
            "FZF_DEFAULT_COMMAND",
        ] {
            command.env_remove(key);
        }
        child = Some(command.spawn()?);
        // fzf is already on screen; finish bookkeeping before handling its exit.
        let agents = array(&snapshot["agents"]).len();
        register_picker(rex, session, client, &block, agents)?;
        loop {
            if signals.stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            if let Some(status) = child
                .as_mut()
                .context("Missing picker process")?
                .try_wait()?
            {
                if status.success() {
                    output.seek(SeekFrom::Start(0))?;
                    let mut line = String::new();
                    output.read_to_string(&mut line)?;
                    let line = line.trim_matches('\n');
                    if !line.is_empty() {
                        selected = line.rsplit('\t').next().map(str::to_owned);
                    }
                } else {
                    ensure!(
                        matches!(status.code(), Some(1 | 130)),
                        "fzf exited with status {status}"
                    );
                }
                break;
            }
            if let Ok(mut snapshot) = events.recv_timeout(Duration::from_millis(100)) {
                let mut left = window
                    .is_some_and(|w| left_picker_tab(&snapshot, session, w, &mut last_active));
                for latest in events.try_iter() {
                    left |= window
                        .is_some_and(|w| left_picker_tab(&latest, session, w, &mut last_active));
                    snapshot = latest;
                }
                if left {
                    return Ok(());
                }
                cache.update(&snapshot, false)?;
            }
        }
        Ok(())
    })();
    if let Some(child) = &mut child {
        process::terminate(child);
    }
    // Resolved only after fzf exits so the lookup does not delay the picker appearing.
    let Some(layer) = picker_layer(rex, session, client, &block) else {
        result?;
        bail!("The picker terminal is no longer in its floating layer");
    };
    let mut args: Vec<String> = [
        "picker-finish",
        "--session",
        session,
        "--client",
        client,
        "--layer",
        &layer,
    ]
    .iter()
    .map(|s| (*s).into())
    .collect();
    if let Some(selected) = selected {
        args.extend(["--block".into(), selected]);
    }
    launcher::spawn_worker(&args, "picker.log")?;
    result
}

#[cfg(test)]
mod discovery_tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn fzf_dispatcher_symlink_keeps_its_tool_name() {
        let directory = tempfile::tempdir().unwrap();
        let dispatcher = directory.path().join("dispatcher");
        std::fs::write(
            &dispatcher,
            r#"#!/bin/sh
case "${0##*/}:$1" in
fzf:--version) printf '0.74.4 (test)\n' ;;
fzf:--ansi) printf 'fzf dispatched\n' ;;
*) printf 'dispatcher is not fzf\n' >&2; exit 2 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&dispatcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        let shim = directory.path().join("fzf");
        symlink(&dispatcher, &shim).unwrap();
        let selected = checked_fzf(&shim).unwrap();
        assert_eq!(selected, shim);
        let result =
            process::output(Command::new(selected).arg("--ansi"), Duration::from_secs(2)).unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, b"fzf dispatched\n");
    }

    #[test]
    fn fzf_path_is_cached_until_it_disappears() {
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path().join("fzf-path");
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        for path in [&first, &second] {
            std::fs::write(path, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(cached_fzf(&cache, || Ok(first.clone())).unwrap(), first);
        let reused = cached_fzf(&cache, || panic!("cache was not used")).unwrap();
        assert_eq!(reused, first);
        std::fs::remove_file(&first).unwrap();
        assert_eq!(cached_fzf(&cache, || Ok(second.clone())).unwrap(), second);
        assert_eq!(
            std::fs::read_to_string(&cache).unwrap(),
            second.to_str().unwrap()
        );
    }

    #[test]
    fn mise_shims_are_recognized_by_their_dispatcher() {
        let directory = tempfile::tempdir().unwrap();
        let mise = directory.path().join("mise");
        std::fs::write(&mise, "").unwrap();
        let shim = directory.path().join("fzf");
        symlink(&mise, &shim).unwrap();
        assert!(mise_shim(&shim));
        assert!(!mise_shim(&mise));
    }
}
