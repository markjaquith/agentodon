import fcntl
from contextlib import nullcontext
from pathlib import Path
import os
import queue
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import unittest
from unittest.mock import patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from agentodon.control import Server
from agentodon.picker import (
	Cache,
	finish_picker,
	fzf_arguments,
	fzf_executable,
	header,
	initial_view,
	popup_bounds,
	queue_picker,
	ready_snapshot,
	rows,
	window_for,
)
from agentodon.launcher import boot_service, prune_pickers
from agentodon.service import Service


def snapshot():
	return {
		"connected": True,
		"state_changes": {"old": 1, "new": 5},
		"agents": [
			{
				"session_id": "s",
				"window_id": "w",
				"block_id": "old",
				"workspace": "Project",
				"tab": "needle old",
				"process": "pi",
				"state": "done",
			},
			{
				"session_id": "s",
				"window_id": "w",
				"block_id": "new",
				"workspace": "Project",
				"tab": "needle new",
				"process": "opencode",
				"state": "blocked",
			},
			{
				"session_id": "s",
				"window_id": "w",
				"block_id": "busy",
				"workspace": "Other",
				"tab": "needle working",
				"process": "claude",
				"state": "working",
			},
			{
				"session_id": "s",
				"window_id": "w",
				"block_id": "idle",
				"workspace": "Other",
				"tab": "Idle",
				"process": "pi",
				"state": "idle",
			},
		],
	}


