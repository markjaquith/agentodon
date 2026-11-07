from contextlib import contextmanager
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from agentodon.picker import (
	HERE,
	LABEL,
	layout_rect,
	open_picker,
	picker_context,
	picker_layout,
	popup_bounds,
)


def terminal(block):
	return {"block_id": block, "creator_name": "com.superlogical.terminal"}


def window(blocks, layout=None, focused=None):
	return {
		"window_id": "window",
		"focused_block_id": focused,
		"layers": [{"blocks": blocks, "layout": layout or {}}],
	}


class PickerLayoutTests(unittest.TestCase):
	def test_rectangle_lookup_searches_both_sides_of_nested_splits(self):
		layout = {
			"split": {
				"before": {"block_id": "left", "rect": [0, 0, 0.5, 1]},
				"after": {
					"split": {
						"before": {"block_id": "top", "rect": [0.5, 0, 0.5, 0.25]},
						"after": {"block_id": "bottom", "rect": [0.5, 0.25, 0.5, 0.75]},
					}
				},
			}
		}
		for block, expected in [
			("left", [0, 0, 0.5, 1]),
			("top", [0.5, 0, 0.5, 0.25]),
			("bottom", [0.5, 0.25, 0.5, 0.75]),
			("missing", None),
		]:
			with self.subTest(block=block):
				self.assertEqual(layout_rect(layout, block), expected)

	def test_rectangle_without_geometry_defaults_to_full_window(self):
		self.assertEqual(layout_rect({"block_id": "terminal"}, "terminal"), [0, 0, 1, 1])

	def test_nonterminal_window_uses_defaults_without_rex_calls(self):
		rex = Mock()
		self.assertEqual(
			picker_context(rex, "session", window([{"block_id": "editor"}])),
			(100, 30, str(Path.home())),
		)
		rex.assert_not_called()
		self.assertEqual(rex.mock_calls, [])

	def test_focused_terminal_size_is_scaled_to_window_viewport(self):
		rex = Mock()
		rex.run.side_effect = [{"columns": 40, "rows": 12}, {"foreground": {"cwd": "/work"}}]
		target = window(
			[terminal("first"), terminal("focused")],
			{
				"split": {
					"before": {"block_id": "first"},
					"after": {"block_id": "focused", "rect": [0.5, 0.75, 0.5, 0.25]},
				}
			},
			"focused",
		)
		with patch("agentodon.picker.Path.is_dir", return_value=True):
			self.assertEqual(picker_context(rex, "session", target), (80, 48, "/work"))
		self.assertEqual(
			rex.run.call_args_list,
			[
				call("block", "call", "-s", "session", "-b", "focused", "size"),
				call("block", "call", "-s", "session", "-b", "focused", "process"),
			],
		)

	def test_nonterminal_focus_falls_back_to_first_tiled_terminal(self):
		rex = Mock()
		rex.run.side_effect = [{"columns": 80, "rows": 24}, {"foreground": None}]
		target = window([terminal("first"), {"block_id": "editor"}], focused="editor")
		self.assertEqual(picker_context(rex, "session", target), (80, 24, str(Path.home())))
		self.assertEqual(
			[args.args[-2:] for args in rex.run.call_args_list],
			[("first", "size"), ("first", "process")],
		)

	def test_floating_terminal_supplies_cwd_but_not_viewport(self):
		rex = Mock()
		rex.run.side_effect = [{"columns": 80, "rows": 24}, {"foreground": {"cwd": "/work"}}]
		target = window([terminal("tiled")], focused="floating")
		target["layers"].append({"blocks": [terminal("floating")]})
		with patch("agentodon.picker.Path.is_dir", return_value=True):
			self.assertEqual(picker_context(rex, "session", target), (80, 24, "/work"))
		self.assertEqual(
			[args.args[-2:] for args in rex.run.call_args_list],
			[("tiled", "size"), ("floating", "process")],
		)

	def test_missing_or_invalid_cwd_keeps_home(self):
		for process in [{}, {"foreground": {}}, {"foreground": {"cwd": "/missing"}}]:
			with self.subTest(process=process):
				rex = Mock()
				rex.run.side_effect = [{"columns": 80, "rows": 24}, process]
				with patch("agentodon.picker.Path.is_dir", return_value=False):
					self.assertEqual(
						picker_context(rex, "session", window([terminal("first")])),
						(80, 24, str(Path.home())),
					)

	def test_zero_rectangle_dimensions_are_clamped(self):
		rex = Mock()
		rex.run.side_effect = [{"columns": 1, "rows": 2}, {}]
		target = window([terminal("first")], {"block_id": "first", "rect": [0, 0, 0, 0]})
		self.assertEqual(picker_context(rex, "session", target), (100, 200, str(Path.home())))

	def test_bounds_are_centered_capped_and_grow_with_agent_count(self):
		self.assertEqual(popup_bounds(0, 100, 40), [0.2, 0.375, 0.6, 0.25])
		self.assertGreater(popup_bounds(12, 100, 40)[3], popup_bounds(0, 100, 40)[3])
		for count, columns, lines in [(100, 1, 1), (0, 0, 0), (1000, 100, 40)]:
			with self.subTest(count=count, columns=columns, lines=lines):
				x, y, width, height = popup_bounds(count, columns, lines)
				self.assertLessEqual(width, 0.94)
				self.assertLessEqual(height, 0.92)
				self.assertAlmostEqual(2 * x + width, 1)
				self.assertAlmostEqual(2 * y + height, 1)

	def test_shell_layout_preserves_argv_and_completion_behavior(self):
		self.assertEqual(
			picker_layout("session with spaces", "client", "/path/fzf", "/work"),
			{
				"block": {
					"flavor": "com.superlogical.terminal.shell",
					"label": LABEL,
					"options": {
						"shell": "none",
						"cwd": "/work",
						"exit": {"on_completion": False},
						"command": [
							sys.executable,
							str(HERE / "runtime.py"),
							"picker-ui",
							"--session",
							"session with spaces",
							"--client",
							"client",
							"--fzf",
							"/path/fzf",
						],
					},
				}
			},
		)


