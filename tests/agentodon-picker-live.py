"""Explicit popup test: owns a native window and sessions, never the service."""

import json
import os
from pathlib import Path
import re
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from agentodon.control import request
from agentodon.launcher import load_registry, sidebar_blocks, start, stop
from agentodon.picker import LABEL, finish_picker, fzf_executable, open_picker
from agentodon.transport import Rex


def main():
	rex = Rex()
	client = rex.client(os.environ.get("REX_CLIENT"))
	fzf_executable()
	before = request(client, {"command": "inspect"})
	baseline = {s["session_id"] for s in rex.run("session", "ls", "--json")["sessions"]}
	sessions, automatic, native = [], [], False

	def wait(predicate):
		deadline = time.monotonic() + 15
		while time.monotonic() < deadline:
			value = predicate()
			if value:
				return value
			time.sleep(0.05)
		raise AssertionError("Picker live test timed out")

	def inspect():
		return request(client, {"command": "inspect"})

	def popup(session):
		return next(
			(
				b["block_id"]
				for w in rex.api("session.view", session=session)["windows"]
				for layer in w["layers"]
				if layer.get("kind") == "floating"
				for b in layer["blocks"]
				if b.get("label") == LABEL
			),
			None,
		)

	def text(session, block):
		return rex.run(
			"block", "call", "-s", session, "-b", block, "format", '{"format":"text","trim":true}'
		)["content"]

	def write(session, block, data):
		rex.run("block", "call", "-s", session, "-b", block, "write", json.dumps({"data": data}))

	def invoke(session, block):
		rex.run("-C", client, "do", "agents_choose", "-s", session, "-b", block, "--json")
		pane = wait(lambda: popup(session))
		wait(lambda: "Attention" in text(session, pane) and "" in text(session, pane))
		return pane

	with tempfile.TemporaryDirectory(
		prefix="agentodon-picker-live-", dir=os.environ.get("TMPDIR")
	) as tmp:
		try:
			rex.run("-C", client, "do", "client.window.new", "--json")
			native = True
			time.sleep(0.6)
			automatic = [
				s["session_id"]
				for s in rex.run("session", "ls", "--json")["sessions"]
				if s["session_id"] not in baseline
			]
			host = rex.run("new", "Agentodon Picker Test Host", "--json")
			sessions.append(host["session_id"])
			state = Path(tmp) / "state"
			state.write_text("done")
			foreign = rex.run(
				"new",
				"Agentodon Picker Test Foreign",
				"--window",
				"ForeignAgentodonPickerTarget",
				"--json",
				"--shell",
				"none",
				"--",
				sys.executable,
				str(ROOT / "tests/fixtures/agent.py"),
				str(state),
			)
			sessions.append(foreign["session_id"])
			sid = host["session_id"]
			target = rex.run(
				"window",
				"new",
				"-s",
				sid,
				"UniqueAgentodonPickerTarget",
				"--focus=false",
				"--json",
				"--shell",
				"none",
				"--",
				sys.executable,
				str(ROOT / "tests/fixtures/agent.py"),
				str(state),
			)
			host_block = host["initial_windows"][0]["block_ids"][0]
			target_block = target["block_ids"][0]
			foreign_block = foreign["initial_windows"][0]["block_ids"][0]
			rex.run("-C", client, "do", "session.select", f"session_id={sid}", "--json")
			wait(
				lambda: any(
					a["block_id"] == target_block and a["state"] == "done"
					for a in inspect()["agents"]
				)
			)
			wait(lambda: any(a["block_id"] == foreign_block for a in inspect()["agents"]))
			pane = invoke(sid, host_block)
			assert "ForeignAgentodonPickerTarget" not in text(sid, pane)
			assert sid not in inspect()["session_visibility"], "Picker enabled a sidebar"
			write(sid, pane, "\x1b")
			wait(lambda: popup(sid) is None)
			view = rex.api("session.view", session=sid)
			assert view["windows"][0]["focused_block_id"] == host_block
			pane = invoke(sid, host_block)
			write(sid, pane, "q")
			wait(lambda: "q" in text(sid, pane))
			assert popup(sid) == pane
			write(sid, pane, "\x03")
			wait(lambda: popup(sid) is None)
			pane = invoke(sid, host_block)
			rex.api("block.close", session=sid, block_id=pane)
			wait(lambda: popup(sid) is None)
			wait(
				lambda: (
					not any(
						entry["block_id"] == pane
						for entry in load_registry(client).get("pickers", {}).values()
					)
				)
			)
			pane = invoke(sid, host_block)
			again = open_picker(rex, sid, client, pane)
			assert again["existing"] and again["block_id"] == pane
			write(sid, pane, "UniqueAgentodonPickerTarget")
			wait(lambda: "UniqueAgentodonPickerTarget" in text(sid, pane))
			write(sid, pane, "\x12")
			time.sleep(0.2)
			write(sid, pane, "\r")
			wait(lambda: popup(sid) is None)
			wait(lambda: inspect()["selected"] == target_block)
			assert (
				next(a["state"] for a in inspect()["agents"] if a["block_id"] == target_block)
				== "idle"
			)
			for action in ("agents_next", "agents_previous"):
				rex.run("-C", client, "do", action, "-s", sid, "-b", target_block, "--json")
				assert inspect()["selected"] == target_block, "Navigation left the local session"
			# The docked sidebar and floating picker share a display name, not ownership.
			start(rex, sid, client)
			pane = invoke(sid, host_block)
			request(client, {"command": "hide", "session": sid})
			wait(lambda: not sidebar_blocks(rex.api("session.view", session=sid)))
			assert popup(sid) == pane, "Hiding the sidebar closed the picker"
			stop(rex, client, sid)
			assert popup(sid) == pane, "Stopping the sidebar closed the picker"
			write(sid, pane, "\x1b")
			wait(lambda: popup(sid) is None)
			assert inspect()["pid"] == before["pid"]
			print(
				json.dumps(
					{
						"floating_fzf_rendered": True,
						"esc_restores_focus": True,
						"ctrl_c_cancels": True,
						"external_close_cleans_up": True,
						"q_is_query_text": True,
						"repeated_open_reuses_popup": True,
						"enter_focuses_same_session_agent": True,
						"foreign_session_agents_hidden": True,
						"navigation_wraps_within_session": True,
						"picker_survives_sidebar_hide_and_stop": True,
						"completion_acknowledged": True,
						"sidebar_not_enabled": True,
						"same_service": True,
					},
					indent=2,
				)
			)
		finally:
			for layer, entry in list(load_registry(client).get("pickers", {}).items()):
				if entry["session_id"] in sessions:
					finish_picker(rex, entry["session_id"], client, layer)
			if native:
				rex.run("-C", client, "do", "client.window.close", "--json")
			for sid in sessions:
				rex.run("kill", sid)
			# Native window creation can make an empty random session. Only
			# remove a verified empty shell created during this test's opening.
			for sid in automatic:
				view = rex.api("session.view", session=sid)
				windows = view.get("windows", [])
				blocks = [b for w in windows for layer in w["layers"] for b in layer["blocks"]]
				if (
					len(windows) == 1
					and re.fullmatch(r"Window [0-9a-f]{8}", windows[0].get("label", ""))
					and len(blocks) == 1
					and blocks[0].get("label") == "shell"
				):
					process = rex.run(
						"block", "call", "-s", sid, "-b", blocks[0]["block_id"], "process"
					)
					status = rex.run(
						"block", "call", "-s", sid, "-b", blocks[0]["block_id"], "program_status"
					)
					if (process.get("foreground") or {}).get("name") in {
						"zsh",
						"bash",
						"sh",
					} and not status["records"]:
						rex.run("kill", sid)
			assert inspect()["pid"] == before["pid"]
			assert set(before["session_visibility"]) <= set(inspect()["session_visibility"])


if __name__ == "__main__":
	main()