class PickerTests(unittest.TestCase):
	def test_header_only_shows_view_tabs_when_connected(self):
		text = header("attention")
		for title in ("Attention", "Working", "All"):
			self.assertIn(title, text)
		self.assertTrue(text.endswith("\n "))
		self.assertEqual(len(text.splitlines()), 2)
		self.assertNotIn("Ctrl-R", text)
		self.assertNotIn("Tab/Shift-Tab", text)
		self.assertIn("disconnected", header("attention", connected=False))

	def test_picker_chrome_matches_original_chooser(self):
		args = fzf_arguments("fzf", "/cache", "attention")
		self.assertIn("--prompt=  ", args)
		self.assertIn("--border-label=", args)
		self.assertFalse(any("Search>" in arg or "Enter focus" in arg for arg in args))

	def test_attention_is_done_blocked_and_newest_first(self):
		lines = rows(snapshot(), "attention").splitlines()
		self.assertEqual([line.split("\t")[-1] for line in lines], ["new", "old"])
		self.assertIn("●", lines[1])
		self.assertEqual(len(rows(snapshot(), "working").splitlines()), 1)
		self.assertEqual(len(rows(snapshot(), "all").splitlines()), 4)
		self.assertIn("○", rows(snapshot(), "all"))

	def test_initial_view_fallbacks_and_empty_state(self):
		data = snapshot()
		self.assertEqual(initial_view(data), "attention")
		data["agents"] = data["agents"][2:]
		self.assertEqual(initial_view(data), "working")
		data["agents"] = []
		self.assertEqual(initial_view(data), "all")
		self.assertEqual(rows(data, "all"), "")

	def test_labels_cannot_inject_ansi_or_tsv_fields(self):
		data = snapshot()
		data["agents"][0]["tab"] = "bad\x1b[31m\tname\n"
		line = rows(data, "all").splitlines()[0]
		self.assertEqual(len(line.split("\t")), 4)
		self.assertNotIn("\x1b[31m", line)

	def test_views_wrap_and_periodic_reload_never_fetches_status(self):
		with tempfile.TemporaryDirectory() as tmp:
			cache = Cache(tmp)
			cache.initialize(snapshot(), "client")
			with patch("agentodon.picker.request") as fetch:
				self.assertEqual(cache.action("periodic", 999), "")
				self.assertIn("reload(", cache.action("periodic", 1000))
				self.assertEqual(cache.action("periodic", 2000), "")
				cache.action("previous")
				self.assertEqual(cache.read("meta")["active"], "all")
				cache.action("next")
				self.assertEqual(cache.read("meta")["active"], "attention")
				cache.action("next")
				self.assertEqual(cache.read("meta")["active"], "working")
				fetch.assert_not_called()

	def test_stream_updates_preserve_view_and_manual_refresh_uses_service(self):
		with tempfile.TemporaryDirectory() as tmp:
			cache = Cache(tmp)
			cache.initialize(snapshot(), "client")
			cache.action("next")
			data = snapshot()
			data["agents"][0]["state"] = "idle"
			cache.update(data)
			self.assertEqual(cache.read("meta")["active"], "working")
			with patch("agentodon.picker.request", return_value=data) as fetch:
				self.assertIn("reload(", cache.action("refresh"))
				fetch.assert_called_once_with("client", {"command": "inspect"})
			cache.update({"connected": False})
			self.assertEqual(len(cache.read("snapshot")["agents"]), 4)

	def test_geometry_fits_even_tiny_terminals(self):
		for count, columns, lines in [(0, 100, 40), (100, 100, 40), (0, 1, 1)]:
			x, y, w, h = popup_bounds(count, columns, lines)
			self.assertGreater(w, 0)
			self.assertGreater(h, 0)
			self.assertLessEqual(x + w, 1)
			self.assertLessEqual(y + h, 1)
		self.assertEqual(popup_bounds(0, 100, 40)[2], 0.6)

	def test_pane_context_wins_over_active_tab(self):
		view = {
			"active_window_id": "a",
			"windows": [
				{"window_id": "a", "layers": [{"blocks": [{"block_id": "one"}]}]},
				{"window_id": "b", "layers": [{"blocks": [{"block_id": "two"}]}]},
			],
		}
		self.assertEqual(window_for(view, "two")["window_id"], "b")
		self.assertIsNone(window_for(view, "gone"))

	def test_missing_fzf_has_an_install_hint(self):
		with (
			patch("agentodon.picker.shutil.which", return_value=None),
			patch("agentodon.picker.os.access", return_value=False),
		):
			with self.assertRaisesRegex(RuntimeError, "Install fzf"):
				fzf_executable()

	def test_picker_service_can_start_without_attaching_a_sidebar(self):
		app = Service(
			object(), "unattached-session", "test-" + uuid.uuid4().hex, attach_session=False
		)
		app.server.thread.start()
		try:
			self.assertEqual(app.command({"command": "inspect"})["session_visibility"], {})
		finally:
			app.server.close()

	def test_finish_closes_popup_before_focusing_selected_agent(self):
		calls = []

		class FakeRex:
			def api(self, method, **kwargs):
				calls.append(method)
				if method == "session.view":
					return {
						"windows": [
							{
								"layers": [
									{
										"layer_id": "layer",
										"blocks": [
											{"block_id": "picker", "label": "Agentodon picker"}
										],
									}
								]
							}
						]
					}

		registry = {
			"sessions": {},
			"pickers": {"layer": {"session_id": "session", "block_id": "picker"}},
		}
		with (
			patch("agentodon.picker.lifecycle_lock", return_value=nullcontext()),
			patch("agentodon.picker.load_registry", return_value=registry),
			patch("agentodon.picker.save_registry"),
			patch("agentodon.picker.request", side_effect=lambda *_: calls.append("focus")),
		):
			finish_picker(FakeRex(), "session", "client", "layer", "agent")
		self.assertEqual(calls, ["session.view", "session.close_layer", "focus"])
		self.assertEqual(registry["pickers"], {})

	def test_unknown_popup_cannot_close_or_focus_anything(self):
		with (
			patch("agentodon.picker.lifecycle_lock", return_value=nullcontext()),
			patch("agentodon.picker.load_registry", return_value={"sessions": {}}),
			patch("agentodon.picker.request") as focus,
		):
			finish_picker(object(), "session", "client", "unknown", "agent")
			focus.assert_not_called()

	def test_already_closed_popup_does_not_focus_a_stale_selection(self):
		class FakeRex:
			def api(self, method, **kwargs):
				assert method == "session.view"
				return {"windows": []}

		registry = {
			"sessions": {},
			"pickers": {"layer": {"session_id": "session", "block_id": "picker"}},
		}
		with (
			patch("agentodon.picker.lifecycle_lock", return_value=nullcontext()),
			patch("agentodon.picker.load_registry", return_value=registry),
			patch("agentodon.picker.save_registry"),
			patch("agentodon.picker.request") as focus,
		):
			finish_picker(FakeRex(), "session", "client", "layer", "gone")
			focus.assert_not_called()
		self.assertEqual(registry["pickers"], {})

	def test_cold_service_boot_does_not_opt_into_sidebars(self):
		with (
			tempfile.TemporaryDirectory() as tmp,
			patch.dict(os.environ, {"XDG_STATE_HOME": tmp}),
			patch("agentodon.launcher.inspect", side_effect=[None, {"pid": 123}]),
			patch("agentodon.launcher.subprocess.Popen") as spawn,
		):
			active, worker = boot_service("session", "client")
			self.assertEqual(active["pid"], 123)
			self.assertIs(worker, spawn.return_value)
			self.assertIn("--no-attach", spawn.call_args.args[0])
			self.assertEqual(spawn.call_args.kwargs["stdin"], subprocess.DEVNULL)

	def test_initial_view_waits_for_streamed_hydration(self):
		events = queue.Queue()
		events.put(snapshot())
		with patch("agentodon.picker.request", return_value={"connected": False}) as fetch:
			self.assertEqual(initial_view(ready_snapshot("client", events)), "attention")
			fetch.assert_called_once_with("client", {"command": "inspect"})

	def test_queued_popup_keeps_context_and_has_no_terminal_stdin(self):
		with (
			tempfile.TemporaryDirectory() as tmp,
			patch.dict(os.environ, {"XDG_STATE_HOME": tmp}),
			patch("agentodon.picker.fzf_executable", return_value="fzf"),
			patch("agentodon.picker.subprocess.Popen") as spawn,
		):
			spawn.return_value.pid = 123
			self.assertEqual(
				queue_picker("client", "session", "pane"), {"queued": True, "pid": 123}
			)
			self.assertEqual(spawn.call_args.args[0][-2:], ["--block", "pane"])
			self.assertEqual(spawn.call_args.kwargs["stdin"], subprocess.DEVNULL)

	def test_external_close_pruning_waits_for_creation_revision(self):
		registry = {
			"sessions": {},
			"pickers": {"layer": {"session_id": "s", "block_id": "picker", "revision": 5}},
		}
		with (
			tempfile.TemporaryDirectory() as tmp,
			patch.dict(os.environ, {"XDG_STATE_HOME": tmp}),
			patch("agentodon.launcher.load_registry", return_value=registry),
			patch("agentodon.launcher.save_registry") as save,
		):
			self.assertFalse(prune_pickers("client", {"s": {"revision": 4, "windows": []}}))
			self.assertIn("layer", registry["pickers"])
			present = {
				"revision": 5,
				"windows": [{"layers": [{"blocks": [{"block_id": "picker"}]}]}],
			}
			self.assertTrue(prune_pickers("client", {"s": present}))
			save.assert_not_called()
			self.assertTrue(prune_pickers("client", {"s": {"revision": 6, "windows": []}}))
			self.assertEqual(registry["pickers"], {})
			save.assert_called_once()

	def test_pruning_never_blocks_service_on_a_launcher_lock(self):
		from agentodon.launcher import lifecycle_lock

		with (
			tempfile.TemporaryDirectory() as tmp,
			patch.dict(os.environ, {"XDG_STATE_HOME": tmp}),
			lifecycle_lock("client"),
			patch("agentodon.launcher.load_registry") as load,
		):
			self.assertFalse(prune_pickers("client", {}))
			load.assert_not_called()


