"""One service per Rex app, independently opted-in session layout controllers."""

from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

from .control import request, socket_path, state_root

HERE = Path(__file__).resolve().parent
LABELS = {"Sidebar", "Sidebar slot", "Agents sidebar", "Agents"}


def pointer_helper():
	if sys.platform != "darwin":
		raise RuntimeError("Agentodon currently supports Rex on macOS")
	source = HERE / "pointer-state.c"
	digest = hashlib.sha256(source.read_bytes()).hexdigest()[:16]
	cache = (
		Path(os.environ.get("XDG_CACHE_HOME", str(Path.home() / ".cache"))) / "agentodon" / digest
	)
	cache.mkdir(parents=True, exist_ok=True)
	target = cache / "pointer-state"
	if not target.exists():
		result = subprocess.run(
			[
				"clang",
				"-Wall",
				"-Wextra",
				"-Werror",
				"-framework",
				"ApplicationServices",
				str(source),
				"-o",
				str(target),
			],
			capture_output=True,
			text=True,
			timeout=60,
		)
		if result.returncode:
			raise RuntimeError("Cannot build mouse-state helper: " + result.stderr.strip())
	return target


def controller_alive(pid, session):
	if not pid:
		return False
	command = subprocess.run(
		["ps", "-p", str(pid), "-o", "command="], capture_output=True, text=True
	).stdout
	return str(HERE / "layout.lua") in command and session in command


def stop_process(pid, session):
	if controller_alive(pid, session):
		os.kill(pid, signal.SIGTERM)
		deadline = time.monotonic() + 5
		while controller_alive(pid, session) and time.monotonic() < deadline:
			time.sleep(0.025)
		if controller_alive(pid, session):
			raise RuntimeError("Layout controller did not stop")


def registry_path(client):
	return state_root() / (client.replace(":", "-") + ".json")


def load_registry(client):
	path = registry_path(client)
	if not path.exists():
		return {"client_id": client, "sessions": {}}
	value = json.loads(path.read_text())
	if "sessions" not in value:
		value = {
			"client_id": client,
			"service_pid": value.get("service_pid"),
			"sessions": {
				value["session_id"]: {
					"sidebar": value.get("sidebar"),
					"layout_pid": value.get("layout_pid"),
				}
			},
		}
	return value


def save_registry(client, value):
	path = registry_path(client)
	temporary = path.with_suffix(".tmp")
	temporary.write_text(json.dumps(value, indent=2) + "\n")
	temporary.chmod(0o600)
	temporary.replace(path)


@contextmanager
def lifecycle_lock(client):
	with registry_path(client).with_suffix(".lock").open("a") as lock:
		fcntl.flock(lock, fcntl.LOCK_EX)
		yield


def inspect(client):
	try:
		return request(client, {"command": "inspect"})
	except (OSError, RuntimeError):
		return None


def prune_pickers(client, views):
	# Block/window closure may kill the popup before its Python finally runs.
	# Use already-streamed layouts, never poll Rex. Don't wait on a launcher
	# holding this lock while waiting for a service command response.
	with registry_path(client).with_suffix(".lock").open("a") as lock:
		try:
			fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
		except BlockingIOError:
			return False
		registry = load_registry(client)
		changed, pending = False, False
		for layer, picker in list(registry.get("pickers", {}).items()):
			view = views.get(picker["session_id"])
			if view and view.get("revision", -1) < picker.get("revision", 0):
				pending = True
				continue
			present = view and any(
				b["block_id"] == picker["block_id"]
				for w in view.get("windows", [])
				for layer in w["layers"]
				for b in layer["blocks"]
			)
			if not present:
				registry["pickers"].pop(layer)
				changed = True
		if changed:
			save_registry(client, registry)
		return not pending


