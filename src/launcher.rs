//! Serialized lifecycle operations. Startup snapshots are bounded; steady state is events only.
use crate::{
    assets, control, coordination,
    model::{array, text},
    process,
    service::require_session,
    sidebars::{self, Catalog, Operation, Sidebars},
    state,
    transport::Rex,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub const LABELS: &[&str] = &["Sidebar", "Sidebar slot", "Agents sidebar", "Agents"];
pub fn sidebar_blocks(view: &Value) -> Vec<&Value> {
    array(&view["windows"])
        .iter()
        .flat_map(|w| array(&w["layers"]))
        .filter(|l| l["kind"] != "floating")
        .flat_map(|l| array(&l["blocks"]))
        .filter(|b| sidebars::owned_label(text(&b["label"])))
        .collect()
}
pub fn binary() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.canonicalize()?)
}
pub fn detach_command(command: &mut Command) {
    // SAFETY: setsid is async-signal-safe; no allocation or locks are used after fork.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}
pub fn spawn_worker(args: &[String], log: &str) -> Result<Child> {
    let output = OpenOptions::new()
        .create(true)
        .append(true)
        .open(state::root()?.join(log))?;
    let mut command = Command::new(binary()?);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output);
    detach_command(&mut command);
    Ok(command.spawn()?)
}
pub fn controller_alive(pid: Option<u64>, session: &str) -> bool {
    let Some(pid) = pid else {
        return false;
    };
    process::output(
        Command::new("ps").args(["-p", &pid.to_string(), "-o", "command="]),
        Duration::from_secs(3),
    )
    .is_ok_and(|output| {
        let command = String::from_utf8_lossy(&output.stdout);
        command.contains("/layout.lua") && command.contains(session)
    })
}
pub fn stop_process(pid: Option<u64>, session: &str) -> Result<()> {
    if !controller_alive(pid, session) {
        return Ok(());
    }
    let pid = pid.context("Missing controller PID")?;
    ensure!(pid <= i32::MAX as u64 && pid > 1, "Invalid controller PID");
    // SAFETY: the positive PID has been verified to belong to this session's layout controller.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while controller_alive(Some(pid), session) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    ensure!(
        !controller_alive(Some(pid), session),
        "Layout controller did not stop"
    );
    Ok(())
}
pub fn inspect(client: &str) -> Option<Value> {
    control::request(client, json!({"command":"inspect"})).ok()
}
pub fn boot_service(session: &str, client: &str) -> Result<(Value, Option<Child>)> {
    if let Some(active) = inspect(client) {
        return Ok((active, None));
    }
    if let Err(error) = adopt_history(client, &state::legacy_clients(client)?) {
        eprintln!("Unable to adopt completion history: {error:#}");
    }
    let mut child = spawn_worker(
        &[
            "serve".into(),
            "--session".into(),
            session.into(),
            "--client".into(),
            client.into(),
            "--no-attach".into(),
        ],
        "service.log",
    )?;
    let result = (|| {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Some(active) = inspect(client) {
                return Ok(active);
            }
            ensure!(
                child.try_wait()?.is_none(),
                "Agentodon service exited; inspect agentodon/service.log"
            );
            thread::sleep(Duration::from_millis(50));
        }
        bail!("Agentodon service did not start")
    })();
    match result {
        Ok(active) => Ok((active, Some(child))),
        Err(error) => {
            process::terminate(&mut child);
            Err(error)
        }
    }
}
pub fn start(
    rex: &Rex,
    session: &str,
    client: &str,
    replace: Option<&str>,
    width: Option<f64>,
) -> Result<Value> {
    retire_legacy(rex, client)?;
    let _session_lock = coordination::lock(session)?;
    let _lock = state::lifecycle_lock(client)?;
    coordination::suspend(session, false)?;
    let (catalog, warning) = session_catalog(rex, client, session, true)?;
    let result = coordinated_attach(rex, session, client, replace, width, &catalog)?;
    Ok(with_warning(result, warning))
}

