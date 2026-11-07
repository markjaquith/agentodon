from pathlib import Path
import ast
import os
import select
import subprocess
import sys
import tempfile
import termios
import time
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from agentodon.model import Model, palette
from agentodon.ui import Input, cells, clip, color, render
from agentodon.control import Server, request, socket_path
from agentodon.shared import SnapshotModel, Subscription
from agentodon.visibility import Visibility
from agentodon.history import History
from agentodon.launcher import load_registry, registry_path
import agentodon.launcher as launcher
from unittest.mock import patch
from agentodon.ui import App
from agentodon.service import Service
import queue
from agentodon.transport import Rex


def session(label="dotfiles", tab="Idle", block="agent-1", revision=1):
	return {
		"type": "session",
		"view": {
			"session_id": "session-1",
			"label": label,
			"revision": revision,
			"active_window_id": "tab-1",
			"windows": [
				{
					"window_id": "tab-1",
					"label": tab,
					"focused_block_id": block,
					"layers": [
						{
							"blocks": [
								{"block_id": "agent-1", "label": "shell"},
								{"block_id": "agent-2", "label": "shell"},
								{"block_id": "sidebar", "label": "Sidebar"},
							]
						}
					],
				}
			],
		},
	}


def agent(block="agent-1", state="idle", app="opencode"):
	return {
		"type": "block",
		"session_id": "session-1",
		"block_id": block,
		"info": {
			"process": {"last_exit": None, "foreground": {"name": app}},
			"status": {"records": [{"app": app, "state": state}]},
		},
	}


