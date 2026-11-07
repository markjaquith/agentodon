"""Small mouse-first terminal surface; all model updates happen outside render."""

import codecs
from dataclasses import asdict
import os
import queue
import re
import select
import shutil
import signal
import sys
import termios
import tty
import unicodedata

from .control import Server, request
from .model import Model, clean, palette
from .transport import Stream


def cells(text):
	return sum(
		0 if unicodedata.combining(c) else 2 if unicodedata.east_asian_width(c) in "WF" else 1
		for c in text
	)


def clip(text, width):
	text = clean(text)
	if cells(text) <= width:
		return text
	result = ""
	for char in text:
		if cells(result + char) > max(0, width - 1):
			break
		result += char
	return result + ("…" if width > 0 else "")


def color(value, background=False):
	rgb = [int(value[i : i + 2], 16) for i in (1, 3, 5)]
	return f"\x1b[{48 if background else 38};2;{rgb[0]};{rgb[1]};{rgb[2]}m"


def render(model, width, height, offset, colors, help_open=False, error="", help_bindings=()):
	"""Pure renderer. Returns terminal bytes and row-to-agent hit targets."""
	lines, hits = [], {}
	entries = model.entries()
	footer = error or ("" if model.connected else "Rex disconnected · reconnecting")
	for row in range(max(0, height - bool(footer))):
		index, part = divmod(row, 3)
		index += offset
		agent = entries[index] if index < len(entries) else None
		selected = agent and agent.block_id == model.selected
		bg = colors["selected"] if selected and part < 2 else colors["background"]
		line = color(bg, True) + " " * width + f"\x1b[{row + 1};1H"
		if agent:
			if part < 2:
				hits[row + 1] = agent
			if part == 0:
				icon = "○" if agent.state in {"idle", "unknown"} else "●"
				prefix = clip(" " + icon + " ", width)
				room = max(0, width - cells(prefix))
				tab_room = min(cells(" · " + agent.tab), max(0, room // 2))
				name = clip(agent.workspace, max(0, room - tab_room))
				remaining = max(0, width - cells(prefix + name))
				tab = clip(" · " + agent.tab, remaining)
				line += (
					color(colors[agent.state])
					+ prefix
					+ "\x1b[1m"
					+ color(colors["text" if selected else "subtext"])
					+ name
					+ "\x1b[22m"
					+ color(colors["muted"])
					+ tab
				)
			elif part == 1:
				line += color(colors["muted"]) + clip("   " + agent.process, width)
		elif row == 0 and not entries:
			line += color(colors["muted"]) + clip(
				" No agents" if model.connected else " Connecting to Rex…", width
			)
		lines.append(f"\x1b[{row + 1};1H" + line)
	if help_open:
		help_lines = [
			"Agents",
			"Click: focus agent",
			*help_bindings,
			"Agent actions: Rex palette",
			"j/k or Ctrl-N/P: navigate",
			"Wheel: scroll",
			"Esc: close help",
			"Ctrl-C: close sidebar",
		]
		for row, text in enumerate(help_lines[: max(0, height - bool(footer))]):
			lines[row] = (
				f"\x1b[{row + 1};1H"
				+ color(colors["selected"], True)
				+ color(colors["text"])
				+ clip(text, width).ljust(width)
			)
		hits = {}
	if height and footer:
		lines.append(
			f"\x1b[{height};1H"
			+ color(colors["background"], True)
			+ color(colors["muted"])
			+ clip(footer, width).ljust(width)
		)
	return "\x1b[?2026h" + "".join(lines) + "\x1b[0m\x1b[?2026l", hits


class Input:
	def __init__(self):
		self.buffer = ""
		self.decoder = codecs.getincrementaldecoder("utf-8")("replace")

	def feed(self, data):
		self.buffer += self.decoder.decode(data)
		result = []
		while self.buffer:
			match = re.match(r"\x1b\[<(\d+);(\d+);(\d+)([mM])", self.buffer)
			if match:
				button, x, y, end = match.groups()
				result.append(("mouse", int(button), int(x), int(y), end))
				self.buffer = self.buffer[match.end() :]
				continue
			if self.buffer.startswith("\x1b[<"):
				break
			sequences = {
				"\x1b[A": "previous",
				"\x1b[B": "next",
				"\x1bj": "next",
				"\x1bk": "previous",
				"\x1b[I": "focus",
				"\x1b[O": "blur",
			}
			found = next((s for s in sequences if self.buffer.startswith(s)), None)
			if found:
				result.append((sequences[found],))
				self.buffer = self.buffer[len(found) :]
				continue
			if any(s.startswith(self.buffer) for s in sequences):
				break
			char, self.buffer = self.buffer[0], self.buffer[1:]
			result.append(
				(
					{
						"j": "next",
						"\x0e": "next",
						"k": "previous",
						"\x10": "previous",
						"\x03": "quit",
						"?": "help",
						"\x1b": "escape",
					}.get(char, "ignore"),
				)
			)
		return result

	def escape(self):
		if self.buffer == "\x1b":
			self.buffer = ""
			return True
		return False


class App:
	def __init__(self, rex, session, client, remote=False, attach_session=True):
		self.rex, self.session, self.client = rex, session, client
		self.remote = remote
		self.model = Model(session)
		self.events, self.commands = queue.Queue(), queue.Queue()
		if remote:
			from .shared import SnapshotModel, Subscription

			self.model = SnapshotModel()
			self.stream = Subscription(client, self.events)
			self.server = None
		else:
			from .history import History
			from .visibility import Visibility
			from .launcher import load_registry

			attached = load_registry(client).get("sessions", {})
			self.visibilities = {
				sid: Visibility(sid)
				for sid in ({session, *attached} if attach_session else set(attached))
			}
			self.history = History(client)
			self.history.load(self.model)
			self.stream = Stream(rex, self.events)
			self.server = Server(client, self.commands)
		self.stopped = False
		self.offset, self.help_open, self.error = 0, False, ""
		self.colors = palette()
		self.hits = {}
		self.pressed_agent = None
		self.help_bindings = []

	def refresh_help_bindings(self):
		if not self.remote:
			return
		labels = {
			"agents_toggle": "toggle sidebar",
			"agents_choose": "choose agent",
			"agents_next": "next agent",
			"agents_previous": "previous agent",
		}
		try:
			keymap = self.rex.run("-C", self.client, "keymap", "--json")
			self.help_bindings = [
				clean(" > ".join(b["keys"]) + ": " + labels[b["action"]])
				for b in keymap.get("bindings", [])
				if b.get("action") in labels
			]
		except (RuntimeError, OSError, ValueError):
			self.help_bindings = []

	def focus(self, agent):
		if agent:
			if self.remote:
				request(self.client, {"command": "focus", "block": agent.block_id})
				return
			self.rex.focus(agent, self.client)
			self.model.view_agent(agent.session_id, agent.block_id)
			self.error = ""

	def command(self, command):
		if self.remote:
			return request(self.client, command)
		kind = command.get("command")
		session = command.get("session")
		if kind == "attach":
			from .visibility import Visibility

			if not isinstance(session, str) or not session:
				raise RuntimeError("Choose a session to attach")
			if session not in self.visibilities:
				self.visibilities[session] = Visibility(session)
			return self.command({"command": "inspect", "session": session})
		if kind == "detach":
			self.visibilities.pop(session, None)
			return {"session_id": session, "attached": False}
		if kind == "inspect":
			states = {sid: state.visible for sid, state in self.visibilities.items()}
			return {
				**self.model.snapshot(),
				"session_id": session or self.session,
				"pid": os.getpid(),
				"visible": states.get(session or self.session),
				"session_visibility": states,
			}
		if kind in {"toggle", "show", "hide"}:
			if session is None and len(self.visibilities) == 1:
				session = next(iter(self.visibilities))
			if session not in self.visibilities:
				raise RuntimeError("Run agentodon start in this window first, or specify --session")
			state = self.visibilities[session]
			return state.set(not state.visible if kind == "toggle" else kind == "show")
		if kind in {"next", "previous"}:
			agent = self.model.navigate(1 if kind == "next" else -1, command.get("block"))
			self.focus(agent)
			return {"block_id": agent.block_id if agent else None}
		if kind in {"resolve-next", "resolve-previous"}:
			agent = self.model.navigate(1 if kind == "resolve-next" else -1, command.get("block"))
			return asdict(agent) if agent else None
		if kind == "focus":
			agent = next(
				(a for a in self.model.entries() if a.block_id == command.get("block")), None
			)
			if not agent:
				raise RuntimeError("Agent no longer exists")
			self.focus(agent)
			return {"block_id": agent.block_id}
		if kind == "quit":
			self.stopped = True
			return None
		raise RuntimeError("Unknown sidebar command")

	def run(self):
		fd = sys.stdin.fileno()
		if not os.isatty(fd) or not sys.stdout.isatty():
			raise RuntimeError("The Agents sidebar needs a terminal; use agentodon start")
		original = termios.tcgetattr(fd)
		parser = Input()
		signals = {s: signal.getsignal(s) for s in (signal.SIGTERM, signal.SIGINT)}
		for sig in signals:
			signal.signal(sig, lambda *_: setattr(self, "stopped", True))
		try:
			tty.setraw(fd)
			sys.stdout.write(
				"\x1b]2;Agents\x07\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h\x1b[2J"
			)
			sys.stdout.flush()
			self.stream.thread.start()
			if self.server:
				self.server.thread.start()
			dirty, old_size, old_selection = True, None, None
			while not self.stopped:
				while not self.events.empty():
					event = self.events.get_nowait()
					self.model.apply(event)
					if event.get("type") == "disconnected" and event.get("error"):
						self.error = clean(event["error"])
					elif event.get("type") == "ready":
						self.error = ""
					dirty = True
				while not self.commands.empty():
					command, response = self.commands.get_nowait()
					try:
						response.put({"ok": True, "result": self.command(command)})
					except (RuntimeError, OSError, ValueError) as error:
						response.put({"ok": False, "error": str(error)})
					dirty = True
				size = shutil.get_terminal_size()
				size_changed = size != old_size
				dirty |= size_changed
				old_size = size
				entries = self.model.entries()
				self.offset = min(self.offset, max(0, len(entries) - max(1, size.lines // 3)))
				selected = next(
					(i for i, a in enumerate(entries) if a.block_id == self.model.selected), None
				)
				if selected is not None and (self.model.selected != old_selection or size_changed):
					visible = max(1, size.lines // 3)
					if selected < self.offset or selected >= self.offset + visible:
						self.offset = max(0, selected - visible + 1)
				old_selection = self.model.selected
				if dirty:
					frame, self.hits = render(
						self.model,
						size.columns,
						size.lines,
						self.offset,
						self.colors,
						self.help_open,
						self.error,
						self.help_bindings,
					)
					sys.stdout.write(frame)
					sys.stdout.flush()
					dirty = False
				ready, _, _ = select.select([fd], [], [], 0.05)
				if not ready:
					if parser.escape():
						self.help_open, dirty = False, True
					continue
				data = os.read(fd, 4096)
				if not data:
					break
				for event in parser.feed(data):
					try:
						if event[0] == "quit":
							self.stopped = True
						elif event[0] == "help":
							self.help_open = not self.help_open
							if self.help_open:
								self.refresh_help_bindings()
						elif event[0] == "escape":
							self.help_open = False
						elif event[0] in {"next", "previous"} and not self.help_open:
							self.command({"command": event[0]})
						elif event[0] == "mouse":
							_, button, _, row, end = event
							if button in {64, 65}:
								self.offset = max(0, self.offset + (1 if button == 65 else -1))
							elif button == 0 and end == "M":
								self.pressed_agent = self.hits.get(row)
							elif button == 0 and end == "m" and row in self.hits:
								target = self.pressed_agent or self.hits[row]
								self.pressed_agent = None
								if any(a.block_id == target.block_id for a in self.model.entries()):
									self.focus(target)
					except (RuntimeError, OSError, ValueError) as error:
						self.error = clean(str(error))
					dirty = True
		finally:
			self.stream.close()
			if self.server:
				self.server.close()
			sys.stdout.write("\x1b[?1000l\x1b[?1006l\x1b[?7h\x1b[?25h\x1b[0m\x1b[?1049l")
			sys.stdout.flush()
			termios.tcsetattr(fd, termios.TCSADRAIN, original)
			for sig, handler in signals.items():
				signal.signal(sig, handler)