/// Called only in response to Rex events. Explicit stop/shutdown must not be
/// undone by the controller's own disconnection event. `last_attempt` lets an
/// unreadable sidebar config fall back instead of leaving the session unmanaged.
pub fn autostart(rex: &Rex, session: &str, client: &str, last_attempt: bool) -> Result<Value> {
    let _session_lock = coordination::lock(session)?;
    if coordination::suspended(session)? {
        return Ok(json!({"session_id":session,"suspended":true}));
    }
    let _lock = state::lifecycle_lock(client)?;
    let (catalog, warning) = if coordination::recover(session)?.is_some() {
        (Sidebars::load(session)?.catalog, None)
    } else {
        session_catalog(rex, client, session, last_attempt)?
    };
    let result = coordinated_attach(rex, session, client, None, None, &catalog)?;
    Ok(with_warning(result, warning))
}

/// Sidebars are an optional view: when their config can't be read, the session
/// still gets tab naming and agent tracking with its last saved sidebars.
fn session_catalog(
    rex: &Rex,
    client: &str,
    session: &str,
    fallback: bool,
) -> Result<(Catalog, Option<String>)> {
    match sidebars::configured(rex, client) {
        Ok(catalog) => Ok((catalog, None)),
        Err(error) if fallback => Ok((
            Sidebars::load(session)?.catalog,
            Some(format!("{error:#}; using this session's saved sidebars")),
        )),
        Err(error) => Err(error),
    }
}

fn with_warning(mut result: Value, warning: Option<String>) -> Value {
    if let Some(warning) = warning {
        if !result["warnings"].is_array() {
            result["warnings"] = json!([]);
        }
        result["warnings"]
            .as_array_mut()
            .unwrap()
            .push(json!(warning));
    }
    result
}

/// Replaces the service and every session controller this app was running, so a
/// newly installed version takes over everywhere. Sessions stay suspended until
/// each restarts, so the autostart listener cannot race the restart.
pub fn restart(rex: &Rex, client: &str) -> Result<Value> {
    retire_legacy(rex, client)?;
    let sessions: Vec<String> = state::load_registry(client)?["sessions"]
        .as_object()
        .context("Invalid session registry")?
        .keys()
        .cloned()
        .collect();
    shutdown_client(rex, client)?;
    let listener =
        crate::autostart::restart_listener().context("Restart the login autostart listener")?;
    let mut started = Vec::new();
    let mut failed = serde_json::Map::new();
    for session in sessions {
        match start(rex, &session, client, None, None) {
            Ok(result) => {
                for warning in array(&result["warnings"]) {
                    eprintln!("agentodon: {session}: {}", text(warning));
                }
                started.push(session);
            }
            Err(error) => {
                failed.insert(session, json!(format!("{error:#}")));
            }
        }
    }
    Ok(json!({"started":started,"failed":failed,"autostart_restarted":listener}))
}

