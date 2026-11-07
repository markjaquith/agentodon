"""Herdr-style fzf chooser, fed only by Agentodon's shared event service."""

from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import queue
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time

from .control import request, state_root
from .launcher import HERE, boot_service, lifecycle_lock, load_registry, save_registry
from .model import Agent, clean, palette, scope_snapshot
from .shared import Subscription
from .ui import color

LABEL = "Agents"
PICKER_LABELS = {LABEL, "Agentodon picker"}
VIEWS = ("attention", "working", "all")


def fzf_executable():
	candidates = [
		os.environ.get("AGENTODON_FZF"),
		shutil.which("fzf"),
		"/opt/homebrew/bin/fzf",
		"/usr/local/bin/fzf",
	]
	mise = shutil.which("mise")
	if mise:
		result = subprocess.run(
			[mise, "-C", str(Path.home()), "which", "fzf"],
			capture_output=True,
			text=True,
			timeout=10,
		)
		if result.returncode == 0:
			candidates.append(result.stdout.strip())
	for candidate in candidates:
		if candidate and os.access(candidate, os.X_OK):
			result = subprocess.run(
				[candidate, "--version"], capture_output=True, text=True, timeout=5
			)
			version = re.match(r"(\d+)\.(\d+)", result.stdout)
			if result.returncode == 0 and version and tuple(map(int, version.groups())) >= (0, 74):
				return str(Path(candidate).expanduser().resolve())
			raise RuntimeError("Agentodon picker requires fzf 0.74 or newer")
	raise RuntimeError("Install fzf 0.74+ (brew install fzf), or set AGENTODON_FZF")


def rows(snapshot, view, colors=None):
	colors = colors or palette()
	agents = list(snapshot.get("agents", []))
	if view == "attention":
		agents = [a for a in agents if a["state"] in {"done", "blocked"}]
		agents.sort(key=lambda a: -snapshot.get("state_changes", {}).get(a["block_id"], 0))
	elif view == "working":
		agents = [a for a in agents if a["state"] == "working"]
	elif view != "all":
		raise ValueError("Unknown picker view")
	result = []
	for agent in agents:
		state = agent["state"]
		icon = "○" if state in {"idle", "unknown"} else "●"
		label = (
			color(colors.get(state, colors["unknown"]))
			+ icon
			+ "\x1b[0m  \x1b[1m"
			+ clean(Agent(**agent).title)
			+ "\x1b[0m\x1b[2m · \x1b[0m"
			+ clean(agent["process"])
		)
		seq = snapshot.get("state_changes", {}).get(agent["block_id"], 0)
		result.append("\t".join([clean(state), label, str(seq), clean(agent["block_id"])]))
	return "".join(line + "\n" for line in result)


def initial_view(snapshot):
	if any(a["state"] in {"done", "blocked"} for a in snapshot.get("agents", [])):
		return "attention"
	if any(a["state"] == "working" for a in snapshot.get("agents", [])):
		return "working"
	return "all"


def header(view, connected=True):
	labels = []
	for name in VIEWS:
		style = (
			"\x1b[1;38;2;30;32;48;48;2;138;173;244m" if name == view else "\x1b[38;2;128;135;162m"
		)
		labels.append(style + " " + name.title() + " \x1b[0m")
	text = " ".join(labels)
	if not connected:
		text += "\nAgentodon disconnected · waiting to reconnect"
	return text + "\n "