@unittest.skipUnless(shutil.which("fzf"), "fzf required for PTY integration")
class FzfTerminalTests(unittest.TestCase):
	def setUp(self):
		# Match the runtime: personal fzf options must not change picker behavior.
		self.fzf_env = {
			key: value
			for key, value in os.environ.items()
			if key not in {"FZF_DEFAULT_OPTS", "FZF_DEFAULT_OPTS_FILE", "FZF_DEFAULT_COMMAND"}
		}

	def test_readline_query_keys_and_empty_list_cancellation(self):
		cases = [
			(b"needle junk\x17\x01X\x05\x7f\x01\x06\x02\x1b[3~\x01\x0b\x19\r", "needle", 0),
			(b"qj?k\r", "qj?k", 0),
			(b"\x1b", None, 130),
			(b"\x03", None, 130),
		]
		for keys, query, status in cases:
			with self.subTest(keys=keys), tempfile.TemporaryDirectory() as tmp:
				data = snapshot()
				if query is None:
					data["agents"] = []
				else:
					data["agents"][0]["tab"] += " qj?k"
				cache = Cache(tmp)
				cache.initialize(data, "unused")
				active = initial_view(data)
				master, slave = os.openpty()
				fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 90, 0, 0))

				def terminal():
					os.setsid()
					fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

				with (
					(Path(tmp) / active).open() as source,
					tempfile.TemporaryFile(mode="w+") as output,
				):
					# Test editing independently of asynchronous fuzzy matching.
					# Selection/acceptance is covered by the other PTY test.
					process = subprocess.Popen(
						fzf_arguments(fzf_executable(), tmp, active)
						+ ["--bind=enter:print-query+abort"],
						stdin=source,
						stdout=output,
						stderr=slave,
						preexec_fn=terminal,
						env=self.fzf_env,
					)
					captured, sent = bytearray(), False
					try:
						deadline = time.monotonic() + 5
						while time.monotonic() < deadline and process.poll() is None:
							if select.select([master], [], [], 0.05)[0]:
								captured.extend(os.read(master, 65536))
							# The prompt can render before the initial input has loaded.
							ready = b"old" if data["agents"] else "".encode()
							if not sent and ready in captured:
								os.write(master, keys)
								sent = True
						output.seek(0)
						result = output.read()
						self.assertEqual(
							process.poll(),
							status,
							f"fzf output: {result!r}; terminal: {captured[-2000:]!r}",
						)
						if query is not None:
							self.assertEqual(result.splitlines()[0], query)
					finally:
						if process.poll() is None:
							process.kill()
							process.wait(timeout=2)
						os.close(master)
						os.close(slave)

	def test_filter_tabs_stream_reload_and_readline_in_real_pty(self):
		client = "picker-test-" + uuid.uuid4().hex
		commands = queue.Queue()
		server = Server(client, commands)
		server.thread.start()
		stop = threading.Event()
		data = snapshot()

		def respond():
			while not stop.is_set():
				try:
					command, response = commands.get(timeout=0.1)
					response.put({"ok": True, "result": data})
				except queue.Empty:
					pass

		thread = threading.Thread(target=respond, daemon=True)
		thread.start()

		def close_server():
			stop.set()
			thread.join(timeout=1)
			server.close()

		self.addCleanup(close_server)
		with tempfile.TemporaryDirectory(prefix="agentodon-picker-test-") as tmp:
			cache = Cache(tmp)
			cache.initialize(data, client)
			master, slave = os.openpty()
			fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 90, 0, 0))

			def terminal():
				os.setsid()
				fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

			with (
				(Path(tmp) / "attention").open() as source,
				tempfile.TemporaryFile(mode="w+") as output,
			):
				# Keep initial selection deterministic; test stable IDs, not fzf's ranking.
				process = subprocess.Popen(
					fzf_arguments(fzf_executable(), tmp, "attention")
					+ ["--print-query", "--no-sort"],
					stdin=source,
					stdout=output,
					stderr=slave,
					preexec_fn=terminal,
					env=self.fzf_env,
				)
				captured = bytearray()

				def wait(predicate):
					deadline = time.monotonic() + 8
					while time.monotonic() < deadline:
						if select.select([master], [], [], 0.05)[0]:
							captured.extend(os.read(master, 65536))
						if predicate():
							return
					self.fail("fzf PTY timed out: " + captured.decode(errors="replace")[-1000:])

				try:
					wait(lambda: b"old" in captured)
					os.write(master, b"needle\t")
					wait(lambda: cache.read("meta")["active"] == "working")
					wait(lambda: b"working" in captured)
					captured.clear()
					os.write(master, b"\x1b[Z")
					wait(lambda: cache.read("meta")["active"] == "attention")
					wait(lambda: b"old" in captured)
					# Keep the selected stable ID while its label changes via events.
					data["agents"][1]["tab"] = "needle refreshed"
					cache.update(data)
					wait(lambda: b"refreshed" in captured)
					os.write(master, b"\x12")
					os.write(master, b"\r")
					wait(lambda: process.poll() is not None)
					self.assertEqual(process.returncode, 0)
					output.seek(0)
					query, selected = output.read().splitlines()
					self.assertEqual(query, "needle")
					self.assertEqual(selected.rsplit("\t", 1)[-1], "new")
					self.assertIn(b"\x1b[?1049l", captured)
					self.assertIn(b"\x1b[?25h", captured)
				finally:
					if process.poll() is None:
						process.terminate()
						deadline = time.monotonic() + 2
						while process.poll() is None and time.monotonic() < deadline:
							if select.select([master], [], [], 0.05)[0]:
								os.read(master, 65536)
						if process.poll() is None:
							process.kill()
						process.wait(timeout=2)
					os.close(master)
					os.close(slave)


if __name__ == "__main__":
	unittest.main()
