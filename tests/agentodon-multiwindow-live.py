"""Opt-in session integration test; never stops an existing user's service."""

import json
import os
from pathlib import Path
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
from agentodon.control import request
from agentodon.launcher import start, stop
from agentodon.transport import Rex


def main():
	rex = Rex()
	client = rex.client(os.environ.get("REX_CLIENT"))
	original = request(client, {"command": "inspect"})
	pid = original["pid"]
	created = []
	attached = []

	def wait(predicate):
		deadline = time.monotonic() + 15
		while time.monotonic() < deadline:
			value = predicate()
			if value:
				return value
			time.sleep(0.05)
		raise AssertionError("Multiwindow live test timed out")

	def views(session):
		return [
			b["block_id"]
			for w in rex.api("session.view", session=session)["windows"]
			for layer in w["layers"]
			for b in layer["blocks"]
			if b.get("label") == "Agents"
		]

	with tempfile.TemporaryDirectory(
		prefix="rex-multiwindow-", dir=os.environ.get("TMPDIR")
	) as tmp:
		try:
			for label in ["ZZZ Window test", "AAA Window test", "Unattached window test"]:
				state = Path(tmp) / label
				state.write_text("idle")
				item = rex.run(
					"new",
					label,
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
				created.append(item["session_id"])
			first, second, unused = created
			# The installed key action must opt in, not merely toggle existing views.
			rex.run("-C", client, "do", "agents_toggle", "-s", first, "--json")
			wait(lambda: len(views(first)) == 1)
			attached.append(first)
			for sid in [first, second]:
				result = start(rex, sid, client, width=0.28)
				if sid not in attached:
					attached.append(sid)
				assert result["service_pid"] == pid
				request(client, {"command": "show", "session": sid})
				wait(lambda: len(views(sid)) == 1)
			assert not views(unused), "Unattached window acquired a sidebar"
			wait(
				lambda: all(
					any(
						a["session_id"] == sid
						for a in request(client, {"command": "inspect"})["agents"]
					)
					for sid in created
				)
			)
			agents = request(client, {"command": "inspect"})["agents"]
			assert [a["workspace"].casefold() for a in agents] == sorted(
				a["workspace"].casefold() for a in agents
			)
			other_view = views(second)
			request(client, {"command": "toggle", "session": first})
			wait(lambda: not views(first))
			assert views(second) == other_view
			stop(rex, client, first)
			attached.remove(first)
			assert views(second) == other_view
			assert request(client, {"command": "inspect"})["pid"] == pid
			rex.run("-C", client, "do", "agents_toggle", "-s", first, "--json")
			attached.append(first)
			wait(lambda: len(views(first)) == 1)
			assert request(client, {"command": "inspect"})["pid"] == pid
			print(
				json.dumps(
					{
						"one_shared_service": True,
						"cmd_b_starts_unattached_session": True,
						"cmd_b_shows_previously_hidden_stopped_session": True,
						"independent_visibility": True,
						"independent_stop_and_reattach": True,
						"sorted_by_window": True,
					},
					indent=2,
				)
			)
		finally:
			for sid in attached:
				stop(rex, client, sid)
			for sid in created:
				rex.run("kill", sid)
			current = request(client, {"command": "inspect"})
			assert current["pid"] == pid
			assert set(original["session_visibility"]) <= set(current["session_visibility"])
			assert not set(created) & set(current["session_visibility"])


if __name__ == "__main__":
	main()
