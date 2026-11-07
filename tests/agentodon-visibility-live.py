"""Isolated live visibility test: owns a session/socket, never a user's sidebar."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from agentodon.control import request
from agentodon.launcher import HERE, pointer_helper
from agentodon.shared import watch_visibility
from agentodon.service import Service
from agentodon.transport import Rex
from agentodon.ui import App


def worker():
	# Private synthetic client: no app discovery or user navigation in this test.
	parser = argparse.ArgumentParser()
	parser.add_argument("command")
	parser.add_argument("--session")
	parser.add_argument("--client", required=True)
	args = parser.parse_args()
	if args.command == "watch-visibility":
		watch_visibility(args.client, args.session)
	elif args.command == "ui":
		App(Rex(), args.session, args.client).run()
	elif args.command == "serve":
		Service(Rex(), args.session, args.client).run()


def test():
	rex = Rex()
	client = "visibility-test-" + uuid.uuid4().hex
	service = controller = session = None

	def wait(predicate):
		deadline = time.monotonic() + 15
		while time.monotonic() < deadline:
			try:
				value = predicate()
				if value:
					return value
			except (RuntimeError, OSError, KeyError):
				pass
			time.sleep(0.05)
		raise AssertionError("Visibility live test timed out")

	def inspect():
		return request(client, {"command": "inspect"})

	def views():
		return [
			b["block_id"]
			for w in rex.api("session.view", session=session)["windows"]
			for layer in w["layers"]
			for b in layer["blocks"]
			if b.get("label") == "Agents"
		]

	with tempfile.TemporaryDirectory(prefix="rex-visibility-", dir=os.environ.get("TMPDIR")) as tmp:
		root = Path(tmp)
		env = {**os.environ, "XDG_STATE_HOME": str(root / "state")}
		state = root / "fixture-state"
		state.write_text("idle")
		width = root / "width.json"
		width.write_text('{"ratio":0.27}\n')
		with (
			(root / "service.log").open("w") as service_log,
			(root / "layout.log").open("w") as layout_log,
		):
			try:
				created = rex.run(
					"new",
					"Visibility Test",
					"--window",
					"Fixture",
					"--json",
					"--shell",
					"none",
					"--",
					sys.executable,
					str(ROOT / "tests/fixtures/agent.py"),
					str(state),
				)
				session = created["session_id"]
				block = created["initial_windows"][0]["block_ids"][0]
				service = subprocess.Popen(
					[sys.executable, __file__, "serve", "--session", session, "--client", client],
					env=env,
					stdout=service_log,
					stderr=subprocess.STDOUT,
				)
				wait(lambda: inspect()["connected"])
				controller = subprocess.Popen(
					[
						rex.path,
						"do",
						"-s",
						session,
						str(HERE / "layout.lua"),
						f"client={client}",
						f"python={sys.executable}",
						f"main={Path(__file__).resolve()}",
						f"pointer={pointer_helper()}",
						f"state={width}",
						f"log={root / 'layout.jsonl'}",
						"--fail-fast",
					],
					env=env,
					stdout=layout_log,
					stderr=subprocess.STDOUT,
				)
				wait(lambda: len(views()) == 1)
				pid = inspect()["pid"]
				request(client, {"command": "toggle"})
				wait(lambda: not views())
				assert not inspect()["visible"] and inspect()["pid"] == pid
				state.write_text("working")
				wait(
					lambda: any(
						a["block_id"] == block and a["state"] == "working"
						for a in inspect()["agents"]
					)
				)
				extra = rex.run("window", "new", "-s", session, "Hidden", "--focus=false", "--json")
				time.sleep(0.25)
				assert not views(), "A hidden tab acquired a sidebar"
				request(client, {"command": "toggle"})
				wait(lambda: len(views()) == 2)
				wait(
					lambda: all(
						abs(w["layers"][0]["layout"]["split"]["ratio"] - 0.27) < 0.000001
						for w in rex.api("session.view", session=session)["windows"]
					)
				)
				assert inspect()["pid"] == pid and inspect()["connected"]
				wait(
					lambda: all(
						"opencode"
						in rex.run(
							"block",
							"call",
							"-s",
							session,
							"-b",
							bid,
							"format",
							'{"format":"text","trim":true}',
						)["content"]
						for bid in views()
					)
				)
				# Finishing away from the agent is unviewed, even when its tab
				# retains a focused pane in the background. Focus acknowledges it.
				rex.api("session.focus_block", session=session, block_id=extra["block_ids"][0])
				wait(lambda: inspect()["selected"] != block)
				state.write_text("done")

				def completion():
					return next(a["state"] for a in inspect()["agents"] if a["block_id"] == block)

				wait(lambda: completion() == "done")
				rex.api("session.focus_block", session=session, block_id=block)
				wait(lambda: completion() == "idle")
				assert any(
					r["state"] == "done"
					for r in rex.run("block", "call", "-s", session, "-b", block, "program_status")[
						"records"
					]
				)
				rex.api("session.focus_block", session=session, block_id=extra["block_ids"][0])
				wait(lambda: inspect()["selected"] != block)
				assert completion() == "idle"
				assert service.poll() is None and controller.poll() is None
				print(
					json.dumps(
						{
							"same_service_while_hidden": True,
							"hidden_state_updates": True,
							"hidden_new_tabs": True,
							"saved_width_restored": True,
							"current_state_rendered": True,
							"completion_unviewed_until_focused": True,
							"viewed_completion_stays_idle": True,
						},
						indent=2,
					)
				)
			finally:
				if controller:
					controller.terminate()
					controller.wait(timeout=5)
				if service:
					service.terminate()
					service.wait(timeout=5)
				if session:
					rex.run("kill", session)


if __name__ == "__main__":
	if len(sys.argv) > 1:
		worker()
	else:
		test()
