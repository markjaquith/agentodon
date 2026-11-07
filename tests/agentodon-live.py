"""Explicit live integration test. Creates one disposable Rex window/session."""

import json
import os
from pathlib import Path
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from agentodon.control import request
from agentodon.launcher import shutdown, start
from agentodon.transport import Rex


rex = Rex()
client = rex.client(os.environ.get("REX_CLIENT"))
session = None
opened = False
controller = None

# This test owns its UI/controller. Never stop or replace a user's live panel.
try:
	active = request(client, {"command": "inspect"})
except (RuntimeError, OSError):
	active = None
if active:
	raise SystemExit(
		"Stop the existing Agents sidebar before this explicit live test; no Rex state was changed."
	)


def wait(predicate, timeout=15):
	deadline = time.monotonic() + timeout
	while time.monotonic() < deadline:
		try:
			value = predicate()
			if value:
				return value
		except (OSError, RuntimeError, KeyError):
			pass
		time.sleep(0.05)
	raise AssertionError("Live integration test timed out")


def inspect():
	return request(client, {"command": "inspect"})


def views():
	return {
		w["window_id"]: next(
			(
				b["block_id"]
				for layer in w["layers"]
				for b in layer["blocks"]
				if b.get("label") == "Agents"
			),
			None,
		)
		for w in rex.api("session.view", session=session).get("windows", [])
	}


def text(block):
	return rex.run(
		"block", "call", "-s", session, "-b", block, "format", '{"format":"text","trim":true}'
	)["content"]