class ModelTests(unittest.TestCase):
	def setUp(self):
		self.model = Model("session-1")
		self.model.apply(session())
		self.model.apply(agent())
		self.model.apply({"type": "ready"})

	def test_status_is_not_inferred_from_tab_name(self):
		self.model.apply(session(tab="Blocked", revision=2))
		self.model.apply(agent(state="working"))
		entry = self.model.entries()[0]
		self.assertEqual(
			(entry.workspace, entry.tab, entry.process, entry.state),
			("dotfiles", "Blocked", "opencode", "working"),
		)

	def test_all_statuses_and_unknown(self):
		self.model.apply(session(block="agent-2", revision=2))
		for state in ["idle", "working", "blocked", "done", "error", "future-state"]:
			self.model.apply(agent(state=state))
			self.assertEqual(
				self.model.entries()[0].state, "unknown" if state == "future-state" else state
			)

	def test_nested_blocked_status_wins(self):
		info = agent(state="idle")
		info["info"]["status"]["records"].append(
			{"effective_app": "opencode", "state": "blocked", "id": "worker"}
		)
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].state, "blocked")

	def test_unknown_when_agent_does_not_report_status(self):
		info = agent()
		info["info"]["status"]["records"] = []
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].state, "unknown")

	def test_wrapped_agent_process(self):
		info = agent()
		info["info"]["status"]["records"] = []
		info["info"]["process"] = {
			"foreground": {"name": "node", "script": "/usr/local/bin/opencode"},
			"last_exit": None,
		}
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].process, "opencode")

	def test_plain_shell_is_not_an_agent(self):
		self.model.apply(agent(app="zsh"))
		self.assertEqual(self.model.entries(), [])

	def test_pi_package_wrapper_is_recognized(self):
		info = agent()
		info["info"]["status"]["records"] = []
		info["info"]["process"]["foreground"] = {
			"name": "node",
			"script": "/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js",
		}
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].process, "pi")

	def test_project_folder_name_does_not_imply_agent(self):
		info = agent()
		info["info"]["status"]["records"] = []
		info["info"]["process"]["foreground"] = {
			"name": "node",
			"script": "/projects/opencode/server.js",
		}
		self.model.apply(info)
		self.assertEqual(self.model.entries(), [])

	def test_sidebar_never_appears(self):
		self.model.apply(agent(block="sidebar"))
		self.assertEqual(len(self.model.entries()), 1)

	def test_exited_agent_removed(self):
		info = agent()
		info["info"]["process"]["last_exit"] = {"exit_code": 0}
		self.model.apply(info)
		self.assertEqual(self.model.entries(), [])

	def test_focus_and_navigation_wrap(self):
		self.model.apply(agent(block="agent-2", app="pi"))
		self.model.apply(session(block="agent-2", revision=2))
		self.assertEqual(self.model.selected, "agent-2")
		self.assertEqual(self.model.navigate(1).block_id, "agent-1")
		self.assertEqual(self.model.navigate(-1, "agent-1").block_id, "agent-2")
		self.assertEqual(self.model.navigate(1, "sidebar").block_id, "agent-1")

	def test_empty_navigation(self):
		self.assertIsNone(Model().navigate(1))
		self.assertIsNone(Model().navigate(-1))

	def test_non_agent_focus_clears_highlight(self):
		self.assertEqual(self.model.selected, "agent-1")
		self.model.apply(session(block="agent-2", revision=2))
		self.assertIsNone(self.model.selected)
		# A background status update must not restore the old highlight.
		self.model.apply(agent(state="working"))
		self.assertIsNone(self.model.selected)
		self.model.apply(session(block="agent-1", revision=3))
		self.assertEqual(self.model.selected, "agent-1")

	def test_focused_process_becoming_shell_clears_highlight(self):
		self.model.apply(agent(app="zsh"))
		self.assertIsNone(self.model.selected)

	def test_unrelated_session_updates_do_not_clear_focus(self):
		other = session(block="shell")
		other["view"]["session_id"] = "other-session"
		self.model.apply(other)
		self.assertEqual(self.model.selected, "agent-1")
		other["view"]["revision"] = 2
		self.model.apply(other)
		self.assertEqual(self.model.selected, "agent-1")

	def test_names_update_without_losing_status(self):
		self.model.apply(session(label="renamed", tab="Done", revision=2))
		entry = self.model.entries()[0]
		self.assertEqual((entry.workspace, entry.tab, entry.state), ("renamed", "Done", "idle"))

	def test_default_tab_label_uses_live_title(self):
		self.model.apply(session(tab="Window tab-1", revision=2))
		info = agent()
		info["info"]["title"] = {"title": "OC | Actual task name"}
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].tab, "OC | Actual task name")
		info["info"]["title"] = {"title": "OC | Renamed task"}
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].tab, "OC | Renamed task")

	def test_explicit_tab_name_wins_over_terminal_title(self):
		info = agent()
		info["info"]["title"] = {"title": "OC | Task name"}
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].tab, "Idle")

	def test_default_tab_title_follows_focused_work_pane_not_sidebar(self):
		self.model.apply(session(tab="Window tab-1", block="agent-2", revision=2))
		info = agent(block="agent-2", app="zsh")
		info["info"]["title"] = {"title": "Shell in this tab"}
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].tab, "Shell in this tab")
		self.model.apply(session(tab="Window tab-1", block="sidebar", revision=3))
		info = agent()
		info["info"]["title"] = {"title": "Agent task"}
		self.model.apply(info)
		self.assertEqual(self.model.entries()[0].tab, "Agent task")

	def test_old_view_cannot_undo_new_name(self):
		self.model.apply(session(label="new", revision=5))
		self.model.apply(session(label="old", revision=2))
		self.assertEqual(self.model.entries()[0].workspace, "new")

	def test_agents_sort_by_window_session_then_tab_order(self):
		other = session(label="A second window")
		other["view"]["session_id"] = "session-2"
		self.model.apply(other)
		info = agent()
		info["session_id"] = "session-2"
		self.model.apply(info)
		self.assertEqual([a.session_id for a in self.model.entries()], ["session-2", "session-1"])
		self.model.apply(session(label="A first window", revision=2))
		self.assertEqual([a.session_id for a in self.model.entries()], ["session-1", "session-2"])

	def test_session_removal_clears_selection(self):
		self.model.apply({"type": "session_removed", "session_id": "session-1"})
		self.assertEqual(self.model.entries(), [])
		self.assertIsNone(self.model.selected)

	def test_reconnect_resets_stale_entries(self):
		self.model.apply({"type": "reset"})
		self.assertEqual(self.model.entries(), [])
		self.assertFalse(self.model.connected)


