"""Pure projection of Rex session, process, and program-status snapshots."""

from dataclasses import asdict, dataclass, replace
from pathlib import Path
import re
import unicodedata


AGENTS = {"opencode", "pi", "claude", "codex", "gemini", "aider", "amp", "goose"}
PACKAGES = {
	"opencode-ai": "opencode",
	"pi-coding-agent": "pi",
	"claude-code": "claude",
	"gemini-cli": "gemini",
}
INTERNAL_LABELS = {"Sidebar", "Sidebar slot", "Agents sidebar", "Agents", "Agentodon picker"}
PRIORITY = {"unknown": 0, "idle": 1, "done": 2, "working": 3, "error": 4, "blocked": 5}
PALETTE = {
	"background": "#24273a",
	"selected": "#1e2030",
	"text": "#cad3f5",
	"subtext": "#a5adcb",
	"muted": "#6e738d",
	"idle": "#a6da95",
	"blocked": "#ed8796",
	"working": "#eed49f",
	"done": "#a6da95",
	"error": "#ed8796",
	"unknown": "#8087a2",
}


def clean(text):
	return "".join(c for c in str(text or "") if not unicodedata.category(c).startswith("C"))


def agent_name(value):
	name = Path(str(value or "")).name.lower().removesuffix(".exe")
	for suffix in (".js", ".mjs", ".cjs", ".py"):
		name = name.removesuffix(suffix)
	if name in AGENTS:
		return name
	for part in re.split(r"[/\\\s]", str(value or "").lower()):
		if part in PACKAGES:
			return PACKAGES[part]
	return None


def identity(process, records):
	if process.get("last_exit") is not None:
		return None
	for record in records:
		name = agent_name(record.get("effective_app") or record.get("app"))
		if name:
			return name
	for item in [
		process.get("foreground"),
		*(process.get("ancestors") or []),
		process.get("child"),
	]:
		for key in ("script", "invoked_path", "argv0", "name", "path"):
			name = agent_name((item or {}).get(key))
			if name:
				return name
	return None


@dataclass(frozen=True)
class Agent:
	session_id: str
	window_id: str
	block_id: str
	workspace: str
	tab: str
	process: str
	state: str
	pane: str = ""

	@property
	def title(self):
		return self.tab + (" · " + self.pane if self.pane else "")


def scope_snapshot(snapshot, session):
	"""Project the shared tracker onto one session without changing its state."""
	if session is None:
		return snapshot
	agents = [a for a in snapshot.get("agents", []) if a["session_id"] == session]
	blocks = {a["block_id"] for a in agents}
	selected = snapshot.get("session_selections", {}).get(session, snapshot.get("selected"))
	return {
		**snapshot,
		"agents": agents,
		"selected": selected if selected in blocks else None,
		"state_changes": {
			key: value for key, value in snapshot.get("state_changes", {}).items() if key in blocks
		},
	}


