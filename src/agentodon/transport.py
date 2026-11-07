"""Rex discovery, event transport, and explicit pane targeting."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import threading
import tempfile


def executable():
	for path in [
		os.environ.get("AGENTODON_REX"),
		os.environ.get("REX_AGENTS_REX"),
		str(Path(os.environ.get("REX_BIN_DIR", "/nonexistent")) / "rex"),
		shutil.which("rex"),
		str(
			Path.home()
			/ "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"
		),
	]:
		if path and os.access(path, os.X_OK):
			return path
	raise RuntimeError("Rex CLI not found")


class Rex:
	def __init__(self):
		self.path = executable()

	def run(self, *args):
		result = subprocess.run([self.path, *args], capture_output=True, text=True, timeout=15)
		if result.returncode:
			raise RuntimeError(result.stderr.strip() or "Rex request failed")
		return json.loads(result.stdout) if result.stdout.strip() else None

	def api(self, method, session=None, **args):
		options = ["api", "call"]
		if session:
			options += ["-s", session]
		return self.run(*options, method, json.dumps(args))

	def client(self, target=None):
		clients = self.run("client", "ls", "--json")["clients"]
		apps = [c for c in clients if c.get("info", {}).get("kind") == "app"]
		if target:
			# CLI-invoked Lua actions carry the CLI caller's ID, not the app's.
			caller = next((c for c in clients if c["client_id"] == target), None)
			if not caller or caller.get("info", {}).get("kind") not in {"cli", "agent"}:
				apps = [
					c
					for c in apps
					if c["client_id"] == target or c.get("info", {}).get("label") == target
				]
		if len(apps) != 1:
			raise RuntimeError("Choose a unique Rex app with --client")
		return apps[0]["client_id"]

	def focus(self, agent, client):
		# session.select controls the actual app tab; server focus alone doesn't.
		self.run(
			"-C",
			client,
			"do",
			"session.select",
			f"session_id={agent.session_id}",
			f"window_id={agent.window_id}",
			"--json",
		)
		self.api("session.focus_block", session=agent.session_id, block_id=agent.block_id)


class Stream:
	def __init__(self, rex, events):
		self.rex = rex
		self.events = events
		self.stopped = threading.Event()
		self.process = None
		self.thread = threading.Thread(target=self.run, daemon=True)

	def run(self):
		delay = 0.5
		while not self.stopped.is_set():
			error = ""
			try:
				with tempfile.TemporaryFile() as errors:
					self.process = subprocess.Popen(
						[self.rex.path, "do", str(Path(__file__).with_name("stream.lua")), "--all"],
						stdout=subprocess.PIPE,
						stderr=errors,
						text=True,
						bufsize=1,
					)
					for line in self.process.stdout:
						if self.stopped.is_set():
							break
						try:
							event = json.loads(line)
						except ValueError:
							continue
						self.events.put(event)
						if event.get("type") == "ready":
							delay = 0.5
					self.process.wait()
					if self.process.returncode:
						errors.seek(max(0, errors.tell() - 4096))
						error = errors.read().decode(errors="replace").strip()
			except (OSError, subprocess.SubprocessError) as failure:
				error = str(failure)
			self.events.put({"type": "disconnected", "error": error})
			if self.stopped.wait(delay):
				break
			delay = min(delay * 2, 5)

	def close(self):
		self.stopped.set()
		if self.process and self.process.poll() is None:
			self.process.terminate()
			try:
				self.process.wait(timeout=3)
			except subprocess.TimeoutExpired:
				self.process.kill()
		self.thread.join(timeout=3)
