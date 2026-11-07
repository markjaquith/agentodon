"""Own the shared agent model, commands, and Rex event feed outside any pane."""

from dataclasses import asdict
import os
import queue
import signal

from .control import Server
from .history import History
from .launcher import load_registry, prune_pickers
from .model import Model
from .transport import Stream
from .visibility import Visibility


class Service:
	def __init__(self, rex, session, client, attach_session=True):
		self.rex, self.session, self.client = rex, session, client
		self.model = Model(session)
		self.events, self.commands = queue.Queue(), queue.Queue()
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

	def focus(self, agent):
		if agent:
			self.rex.focus(agent, self.client)
			self.model.view_agent(agent.session_id, agent.block_id)

	def command(self, command):
		kind = command.get("command")
		session = command.get("session")
		if kind == "attach":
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
				**self.model.snapshot(session),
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
			self.require_session(session)
			agent = self.model.navigate(1 if kind == "next" else -1, command.get("block"), session)
			self.focus(agent)
			return {"block_id": agent.block_id if agent else None}
		if kind in {"resolve-next", "resolve-previous"}:
			self.require_session(session)
			agent = self.model.navigate(
				1 if kind == "resolve-next" else -1, command.get("block"), session
			)
			return asdict(agent) if agent else None
		if kind == "focus":
			self.require_session(session)
			agent = next(
				(a for a in self.model.entries(session) if a.block_id == command.get("block")), None
			)
			if not agent:
				raise RuntimeError("Agent no longer exists")
			self.focus(agent)
			return {"block_id": agent.block_id}
		if kind == "quit":
			self.stopped = True
			return None
		raise RuntimeError("Unknown sidebar command")

	@staticmethod
	def require_session(session):
		if not isinstance(session, str) or not session:
			raise RuntimeError("Run inside the desired Rex session, or specify --session")

	def run(self):
		signals = {s: signal.getsignal(s) for s in (signal.SIGTERM, signal.SIGINT)}
		for sig in signals:
			signal.signal(sig, lambda *_: setattr(self, "stopped", True))
		pending_prune = False
		try:
			self.stream.thread.start()
			self.server.thread.start()
			while not self.stopped:
				dirty = False
				try:
					event = self.events.get(timeout=0.05)
					self.model.apply(event)
					pending_prune |= event.get("type") in {"session", "session_removed", "ready"}
					dirty = True
				except queue.Empty:
					pass
				while not self.commands.empty():
					command, response = self.commands.get_nowait()
					try:
						response.put({"ok": True, "result": self.command(command)})
					except (RuntimeError, OSError, ValueError) as error:
						response.put({"ok": False, "error": str(error)})
					dirty = True
				if dirty:
					if self.model.connected and not self.model.hydrating:
						self.history.save(self.model)
					self.server.publish(self.command({"command": "inspect"}))
				if pending_prune and self.model.connected and not self.model.hydrating:
					pending_prune = not prune_pickers(self.client, self.model.sessions)
		finally:
			self.stream.close()
			self.server.close()
			for sig, handler in signals.items():
				signal.signal(sig, handler)