def boot_service(session, client):
	active = inspect(client)
	if active:
		return active, None
	with (state_root() / "service.log").open("w") as output:
		service = subprocess.Popen(
			[
				sys.executable,
				str(HERE / "runtime.py"),
				"serve",
				"--session",
				session,
				"--client",
				client,
				"--no-attach",
			],
			stdin=subprocess.DEVNULL,
			stdout=output,
			stderr=subprocess.STDOUT,
			start_new_session=True,
		)
	try:
		deadline = time.monotonic() + 15
		while time.monotonic() < deadline:
			active = inspect(client)
			if active:
				return active, service
			if service.poll() is not None:
				raise RuntimeError("Agentodon service exited; inspect agentodon/service.log")
			time.sleep(0.05)
		raise RuntimeError("Agentodon service did not start")
	except BaseException:
		if service.poll() is None:
			service.terminate()
			service.wait(timeout=5)
		raise


def start(rex, session, client, replace=None, width=None):
	with lifecycle_lock(client):
		return attach(rex, session, client, replace, width)


def toggle(rex, client, session=None):
	# Serialize rapid key presses with startup, stop, and shutdown.
	with lifecycle_lock(client):
		active = inspect(client)
		if session is None:
			attached = (active or {}).get("session_visibility", {})
			if len(attached) != 1:
				raise RuntimeError("Run inside the desired Rex window, or specify --session")
			session = next(iter(attached))
		registry = load_registry(client)
		entry = registry["sessions"].get(session, {})
		if (
			active
			and session in active.get("session_visibility", {})
			and controller_alive(entry.get("layout_pid"), session)
		):
			return request(client, {"command": "toggle", "session": session})
		attach(rex, session, client, None, None)
		return request(client, {"command": "show", "session": session})


def queue_toggle(client, session):
	if not session:
		raise RuntimeError("Choose the Rex session to toggle")
	# Never wait for layout RPCs inside a Rex key action. Resolve the app caller
	# first, then let a detached worker start/attach after the action returns.
	with (state_root() / "toggle.log").open("a") as output:
		worker = subprocess.Popen(
			[
				sys.executable,
				str(HERE / "runtime.py"),
				"toggle",
				"--session",
				session,
				"--client",
				client,
			],
			stdin=subprocess.DEVNULL,
			stdout=output,
			stderr=subprocess.STDOUT,
			start_new_session=True,
		)
	return {"queued": True, "pid": worker.pid}