with tempfile.TemporaryDirectory(
	prefix="rex-agents-test-", dir=os.environ.get("TMPDIR")
) as temporary:
	try:
		states = ["idle", "blocked", "working", "done"]
		files = []
		for state in states:
			path = Path(temporary) / state
			path.write_text(state)
			files.append(path)
		command = [sys.executable, str(ROOT / "tests/fixtures/agent.py")]
		created = rex.run(
			"new",
			"Rex Agents Test",
			"--window",
			"Idle",
			"--json",
			"--shell",
			"none",
			"--",
			*command,
			str(files[0]),
		)
		session = created["session_id"]
		windows = [created["initial_windows"][0]]
		for state, path in zip(states[1:], files[1:]):
			windows.append(
				rex.run(
					"window",
					"new",
					"-s",
					session,
					state.title(),
					"--focus=false",
					"--json",
					"--shell",
					"none",
					"--",
					*command,
					str(path),
				)
			)
		rex.run("-C", client, "do", "client.window.new", "--json")
		opened = True
		# Native window creation is asynchronous; wait before selecting its session.
		time.sleep(0.6)
		rex.run("-C", client, "do", "session.select", f"session_id={session}", "--json")
		controller = start(rex, session, client, width=0.4)
		initial = wait(lambda: inspect() if len(inspect()["agents"]) == 4 else None)
		assert [a["state"] for a in initial["agents"]] == states, initial
		assert all(a["process"] == "opencode" for a in initial["agents"])
		sidebar = controller["sidebar"]
		wait(lambda: len(views()) == 4 and all(views().values()))
		original_views = views()
		wait(lambda: all("opencode" in text(b) for b in original_views.values()))
		# Allow initial client layout realization to finish before a user resize.
		time.sleep(0.85)
		# Every divider is authoritative, including a background tab's divider.
		resized = rex.api("session.view", session=session)["windows"][2]
		rex.api(
			"session.resize_pane",
			session=session,
			before_block_id=original_views[resized["window_id"]],
			after_block_id=windows[2]["block_ids"][0],
			direction="horizontal",
			ratio=0.31,
		)
		wait(
			lambda: all(
				abs(w["layers"][0]["layout"]["split"]["ratio"] - 0.31) < 0.00001
				for w in rex.api("session.view", session=session)["windows"]
			)
		)
		# SGR mouse release exercises the same input path as a terminal click.
		rex.run(
			"block",
			"call",
			"-s",
			session,
			"-b",
			sidebar,
			"write",
			json.dumps({"data": "\x1b[<0;3;4m"}),
		)
		wait(lambda: inspect()["selected"] == windows[1]["block_ids"][0])
		assert views() == original_views, "Tab selection moved a sidebar"
		view = rex.api("session.view", session=session)
		assert view["active_window_id"] == windows[1]["window_id"]
		# Exercise exactly the Lua action used by Option-J, with caller context.
		rex.run(
			"-C",
			client,
			"do",
			str(ROOT / "src/agentodon/actions.lua"),
			"--action",
			"agents_next",
			"-s",
			session,
			"-b",
			windows[1]["block_ids"][0],
			"--json",
		)
		wait(lambda: inspect()["selected"] == windows[2]["block_ids"][0])
		rex.run(
			"-C",
			client,
			"do",
			str(ROOT / "src/agentodon/actions.lua"),
			"--action",
			"agents_previous",
			"-s",
			session,
			"-b",
			windows[2]["block_ids"][0],
			"--json",
		)
		wait(lambda: inspect()["selected"] == windows[1]["block_ids"][0])
		# The fixture emits a new real OSC status; no recurring Rex polling exists.
		rex.api(
			"session.set_window_label",
			session=session,
			window_id=windows[0]["window_id"],
			label="Window " + windows[0]["window_id"][-8:],
		)
		wait(lambda: inspect()["agents"][0]["tab"] == "Rex protocol fixture - idle")
		files[0].write_text("working")
		wait(lambda: inspect()["agents"][0]["state"] == "working")
		wait(lambda: inspect()["agents"][0]["tab"] == "Rex protocol fixture - working")
		rex.api("session.set_label", session=session, label="dotfiles")
		rex.api(
			"session.set_window_label",
			session=session,
			window_id=windows[0]["window_id"],
			label="Renamed",
		)
		wait(
			lambda: (
				inspect()["agents"][0]["workspace"] == "dotfiles"
				and inspect()["agents"][0]["tab"] == "Renamed"
			)
		)
		wait(lambda: all("dotfiles" in text(b) for b in original_views.values()))
		vt = rex.run("block", "call", "-s", session, "-b", sidebar, "format", '{"format":"vt"}')[
			"content"
		]
		assert "48;2;30;32;48" in vt, "Selected-row background missing"
		# Toggle only presentation: the same service keeps consuming events.
		service_pid = inspect()["pid"]
		rex.run(
			"-C",
			client,
			"do",
			str(ROOT / "src/agentodon/actions.lua"),
			"--action",
			"agents_toggle",
			"--json",
		)
		wait(lambda: not inspect()["visible"] and not any(views().values()))
		assert inspect()["pid"] == service_pid and inspect()["connected"]
		files[0].write_text("done")
		wait(lambda: inspect()["agents"][0]["state"] == "done")
		hidden_tab = rex.run(
			"window", "new", "-s", session, "Hidden tab", "--focus=false", "--json"
		)
		time.sleep(0.2)
		assert views().get(hidden_tab["window_id"]) is None
		rex.run(
			"-C",
			client,
			"do",
			str(ROOT / "src/agentodon/actions.lua"),
			"--action",
			"agents_toggle",
			"--json",
		)
		wait(lambda: all(views().values()))
		wait(
			lambda: all(
				abs(w["layers"][0]["layout"]["split"]["ratio"] - 0.31) < 0.00001
				for w in rex.api("session.view", session=session)["windows"]
			)
		)
		assert inspect()["pid"] == service_pid
		wait(lambda: all("dotfiles" in text(b) for b in views().values()))
		rex.api("block.close", session=session, block_id=hidden_tab["block_ids"][0])
		wait(lambda: hidden_tab["window_id"] not in views())
		# New tabs get a view; closing a view cannot kill the shared feed.
		extra = rex.run("window", "new", "-s", session, "New tab", "--focus=false", "--json")
		wait(lambda: views().get(extra["window_id"]))
		extra_view = views()[extra["window_id"]]
		# Model the app's delayed equalization of a newly realized split.
		rex.api(
			"session.resize_pane",
			session=session,
			before_block_id=extra_view,
			after_block_id=extra["block_ids"][0],
			direction="horizontal",
			ratio=0.5,
		)
		wait(
			lambda: all(
				abs(w["layers"][0]["layout"]["split"]["ratio"] - 0.31) < 0.00001
				for w in rex.api("session.view", session=session)["windows"]
			)
		)
		time.sleep(0.85)
		assert all(
			abs(w["layers"][0]["layout"]["split"]["ratio"] - 0.31) < 0.00001
			for w in rex.api("session.view", session=session)["windows"]
		), "New tab overwrote saved sidebar width"
		rex.api("block.close", session=session, block_id=extra_view)
		wait(lambda: views().get(extra["window_id"]) and views()[extra["window_id"]] != extra_view)
		assert inspect()["connected"]
		rex.api("block.close", session=session, block_id=extra["block_ids"][0])
		wait(lambda: extra["window_id"] not in views())
		# Removal of the agent and its last-work-pane tab is event driven too.
		rex.api("block.close", session=session, block_id=windows[3]["block_ids"][0])
		wait(lambda: len(inspect()["agents"]) == 3)
		wait(lambda: windows[3]["window_id"] not in views())
		print(
			json.dumps(
				{
					"startup_statuses": states,
					"mouse_click_focus": True,
					"option_j_k_actions": True,
					"streamed_status_update": True,
					"live_workspace_and_tab_names": True,
					"all_tabs_render_same_view": True,
					"stable_sidebar_ids": True,
					"width_synchronized_from_background_tab": True,
					"new_tabs_get_views": True,
					"closed_view_recreated_without_feed_loss": True,
					"dark_selected_row": True,
					"last_work_pane_closes_tab": True,
				},
				indent=2,
			)
		)
	finally:
		if session:
			if controller:
				shutdown(rex, client)
			if opened:
				# Close the disposable native window before destroying its session;
				# doing the latter first makes Rex create an unwanted empty session.
				rex.run("-C", client, "do", "client.window.close", "--json")
			rex.run("kill", session)