fn coordinated_attach(
    rex: &Rex,
    session: &str,
    client: &str,
    replace: Option<&str>,
    width: Option<f64>,
    catalog: &Catalog,
) -> Result<Value> {
    let previous = coordination::recover(session)?;
    if let Some(owner) = &previous {
        if owner.client != client && owner.alive(session) && owner.attached(rex, session)? {
            ensure!(
                inspect(&owner.client).is_some_and(|v| v["coordination_api"] == 1),
                "Restart Agentodon to enable multi-device coordination"
            );
            ensure!(
                replace.is_none() && width.is_none(),
                "This session is coordinated by {}; change its shared layout there",
                owner.client
            );
            // The first device's catalog wins. A follower may have different
            // defaults, but it must never replace another device's custom bars.
            let registry = state::load_registry(&owner.client)?;
            let shared = registry["sessions"][session].clone();
            let shared_catalog = shared
                .get("catalog")
                .context("Missing coordinator catalog")?;
            let (active, mut child) = boot_service(session, client)?;
            ensure!(
                active["coordination_api"] == 1,
                "Restart Agentodon to enable multi-device coordination"
            );
            let result = control::request(
                client,
                json!({"command":"attach","session":session,"catalog":shared_catalog,"follower":true}),
            );
            if result.is_err() {
                if let Some(child) = &mut child {
                    process::terminate(child);
                }
            }
            result?;
            let mut registry = state::load_registry(client)?;
            registry["sessions"][session] =
                json!({"coordinator":owner.client,"catalog":shared_catalog});
            state::save_registry(client, &registry)?;
            let mut result = shared;
            result["session_id"] = json!(session);
            result["client_id"] = json!(client);
            result["coordinator"] = json!(owner.client);
            result["shared"] = json!(true);
            return Ok(result);
        }
    }
    let preserved;
    let catalog = if previous.as_ref().is_some_and(|o| o.client != client) {
        preserved = Sidebars::load(session)?.catalog;
        &preserved
    } else {
        catalog
    };
    if let Some(active) = inspect(client) {
        ensure!(
            active["coordination_api"] == 1,
            "Restart Agentodon to enable multi-device coordination"
        );
    }
    if let Some(owner) = previous.as_ref().filter(|o| o.client != client) {
        // Never let the old layout stream and its successor mutate Rex at
        // once. Sidebar content is rebound below; work panes are untouched.
        stop_process(Some(owner.layout_pid), session)?;
    }
    let result = attach(rex, session, client, replace, width, catalog)?;
    coordination::save(
        session,
        Some(&coordination::Owner {
            client: client.into(),
            layout_pid: result["layout_pid"]
                .as_u64()
                .context("Missing layout PID")?,
        }),
    )?;
    Ok(result)
}
fn attach(
    rex: &Rex,
    session: &str,
    client: &str,
    replace: Option<&str>,
    width: Option<f64>,
    catalog: &Catalog,
) -> Result<Value> {
    let mut warnings = catalog.command_warnings();
    let view = rex.api("session.view", Some(session), json!({}))?;
    ensure!(
        !array(&view["windows"]).is_empty(),
        "Open a work tab in this session first"
    );
    ensure!(
        width.is_none_or(|w| w > 0.0 && w < 1.0),
        "--width must be a fraction between zero and one"
    );
    ensure!(
        replace.is_none_or(|id| sidebar_blocks(&view).iter().any(|b| b["block_id"] == id)),
        "--replace must name an existing sidebar, not a work pane"
    );
    let mut registry = state::load_registry(client)?;
    let previous = registry["sessions"][session].clone();
    let active = inspect(client);
    if let Some(active) = &active {
        ensure!(
            active["coordination_api"] == 1,
            "Restart Agentodon to enable multi-device coordination"
        );
        ensure!(
            active["sidebar_api"] == 1,
            "Restart Agentodon to use the sidebar API; the running service predates it"
        );
    }
    let previous_catalog = previous
        .get("catalog")
        .map(sidebars::parse_catalog)
        .transpose()?
        .unwrap_or_default();
    let handoff = coordination::owner(session)?.is_some_and(|o| o.client != client);
    let changed = previous_catalog != *catalog || handoff;
    if let Some(active) = &active {
        if active["session_visibility"].get(session).is_some()
            && !changed
            && controller_alive(previous["layout_pid"].as_u64(), session)
        {
            let mut result = previous;
            result["sidebar"] = sidebar_blocks(&view)
                .iter()
                .find(|b| catalog.bars[0].owns_label(text(&b["label"])))
                .map(|b| b["block_id"].clone())
                .unwrap_or(Value::Null);
            result["session_id"] = json!(session);
            result["service_pid"] = active["pid"].clone();
            if !warnings.is_empty() {
                result["warnings"] = json!(warnings);
            }
            return Ok(result);
        }
    }
    let directory = state::session_dir(session)?;
    let state_path = if catalog.default_id() == "agents" {
        directory.join("width.json")
    } else {
        directory
            .join("bars")
            .join(catalog.default_id())
            .join("width.json")
    };
    if width.is_some() || !state_path.exists() {
        state::write_json(
            &state_path,
            &json!({"ratio":width.unwrap_or(catalog.bars[0].size)}),
        )?;
    }
    let runtime = binary()?;
    let config_path = directory.join("sidebar-layout.json");
    state::write_json(
        &config_path,
        &sidebars::layout_config(catalog, session, client, &runtime)?,
    )?;
    let resources = assets::directory()?;
    let previous_panels: Vec<_> = sidebar_blocks(&view)
        .iter()
        .map(|b| b["block_id"].clone())
        .collect();
    let was_attached = active
        .as_ref()
        .is_some_and(|a| a["session_visibility"].get(session).is_some());
    let mut service = None;
    let mut controller = None;
    let result = (|| -> Result<Value> {
        let active = if let Some(active) = active {
            active
        } else {
            let (active, child) = boot_service(session, client)?;
            service = child;
            active
        };
        stop_process(previous["layout_pid"].as_u64(), session)?;
        if changed {
            for block in sidebar_blocks(&view) {
                rex.api(
                    "block.close",
                    Some(session),
                    json!({"block_id":block["block_id"]}),
                )?;
            }
        }
        control::request(
            client,
            json!({"command":"attach","session":session,"catalog":catalog}),
        )?;
        if let Some(id) = replace.filter(|_| !changed) {
            rex.api("block.close", Some(session), json!({"block_id":id}))?;
        }
        let output = fs::File::create(directory.join("layout.log"))?;
        let mut command = Command::new(&rex.path);
        command
            .args(["do", "-s", session])
            .arg(resources.join("layout.lua"))
            .args([
                format!("log={}", directory.join("layout.jsonl").display()),
                format!("state={}", state_path.display()),
                format!("config={}", config_path.display()),
                format!("binary={}", runtime.display()),
                format!("client={client}"),
            ])
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output);
        detach_command(&mut command);
        controller = Some(command.spawn()?);
        // Sidebars are only a view: if they never settle, the controller keeps
        // naming tabs, so it is left running with a warning.
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut sidebar = None;
        let mut ready = false;
        while Instant::now() < deadline {
            ensure!(
                controller
                    .as_mut()
                    .context("Missing controller")?
                    .try_wait()?
                    .is_none(),
                "{}",
                fs::read_to_string(directory.join("layout.log")).unwrap_or_default()
            );
            let current = rex.api("session.view", Some(session), json!({}))?;
            let snapshot =
                control::request(client, json!({"command":"inspect","session":session}))?;
            let visibility = sidebars::scoped_visibility(&snapshot, session);
            let ready_bars = array(&current["windows"]).iter().all(|w| {
                catalog.bars.iter().all(|bar| {
                    let count = array(&w["layers"])
                        .iter()
                        .filter(|l| l["kind"] != "floating")
                        .flat_map(|l| array(&l["blocks"]))
                        .filter(|b| bar.owns_label(text(&b["label"])))
                        .count();
                    count == usize::from(visibility[&bar.id].as_bool().unwrap_or(false))
                })
            });
            if ready_bars {
                sidebar = sidebar_blocks(&current)
                    .iter()
                    .find(|b| catalog.bars[0].owns_label(text(&b["label"])))
                    .map(|b| b["block_id"].clone());
                ready = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if !ready {
            warnings.push(format!(
                "Sidebars did not become ready; see {}",
                directory.join("layout.log").display()
            ));
        }
        let result = json!({"sidebar":sidebar,"layout_pid":controller.as_ref().context("Missing controller")?.id(),"catalog":catalog});
        registry["service_pid"] = active["pid"].clone();
        registry["sessions"][session] = result.clone();
        state::save_registry(client, &registry)?;
        let mut result = result;
        result["session_id"] = json!(session);
        result["client_id"] = json!(client);
        result["service_pid"] = active["pid"].clone();
        if !warnings.is_empty() {
            result["warnings"] = json!(warnings);
        }
        Ok(result)
    })();
    if result.is_err() {
        if let Some(child) = &mut controller {
            process::terminate(child);
        }
        if let Ok(current) = rex.api("session.view", Some(session), json!({})) {
            for b in sidebar_blocks(&current) {
                if !previous_panels.contains(&b["block_id"]) {
                    let _ = rex.api(
                        "block.close",
                        Some(session),
                        json!({"block_id":b["block_id"]}),
                    );
                }
            }
        }
        if !was_attached {
            let _ = control::request(client, json!({"command":"detach","session":session}));
        }
        if let Some(child) = &mut service {
            process::terminate(child);
        }
    }
    result
}
pub fn toggle(rex: &Rex, client: &str, session: Option<&str>) -> Result<Value> {
    change_sidebar(rex, client, session, None, Operation::Toggle)
}
pub fn change_sidebar(
    rex: &Rex,
    client: &str,
    session: Option<&str>,
    id: Option<&str>,
    operation: Operation,
) -> Result<Value> {
    let active = inspect(client);
    let session = session
        .map(str::to_owned)
        .or_else(|| {
            let states = active.as_ref()?["session_visibility"].as_object()?;
            if states.len() == 1 {
                states.keys().next().cloned()
            } else {
                None
            }
        })
        .context("Run inside the desired Rex window, or specify --session")?;
    let _session_lock = coordination::lock(&session)?;
    let _lock = state::lifecycle_lock(client)?;
    if let Some(owner) = coordination::recover(&session)? {
        if owner.client != client && owner.alive(&session) && owner.attached(rex, &session)? {
            ensure!(
                inspect(&owner.client).is_some_and(|v| v["coordination_api"] == 1),
                "Restart Agentodon to enable multi-device coordination"
            );
            return control::request(
                &owner.client,
                json!({"command":operation.name(),"session":session,"sidebar":id}),
            );
        }
    }
    let registry = state::load_registry(client)?;
    let catalog = if coordination::owner(&session)?.is_some() {
        Sidebars::load(&session)?.catalog
    } else {
        sidebars::configured(rex, client)?
    };
    catalog.get(id.unwrap_or(catalog.default_id()))?;
    if let Some(active) = &active {
        ensure!(
            active["sidebar_api"] == 1,
            "Restart Agentodon to use the sidebar API; the running service predates it"
        );
    }
    let running = active
        .as_ref()
        .is_some_and(|a| a["session_visibility"].get(&session).is_some())
        && controller_alive(
            registry["sessions"][&session]["layout_pid"].as_u64(),
            &session,
        );
    let previous = registry["sessions"][&session]
        .get("catalog")
        .map(sidebars::parse_catalog)
        .transpose()?
        .unwrap_or_default();
    if !running && operation == Operation::Hide {
        let mut state = Sidebars::load(&session)?;
        state.configure(catalog)?;
        let result = state.set(id, operation)?;
        return Ok(if id.is_some() {
            result
        } else {
            json!({"visible":result["visible"]})
        });
    }
    if !running || previous != catalog {
        coordination::suspend(&session, false)?;
        coordinated_attach(rex, &session, client, None, None, &catalog)?;
    }
    let operation = if !running && operation == Operation::Toggle {
        Operation::Show
    } else {
        operation
    };
    control::request(
        client,
        json!({"command":operation.name(),"session":session,"sidebar":id}),
    )
}

pub fn queue_sidebar(
    client: &str,
    session: Option<&str>,
    id: &str,
    operation: Operation,
) -> Result<Value> {
    ensure!(sidebars::valid_id(id), "Invalid sidebar id: {id}");
    let session = require_session(session)?;
    let args = [
        operation.name(),
        "--session",
        session,
        "--client",
        client,
        "--sidebar",
        id,
    ]
    .iter()
    .map(|s| (*s).into())
    .collect::<Vec<String>>();
    let child = spawn_worker(&args, "sidebars.log")?;
    Ok(json!({"queued":true,"pid":child.id()}))
}
pub fn queue(
    command: &str,
    client: &str,
    session: Option<&str>,
    block: Option<&str>,
) -> Result<Value> {
    let session = require_session(session)?;
    let mut args: Vec<String> = [command, "--session", session, "--client", client]
        .iter()
        .map(|s| (*s).into())
        .collect();
    if let Some(block) = block {
        args.extend(["--block".into(), block.into()]);
    }
    let child = spawn_worker(
        &args,
        if command == "picker" {
            "picker.log"
        } else {
            "toggle.log"
        },
    )?;
    Ok(json!({"queued":true,"pid":child.id()}))
}
fn detach(rex: &Rex, client: &str, registry: &mut Value, session: &str) -> Result<()> {
    if registry["sessions"].get(session).is_none() {
        return Ok(());
    }
    let owner = coordination::owner(session)?;
    let owns_layout = owner.as_ref().is_none_or(|o| o.client == client)
        && registry["sessions"][session].get("coordinator").is_none();
    if owns_layout {
        coordination::suspend(session, true)?;
        stop_process(
            registry["sessions"][session]["layout_pid"].as_u64(),
            session,
        )?;
        coordination::save(session, None)?;
    }
    let _ = control::request(client, json!({"command":"detach","session":session}));
    if let Some(view) = owns_layout
        .then(|| rex.api("session.view", Some(session), json!({})).ok())
        .flatten()
    {
        for block in sidebar_blocks(&view) {
            rex.api(
                "block.close",
                Some(session),
                json!({"block_id":block["block_id"]}),
            )?;
        }
    }
    registry["sessions"]
        .as_object_mut()
        .context("Invalid session registry")?
        .remove(session);
    state::save_registry(client, registry)
}
pub fn stop(rex: &Rex, client: &str, session: Option<&str>) -> Result<Value> {
    let registry = state::load_registry(client)?;
    let sessions = registry["sessions"]
        .as_object()
        .context("Invalid session registry")?;
    if session.is_none() && sessions.is_empty() {
        return Ok(Value::Null);
    }
    let session = session
        .map(str::to_owned)
        .or_else(|| {
            if sessions.len() == 1 {
                sessions.keys().next().cloned()
            } else {
                None
            }
        })
        .context("Run stop inside the desired Rex window, or specify --session")?;
    let _session_lock = coordination::lock(&session)?;
    let _lock = state::lifecycle_lock(client)?;
    let mut registry = state::load_registry(client)?;
    if let Some(owner) = coordination::owner(&session)? {
        if owner.client != client {
            let _owner_lock = state::lifecycle_lock(&owner.client)?;
            let mut owner_registry = state::load_registry(&owner.client)?;
            detach(rex, &owner.client, &mut owner_registry, &session)?;
        }
    }
    detach(rex, client, &mut registry, &session)?;
    Ok(json!({"session_id":session,"attached":false}))
}
/// Copies the newest completion history kept under a legacy client ID, so done and
/// blocked markers survive the move to a stable app identity.
fn adopt_history(client: &str, legacy: &[String]) -> Result<()> {
    let target = state::history_path(client)?;
    if target.exists() {
        return Ok(());
    }
    let mut newest = None;
    for id in legacy {
        let path = state::history_path(id)?;
        if let Ok(modified) = path.metadata().and_then(|m| m.modified()) {
            if newest.as_ref().is_none_or(|(time, _)| modified > *time) {
                newest = Some((modified, path));
            }
        }
    }
    if let Some((_, path)) = newest {
        if let Some(parent) = target.parent() {
            state::private_dir(parent)?;
        }
        state::atomic_write(&target, &fs::read(path)?, 0o600)?;
    }
    Ok(())
}
/// Stops services, controllers, and pickers still bound to a legacy client ID, which a
/// Rex app restart leaves pointing at an app that no longer exists.
fn retire_legacy(rex: &Rex, client: &str) -> Result<()> {
    let legacy = state::legacy_clients(client)?;
    let connected = if legacy.is_empty() {
        Value::Null
    } else {
        rex.run(&["client", "ls", "--json"])?
    };
    for id in &legacy {
        if coordination::app_present(&connected, id) {
            continue;
        }
        shutdown_client(rex, id).with_context(|| format!("Retire Agentodon state for {id}"))?;
    }
    adopt_history(client, &legacy)
}
pub fn shutdown(rex: &Rex, client: &str) -> Result<Value> {
    retire_legacy(rex, client)?;
    shutdown_client(rex, client)
}
fn shutdown_client(rex: &Rex, client: &str) -> Result<Value> {
    let lock = state::lifecycle_lock(client)?;
    let mut registry = state::load_registry(client)?;
    if let Some(pickers) = registry["pickers"].as_object() {
        for (layer, picker) in pickers {
            let _ = rex.api(
                "session.close_layer",
                picker["session_id"].as_str(),
                json!({"layer_id":layer}),
            );
        }
    }
    registry["pickers"] = json!({});
    state::save_registry(client, &registry)?;
    let sessions: Vec<_> = registry["sessions"]
        .as_object()
        .context("Invalid session registry")?
        .keys()
        .cloned()
        .collect();
    drop(lock);
    for session in sessions {
        let _session_lock = coordination::lock(&session)?;
        let _lock = state::lifecycle_lock(client)?;
        let mut registry = state::load_registry(client)?;
        detach(rex, client, &mut registry, &session)?;
    }
    let _lock = state::lifecycle_lock(client)?;
    if inspect(client).is_some() {
        let _ = control::request(client, json!({"command":"quit"}));
        let deadline = Instant::now() + Duration::from_secs(5);
        while state::socket_path(client)?.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        ensure!(
            !state::socket_path(client)?.exists(),
            "Agents service did not stop"
        );
    }
    let path = state::registry_path(client)?;
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(Value::Null)
}