def attach(rex, session, client, replace, width):
	view = rex.api("session.view", session=session)
	if not view.get("windows"):
		raise RuntimeError("Open a work tab in this session first")
	if width is not None and not 0 < width < 1:
		raise RuntimeError("--width must be a fraction between zero and one")
	if replace and not any(
		b["block_id"] == replace and b.get("label") in LABELS
		for w in view["windows"]
		for layer in w["layers"]
		for b in layer["blocks"]
	):
		raise RuntimeError("--replace must name an existing sidebar, not a work pane")
	registry = load_registry(client)
	previous = registry["sessions"].get(session, {})
	active = inspect(client)
	if (
		active
		and session in active.get("session_visibility", {})
		and controller_alive(previous.get("layout_pid"), session)
	):
		panels = [
			b["block_id"]
			for w in view["windows"]
			for layer in w["layers"]
			for b in layer["blocks"]
			if b.get("label") == "Agents"
		]
		return {
			**previous,
			"sidebar": panels[0] if panels else None,
			"session_id": session,
			"service_pid": active["pid"],
		}
	directory = state_root() / session.replace(":", "-")
	directory.mkdir(mode=0o700, parents=True, exist_ok=True)
	state = directory / "width.json"
	if width is not None or not state.exists():
		state.write_text(json.dumps({"ratio": width if width is not None else 0.2}) + "\n")
	helper = pointer_helper()
	service = controller = None
	previous_panels = {
		b["block_id"]
		for w in view["windows"]
		for layer in w["layers"]
		for b in layer["blocks"]
		if b.get("label") in LABELS
	}
	was_attached = active and session in active.get("session_visibility", {})
	try:
		if not active:
			active, service = boot_service(session, client)
		request(client, {"command": "attach", "session": session})
		stop_process(previous.get("layout_pid"), session)
		if replace:
			rex.api("block.close", session=session, block_id=replace)
		with (directory / "layout.log").open("w") as output:
			controller = subprocess.Popen(
				[
					rex.path,
					"do",
					"-s",
					session,
					str(HERE / "layout.lua"),
					f"log={directory / 'layout.jsonl'}",
					f"state={state}",
					f"pointer={helper}",
					f"client={client}",
					f"python={sys.executable}",
					f"main={HERE / 'runtime.py'}",
					"--fail-fast",
				],
				stdin=subprocess.DEVNULL,
				stdout=output,
				stderr=subprocess.STDOUT,
				start_new_session=True,
			)
		deadline = time.monotonic() + 15
		sidebar = None
		while time.monotonic() < deadline:
			if controller.poll() is not None:
				raise RuntimeError((directory / "layout.log").read_text())
			current = rex.api("session.view", session=session)
			panels = [
				b["block_id"]
				for w in current["windows"]
				for layer in w["layers"]
				for b in layer["blocks"]
				if b.get("label") == "Agents"
			]
			visible = request(client, {"command": "inspect", "session": session})["visible"]
			if not visible or len(panels) == len(current["windows"]):
				sidebar = panels[0] if panels else None
				break
			time.sleep(0.05)
		else:
			raise RuntimeError("Agents views did not become ready")
		result = {"sidebar": sidebar, "layout_pid": controller.pid}
		registry["service_pid"] = active["pid"]
		registry["sessions"][session] = result
		save_registry(client, registry)
		return {**result, "session_id": session, "client_id": client, "service_pid": active["pid"]}
	except BaseException:
		if controller and controller.poll() is None:
			controller.terminate()
			controller.wait(timeout=5)
		try:
			current = rex.api("session.view", session=session)
			for window in current["windows"]:
				for layer in window["layers"]:
					for block in layer["blocks"]:
						if (
							block.get("label") == "Agents"
							and block["block_id"] not in previous_panels
						):
							rex.api("block.close", session=session, block_id=block["block_id"])
		except RuntimeError:
			pass
		if not was_attached:
			try:
				request(client, {"command": "detach", "session": session})
			except (OSError, RuntimeError):
				pass
		if service and service.poll() is None:
			service.terminate()
			service.wait(timeout=5)
		raise


def detach(rex, client, registry, session):
	entry = registry["sessions"].get(session)
	if not entry:
		return
	stop_process(entry.get("layout_pid"), session)
	try:
		request(client, {"command": "detach", "session": session})
	except (OSError, RuntimeError):
		pass
	try:
		view = rex.api("session.view", session=session)
	except RuntimeError:
		view = {"windows": []}
	for w in view["windows"]:
		for layer in w["layers"]:
			for block in layer["blocks"]:
				if block.get("label") in LABELS:
					rex.api("block.close", session=session, block_id=block["block_id"])
	registry["sessions"].pop(session)
	save_registry(client, registry)


def stop(rex, client, session=None):
	with lifecycle_lock(client):
		registry = load_registry(client)
		if session is None:
			if not registry["sessions"]:
				return
			if len(registry["sessions"]) != 1:
				raise RuntimeError("Run stop inside the desired Rex window, or specify --session")
			session = next(iter(registry["sessions"]))
		detach(rex, client, registry, session)
		return {"session_id": session, "attached": False}


def shutdown(rex, client):
	with lifecycle_lock(client):
		registry = load_registry(client)
		for layer, picker in registry.get("pickers", {}).items():
			try:
				rex.api("session.close_layer", session=picker["session_id"], layer_id=layer)
			except RuntimeError:
				pass
		registry["pickers"] = {}
		save_registry(client, registry)
		for session in list(registry["sessions"]):
			detach(rex, client, registry, session)
		if inspect(client):
			request(client, {"command": "quit"})
			deadline = time.monotonic() + 5
			while socket_path(client).exists() and time.monotonic() < deadline:
				time.sleep(0.05)
			if socket_path(client).exists():
				raise RuntimeError("Agents service did not stop")
		registry_path(client).unlink(missing_ok=True)