class CompletionTests(unittest.TestCase):
	def setUp(self):
		self.model = Model("session-1")
		self.model.apply(session(block="agent-2"))
		self.model.apply(agent())
		self.model.apply({"type": "ready"})

	def status(self, state):
		self.model.apply(agent(state=state))
		return self.model.entries()[0].state

	def test_initial_idle_is_not_an_unviewed_completion(self):
		self.assertEqual(self.status("idle"), "idle")
		self.assertFalse(self.model.unviewed)

	def test_working_to_idle_stays_done_until_viewed(self):
		self.status("working")
		self.assertEqual(self.status("idle"), "done")
		self.assertEqual(self.status("idle"), "done")
		self.model.apply(session(label="renamed", block="agent-2", revision=2))
		self.assertEqual(self.model.entries()[0].state, "done")
		self.assertEqual(self.model.reported_entries()[0].state, "idle")
		# Reading/rendering the sidebar does not count as viewing the agent.
		before = self.model.snapshot()
		render(self.model, 40, 12, 0, palette())
		self.assertEqual(self.model.snapshot(), before)

	def test_focusing_done_acknowledges_it_without_changing_the_report(self):
		self.assertEqual(self.status("done"), "done")
		self.model.apply(session(block="agent-1", revision=2))
		self.assertEqual(self.model.entries()[0].state, "idle")
		self.assertEqual(self.model.reported_entries()[0].state, "done")
		self.model.apply(session(block="agent-2", revision=3))
		self.assertEqual(self.status("done"), "idle")
		self.assertEqual(self.status("idle"), "idle")

	def test_completion_while_focused_is_already_viewed(self):
		self.model.apply(session(block="agent-1", revision=2))
		self.status("working")
		self.assertEqual(self.status("done"), "idle")
		self.model.apply(session(block="agent-2", revision=3))
		self.assertEqual(self.status("done"), "idle")

	def test_new_work_resets_acknowledgement(self):
		self.status("done")
		self.model.view_agent("session-1", "agent-1")
		self.model.apply(session(block="agent-2", revision=2))
		self.assertEqual(self.status("working"), "working")
		self.assertEqual(self.status("done"), "done")

	def test_acknowledged_done_does_not_relight_after_reconnect(self):
		self.status("done")
		self.model.view_agent("session-1", "agent-1")
		self.model.apply(session(block="agent-2", revision=2))
		self.model.apply({"type": "reset"})
		self.model.apply(session(block="agent-2"))
		self.status("done")
		self.model.apply({"type": "ready"})
		self.assertEqual(self.model.entries()[0].state, "idle")

	def test_unviewed_idle_completion_survives_reconnect(self):
		self.status("working")
		self.status("idle")
		self.model.apply({"type": "reset"})
		self.model.apply(session(block="agent-2"))
		self.status("idle")
		self.model.apply({"type": "ready"})
		self.assertEqual(self.model.entries()[0].state, "done")

	def test_closed_agents_drop_completion_history(self):
		self.status("done")
		self.model.apply(agent(app="zsh"))
		self.assertFalse(self.model.unviewed)
		self.assertFalse(self.model.reported)

	def test_focused_pane_in_background_tab_does_not_acknowledge(self):
		view = session(block="agent-2", revision=2)
		view["view"]["windows"][0]["layers"][0]["blocks"] = [{"block_id": "agent-2"}]
		view["view"]["windows"].append(
			{
				"window_id": "tab-2",
				"focused_block_id": "agent-1",
				"layers": [{"blocks": [{"block_id": "agent-1"}]}],
			}
		)
		self.model.apply(view)
		self.assertEqual(self.status("done"), "done")
		view["view"] = {**view["view"], "revision": 3, "active_window_id": "tab-2"}
		self.model.apply(view)
		self.assertEqual(self.model.entries()[0].state, "idle")

	def test_click_focus_acknowledges_shared_model(self):
		self.status("done")
		app = object.__new__(Service)
		app.model, app.client = self.model, "app"

		class RexFocus:
			def focus(self, *_):
				pass

		app.rex = RexFocus()
		app.focus(self.model.entries()[0])
		self.assertEqual(self.model.entries()[0].state, "idle")

	def test_done_and_idle_have_solid_and_hollow_green_dots(self):
		self.status("done")
		colors = palette()
		self.assertEqual(colors["done"], colors["idle"])
		frame, _ = render(self.model, 40, 12, 0, colors)
		self.assertIn(color(colors["idle"]) + " ● ", frame)
		self.model.view_agent("session-1", "agent-1")
		frame, _ = render(self.model, 40, 12, 0, colors)
		self.assertIn(color(colors["idle"]) + " ○ ", frame)

	def test_recency_changes_only_with_status_or_acknowledgement(self):
		before = self.model.snapshot()["state_changes"]["agent-1"]
		self.status("done")
		changed = self.model.snapshot()["state_changes"]["agent-1"]
		self.assertGreater(changed, before)
		self.status("done")
		self.model.apply(session(label="rename", block="agent-2", revision=2))
		self.assertEqual(self.model.snapshot()["state_changes"]["agent-1"], changed)
		self.model.view_agent("session-1", "agent-1")
		self.assertGreater(self.model.snapshot()["state_changes"]["agent-1"], changed)

	def test_history_preserves_read_and_unread_completions_on_restart(self):
		for viewed in [False, True]:
			with self.subTest(viewed=viewed):
				self.setUp()
				self.status("done")
				if viewed:
					self.model.view_agent("session-1", "agent-1")
				tracking = self.model.tracking()
				restarted = Model("session-1")
				restarted.restore_tracking(tracking)
				restarted.apply({"type": "reset"})
				restarted.apply(session(block="agent-2"))
				restarted.apply(agent(state="done"))
				restarted.apply({"type": "ready"})
				self.assertEqual(restarted.entries()[0].state, "idle" if viewed else "done")
				self.assertEqual(restarted.sequence, tracking["sequence"])

	def test_history_is_private_atomic_and_skips_unchanged_writes(self):
		with (
			tempfile.TemporaryDirectory() as root,
			patch.dict(os.environ, {"XDG_STATE_HOME": root}),
		):
			self.status("done")
			history = History("test-client")
			history.save(self.model)
			self.assertEqual(history.path.stat().st_mode & 0o777, 0o600)
			inode = history.path.stat().st_ino
			history.save(self.model)
			self.assertEqual(history.path.stat().st_ino, inode)
			restarted = Model()
			history.load(restarted)
			self.assertEqual(restarted.tracking(), self.model.tracking())


