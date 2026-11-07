"""Pure projection of Rex session, process, and program-status snapshots."""

from dataclasses import asdict, dataclass
from pathlib import Path
import re
import unicodedata


AGENTS = {"opencode", "pi", "claude", "codex", "gemini", "aider", "amp", "goose"}
PACKAGES = {"opencode-ai": "opencode", "pi-coding-agent": "pi", "claude-code": "claude", "gemini-cli": "gemini"}
INTERNAL_LABELS = {"Sidebar", "Sidebar slot", "Agents sidebar", "Agents"}
PRIORITY = {"unknown": 0, "idle": 1, "done": 2, "working": 3, "error": 4, "blocked": 5}
PALETTE = {
	"background": "#24273a", "selected": "#1e2030", "text": "#cad3f5",
	"subtext": "#a5adcb", "muted": "#6e738d", "idle": "#a6da95",
	"blocked": "#ed8796", "working": "#eed49f", "done": "#8bd5ca",
	"error": "#ed8796", "unknown": "#8087a2",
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
	for item in [process.get("foreground"), *(process.get("ancestors") or []), process.get("child")]:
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


class Model:
	def __init__(self, home_session=None):
		self.sessions = {}
		self.blocks = {}
		self.selected = None
		self.home_session = home_session
		self.focus_session = home_session
		self.connected = False

	def tab_name(self, sid, window, agent_block):
		label = window.get("label") or ""
		if label and label != "Window " + window["window_id"][-8:]:
			return clean(label)
		blocks = [b for layer in window.get("layers") or [] for b in layer.get("blocks") or [] if b.get("label") not in INTERNAL_LABELS]
		focused = window.get("focused_block_id")
		candidates = [b["block_id"] for b in blocks if b["block_id"] == focused]
		candidates += [agent_block] + [b["block_id"] for b in blocks]
		for bid in candidates:
			title = (self.blocks.get((sid, bid), {}).get("title") or {}).get("title")
			if title and clean(title).strip():
				return clean(title)
		return clean(label or "Tab")

	def entries(self):
		result = []
		for sid, view in sorted(self.sessions.items(), key=lambda item: (clean(item[1].get("label") or item[0]).casefold(), item[0])):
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
						relevant = [r for r in records if not (r.get("effective_app") or r.get("app")) or agent_name(r.get("effective_app") or r.get("app")) == name]
						state = max((r.get("state", "unknown") for r in relevant), key=lambda s: PRIORITY.get(s, 0), default="unknown")
						if state not in PRIORITY:
							state = "unknown"
						result.append(Agent(sid, window["window_id"], bid, clean(view.get("label") or sid), self.tab_name(sid, window, bid), name, state))
		return result

	def focused(self, view):
		return next((w.get("focused_block_id") for w in view.get("windows") or [] if w["window_id"] == view.get("active_window_id")), None)

	def update_selection(self):
		focused = self.focused(self.sessions.get(self.focus_session, {}))
		self.selected = next((a.block_id for a in self.entries() if a.session_id == self.focus_session and a.block_id == focused), None)

	def apply(self, event):
		kind = event.get("type")
		if kind == "ready":
			self.connected = True
		elif kind == "reset":
			self.sessions.clear()
			self.blocks.clear()
			self.connected = False
			self.focus_session = self.home_session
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
			present = {b["block_id"] for w in view.get("windows") or [] for l in w.get("layers") or [] for b in l.get("blocks") or []}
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

	def navigate(self, delta, current=None):
		entries = self.entries()
		if not entries:
			return None
		index = next((i for i, a in enumerate(entries) if a.block_id == current), None)
		if index is None:
			index = next((i for i, a in enumerate(entries) if a.block_id == self.selected), None)
		if index is None:
			return entries[0 if delta > 0 else -1]
		return entries[(index + delta) % len(entries)]

	def snapshot(self):
		return {"connected": self.connected, "selected": self.selected, "agents": [asdict(a) for a in self.entries()]}


def palette(path=None):
	colors = dict(PALETTE)
	try:
		import tomllib
		with (path or Path.home() / ".config/herdr/config.toml").open("rb") as file:
			custom = tomllib.load(file).get("theme", {}).get("custom", {})
		mapping = {"selected": "surface_dim", "text": "text", "subtext": "subtext0", "muted": "overlay0", "idle": "green", "blocked": "red", "working": "yellow", "done": "teal", "error": "red", "unknown": "overlay1"}
		for key, source in mapping.items():
			if re.fullmatch(r"#[0-9a-fA-F]{6}", str(custom.get(source, ""))):
				colors[key] = custom[source]
	except (OSError, ValueError, ImportError):
		pass
	return colors
