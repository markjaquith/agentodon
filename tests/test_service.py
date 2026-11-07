from pathlib import Path
import os
import queue
import signal
import sys
import tempfile
import threading
import unittest
from unittest.mock import Mock, patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from agentodon.control import request, socket_path
from agentodon.model import Agent
from agentodon.service import Service
from agentodon.shared import SnapshotModel, Subscription
from agentodon.ui import App


class ServiceTests(unittest.TestCase):
	def test_sidebar_only_subscribes_and_forwards_commands(self):
		rex = Mock()
		with (
			patch("agentodon.ui.Subscription") as subscription,
			patch("agentodon.ui.request") as send,
		):
			app = App(rex, "session", "client")
			self.assertIsInstance(app.model, SnapshotModel)
			subscription.assert_called_once_with("client", app.events)
			self.assertFalse(hasattr(app, "server"))
			self.assertFalse(hasattr(app, "history"))
			agent = Agent("session", "window", "block", "Project", "Tab", "pi", "done")
			app.focus(agent)
			send.assert_called_once_with(
				"client", {"command": "focus", "session": "session", "block": "block"}
			)
			rex.focus.assert_not_called()

	def test_service_streams_snapshots_handles_errors_and_shuts_down_without_a_terminal(self):
		class Feed:
			def __init__(self, rex, events):
				self.thread = threading.Thread(target=lambda: events.put({"type": "ready"}))

			def close(self):
				self.thread.join(timeout=2)

		client = "service-test-" + uuid.uuid4().hex
		events, failures = queue.Queue(), queue.Queue()
		signals = {sig: signal.getsignal(sig) for sig in (signal.SIGTERM, signal.SIGINT)}
		with (
			tempfile.TemporaryDirectory() as tmp,
			patch.dict(os.environ, {"XDG_STATE_HOME": tmp}),
			patch("agentodon.service.Stream", Feed),
		):
			service = Service(Mock(), "session", client, attach_session=False)
			view = Subscription(client, events)

			def use_service():
				try:
					view.thread.start()
					while not events.get(timeout=3).get("connected"):
						pass
					self.assertEqual(
						request(client, {"command": "inspect"})["session_visibility"], {}
					)
					with self.assertRaisesRegex(RuntimeError, "Unknown sidebar command"):
						request(client, {"command": "not-a-command"})
					self.assertEqual(
						request(client, {"command": "next", "session": "session"}),
						{"block_id": None},
					)
					attached = request(client, {"command": "attach", "session": "other"})
					self.assertEqual(attached["session_visibility"], {"other": True})
					self.assertEqual(
						request(client, {"command": "hide", "session": "other"}), {"visible": False}
					)
				except Exception as error:
					failures.put(error)
				finally:
					try:
						request(client, {"command": "quit"})
					except (RuntimeError, OSError) as error:
						failures.put(error)
						service.stopped = True
					view.close()

			worker = threading.Thread(target=use_service)
			worker.start()
			try:
				service.run()
			finally:
				worker.join(timeout=5)
			self.assertFalse(worker.is_alive())
			if not failures.empty():
				raise failures.get_nowait()
			self.assertFalse(socket_path(client).exists())
			for sig, handler in signals.items():
				self.assertEqual(signal.getsignal(sig), handler)