class Cache:
	def __init__(self, directory):
		self.directory = Path(directory)

	@contextmanager
	def lock(self):
		with (self.directory / "lock").open("a") as file:
			fcntl.flock(file, fcntl.LOCK_EX)
			yield

	def write(self, name, text):
		temporary = self.directory / (name + ".tmp")
		temporary.write_text(text)
		temporary.replace(self.directory / name)

	def read(self, name):
		return json.loads((self.directory / name).read_text())

	def initialize(self, snapshot, client, session=None):
		snapshot = scope_snapshot(snapshot, session)
		with self.lock():
			self.write(
				"meta",
				json.dumps(
					{
						"client": client,
						"session": session,
						"active": initial_view(snapshot),
						"version": 0,
						"shown": 0,
					}
				),
			)
		self.update(snapshot)

	def update(self, snapshot, force=False):
		with self.lock():
			meta = self.read("meta")
			previous = self.read("snapshot") if (self.directory / "snapshot").exists() else {}
			data = {
				key: snapshot.get(key, previous.get(key, default))
				for key, default in [("agents", []), ("state_changes", {}), ("connected", False)]
			}
			data = {
				key: value
				for key, value in scope_snapshot(data, meta.get("session")).items()
				if key in data
			}
			if data == previous and not force:
				return
			for view in VIEWS:
				self.write(view, rows(data, view))
				self.write("header-" + view, header(view, data.get("connected", False)))
			self.write("snapshot", json.dumps(data))
			meta["version"] += 1
			self.write("meta", json.dumps(meta))

	def action(self, action, idle_ms=0):
		if action == "refresh":
			with self.lock():
				meta = self.read("meta")
			command = {"command": "inspect"}
			if meta.get("session") is not None:
				command["session"] = meta["session"]
			self.update(request(meta["client"], command), force=True)
		with self.lock():
			meta = self.read("meta")
			if action in {"next", "previous"}:
				index = VIEWS.index(meta["active"])
				meta["active"] = VIEWS[(index + (1 if action == "next" else -1)) % len(VIEWS)]
			elif action == "periodic":
				if idle_ms < 1000 or meta["shown"] == meta["version"]:
					return ""
			elif action != "refresh":
				raise ValueError("Unknown picker action")
			meta["shown"] = meta["version"]
			self.write("meta", json.dumps(meta))
			view = meta["active"]
			return (
				"transform-header(cat "
				+ shlex.quote(str(self.directory / ("header-" + view)))
				+ ")+reload(cat "
				+ shlex.quote(str(self.directory / view))
				+ ")"
			)


def fzf_arguments(executable, directory, active, connected=True):
	def command(action):
		return shlex.join(
			[
				sys.executable,
				str(HERE / "runtime.py"),
				"picker-action",
				"--directory",
				str(directory),
				"--picker-action",
				action,
			]
		)

	colors = palette()
	theme = ",".join(
		key + ":" + value
		for key, value in {
			"bg": colors["background"],
			"bg+": colors["selected"],
			"fg": colors["subtext"],
			"fg+": colors["text"],
			"hl": "#8aadf4",
			"hl+": "#8aadf4",
			"pointer": "#8aadf4",
			"prompt": colors["subtext"],
			"border": colors["muted"],
		}.items()
	)
	return [
		executable,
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
		"--color=" + theme,
		"--header=" + header(active, connected),
		"--bind=tab:transform:" + command("next"),
		"--bind=btab:transform:" + command("previous"),
		"--bind=ctrl-r:bg-transform:" + command("refresh"),
		"--bind=every(1):bg-transform:" + command("periodic"),
		"--bind=ctrl-n:down,ctrl-p:up,ctrl-a:beginning-of-line,ctrl-e:end-of-line,ctrl-b:backward-char,ctrl-f:forward-char,alt-b:backward-word,alt-f:forward-word,ctrl-u:unix-line-discard,ctrl-k:kill-line,ctrl-w:backward-kill-word,ctrl-y:yank,home:beginning-of-line,end:end-of-line,delete:delete-char,ctrl-c:abort,esc:abort",
	]


def popup_bounds(count, columns, rows):
	width = min(0.94, 60 / max(1, columns))
	height = min(0.92, max(10, count + 9) / max(1, rows))
	return [(1 - width) / 2, (1 - height) / 2, width, height]


def window_for(view, block):
	if block:
		return next(
			(
				w
				for w in view["windows"]
				if any(b["block_id"] == block for layer in w["layers"] for b in layer["blocks"])
			),
			None,
		)
	return next(
		(w for w in view["windows"] if w["window_id"] == view.get("active_window_id")), None
	)


def layout_rect(node, block):
	"""Find a block's normalized rectangle, including within nested splits."""
	if node.get("block_id") == block:
		return node.get("rect", [0, 0, 1, 1])
	if "split" in node:
		return layout_rect(node["split"]["before"], block) or layout_rect(
			node["split"]["after"], block
		)
	return None