class RenderTests(unittest.TestCase):
	def test_connected_view_has_no_footer_and_uses_last_row(self):
		model = Model("session-1")
		model.apply(session())
		model.apply(agent())
		model.apply({"type": "ready"})
		frame, hits = render(model, 32, 2, 0, palette())
		self.assertNotIn("⌥J/K", frame)
		self.assertNotIn("? help", frame)
		self.assertEqual(hits[2].block_id, "agent-1")

	def test_colors_text_and_click_targets(self):
		model = Model("session-1")
		model.apply(session())
		model.apply(agent())
		frame, hits = render(model, 32, 12, 0, palette())
		self.assertIn("Idle", frame)
		self.assertNotIn("dotfiles", frame)
		self.assertIn("opencode", frame)
		self.assertIn(color("#1e2030", True), frame)
		self.assertEqual(hits[1].block_id, "agent-1")
		self.assertEqual(hits[2].block_id, "agent-1")

	def test_narrow_and_empty_render(self):
		for width in [1, 2, 5, 20]:
			frame, hits = render(Model(), width, 2, 0, palette())
			self.assertIsInstance(frame, str)
			self.assertFalse(hits)

	def test_wide_unicode_and_control_sanitizing(self):
		self.assertLessEqual(cells(clip("工作 workspace", 6)), 6)
		self.assertNotIn("\x1b", clip("evil\x1b[31m", 20))

	def test_palette_reads_herdr_override(self):
		with tempfile.TemporaryDirectory() as root:
			path = Path(root) / "config.toml"
			path.write_text('[theme.custom]\nred = "#123456"\ntext = "not-an-escape"\n')
			colors = palette(path)
			self.assertEqual(colors["blocked"], "#123456")
			self.assertEqual(colors["text"], "#cad3f5")

	def test_help_hides_click_targets(self):
		_, hits = render(Model(), 30, 10, 0, palette(), help_open=True)
		self.assertFalse(hits)

	def test_help_uses_actual_remapped_keys(self):
		app = object.__new__(App)
		app.client = "app"

		class RexKeymap:
			def run(self, *_):
				return {
					"bindings": [
						{"keys": ["cmd+shift+b"], "action": "agents_toggle"},
						{"keys": ["ctrl+h"], "action": "pane.focus"},
					]
				}

		app.rex = RexKeymap()
		app.refresh_help_bindings()
		self.assertEqual(app.help_bindings, ["cmd+shift+b: toggle sidebar"])
		frame, _ = render(
			Model(), 50, 12, 0, palette(), help_open=True, help_bindings=app.help_bindings
		)
		self.assertIn("cmd+shift+b: toggle sidebar", frame)
		self.assertNotIn("⌘B", frame)
		self.assertNotIn("⌥J", frame)


