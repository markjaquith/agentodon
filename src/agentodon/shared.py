"""One Rex event feed/model, streamed to independent per-tab terminal views."""

import json
import os
import queue
import signal
import socket
import threading

from .control import socket_path
from .model import Agent


class SnapshotModel:
	def __init__(self):
		self.connected = False
		self.selected = None
		self.agents = []

	def entries(self):
		return self.agents

	def apply(self, snapshot):
		self.connected = snapshot.get("connected", False)
		self.selected = snapshot.get("selected")
		self.agents = [Agent(**agent) for agent in snapshot.get("agents", [])]


class Subscription:
	def __init__(self, client, events):
		self.client, self.events = client, events
		self.stopped = threading.Event()
		self.connection = None
		self.thread = threading.Thread(target=self.run, daemon=True)

	def run(self):
		while not self.stopped.is_set():
			try:
				with socket.socket(socket.AF_UNIX) as connection:
					self.connection = connection
					connection.connect(str(socket_path(self.client)))
					connection.sendall(b'{"command":"subscribe"}\n')
					with connection.makefile("rb") as reader:
						for line in reader:
							if self.stopped.is_set():
								return
							self.events.put(json.loads(line))
				self.events.put({"connected": False})
			except (OSError, ValueError):
				self.events.put({"connected": False})
			if self.stopped.wait(0.5):
				return

	def close(self):
		self.stopped.set()
		if self.connection:
			try:
				self.connection.shutdown(socket.SHUT_RDWR)
			except OSError:
				pass
		self.thread.join(timeout=2)


def serve(app):
	"""Reuse command dispatch, but keep ownership outside any terminal pane."""
	signals = {s: signal.getsignal(s) for s in (signal.SIGTERM, signal.SIGINT)}
	for sig in signals:
		signal.signal(sig, lambda *_: setattr(app, "stopped", True))
	app.stream.thread.start()
	app.server.thread.start()
	pending_prune = False
	try:
		while not app.stopped:
			dirty = False
			try:
				event = app.events.get(timeout=0.05)
				app.model.apply(event)
				pending_prune |= event.get("type") in {"session", "session_removed", "ready"}
				dirty = True
			except queue.Empty:
				pass
			while not app.commands.empty():
				command, response = app.commands.get_nowait()
				try:
					response.put({"ok": True, "result": app.command(command)})
				except (RuntimeError, OSError, ValueError) as error:
					response.put({"ok": False, "error": str(error)})
				dirty = True
			if dirty:
				if app.model.connected and not app.model.hydrating:
					app.history.save(app.model)
				app.server.publish(app.command({"command": "inspect"}))
			if pending_prune and app.model.connected and not app.model.hydrating:
				from .launcher import prune_pickers

				pending_prune = not prune_pickers(app.client, app.model.sessions)
	finally:
		app.stream.close()
		app.server.close()
		for sig, handler in signals.items():
			signal.signal(sig, handler)


def watch_visibility(client, session=None):
	"""Push only visibility changes to Lua; exit if its owning process exits."""
	parent = os.getppid()
	events = queue.Queue()
	stream = Subscription(client, events)
	stream.thread.start()
	previous = None
	try:
		while os.getppid() == parent:
			try:
				snapshot = events.get(timeout=0.5)
			except queue.Empty:
				continue
			visible = (
				snapshot.get("session_visibility", {}).get(session, False)
				if session
				else snapshot.get("visible")
			)
			if isinstance(visible, bool) and visible != previous:
				print(json.dumps({"visible": visible}), flush=True)
				previous = visible
	finally:
		stream.close()