class OpenPickerLayoutTests(unittest.TestCase):
	def setUp(self):
		self.locked = False

		@contextmanager
		def lock(_):
			self.locked = True
			try:
				yield
			finally:
				self.locked = False

		self.registry = {}
		for name, kwargs in [
			("lifecycle_lock", {"side_effect": lock}),
			("fzf_executable", {"return_value": "fzf"}),
			("boot_service", {"return_value": ({"connected": True, "pid": 123}, None)}),
			("load_registry", {"return_value": self.registry}),
			("save_registry", {}),
		]:
			patcher = patch("agentodon.picker." + name, **kwargs)
			setattr(self, name, patcher.start())
			self.addCleanup(patcher.stop)

	def test_new_layer_uses_resolved_layout_and_post_creation_revision_under_lock(self):
		target = window([{"block_id": "editor"}])
		rex = Mock()
		revisions = iter([7, 9])

		def api(method, **kwargs):
			self.assertTrue(self.locked)
			if method == "session.new_layer":
				self.assertEqual(kwargs["bounds"], popup_bounds(0, 100, 30))
				self.assertTrue(kwargs["focus"])
				self.assertEqual(kwargs["window_id"], "window")
				self.assertEqual(
					kwargs["layout"], picker_layout("session", "client", "fzf", str(Path.home()))
				)
				return {"layer_id": "new", "block_ids": ["picker"]}
			self.assertEqual(method, "session.view")
			return {"active_window_id": "window", "windows": [target], "revision": next(revisions)}

		rex.api.side_effect = api
		self.assertEqual(
			open_picker(rex, "session", "client"), {"layer_id": "new", "block_id": "picker"}
		)
		self.assertEqual(
			self.registry,
			{
				"service_pid": 123,
				"pickers": {"new": {"session_id": "session", "block_id": "picker", "revision": 9}},
			},
		)
		self.save_registry.assert_called_once_with("client", self.registry)
		rex.run.assert_not_called()
		self.assertFalse(self.locked)

	def test_existing_picker_is_registered_raised_and_focused_without_setup(self):
		target = window([])
		target["layers"].append(
			{
				"kind": "floating",
				"layer_id": "existing",
				"blocks": [{"block_id": "picker", "label": LABEL}],
			}
		)
		rex = Mock()
		rex.api.return_value = {"active_window_id": "window", "windows": [target], "revision": 7}
		with patch("agentodon.picker.picker_context") as context:
			self.assertEqual(
				open_picker(rex, "session", "client"),
				{
					"layer_id": "existing",
					"block_id": "picker",
					"existing": True,
				},
			)
			context.assert_not_called()
		self.assertEqual(
			rex.api.call_args_list,
			[
				call("session.view", session="session"),
				call("session.raise_layer", session="session", layer_id="existing"),
				call("session.focus_block", session="session", block_id="picker"),
			],
		)
		self.assertEqual(self.registry["pickers"]["existing"]["revision"], 7)
		self.save_registry.assert_called_once_with("client", self.registry)
		rex.run.assert_not_called()


if __name__ == "__main__":
	unittest.main()