class InputTests(unittest.TestCase):
	def test_keyboard_conventions(self):
		self.assertEqual(
			Input().feed(b"j\x0ek\x10\x03q?"),
			[("next",), ("next",), ("previous",), ("previous",), ("quit",), ("ignore",), ("help",)],
		)

	def test_fragmented_mouse_release(self):
		parser = Input()
		self.assertEqual(parser.feed(b"\x1b[<0;4;"), [])
		self.assertEqual(parser.feed(b"5m"), [("mouse", 0, 4, 5, "m")])

	def test_alt_navigation_and_arrows(self):
		self.assertEqual(
			Input().feed(b"\x1bj\x1bk\x1b[A\x1b[B"),
			[("next",), ("previous",), ("previous",), ("next",)],
		)

	def test_escape_closes_one_layer(self):
		parser = Input()
		self.assertEqual(parser.feed(b"\x1b"), [])
		self.assertTrue(parser.escape())
		self.assertFalse(parser.escape())


class VisibilityTests(unittest.TestCase):
	def test_default_and_saved_visibility(self):
		with tempfile.TemporaryDirectory() as root:
			path = Path(root) / "visibility.json"
			state = Visibility("test", path)
			self.assertTrue(state.visible)
			self.assertEqual(state.set(False), {"visible": False})
			self.assertFalse(Visibility("test", path).visible)
			state.set(True)
			self.assertTrue(Visibility("test", path).visible)

	def test_toggle_does_not_change_agent_model_or_stop_service(self):
		with tempfile.TemporaryDirectory() as root:
			app = object.__new__(Service)
			app.model = Model("session-1")
			app.model.apply(session())
			app.model.apply(agent())
			app.model.apply({"type": "ready"})
			app.session = "session-1"
			app.visibilities = {app.session: Visibility("test", Path(root) / "visibility.json")}
			app.stopped = False
			before = app.model.snapshot()
			self.assertEqual(app.command({"command": "toggle"}), {"visible": False})
			self.assertEqual(app.model.snapshot(), before)
			self.assertFalse(app.stopped)
			app.model.apply(agent(state="working"))
			self.assertEqual(app.command({"command": "show"}), {"visible": True})
			self.assertEqual(app.model.entries()[0].state, "working")
			self.assertEqual(app.command({"command": "toggle"}), {"visible": False})
			self.assertEqual(app.command({"command": "hide"}), {"visible": False})

	def test_visibility_is_independent_and_unattached_windows_cannot_toggle(self):
		with tempfile.TemporaryDirectory() as root:
			app = object.__new__(Service)
			app.session = "a"
			app.visibilities = {
				sid: Visibility(sid, Path(root) / f"{sid}.json") for sid in ["a", "b"]
			}
			app.command({"command": "toggle", "session": "a"})
			self.assertFalse(app.visibilities["a"].visible)
			self.assertTrue(app.visibilities["b"].visible)
			with self.assertRaises(RuntimeError):
				app.command({"command": "toggle", "session": "not-attached"})
			with self.assertRaises(RuntimeError):
				app.command({"command": "toggle"})
			app.command({"command": "detach", "session": "a"})
			self.assertEqual(list(app.visibilities), ["b"])

	def test_legacy_registry_migrates_without_losing_layout(self):
		with (
			tempfile.TemporaryDirectory() as root,
			patch.dict(os.environ, {"XDG_STATE_HOME": root}),
		):
			path = registry_path("test-client")
			path.write_text(
				'{"session_id":"a","layout_pid":123,"service_pid":456,"sidebar":"pane"}'
			)
			registry = load_registry("test-client")
			self.assertEqual(registry["service_pid"], 456)
			self.assertEqual(registry["sessions"]["a"], {"layout_pid": 123, "sidebar": "pane"})


