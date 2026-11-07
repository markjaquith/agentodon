import json
from pathlib import Path
import stat
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from agentodon.history import History
from agentodon.model import Model


class HistoryTests(unittest.TestCase):
	def setUp(self):
		self.directory = tempfile.TemporaryDirectory()
		self.addCleanup(self.directory.cleanup)
		with patch("agentodon.history.state_root", return_value=Path(self.directory.name)):
			self.history = History("test-client")
		self.model = Model("session-1")

	def write_history(self, value):
		self.history.path.parent.mkdir(parents=True, exist_ok=True)
		self.history.path.write_bytes(value)

	def test_missing_history_is_silent(self):
		before = self.model.tracking()
		with self.assertNoLogs("agentodon.history"):
			self.history.load(self.model)
		self.assertEqual(self.model.tracking(), before)
		self.assertIsNone(self.history.last)

	def test_invalid_history_warns_and_can_be_replaced(self):
		for value in (b"{", b"\xff", b"[]", b'{"version": 1}', b"null"):
			with self.subTest(value=value):
				self.history.last = None
				self.write_history(value)
				before = self.model.tracking()
				with self.assertLogs("agentodon.history", level="WARNING") as logs:
					self.history.load(self.model)
				self.assertIn(str(self.history.path), logs.output[0])
				self.assertIn("Unable to load", logs.output[0])
				self.assertEqual(self.model.tracking(), before)
				self.assertIsNone(self.history.last)
				self.history.save(self.model)
				self.assertEqual(json.loads(self.history.path.read_text()), before)

	def test_malformed_nested_states_leave_model_unchanged(self):
		agent = {
			"session_id": "session-1",
			"block_id": "agent-1",
			"process": "opencode",
			"reported": "idle",
			"state": "done",
			"unviewed": True,
			"sequence": 2,
		}
		tracking = {
			"version": 1,
			"sequence": 2,
			"focus_session": "session-1",
			"agents": [agent],
		}
		self.model.restore_tracking(tracking)
		self.history.save(self.model)
		before = self.model.tracking()
		last = self.history.last
		for field in ("reported", "state"):
			for value in ([], {}):
				with self.subTest(field=field, value=value):
					malformed = {**agent, "block_id": "agent-2", field: value}
					self.write_history(
						json.dumps({**tracking, "agents": [agent, malformed]}).encode()
					)
					with self.assertLogs("agentodon.history", level="WARNING") as logs:
						self.history.load(self.model)
					self.assertIn("Unable to load", logs.output[0])
					self.assertIn(str(self.history.path), logs.output[0])
					self.assertIn("unhashable type", logs.output[0])
					self.assertEqual(self.model.tracking(), before)
					self.assertEqual(self.history.last, last)

	def test_read_failures_warn(self):
		for error in (PermissionError("access denied"), OSError("read failed")):
			with self.subTest(error=error):
				with patch.object(Path, "read_text", side_effect=error):
					with self.assertLogs("agentodon.history", level="WARNING") as logs:
						self.history.load(self.model)
				self.assertIn(str(error), logs.output[0])
				self.assertIn(str(self.history.path), logs.output[0])
				self.assertIsNone(self.history.last)

	def test_save_round_trip_and_unchanged_save(self):
		self.model.sequence = 7
		self.history.save(self.model)
		value = json.dumps(self.model.tracking(), sort_keys=True)
		self.assertEqual(self.history.path.read_text(), value + "\n")
		self.assertEqual(stat.S_IMODE(self.history.path.stat().st_mode), 0o600)
		self.assertFalse(self.history.path.with_suffix(".tmp").exists())
		restored = Model("session-1")
		self.history.load(restored)
		self.assertEqual(restored.tracking(), self.model.tracking())
		self.assertEqual(self.history.last, value)
		with patch.object(Path, "mkdir") as mkdir, patch.object(Path, "write_text") as write:
			self.history.save(restored)
		mkdir.assert_not_called()
		write.assert_not_called()

	def test_write_failures_preserve_checkpoint_and_retry(self):
		for operation in ("mkdir", "write_text", "chmod", "replace"):
			with self.subTest(operation=operation):
				self.history.save(self.model)
				previous = self.history.path.read_text()
				last = self.history.last
				self.model.sequence += 1
				with patch.object(Path, operation, side_effect=PermissionError("access denied")):
					with self.assertLogs("agentodon.history", level="WARNING") as logs:
						self.history.save(self.model)
				self.assertIn("Unable to save", logs.output[0])
				self.assertIn(str(self.history.path), logs.output[0])
				self.assertIn("access denied", logs.output[0])
				self.assertEqual(self.history.last, last)
				self.assertEqual(self.history.path.read_text(), previous)
				self.history.save(self.model)
				self.assertEqual(json.loads(self.history.path.read_text()), self.model.tracking())
				self.assertEqual(
					self.history.last, json.dumps(self.model.tracking(), sort_keys=True)
				)

	def test_initial_write_failure_can_be_retried(self):
		with patch.object(Path, "write_text", side_effect=OSError("disk full")):
			with self.assertLogs("agentodon.history", level="WARNING"):
				self.history.save(self.model)
		self.assertIsNone(self.history.last)
		self.assertFalse(self.history.path.exists())
		self.history.save(self.model)
		self.assertEqual(json.loads(self.history.path.read_text()), self.model.tracking())


if __name__ == "__main__":
	unittest.main()
