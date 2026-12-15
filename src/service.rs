//! One shared agent model and event feed per Rex app, independent of terminal panes.
use crate::{
    control::{self, Server, Subscription},
    coordination,
    model::{Model, array, text},
    sidebars::{self, Operation, Sidebars},
    signals::Signals,
    state::{self, History, Lock},
    transport::{Rex, Stream},
};
use anyhow::{Context, Result, bail, ensure};
use crossbeam_channel::{select, unbounded};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

/// How long after a navigation a press may still report a pane the burst already left.
pub const BURST: Duration = Duration::from_millis(1500);
pub(crate) const DEFAULT_FONT_SCALE: u16 = 100;
const FONT_SCALE_RANGE: std::ops::RangeInclusive<u16> = 60..=160;

/// A device's latest navigation and the panes it has left behind.
pub struct Burst {
    pub target: String,
    pub stale: BTreeSet<String>,
    pub at: Instant,
}

pub struct Service {
    pub model: Model,
    pub visibilities: BTreeMap<String, Sidebars>,
    pub stopped: bool,
    pub session: String,
    pub client: String,
    pub rex: Rex,
    pub navigation: BTreeMap<String, Burst>,
    pub font_scales: BTreeMap<String, u16>,
}
impl Service {
    pub fn new(rex: Rex, session: &str, client: &str, attach: bool) -> Result<Self> {
        let registry = state::load_registry(client)?;
        let mut visibilities = BTreeMap::new();
        for sid in registry["sessions"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(sid, _)| sid.as_str())
            .chain(attach.then_some(session))
        {
            visibilities.insert(sid.into(), Sidebars::load(sid)?);
        }
        Ok(Self {
            model: Model::new(Some(session)),
            visibilities,
            stopped: false,
            session: session.into(),
            client: client.into(),
            rex,
            navigation: BTreeMap::new(),
            font_scales: state::read_json(&state::font_scales_path(client)?)
                .ok()
                .and_then(|value| serde_json::from_value::<BTreeMap<String, u16>>(value).ok())
                .unwrap_or_default()
                .into_iter()
                .filter(|(id, scale)| sidebars::valid_id(id) && FONT_SCALE_RANGE.contains(scale))
                .collect(),
        })
    }
    pub fn command(&mut self, command: &Value) -> Result<Value> {
        let kind = text(&command["command"]);
        let session = command["session"].as_str();
        match kind {
            "attach" => {
                let sid = require_session(session)?;
                let catalog = command
                    .get("catalog")
                    .map(sidebars::parse_catalog)
                    .transpose()?;
                if !self.visibilities.contains_key(sid) {
                    self.visibilities.insert(sid.into(), Sidebars::load(sid)?);
                }
                if let Some(catalog) = catalog {
                    if command["follower"] != true {
                        self.visibilities.get_mut(sid).unwrap().configure(catalog)?;
                    }
                }
                self.command(&json!({"command":"inspect","session":sid}))
            }
            "detach" => {
                if let Some(sid) = session {
                    self.visibilities.remove(sid);
                }
                Ok(json!({"session_id":session,"attached":false}))
            }
            "inspect" => {
                // Followers share durable visibility/catalog state, not an
                // independently writable copy. This read performs no Rex RPC.
                for (sid, bars) in &mut self.visibilities {
                    if coordination::owner(sid)?.is_some_and(|o| o.client != self.client) {
                        *bars = Sidebars::load(sid)?;
                    }
                }
                let mut result = self.model.snapshot(session);
                let sid = session.unwrap_or(&self.session);
                result["session_id"] = json!(sid);
                result["sidebar_api"] = json!(1);
                result["sidebar_font_scales"] = json!(self.font_scales);
                result["coordination_api"] = json!(1);
                result["pid"] = json!(std::process::id());
                result["coordinator"] = coordination::owner(sid)?
                    .map(|o| json!(o.client))
                    .unwrap_or(Value::Null);
                result["visible"] = json!(self.visibilities.get(sid).map(|v| v.default_visible()));
                result["sidebars"] = self
                    .visibilities
                    .get(sid)
                    .map(|v| v.inspect())
                    .unwrap_or(json!([]));
                result["session_sidebars"] = json!(
                    self.visibilities
                        .iter()
                        .map(|(sid, v)| (sid, v.visibility()))
                        .collect::<BTreeMap<_, _>>()
                );
                result["session_visibility"] = json!(
                    self.visibilities
                        .iter()
                        .map(|(sid, v)| (sid, v.default_visible()))
                        .collect::<BTreeMap<_, _>>()
                );
                Ok(result)
            }
            "font-scale" => {
                let sidebar = sidebars::target(command)
                    .filter(|id| sidebars::valid_id(id))
                    .context("A valid sidebar ID is required")?;
                let step = match text(&command["direction"]) {
                    "smaller" => -10,
                    "larger" => 10,
                    _ => bail!("Font scale direction must be smaller or larger"),
                };
                let current = self
                    .font_scales
                    .get(sidebar)
                    .copied()
                    .unwrap_or(DEFAULT_FONT_SCALE);
                let scale = current
                    .saturating_add_signed(step)
                    .clamp(*FONT_SCALE_RANGE.start(), *FONT_SCALE_RANGE.end());
                if scale != current {
                    let mut next = self.font_scales.clone();
                    next.insert(sidebar.into(), scale);
                    state::write_json(&state::font_scales_path(&self.client)?, &json!(next))?;
                    self.font_scales = next;
                }
                Ok(json!({"scale":scale}))
            }
            "toggle" | "show" | "hide" => {
                if let Some(id) = command.get("sidebar").filter(|v| !v.is_null()) {
                    ensure!(
                        id.as_str().is_some_and(|id| !id.is_empty()),
                        "Sidebar id must be a nonempty string"
                    );
                }
                let sid = session
                    .map(str::to_owned)
                    .or_else(|| {
                        if self.visibilities.len() == 1 {
                            self.visibilities.keys().next().cloned()
                        } else {
                            None
                        }
                    })
                    .context("Run inside the desired Rex window, or specify --session")?;
                if let Some(owner) = coordination::owner(&sid)? {
                    if owner.client != self.client {
                        return control::request(&owner.client, command.clone());
                    }
                }
                let visibility = self
                    .visibilities
                    .get_mut(&sid)
                    .context("Run agentodon start in this window first, or specify --session")?;
                let result = visibility.set(sidebars::target(command), Operation::parse(kind)?)?;
                Ok(if sidebars::target(command).is_some() {
                    result
                } else {
                    json!({"visible":result["visible"]})
                })
            }
            "next" | "previous" | "resolve-next" | "resolve-previous" => {
                let sid = require_session(session)?;
                let delta = if kind.ends_with("next") { 1 } else { -1 };
                let device = command["client"].as_str().unwrap_or_default().to_owned();
                let agent = self.navigate(&device, sid, delta, command["block"].as_str());
                if kind.starts_with("resolve-") {
                    let mut result = serde_json::to_value(&agent)?;
                    if let Some(block) = agent.as_ref().and_then(|a| self.return_block(sid, a)) {
                        result["return_block_id"] = json!(block);
                    }
                    return Ok(result);
                }
                if let Some(agent) = &agent {
                    self.leave_tab(sid, agent);
                    self.rex
                        .focus(agent, command["client"].as_str().unwrap_or(&self.client))?;
                    self.model.view_agent(&agent.session_id, &agent.block_id);
                }
                Ok(json!({"block_id":agent.map(|a| a.block_id)}))
            }
            "focus" => {
                // `session` is where the request came from; the switcher can
                // choose an agent in any session.
                let origin = require_session(session)?;
                let entries = self.model.entries(None);
                let agent = entries
                    .iter()
                    .find(|a| command["block"] == a.block_id && a.session_id == origin)
                    .or_else(|| entries.iter().find(|a| command["block"] == a.block_id))
                    .cloned()
                    .context("Agent no longer exists")?;
                self.leave_tab(origin, &agent);
                self.rex
                    .focus(&agent, command["client"].as_str().unwrap_or(&self.client))?;
                self.model.view_agent(&agent.session_id, &agent.block_id);
                Ok(json!({"block_id":agent.block_id}))
            }
            "quit" => {
                self.stopped = true;
                Ok(Value::Null)
            }
            _ => bail!("Unknown sidebar command"),
        }
    }
    /// Rapid presses overlap: Rex keeps handling keys while an action waits for its
    /// `resolve-*` command, and the app changes tabs only after each action returns. A
    /// press can therefore report a pane that an earlier press of the same burst already
    /// left; navigation continues from that burst's latest target instead.
    ///
    /// Navigation cycles through agents in every session, so a burst belongs to the
    /// device pressing the keys, not to a session. From a pane that isn't an agent, it
    /// starts with that session's own agents.
    fn navigate(
        &mut self,
        device: &str,
        sid: &str,
        delta: i32,
        reported: Option<&str>,
    ) -> Option<crate::model::Agent> {
        let focused = self.model.sessions.get(sid).and_then(Model::focused);
        let origin = reported.or(focused).map(str::to_owned);
        let burst = self
            .navigation
            .remove(device)
            .filter(|b| b.at.elapsed() < BURST)
            .filter(|b| origin.as_ref().is_some_and(|o| b.stale.contains(o)));
        let from = burst
            .as_ref()
            .map(|b| b.target.as_str())
            .or(origin.as_deref());
        let entries = self.model.entries(None);
        let count = entries.len() as i64;
        let index = match from.and_then(|b| entries.iter().position(|a| a.block_id == b)) {
            Some(i) => (i as i64 + i64::from(delta)).rem_euclid(count.max(1)) as usize,
            None => {
                let mut own = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.session_id == sid)
                    .map(|(i, _)| i);
                let first = if delta > 0 {
                    own.next()
                } else {
                    own.next_back()
                };
                first.unwrap_or(if delta > 0 {
                    0
                } else {
                    (count - 1).max(0) as usize
                })
            }
        };
        let agent = entries.get(index)?.clone();
        let mut stale = burst
            .map(|b| {
                let mut stale = b.stale;
                stale.insert(b.target);
                stale
            })
            .unwrap_or_default();
        stale.extend(origin);
        stale.remove(&agent.block_id);
        self.navigation.insert(
            device.into(),
            Burst {
                target: agent.block_id.clone(),
                stale,
                at: Instant::now(),
            },
        );
        Some(agent)
    }
    /// See sidebars::return_target. `sid` is the session being left, which differs from
    /// the agent's when the switcher crosses sessions. Best effort: navigation proceeds
    /// regardless.
    fn return_block(&self, sid: &str, agent: &crate::model::Agent) -> Option<String> {
        let catalog = &self.visibilities.get(sid)?.catalog;
        let view = self.rex.api("session.view", Some(sid), json!({})).ok()?;
        let active = text(&view["active_window_id"]);
        sidebars::return_target(
            &view,
            catalog,
            &agent.window_id,
            self.model.work_focus(sid, active),
        )
    }
    /// Focusing a pane in the active tab does not change tabs, so this settles the tab
    /// being left without the flash of visiting it later.
    fn leave_tab(&self, sid: &str, agent: &crate::model::Agent) {
        if let Some(block) = self.return_block(sid, agent) {
            let _ = self
                .rex
                .api("session.focus_block", Some(sid), json!({"block_id":block}));
        }
    }
    pub fn run(mut self) -> Result<()> {
        let signals = Signals::new()?;
        let mut history = History::new(&self.client)?;
        history.load(&mut self.model);
        let (events_tx, events) = unbounded();
        let (commands_tx, commands) = unbounded();
        let server = Server::start(&self.client, commands_tx)?;
        let _stream = Stream::start(self.rex.clone(), events_tx)?;
        server.publish(self.command(&json!({"command":"inspect"}))?);
        let mut pending_prune = false;
        while !self.stopped && !signals.stopped.load(Ordering::Acquire) {
            let mut dirty = false;
            select! {
                recv(events) -> event => if let Ok(event) = event { pending_prune |= matches!(text(&event["type"]), "session" | "session_removed" | "ready"); self.model.apply(&event); dirty = true; },
                recv(commands) -> request => if let Ok(request) = request { let response = match self.command(&request.command) { Ok(value) => json!({"ok":true,"result":value}), Err(error) => json!({"ok":false,"error":error.to_string()}) }; let _ = request.response.send(response); dirty = true; },
                default(Duration::from_millis(50)) => {}
            }
            if dirty {
                if self.model.connected && !self.model.hydrating {
                    history.save(&self.model);
                }
                server.publish(self.command(&json!({"command":"inspect"}))?);
            }
            if pending_prune && self.model.connected && !self.model.hydrating {
                let (done, gone) = prune_registry(&self.client, &self.model.sessions)?;
                pending_prune = !done;
                if !gone.is_empty() {
                    for sid in &gone {
                        self.visibilities.remove(sid);
                    }
                    server.publish(self.command(&json!({"command":"inspect"}))?);
                }
            }
        }
        Ok(())
    }
}
pub fn require_session(session: Option<&str>) -> Result<&str> {
    session
        .filter(|s| !s.is_empty())
        .context("Run inside the desired Rex session, or specify --session")
}
/// Forgets pickers and attached sessions that Rex no longer has. Returns whether pruning
/// finished (the registry was free and every picker's tab has arrived) and the forgotten
/// sessions.
pub fn prune_registry(
    client: &str,
    views: &BTreeMap<String, Value>,
) -> Result<(bool, Vec<String>)> {
    let Some(_lock) = Lock::try_acquire(&state::registry_path(client)?.with_extension("lock"))?
    else {
        return Ok((false, Vec::new()));
    };
    let mut registry = state::load_registry(client)?;
    let mut changed = false;
    let mut pending = false;
    // A closed session's layout controller exits with it; a running one means the
    // session is still being attached, so it is left alone.
    let mut gone = Vec::new();
    if let Some(sessions) = registry["sessions"].as_object_mut() {
        sessions.retain(|sid, entry| {
            let keep = views.contains_key(sid)
                || crate::launcher::controller_alive(entry["layout_pid"].as_u64(), sid);
            if !keep {
                gone.push(sid.clone());
            }
            keep
        });
    }
    changed |= !gone.is_empty();
    if let Some(pickers) = registry["pickers"].as_object_mut() {
        pickers.retain(|_, picker| {
            let view = views.get(text(&picker["session_id"]));
            if view.is_some_and(|v| {
                v["revision"].as_i64().unwrap_or(-1) < picker["revision"].as_i64().unwrap_or(0)
            }) {
                pending = true;
                return true;
            }
            let present = view.is_some_and(|v| {
                array(&v["windows"])
                    .iter()
                    .flat_map(|w| array(&w["layers"]))
                    .flat_map(|l| array(&l["blocks"]))
                    .any(|b| b["block_id"] == picker["block_id"])
            });
            changed |= !present;
            present
        });
    }
    if changed {
        state::save_registry(client, &registry)?;
    }
    Ok((!pending, gone))
}
pub fn watch_visibility(client: &str, session: Option<&str>, all_sidebars: bool) -> Result<()> {
    let signals = Signals::new()?;
    let parent = unsafe { libc::getppid() };
    let (send, receive) = unbounded();
    let _stream = Subscription::start(client, send)?;
    let mut previous = None;
    let mut output = std::io::stdout().lock();
    while unsafe { libc::getppid() } == parent && !signals.stopped.load(Ordering::Acquire) {
        if let Ok(snapshot) = receive.recv_timeout(Duration::from_millis(500)) {
            if all_sidebars {
                let sid = require_session(session)?;
                let value = json!({"sidebars":sidebars::scoped_visibility(&snapshot,sid)});
                if previous.as_ref() != Some(&value) {
                    writeln!(output, "{value}")?;
                    output.flush()?;
                    previous = Some(value);
                }
                continue;
            }
            let visible = if let Some(session) = session {
                Some(
                    snapshot["session_visibility"][session]
                        .as_bool()
                        .unwrap_or(false),
                )
            } else {
                snapshot["visible"].as_bool()
            };
            let value = json!({"visible":visible});
            if visible.is_some() && previous.as_ref() != Some(&value) {
                writeln!(output, "{value}")?;
                output.flush()?;
                previous = Some(value);
            }
        }
    }
    Ok(())
}
pub fn snapshot(rex: Rex, session: Option<&str>) -> Result<Value> {
    let (send, receive) = unbounded();
    let _stream = Stream::start(rex, send)?;
    let mut model = Model::new(session);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        ensure!(
            !remaining.is_zero(),
            "Timed out waiting for the initial Rex snapshot"
        );
        let event = receive
            .recv_timeout(remaining)
            .context("Timed out waiting for the initial Rex snapshot")?;
        model.apply(&event);
        if event["type"] == "ready" {
            return Ok(model.snapshot(None));
        }
    }
}