class LauncherToggleTests(unittest.TestCase):
	def test_toggle_starts_shows_or_toggles_as_needed(self):
		cases = [
			(None, False, True),
			({"session_visibility": {}}, False, True),
			({"session_visibility": {"s": False}}, False, True),
			({"session_visibility": {"s": False}}, True, False),
		]
		for active, alive, should_start in cases:
			with (
				self.subTest(active=active, alive=alive),
				tempfile.TemporaryDirectory() as root,
				patch.dict(os.environ, {"XDG_STATE_HOME": root}),
				patch("agentodon.launcher.inspect", return_value=active),
				patch(
					"agentodon.launcher.load_registry",
					return_value={"sessions": {"s": {"layout_pid": 123}}},
				),
				patch("agentodon.launcher.controller_alive", return_value=alive),
				patch("agentodon.launcher.attach") as attach,
				patch("agentodon.launcher.request", return_value={"visible": True}) as send,
			):
				launcher.toggle(object(), "test", "s")
				self.assertEqual(attach.called, should_start)
				send.assert_called_once_with(
					"test", {"command": "show" if should_start else "toggle", "session": "s"}
				)

	def test_key_toggle_queues_worker_with_resolved_app_and_session(self):
		with (
			tempfile.TemporaryDirectory() as root,
			patch.dict(os.environ, {"XDG_STATE_HOME": root}),
			patch("agentodon.launcher.subprocess.Popen") as spawn,
		):
			spawn.return_value.pid = 123
			self.assertEqual(launcher.queue_toggle("app", "session"), {"queued": True, "pid": 123})
			args = spawn.call_args.args[0]
			self.assertEqual(args[-5:], ["toggle", "--session", "session", "--client", "app"])
			self.assertTrue(spawn.call_args.kwargs["start_new_session"])
		with self.assertRaises(RuntimeError):
			launcher.queue_toggle("app", None)


class SharedViewTests(unittest.TestCase):
	def test_snapshot_projection_preserves_data_and_selection(self):
		model = Model("session-1")
		model.apply(session())
		model.apply(agent())
		model.apply({"type": "ready"})
		view = SnapshotModel()
		view.apply(model.snapshot())
		self.assertEqual(view.entries(), model.entries())
		self.assertEqual(view.selected, model.selected)
		self.assertTrue(view.connected)

	def test_two_views_receive_initial_and_streamed_snapshots(self):
		client = "test-" + uuid.uuid4().hex
		server = Server(client, queue.Queue())
		events = [queue.Queue(), queue.Queue()]
		views = [Subscription(client, event) for event in events]
		server.thread.start()
		try:
			initial = {"connected": True, "selected": None, "agents": []}
			server.publish(initial)
			for view in views:
				view.thread.start()
			for event in events:
				self.assertEqual(event.get(timeout=3), initial)
			changed = {**initial, "selected": "agent-1"}
			server.publish(changed)
			for event in events:
				self.assertEqual(event.get(timeout=3), changed)
			views[0].close()
			server.publish(initial)
			self.assertEqual(events[1].get(timeout=3), initial)
		finally:
			for view in views:
				view.close()
			server.close()