def picker_context(rex, session, window):
	"""Resolve the window viewport and shell cwd without changing its focus."""
	columns, lines, cwd = 100, 30, str(Path.home())
	tiled = window["layers"][0]
	terminals = [b for b in tiled["blocks"] if b.get("creator_name") == "com.superlogical.terminal"]
	if not terminals:
		return columns, lines, cwd
	anchor = next(
		(b for b in terminals if b["block_id"] == window.get("focused_block_id")),
		terminals[0],
	)
	size = rex.run("block", "call", "-s", session, "-b", anchor["block_id"], "size")
	area = layout_rect(tiled["layout"], anchor["block_id"]) or [0, 0, 1, 1]
	columns, lines = size["columns"] / max(0.01, area[2]), size["rows"] / max(0.01, area[3])
	focused = next(
		(
			b["block_id"]
			for layer in window["layers"]
			for b in layer["blocks"]
			if b["block_id"] == window.get("focused_block_id")
			and b.get("creator_name") == "com.superlogical.terminal"
		),
		anchor["block_id"],
	)
	process = rex.run("block", "call", "-s", session, "-b", focused, "process")
	candidate = (process.get("foreground") or {}).get("cwd")
	if candidate and Path(candidate).is_dir():
		cwd = candidate
	return columns, lines, cwd


def picker_layout(session, client, fzf, cwd):
	"""Build the terminal shell specification for a new picker layer."""
	return {
		"block": {
			"flavor": "com.superlogical.terminal.shell",
			"label": LABEL,
			"options": {
				"shell": "none",
				"cwd": cwd,
				"exit": {"on_completion": False},
				"command": [
					sys.executable,
					str(HERE / "runtime.py"),
					"picker-ui",
					"--session",
					session,
					"--client",
					client,
					"--fzf",
					fzf,
				],
			},
		}
	}


def ready_snapshot(client, events=None):
	snapshot = request(client, {"command": "inspect"})
	stream = None
	if snapshot.get("connected"):
		return snapshot
	if events is None:
		events = queue.Queue()
		stream = Subscription(client, events)
		stream.thread.start()
	try:
		deadline = time.monotonic() + 15
		while not snapshot.get("connected"):
			remaining = deadline - time.monotonic()
			if remaining <= 0:
				raise RuntimeError("Timed out waiting for Agentodon's initial agent snapshot")
			try:
				snapshot = events.get(timeout=remaining)
			except queue.Empty as error:
				raise RuntimeError(
					"Timed out waiting for Agentodon's initial agent snapshot"
				) from error
		return snapshot
	finally:
		if stream:
			stream.close()


def open_picker(rex, session, client, block=None):
	if not session:
		raise RuntimeError("Open the picker inside a Rex session, or specify --session")
	fzf = fzf_executable()
	with lifecycle_lock(client):
		active, _ = boot_service(session, client)
		if not active.get("connected"):
			active = ready_snapshot(client)
		active = scope_snapshot(active, session)
		view = rex.api("session.view", session=session)
		window = window_for(view, block)
		if not window:
			raise RuntimeError("The picker target tab no longer exists")
		for layer in window["layers"]:
			for b in layer["blocks"]:
				if layer.get("kind") == "floating" and b.get("label") in PICKER_LABELS:
					registry = load_registry(client)
					registry["service_pid"] = active["pid"]
					registry.setdefault("pickers", {})[layer["layer_id"]] = {
						"session_id": session,
						"block_id": b["block_id"],
						"revision": view["revision"],
					}
					save_registry(client, registry)
					rex.api("session.raise_layer", session=session, layer_id=layer["layer_id"])
					rex.api("session.focus_block", session=session, block_id=b["block_id"])
					return {
						"layer_id": layer["layer_id"],
						"block_id": b["block_id"],
						"existing": True,
					}
		columns, lines, cwd = picker_context(rex, session, window)
		created = rex.api(
			"session.new_layer",
			session=session,
			window_id=window["window_id"],
			bounds=popup_bounds(len(active.get("agents", [])), columns, lines),
			focus=True,
			layout=picker_layout(session, client, fzf, cwd),
		)
		registry = load_registry(client)
		registry["service_pid"] = active["pid"]
		placed = rex.api("session.view", session=session)
		registry.setdefault("pickers", {})[created["layer_id"]] = {
			"session_id": session,
			"block_id": created["block_ids"][0],
			"revision": placed["revision"],
		}
		save_registry(client, registry)
		return {"layer_id": created["layer_id"], "block_id": created["block_ids"][0]}


def queue_picker(client, session, block=None):
	if not session:
		raise RuntimeError("Choose a Rex session for the picker")
	fzf_executable()
	argv = [
		sys.executable,
		str(HERE / "runtime.py"),
		"picker",
		"--session",
		session,
		"--client",
		client,
	]
	if block:
		argv += ["--block", block]
	with (state_root() / "picker.log").open("a") as output:
		worker = subprocess.Popen(
			argv,
			stdin=subprocess.DEVNULL,
			stdout=output,
			stderr=subprocess.STDOUT,
			start_new_session=True,
		)
	return {"queued": True, "pid": worker.pid}