class Model:
	def __init__(self, home_session=None):
		self.sessions = {}
		self.blocks = {}
		self.selected = None
		self.home_session = home_session
		self.focus_session = home_session
		self.connected = False
		self.reported = {}
		self.unviewed = set()
		self.hydrating = False
		self.sequence = 0
		self.state_changes = {}
		self.previous_states = {}

	def tab_name(self, sid, window, agent_block):
		label = window.get("label") or ""
		if label and label != "Window " + window["window_id"][-8:]:
			return clean(label)
		blocks = [
			b
			for layer in window.get("layers") or []
			for b in layer.get("blocks") or []
			if b.get("label") not in INTERNAL_LABELS
		]
		focused = window.get("focused_block_id")
		candidates = [b["block_id"] for b in blocks if b["block_id"] == focused]
		candidates += [agent_block] + [b["block_id"] for b in blocks]
		for bid in candidates:
			title = (self.blocks.get((sid, bid), {}).get("title") or {}).get("title")
			if title and clean(title).strip():
				return clean(title)
		return clean(label or "Tab")

	def reported_entries(self):
		result = []
		pane_labels = {}
		for sid, view in sorted(
			self.sessions.items(),
			key=lambda item: (clean(item[1].get("label") or item[0]).casefold(), item[0]),
		):
			for window in view.get("windows") or []:
				for layer in window.get("layers") or []:
					for block in layer.get("blocks") or []:
						bid = block["block_id"]
						if block.get("label") in INTERNAL_LABELS:
							continue
						info = self.blocks.get((sid, bid), {})
						records = (info.get("status") or {}).get("records") or []
						process = info.get("process") or {}
						name = identity(process, records)
						if not name:
							continue
						relevant = [
							r
							for r in records
							if not (r.get("effective_app") or r.get("app"))
							or agent_name(r.get("effective_app") or r.get("app")) == name
						]
						state = max(
							(r.get("state", "unknown") for r in relevant),
							key=lambda s: PRIORITY.get(s, 0),
							default="unknown",
						)
						if state not in PRIORITY:
							state = "unknown"
						label = clean(block.get("label"))
						if not label or label == "shell":
							label = clean((info.get("title") or {}).get("title"))
						pane_labels[(sid, bid)] = label
						result.append(
							Agent(
								sid,
								window["window_id"],
								bid,
								clean(view.get("label") or sid),
								self.tab_name(sid, window, bid),
								name,
								state,
							)
						)
		# A tab name is enough until multiple agents share that tab.
		groups = {}
		for index, agent in enumerate(result):
			groups.setdefault((agent.session_id, agent.window_id), []).append(index)
		for indices in groups.values():
			if len(indices) < 2:
				continue
			labels = []
			for number, index in enumerate(indices, 1):
				agent = result[index]
				label = pane_labels[(agent.session_id, agent.block_id)]
				labels.append(label if label and label != agent.tab else f"Pane {number}")
			for number, (index, label) in enumerate(zip(indices, labels), 1):
				if labels.count(label) > 1:
					label += f" (pane {number})"
				result[index] = replace(result[index], pane=label)
		return result

	def entries(self, session=None):
		result = []
		for agent in self.reported_entries():
			if session is not None and agent.session_id != session:
				continue
			state = agent.state
			if state in {"idle", "done"}:
				state = "done" if (agent.session_id, agent.block_id) in self.unviewed else "idle"
			result.append(replace(agent, state=state))
		return result

	def sync_completions(self):
		current = {}
		for agent in self.reported_entries():
			key = (agent.session_id, agent.block_id)
			previous_name, previous_state = self.reported.get(key, (None, None))
			if previous_name != agent.process:
				self.unviewed.discard(key)
				previous_state = None
			if (agent.state == "done" and previous_state != "done") or (
				agent.state == "idle" and previous_state == "working"
			):
				self.unviewed.add(key)
			elif agent.state in {"working", "blocked", "error"}:
				self.unviewed.discard(key)
			current[key] = (agent.process, agent.state)
		# A reconnect hydrates sessions/blocks incrementally. Keep completion
		# history until ready, so repeated reports cannot relight a viewed task.
		if self.hydrating:
			self.reported.update(current)
		else:
			self.reported = current
			self.unviewed.intersection_update(current)
		if self.selected:
			self.unviewed.discard((self.focus_session, self.selected))

	def view_agent(self, session, block):
		self.focus_session = session
		self.selected = block
		self.unviewed.discard((session, block))
		self.track_changes()

	def track_changes(self):
		current = {}
		for agent in self.entries():
			key = (agent.session_id, agent.block_id)
			current[key] = agent.state
			if self.previous_states.get(key) != agent.state:
				self.sequence += 1
				self.state_changes[key] = self.sequence
		if self.hydrating:
			self.previous_states.update(current)
		else:
			self.previous_states = current
			self.state_changes = {k: v for k, v in self.state_changes.items() if k in current}

	def focused(self, view):
		return next(
			(
				w.get("focused_block_id")
				for w in view.get("windows") or []
				if w["window_id"] == view.get("active_window_id")
			),
			None,
		)

	def update_selection(self):
		focused = self.focused(self.sessions.get(self.focus_session, {}))
		self.selected = next(
			(
				a.block_id
				for a in self.entries()
				if a.session_id == self.focus_session and a.block_id == focused
			),
			None,
		)

	def apply(self, event):
		kind = event.get("type")
		if kind == "ready":
			self.connected = True
			self.hydrating = False
		elif kind == "reset":
			self.sessions.clear()
			self.blocks.clear()
			self.connected = False
			self.hydrating = True
		elif kind == "disconnected":
			self.connected = False
		elif kind == "session_removed":
			sid = event["session_id"]
			self.sessions.pop(sid, None)
			self.blocks = {k: v for k, v in self.blocks.items() if k[0] != sid}
			if self.focus_session == sid:
				self.focus_session = None
				self.selected = None
		elif kind == "session":
			view = event["view"]
			sid = view["session_id"]
			previous = self.sessions.get(sid, {})
			if view.get("revision", 0) < previous.get("revision", -1):
				return
			self.sessions[sid] = view
			present = {
				b["block_id"]
				for w in view.get("windows") or []
				for layer in w.get("layers") or []
				for b in layer.get("blocks") or []
			}
			self.blocks = {k: v for k, v in self.blocks.items() if k[0] != sid or k[1] in present}
			focused = self.focused(view)
			if self.focus_session is None or (previous and focused != self.focused(previous)):
				self.focus_session = sid
			if sid == self.focus_session:
				self.update_selection()
		elif kind == "block":
			sid, bid = event["session_id"], event["block_id"]
			self.blocks[(sid, bid)] = event["info"]
			if sid == self.focus_session:
				self.update_selection()
		if self.selected and not any(a.block_id == self.selected for a in self.entries()):
			self.selected = None
		self.sync_completions()
		self.track_changes()

	def navigate(self, delta, current=None, session=None):
		entries = self.entries(session)
		if not entries:
			return None
		index = next((i for i, a in enumerate(entries) if a.block_id == current), None)
		if index is None:
			selected = (
				self.focused(self.sessions.get(session, {}))
				if session is not None
				else self.selected
			)
			index = next((i for i, a in enumerate(entries) if a.block_id == selected), None)
		if index is None:
			return entries[0 if delta > 0 else -1]
		return entries[(index + delta) % len(entries)]

	def snapshot(self, session=None):
		entries = self.entries()
		blocks = {a.block_id for a in entries}
		return scope_snapshot(
			{
				"connected": self.connected,
				"selected": self.selected,
				"agents": [asdict(a) for a in entries],
				"session_selections": {
					sid: focused if (focused := self.focused(view)) in blocks else None
					for sid, view in self.sessions.items()
				},
				"state_changes": {bid: seq for (sid, bid), seq in self.state_changes.items()},
			},
			session,
		)

	def tracking(self):
		return {
			"version": 1,
			"sequence": self.sequence,
			"focus_session": self.focus_session,
			"agents": [
				{
					"session_id": sid,
					"block_id": bid,
					"process": process,
					"reported": state,
					"state": self.previous_states.get((sid, bid), state),
					"unviewed": (sid, bid) in self.unviewed,
					"sequence": self.state_changes.get((sid, bid), 0),
				}
				for (sid, bid), (process, state) in sorted(self.reported.items())
			],
		}

	def restore_tracking(self, tracking):
		if (
			not isinstance(tracking, dict)
			or tracking.get("version") != 1
			or type(tracking.get("sequence")) is not int
			or tracking["sequence"] < 0
			or not isinstance(tracking.get("agents"), list)
		):
			raise ValueError("Invalid completion history")
		if tracking.get("focus_session") is not None and not isinstance(
			tracking["focus_session"], str
		):
			raise ValueError("Invalid completion history focus")
		reported, unviewed, states, changes = {}, set(), {}, {}
		for agent in tracking.get("agents", []):
			if (
				not isinstance(agent, dict)
				or not all(
					isinstance(agent.get(k), str) and agent[k]
					for k in ("session_id", "block_id", "process")
				)
				or agent.get("reported") not in PRIORITY
				or agent.get("state") not in PRIORITY
				or type(agent.get("sequence")) is not int
				or not 0 <= agent["sequence"] <= tracking["sequence"]
				or type(agent.get("unviewed")) is not bool
			):
				raise ValueError("Invalid completion history entry")
			key = (agent["session_id"], agent["block_id"])
			reported[key] = (agent["process"], agent["reported"])
			states[key], changes[key] = agent["state"], agent["sequence"]
			if agent["unviewed"]:
				unviewed.add(key)
		self.reported, self.unviewed = reported, unviewed
		self.previous_states, self.state_changes = states, changes
		self.sequence, self.hydrating = tracking["sequence"], True
		if "focus_session" in tracking:
			self.focus_session = tracking["focus_session"] or ""


def palette(path=None):
	colors = dict(PALETTE)
	try:
		import tomllib

		with (path or Path.home() / ".config/herdr/config.toml").open("rb") as file:
			custom = tomllib.load(file).get("theme", {}).get("custom", {})
		mapping = {
			"selected": "surface_dim",
			"text": "text",
			"subtext": "subtext0",
			"muted": "overlay0",
			"idle": "green",
			"blocked": "red",
			"working": "yellow",
			"done": "green",
			"error": "red",
			"unknown": "overlay1",
		}
		for key, source in mapping.items():
			if re.fullmatch(r"#[0-9a-fA-F]{6}", str(custom.get(source, ""))):
				colors[key] = custom[source]
	except (OSError, ValueError, ImportError):
		pass
	return colors
