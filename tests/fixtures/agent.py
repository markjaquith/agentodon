"""Protocol fixture, not a real coding agent. Emits real Rex OSC 7501 reports."""

from pathlib import Path
import sys
import time

path = Path(sys.argv[1])
last = None
print("REX AGENTS PROTOCOL TEST FIXTURE (not an actual agent)", flush=True)
while True:
	state = path.read_text().strip()
	if state != last:
		print(f"\x1b]2;Rex protocol fixture - {state}\x07", end="", flush=True)
		print(f"\x1b]7501;state={state}:app=opencode\x07", end="", flush=True)
		last = state
	time.sleep(0.05)
