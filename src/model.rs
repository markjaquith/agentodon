//! Pure projection of Rex snapshots and events, including completion acknowledgement.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use unicode_general_category::{GeneralCategory, get_general_category};

pub const INTERNAL_LABELS: &[&str] = &[
    "Sidebar",
    "Sidebar slot",
    "Agents sidebar",
    "Agents",
    "Agentodon picker",
];
pub fn internal_label(value: &str) -> bool {
    INTERNAL_LABELS.contains(&value) || value.starts_with(crate::sidebars::PREFIX)
}
type Key = (String, String);

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}
pub fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}
pub fn clean(value: &str) -> String {
    value
        .chars()
        .filter(|c| {
            !matches!(
                get_general_category(*c),
                GeneralCategory::Control
                    | GeneralCategory::Format
                    | GeneralCategory::Surrogate
                    | GeneralCategory::Unassigned
            )
        })
        .collect()
}
/// A pane's terminal title, without OpenCode's `OC | ` or Pi's `π - ` prefix.
fn terminal_title(info: &Value) -> String {
    let title = clean(text(&info["title"]["title"]));
    match title
        .strip_prefix("OC | ")
        .or_else(|| title.strip_prefix("π - "))
    {
        Some(rest) if !rest.trim().is_empty() => rest.into(),
        _ => title,
    }
}
pub fn agent_name(value: &str) -> Option<String> {
    let lower = value.to_lowercase();
    let name = lower
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_end_matches(".exe");
    let name = [".js", ".mjs", ".cjs", ".py"]
        .iter()
        .fold(name, |s, suffix| s.strip_suffix(suffix).unwrap_or(s));
    if [
        "opencode", "pi", "claude", "codex", "gemini", "aider", "amp", "goose",
    ]
    .contains(&name)
    {
        return Some(name.into());
    }
    for part in lower.split(|c: char| c == '/' || c == '\\' || c.is_whitespace()) {
        let name = match part {
            "opencode-ai" => "opencode",
            "pi-coding-agent" => "pi",
            "claude-code" => "claude",
            "gemini-cli" => "gemini",
            _ => continue,
        };
        return Some(name.into());
    }
    None
}
fn app(record: &Value) -> &str {
    if text(&record["effective_app"]).is_empty() {
        text(&record["app"])
    } else {
        text(&record["effective_app"])
    }
}
fn identity(process: &Value, records: &[Value]) -> Option<String> {
    if !process["last_exit"].is_null() {
        return None;
    }
    for record in records {
        if let Some(name) = agent_name(app(record)) {
            return Some(name);
        }
    }
    for item in std::iter::once(&process["foreground"])
        .chain(array(&process["ancestors"]))
        .chain(std::iter::once(&process["child"]))
    {
        for key in ["script", "invoked_path", "argv0", "name", "path"] {
            if let Some(name) = agent_name(text(&item[key])) {
                return Some(name);
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Unknown,
    Idle,
    Done,
    Working,
    Error,
    Blocked,
}
impl State {
    pub fn parse(value: &Value) -> Self {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Idle => "idle",
            Self::Done => "done",
            Self::Working => "working",
            Self::Error => "error",
            Self::Blocked => "blocked",
        }
    }
    pub fn hollow(self) -> bool {
        matches!(self, Self::Idle | Self::Unknown)
    }
    pub fn icon(self) -> &'static str {
        if self.hollow() { "○" } else { "●" }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    pub session_id: String,
    pub window_id: String,
    pub block_id: String,
    pub workspace: String,
    pub tab: String,
    pub process: String,
    pub state: State,
    #[serde(default)]
    pub pane: String,
}
impl Agent {
    pub fn title(&self) -> String {
        if self.pane.is_empty() {
            self.tab.clone()
        } else {
            format!("{} · {}", self.tab, self.pane)
        }
    }
    fn key(&self) -> Key {
        (self.session_id.clone(), self.block_id.clone())
    }
}

pub fn scope_snapshot(mut snapshot: Value, session: Option<&str>) -> Value {
    let Some(session) = session else {
        return snapshot;
    };
    let agents: Vec<Value> = array(&snapshot["agents"])
        .iter()
        .filter(|a| a["session_id"] == session)
        .cloned()
        .collect();
    let blocks: BTreeSet<String> = agents.iter().map(|a| text(&a["block_id"]).into()).collect();
    let selected = snapshot["session_selections"]
        .get(session)
        .unwrap_or(&snapshot["selected"])
        .clone();
    snapshot["selected"] = if blocks.contains(text(&selected)) {
        selected
    } else {
        Value::Null
    };
    let changes = snapshot["state_changes"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| blocks.contains(*key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<serde_json::Map<_, _>>();
    snapshot["agents"] = json!(agents);
    snapshot["state_changes"] = json!(changes);
    snapshot
}

#[derive(Default)]
pub struct Model {
    pub sessions: BTreeMap<String, Value>,
    blocks: BTreeMap<Key, Value>,
    pub selected: Option<String>,
    focus_session: Option<String>,
    pub connected: bool,
    pub hydrating: bool,
    reported: BTreeMap<Key, (String, State)>,
    unviewed: BTreeSet<Key>,
    sequence: u64,
    state_changes: BTreeMap<Key, u64>,
    previous_states: BTreeMap<Key, State>,
    /// The last focused non-sidebar pane of each (session, tab).
    work_focus: BTreeMap<Key, String>,
}
impl Model {
    pub fn work_focus(&self, session: &str, window: &str) -> Option<&str> {
        self.work_focus
            .get(&(session.into(), window.into()))
            .map(String::as_str)
    }
    fn remember_work_focus(&mut self, sid: &str, view: &Value) {
        let windows = array(&view["windows"]);
        self.work_focus
            .retain(|(s, w), _| s != sid || windows.iter().any(|window| window["window_id"] == *w));
        for window in windows {
            let focused = &window["focused_block_id"];
            let work = array(&window["layers"])
                .iter()
                .flat_map(|l| array(&l["blocks"]))
                .find(|b| &b["block_id"] == focused)
                .is_some_and(|b| !internal_label(text(&b["label"])));
            if work {
                self.work_focus.insert(
                    (sid.into(), text(&window["window_id"]).into()),
                    text(focused).into(),
                );
            }
        }
    }
    pub fn new(session: Option<&str>) -> Self {
        Self {
            focus_session: session.map(str::to_owned),
            ..Self::default()
        }
    }
    pub fn focused(view: &Value) -> Option<&str> {
        array(&view["windows"])
            .iter()
            .find(|w| w["window_id"] == view["active_window_id"])
            .and_then(|w| w["focused_block_id"].as_str())
    }
    /// The tab's name and whether the user gave it one. An unnamed tab is named after
    /// the agent's own terminal title, not the focused pane's: otherwise every agent
    /// in a shared tab would carry whichever conversation has focus.
    fn tab_name(&self, sid: &str, window: &Value, agent_block: &str) -> (String, bool) {
        let label = text(&window["label"]);
        let wid = text(&window["window_id"]);
        let tail: String = wid
            .chars()
            .rev()
            .take(8)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if window["agentodon_auto_title"] != true
            && !label.is_empty()
            && label != format!("Window {tail}")
        {
            return (clean(label), true);
        }
        let blocks: Vec<&str> = array(&window["layers"])
            .iter()
            .flat_map(|l| array(&l["blocks"]))
            .filter(|b| !internal_label(text(&b["label"])))
            .map(|b| text(&b["block_id"]))
            .collect();
        let focused = text(&window["focused_block_id"]);
        for bid in std::iter::once(agent_block)
            .chain(blocks.iter().copied().filter(|b| *b == focused))
            .chain(blocks.iter().copied())
        {
            if let Some(info) = self.blocks.get(&(sid.into(), bid.into())) {
                let title = terminal_title(info);
                if !title.trim().is_empty() {
                    return (title, false);
                }
            }
        }
        (clean(if label.is_empty() { "Tab" } else { label }), false)
    }
    fn reported_entries(&self) -> Vec<Agent> {
        let mut sessions: Vec<_> = self.sessions.iter().collect();
        sessions.sort_by_key(|(sid, view)| {
            let label = text(&view["label"]);
            (
                clean(if label.is_empty() { sid } else { label }).to_lowercase(),
                (*sid).clone(),
            )
        });
        let mut result = Vec::new();
        let mut pane_labels = BTreeMap::new();
        let mut unnamed = BTreeSet::new();
        for (sid, view) in sessions {
            for window in array(&view["windows"]) {
                for block in array(&window["layers"])
                    .iter()
                    .flat_map(|l| array(&l["blocks"]))
                {
                    if internal_label(text(&block["label"])) {
                        continue;
                    }
                    let bid = text(&block["block_id"]);
                    let info = self
                        .blocks
                        .get(&(sid.clone(), bid.into()))
                        .unwrap_or(&Value::Null);
                    let records = array(&info["status"]["records"]);
                    let Some(name) = identity(&info["process"], records) else {
                        continue;
                    };
                    let state = records
                        .iter()
                        .filter(|r| app(r).is_empty() || agent_name(app(r)).as_ref() == Some(&name))
                        .map(|r| State::parse(&r["state"]))
                        .max()
                        .unwrap_or_default();
                    let mut label = clean(text(&block["label"]));
                    if label.is_empty() || label == "shell" {
                        label = terminal_title(info);
                    }
                    pane_labels.insert((sid.clone(), bid.into()), label);
                    let (tab, named) = self.tab_name(sid, window, bid);
                    if !named {
                        unnamed.insert((sid.clone(), bid.to_owned()));
                    }
                    result.push(Agent {
                        session_id: sid.clone(),
                        window_id: text(&window["window_id"]).into(),
                        block_id: bid.into(),
                        workspace: clean(
                            view["label"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .unwrap_or(sid),
                        ),
                        tab,
                        process: name,
                        state,
                        pane: String::new(),
                    });
                }
            }
        }
        let mut groups: BTreeMap<Key, Vec<usize>> = BTreeMap::new();
        for (i, agent) in result.iter().enumerate() {
            groups
                .entry((agent.session_id.clone(), agent.window_id.clone()))
                .or_default()
                .push(i);
        }
        for indices in groups.values().filter(|indices| indices.len() > 1) {
            let labels: Vec<String> = indices
                .iter()
                .enumerate()
                .map(|(n, i)| {
                    let agent = &result[*i];
                    let label = &pane_labels[&agent.key()];
                    if label.is_empty() || *label == agent.tab {
                        format!("Pane {}", n + 1)
                    } else {
                        label.clone()
                    }
                })
                .collect();
            for (n, i) in indices.iter().enumerate() {
                let agent = &result[*i];
                // In an unnamed tab, an agent's own title already tells it apart.
                if unnamed.contains(&agent.key())
                    && pane_labels[&agent.key()] == agent.tab
                    && indices
                        .iter()
                        .filter(|j| result[**j].tab == agent.tab)
                        .count()
                        == 1
                {
                    continue;
                }
                let label = &labels[n];
                result[*i].pane = if labels.iter().filter(|l| *l == label).count() > 1 {
                    format!("{label} (pane {})", n + 1)
                } else {
                    label.clone()
                };
            }
        }
        result
    }
    pub fn entries(&self, session: Option<&str>) -> Vec<Agent> {
        self.reported_entries()
            .into_iter()
            .filter(|a| session.is_none_or(|sid| a.session_id == sid))
            .map(|mut a| {
                if matches!(a.state, State::Idle | State::Done) {
                    a.state = if self.unviewed.contains(&a.key()) {
                        State::Done
                    } else {
                        State::Idle
                    };
                }
                a
            })
            .collect()
    }
    fn sync_completions(&mut self) {
        let mut current = BTreeMap::new();
        for agent in self.reported_entries() {
            let key = agent.key();
            let previous = self
                .reported
                .get(&key)
                .filter(|(name, _)| *name == agent.process)
                .map(|(_, state)| *state);
            if previous.is_none() {
                self.unviewed.remove(&key);
            }
            if (agent.state == State::Done && previous != Some(State::Done))
                || (agent.state == State::Idle && previous == Some(State::Working))
            {
                self.unviewed.insert(key.clone());
            } else if matches!(agent.state, State::Working | State::Blocked | State::Error) {
                self.unviewed.remove(&key);
            }
            current.insert(key, (agent.process, agent.state));
        }
        if self.hydrating {
            self.reported.extend(current);
        } else {
            self.reported = current;
            self.unviewed.retain(|k| self.reported.contains_key(k));
        }
        if let (Some(sid), Some(bid)) = (&self.focus_session, &self.selected) {
            self.unviewed.remove(&(sid.clone(), bid.clone()));
        }
    }
    fn track_changes(&mut self) {
        let mut current = BTreeMap::new();
        for a in self.entries(None) {
            let key = a.key();
            if self.previous_states.get(&key) != Some(&a.state) {
                self.sequence += 1;
                self.state_changes.insert(key.clone(), self.sequence);
            }
            current.insert(key, a.state);
        }
        if self.hydrating {
            self.previous_states.extend(current);
        } else {
            self.previous_states = current;
            self.state_changes
                .retain(|k, _| self.previous_states.contains_key(k));
        }
    }
    pub fn view_agent(&mut self, session: &str, block: &str) {
        self.focus_session = Some(session.into());
        self.selected = Some(block.into());
        self.unviewed.remove(&(session.into(), block.into()));
        self.track_changes();
    }
    fn update_selection(&mut self) {
        let focused = self
            .focus_session
            .as_ref()
            .and_then(|sid| self.sessions.get(sid))
            .and_then(Self::focused);
        self.selected = self
            .entries(None)
            .iter()
            .find(|a| {
                Some(a.session_id.as_str()) == self.focus_session.as_deref()
                    && Some(a.block_id.as_str()) == focused
            })
            .map(|a| a.block_id.clone());
    }
    pub fn apply(&mut self, event: &Value) {
        match text(&event["type"]) {
            "ready" => {
                self.connected = true;
                self.hydrating = false;
            }
            "reset" => {
                self.sessions.clear();
                self.blocks.clear();
                self.connected = false;
                self.hydrating = true;
            }
            "disconnected" => self.connected = false,
            "session_removed" => {
                let sid = text(&event["session_id"]);
                self.sessions.remove(sid);
                self.blocks.retain(|k, _| k.0 != sid);
                self.work_focus.retain(|k, _| k.0 != sid);
                if self.focus_session.as_deref() == Some(sid) {
                    self.focus_session = None;
                    self.selected = None;
                }
            }
            "session" => {
                let view = &event["view"];
                let sid = text(&view["session_id"]).to_owned();
                let previous = self.sessions.get(&sid);
                if view["revision"].as_i64().unwrap_or(0)
                    < previous.and_then(|v| v["revision"].as_i64()).unwrap_or(-1)
                {
                    return;
                }
                let focus_changed =
                    previous.is_some_and(|p| Self::focused(view) != Self::focused(p));
                let present: BTreeSet<_> = array(&view["windows"])
                    .iter()
                    .flat_map(|w| array(&w["layers"]))
                    .flat_map(|l| array(&l["blocks"]))
                    .map(|b| text(&b["block_id"]))
                    .collect();
                self.blocks
                    .retain(|k, _| k.0 != sid || present.contains(k.1.as_str()));
                if self.focus_session.is_none() || focus_changed {
                    self.focus_session = Some(sid.clone());
                }
                self.remember_work_focus(&sid, view);
                self.sessions.insert(sid.clone(), view.clone());
                if self.focus_session.as_deref() == Some(&sid) {
                    self.update_selection();
                }
            }
            "block" => {
                let sid = text(&event["session_id"]);
                self.blocks.insert(
                    (sid.into(), text(&event["block_id"]).into()),
                    event["info"].clone(),
                );
                if self.focus_session.as_deref() == Some(sid) {
                    self.update_selection();
                }
            }
            _ => {}
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|bid| !self.entries(None).iter().any(|a| a.block_id == *bid))
        {
            self.selected = None;
        }
        self.sync_completions();
        self.track_changes();
    }
    pub fn navigate(
        &self,
        delta: i32,
        current: Option<&str>,
        session: Option<&str>,
    ) -> Option<Agent> {
        let entries = self.entries(session);
        if entries.is_empty() {
            return None;
        }
        let selected = session
            .and_then(|sid| self.sessions.get(sid))
            .and_then(Self::focused)
            .or_else(|| {
                if session.is_none() {
                    self.selected.as_deref()
                } else {
                    None
                }
            });
        let index = entries
            .iter()
            .position(|a| Some(a.block_id.as_str()) == current)
            .or_else(|| {
                entries
                    .iter()
                    .position(|a| Some(a.block_id.as_str()) == selected)
            });
        let i = index
            .map(|i| (i as i64 + i64::from(delta)).rem_euclid(entries.len() as i64) as usize)
            .unwrap_or(if delta > 0 { 0 } else { entries.len() - 1 });
        Some(entries[i].clone())
    }
    pub fn snapshot(&self, session: Option<&str>) -> Value {
        let entries = self.entries(None);
        let blocks: BTreeSet<_> = entries.iter().map(|a| a.block_id.as_str()).collect();
        let selections: BTreeMap<_, _> = self
            .sessions
            .iter()
            .map(|(sid, v)| (sid.clone(), Self::focused(v).filter(|b| blocks.contains(b))))
            .collect();
        let changes: BTreeMap<_, _> = self
            .state_changes
            .iter()
            .map(|((_, bid), seq)| (bid, seq))
            .collect();
        let active_windows: BTreeMap<_, _> = self
            .sessions
            .iter()
            .map(|(sid, v)| (sid, &v["active_window_id"]))
            .collect();
        scope_snapshot(
            json!({"connected":self.connected,"selected":self.selected,"agents":entries,"session_selections":selections,"state_changes":changes,"active_windows":active_windows}),
            session,
        )
    }
    pub fn tracking(&self) -> Value {
        let agents: Vec<_> = self.reported.iter().map(|(key, (process, state))| json!({"session_id":key.0,"block_id":key.1,"process":process,"reported":state,"state":self.previous_states.get(key).unwrap_or(state),"unviewed":self.unviewed.contains(key),"sequence":self.state_changes.get(key).copied().unwrap_or(0)})).collect();
        json!({"version":1,"sequence":self.sequence,"focus_session":self.focus_session,"agents":agents})
    }
    pub fn restore_tracking(&mut self, value: &Value) -> Result<()> {
        #[derive(Deserialize)]
        struct Tracking {
            version: u32,
            sequence: u64,
            focus_session: Option<String>,
            agents: Vec<Entry>,
        }
        #[derive(Deserialize)]
        struct Entry {
            session_id: String,
            block_id: String,
            process: String,
            reported: State,
            state: State,
            unviewed: bool,
            sequence: u64,
        }
        let tracking: Tracking = serde_json::from_value(value.clone())?;
        ensure!(tracking.version == 1, "Invalid completion history version");
        for a in &tracking.agents {
            ensure!(
                !a.session_id.is_empty()
                    && !a.block_id.is_empty()
                    && !a.process.is_empty()
                    && a.sequence <= tracking.sequence,
                "Invalid completion history entry"
            );
        }
        let mut reported = BTreeMap::new();
        let mut states = BTreeMap::new();
        let mut changes = BTreeMap::new();
        let mut unviewed = BTreeSet::new();
        for a in tracking.agents {
            let key = (a.session_id, a.block_id);
            if a.unviewed {
                unviewed.insert(key.clone());
            }
            states.insert(key.clone(), a.state);
            changes.insert(key.clone(), a.sequence);
            reported.insert(key, (a.process, a.reported));
        }
        self.reported = reported;
        self.previous_states = states;
        self.state_changes = changes;
        self.unviewed = unviewed;
        self.sequence = tracking.sequence;
        self.hydrating = true;
        if value.get("focus_session").is_some() {
            self.focus_session = Some(tracking.focus_session.unwrap_or_default());
        }
        Ok(())
    }
}