class ClientTests(unittest.TestCase):
	def test_cli_action_context_resolves_only_unique_app(self):
		rex = object.__new__(Rex)
		clients = [
			{"client_id": "app", "info": {"kind": "app", "label": "Mac"}},
			{"client_id": "cli", "info": {"kind": "cli"}},
		]
		rex.run = lambda *_: {"clients": clients}
		self.assertEqual(rex.client("cli"), "app")
		self.assertEqual(rex.client("Mac"), "app")
		with self.assertRaises(RuntimeError):
			rex.client("typo")
		clients.append({"client_id": "other", "info": {"kind": "app"}})
		with self.assertRaises(RuntimeError):
			rex.client("cli")


class TerminalTests(unittest.TestCase):
	def test_real_pty_controls_socket_and_terminal_restore(self):
		client = "test-" + uuid.uuid4().hex
		program = """
import sys, threading, termios, queue
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from agentodon import ui
from agentodon.control import Server
snapshot = {"connected": True, "selected": None, "agents": []}
commands = queue.Queue()
server = Server(sys.argv[2], commands)
server.thread.start()
server.publish(snapshot)
stopped = threading.Event()
def respond():
    while not stopped.is_set():
        try:
            command, response = commands.get(timeout=.05)
        except queue.Empty:
            continue
        result = snapshot if command["command"] == "inspect" else {"block_id": None}
        response.put({"ok": True, "result": result})
responder = threading.Thread(target=respond)
responder.start()
class Rex:
    def run(self, *_):
        return {"bindings": []}
app = ui.App(Rex(), "session-test", sys.argv[2])
Path(sys.argv[3]).write_text(repr(termios.tcgetattr(0)))
try:
    app.run()
finally:
    stopped.set()
    responder.join()
    server.close()
"""
		master, slave = os.openpty()
		baseline_fd, baseline_name = tempfile.mkstemp(prefix="rex-agents-terminal-")
		os.close(baseline_fd)
		baseline = Path(baseline_name)
		process = subprocess.Popen(
			[sys.executable, "-c", program, str(ROOT / "src"), client, str(baseline)],
			stdin=slave,
			stdout=slave,
			stderr=subprocess.PIPE,
		)
		captured = bytearray()
		try:
			deadline = time.monotonic() + 5
			while time.monotonic() < deadline:
				if select.select([master], [], [], 0.05)[0]:
					captured.extend(os.read(master, 65536))
				if b"No agents" in captured and captured.rfind(b"\x1b[?2026l") > captured.find(
					b"No agents"
				):
					break
			self.assertIn(b"No agents", captured)
			self.assertEqual(socket_path(client).stat().st_mode & 0o777, 0o600)
			self.assertTrue(request(client, {"command": "inspect"})["connected"])
			# q does not quit; empty-list navigation is safe; Esc only closes help.
			os.write(master, b"q\x0e\x10?\x1b")
			time.sleep(0.15)
			self.assertIsNone(process.poll())
			os.write(master, b"\x03")
			deadline = time.monotonic() + 5
			while process.poll() is None and time.monotonic() < deadline:
				if select.select([master], [], [], 0.05)[0]:
					captured.extend(os.read(master, 65536))
			process.wait(timeout=1)
			while select.select([master], [], [], 0.05)[0]:
				captured.extend(os.read(master, 65536))
			self.assertEqual(process.returncode, 0, process.stderr.read().decode())
			# Restoring canonical mode can set the kernel's pending-input flag.
			# It isn't a user terminal setting (also occurs with plain tty.setraw).
			after = termios.tcgetattr(slave)
			before = ast.literal_eval(baseline.read_text())
			after[3] &= ~getattr(termios, "PENDIN", 0)
			before[3] &= ~getattr(termios, "PENDIN", 0)
			self.assertEqual(after, before)
			self.assertIn(b"\x1b[?1000l", captured)
			self.assertIn(b"\x1b[?1049l", captured)
			self.assertFalse(socket_path(client).exists())
		finally:
			if process.poll() is None:
				process.kill()
				process.wait()
			process.stderr.close()
			os.close(master)
			os.close(slave)
			baseline.unlink(missing_ok=True)


if __name__ == "__main__":
	unittest.main()
