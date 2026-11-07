"""One Rex event feed/model, streamed to independent per-tab terminal views."""

import json
import os
import queue
import socket
import threading

from .control import socket_path
from .model import Agent, scope_snapshot


class SnapshotModel:
	def __init__(self, session=None):
		self.session = session
		self.connected = False
		self.selected = None
		self.agents = []

	def entries(self):
		return self.agents

	def apply(self, snapshot):
		snapshot = scope_snapshot(snapshot, self.session)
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