def finish_picker(rex, session, client, layer, selected=None):
	with lifecycle_lock(client):
		registry = load_registry(client)
		entry = registry.get("pickers", {}).get(layer)
		if not entry or entry["session_id"] != session:
			return
		try:
			view = rex.api("session.view", session=session)
		except RuntimeError:
			view = {"windows": []}
		exists = any(
			candidate_layer["layer_id"] == layer
			and any(
				b["block_id"] == entry["block_id"] and b.get("label") in PICKER_LABELS
				for b in candidate_layer["blocks"]
			)
			for w in view["windows"]
			for candidate_layer in w["layers"]
		)
		if exists:
			rex.api("session.close_layer", session=session, layer_id=layer)
		registry["pickers"].pop(layer)
		save_registry(client, registry)
		if exists and selected:
			request(client, {"command": "focus", "session": session, "block": selected})


def run_picker(rex, session, client, fzf=None):
	if not sys.stdin.isatty() or not sys.stdout.isatty():
		raise RuntimeError("The picker needs a terminal; use agentodon picker")
	block = os.environ.get("REX_BLOCK")
	view = rex.api("session.view", session=session)
	layer = next(
		(
			candidate_layer["layer_id"]
			for w in view["windows"]
			for candidate_layer in w["layers"]
			if candidate_layer.get("kind") == "floating"
			and any(
				b["block_id"] == block and b.get("label") in PICKER_LABELS
				for b in candidate_layer["blocks"]
			)
		),
		None,
	)
	if not layer:
		raise RuntimeError("The picker terminal is no longer in its floating layer")
	selected, process = None, None
	events = queue.Queue()
	stream = Subscription(client, events)
	signals = {s: signal.getsignal(s) for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP)}

	def cancel(*_):
		raise KeyboardInterrupt

	for sig in signals:
		signal.signal(sig, cancel)
	try:
		stream.thread.start()
		with tempfile.TemporaryDirectory(
			prefix="agentodon-picker-", dir=os.environ.get("TMPDIR")
		) as tmp:
			cache = Cache(tmp)
			snapshot = ready_snapshot(client, events)
			cache.initialize(snapshot, client, session)
			active = initial_view(scope_snapshot(snapshot, session))
			env = {
				k: v
				for k, v in os.environ.items()
				if k not in {"FZF_DEFAULT_OPTS", "FZF_DEFAULT_OPTS_FILE", "FZF_DEFAULT_COMMAND"}
			}
			with (Path(tmp) / active).open() as source, tempfile.TemporaryFile(mode="w+") as output:
				process = subprocess.Popen(
					fzf_arguments(
						fzf or fzf_executable(), tmp, active, snapshot.get("connected", False)
					),
					stdin=source,
					stdout=output,
					env=env,
					text=True,
				)
				while process.poll() is None:
					try:
						snapshot = events.get(timeout=0.1)
						while not events.empty():
							snapshot = events.get_nowait()
						cache.update(snapshot)
					except queue.Empty:
						pass
				if process.returncode == 0:
					output.seek(0)
					line = output.read().strip("\n")
					selected = line.rsplit("\t", 1)[-1] if line else None
				elif process.returncode not in {1, 130}:
					raise RuntimeError(f"fzf exited with status {process.returncode}")
	except KeyboardInterrupt:
		pass
	finally:
		for sig in signals:
			signal.signal(sig, signal.SIG_IGN)
		if process and process.poll() is None:
			process.terminate()
			try:
				process.wait(timeout=2)
			except subprocess.TimeoutExpired:
				process.kill()
				process.wait()
		stream.close()
		for sig, handler in signals.items():
			signal.signal(sig, handler)
		argv = [
			sys.executable,
			str(HERE / "runtime.py"),
			"picker-finish",
			"--session",
			session,
			"--client",
			client,
			"--layer",
			layer,
		]
		if selected:
			argv += ["--block", selected]
		with (state_root() / "picker.log").open("a") as output:
			subprocess.Popen(
				argv,
				stdin=subprocess.DEVNULL,
				stdout=output,
				stderr=subprocess.STDOUT,
				start_new_session=True,
			)
