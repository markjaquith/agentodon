from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from agentodon.model import Model, palette
from agentodon.picker import Cache, rows
from agentodon.service import Service
from agentodon.shared import SnapshotModel
from agentodon.ui import render


def add_session(model, sid, tabs):
	model.apply(
		{
			"type": "session",
			"view": {
				"session_id": sid,
				"label": "Repeated session " + sid,
				"active_window_id": tabs[0][0],
				"windows": [
					{
						"window_id": wid,
						"label": title,
						"focused_block_id": blocks[0][0],
						"layers": [
							{"blocks": [{"block_id": bid, "label": label} for bid, label in blocks]}
						],
					}
					for wid, title, blocks in tabs
				],
			},
		}
	)
	for _, _, blocks in tabs:
		for bid, _ in blocks:
			model.apply(
				{
					"type": "block",
					"session_id": sid,
					"block_id": bid,
					"info": {
						"process": {"foreground": {"name": "pi"}},
						"status": {"records": [{"app": "pi", "state": "working"}]},
					},
				}
			)


class SessionScopeTests(unittest.TestCase):
	def setUp(self):
		self.model = Model("a")
		add_session(
			self.model,
			"a",
			[("t1", "Fix tests", [("a1", "shell")]), ("t2", "Update docs", [("a2", "shell")])],
		)
		add_session(self.model, "b", [("t3", "Other window", [("b1", "shell")])])
		self.model.apply({"type": "ready"})

	def service(self):
		service = object.__new__(Service)
		service.model, service.rex = self.model, Mock()
		service.session, service.client = "a", "app"
		service.visibilities = {}
		return service

	def test_local_navigation_wraps_without_entering_another_session(self):
		self.assertEqual(self.model.navigate(1, "a2", "a").block_id, "a1")
		self.assertEqual(self.model.navigate(-1, "a1", "a").block_id, "a2")
		self.assertIsNone(self.model.navigate(1, session="empty"))
		# Focus in a different native window must not move the local starting point.
		self.model.view_agent("b", "b1")
		self.assertEqual(self.model.navigate(1, session="a").block_id, "a2")

	def test_service_filters_inspect_resolve_and_focus(self):
		service = self.service()
		self.assertEqual(
			[
				a["block_id"]
				for a in service.command({"command": "inspect", "session": "a"})["agents"]
			],
			["a1", "a2"],
		)
		self.assertEqual(
			service.command({"command": "resolve-next", "session": "a", "block": "a2"})["block_id"],
			"a1",
		)
		self.assertEqual(
			service.command({"command": "next", "session": "a", "block": "a2"}), {"block_id": "a1"}
		)
		service.rex.focus.assert_called_once()
		service.rex.focus.reset_mock()
		with self.assertRaisesRegex(RuntimeError, "no longer exists"):
			service.command({"command": "focus", "session": "a", "block": "b1"})
		service.rex.focus.assert_not_called()

	def test_navigation_requires_a_session_instead_of_falling_back_to_global(self):
		for command in ("next", "previous", "resolve-next", "resolve-previous", "focus"):
			with self.subTest(command=command), self.assertRaisesRegex(RuntimeError, "--session"):
				self.service().command({"command": command})

	def test_sidebar_filters_every_streamed_snapshot_and_keeps_local_selection(self):
		self.model.view_agent("b", "b1")
		view = SnapshotModel("a")
		view.apply(self.model.snapshot())
		self.assertEqual([a.block_id for a in view.entries()], ["a1", "a2"])
		self.assertEqual(view.selected, "a1")
		frame, hits = render(view, 60, 12, 0, palette())
		self.assertIn("Fix tests", frame)
		self.assertNotIn("Repeated session", frame)
		self.assertNotIn("Other window", frame)
		self.assertEqual({a.session_id for a in hits.values()}, {"a"})

	def test_picker_filters_initial_streamed_and_manual_refresh_data(self):
		data = self.model.snapshot()
		data["agents"][-1]["state"] = "blocked"
		with tempfile.TemporaryDirectory() as tmp:
			cache = Cache(tmp)
			cache.initialize(data, "app", "a")
			self.assertEqual(cache.read("meta")["active"], "working")
			self.assertEqual(
				[a["block_id"] for a in cache.read("snapshot")["agents"]], ["a1", "a2"]
			)
			cache.update(data, force=True)
			self.assertNotIn("b1", (Path(tmp) / "all").read_text())
			with patch("agentodon.picker.request", return_value=data) as fetch:
				cache.action("refresh")
				fetch.assert_called_once_with("app", {"command": "inspect", "session": "a"})
			self.assertNotIn("Other window", (Path(tmp) / "all").read_text())

	def test_labels_use_tab_names_and_agent_type_not_session_names(self):
		text = rows(self.model.snapshot("a"), "all")
		self.assertIn("Fix tests", text)
		self.assertIn("pi", text)
		self.assertNotIn("Repeated session", text)

	def test_agents_sharing_a_tab_use_pane_labels(self):
		model = Model("a")
		add_session(model, "a", [("t1", "Feature", [("a1", "Backend"), ("a2", "Frontend")])])
		self.assertEqual(
			[a.title for a in model.entries()], ["Feature · Backend", "Feature · Frontend"]
		)

	def test_unnamed_or_duplicate_panes_have_distinct_stable_names(self):
		for labels in (("shell", "shell"), ("Worker", "Worker")):
			with self.subTest(labels=labels):
				model = Model("a")
				add_session(model, "a", [("t1", "Feature", [("a1", labels[0]), ("a2", labels[1])])])
				titles = [a.title for a in model.entries()]
				self.assertEqual(len(set(titles)), 2)
				self.assertEqual(titles, [a.title for a in model.entries()])
