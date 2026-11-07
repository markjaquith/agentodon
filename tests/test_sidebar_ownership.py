from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from agentodon.launcher import attach, detach, sidebar_blocks
from agentodon.picker import LABEL, picker_layout


def view():
	return {
		"windows": [
			{
				"layers": [
					{
						"kind": "tiled",
						"blocks": [
							{"block_id": "sidebar", "label": "Agents"},
							{"block_id": "work", "label": "shell"},
						],
					},
					{"kind": "floating", "blocks": [{"block_id": "picker", "label": "Agents"}]},
				]
			}
		]
	}


class SidebarOwnershipTests(unittest.TestCase):
	def test_picker_is_titled_agents_but_not_identified_as_a_sidebar(self):
		self.assertEqual(LABEL, "Agents")
		self.assertEqual(picker_layout("s", "c", "fzf", "/cwd")["block"]["label"], "Agents")
		self.assertEqual([b["block_id"] for b in sidebar_blocks(view())], ["sidebar"])

	def test_detaching_sidebar_does_not_close_picker_with_same_title(self):
		rex = Mock()
		rex.api.return_value = view()
		registry = {"sessions": {"s": {"layout_pid": 123}}}
		with (
			patch("agentodon.launcher.stop_process"),
			patch("agentodon.launcher.request"),
			patch("agentodon.launcher.save_registry"),
		):
			detach(rex, "client", registry, "s")
		self.assertEqual(
			[
				call.kwargs["block_id"]
				for call in rex.api.call_args_list
				if call.args[0] == "block.close"
			],
			["sidebar"],
		)

	def test_picker_cannot_be_used_as_sidebar_replacement(self):
		rex = Mock()
		rex.api.return_value = view()
		with self.assertRaisesRegex(RuntimeError, "existing sidebar"):
			attach(rex, "s", "client", replace="picker", width=None)
		rex.api.assert_called_once_with("session.view", session="s")
