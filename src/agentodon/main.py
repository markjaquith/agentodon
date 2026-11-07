#!/usr/bin/env python3
"""Agentodon: a live agent sidebar for Rex, backed by a snapshot and events."""

import argparse
import json
import os
from pathlib import Path
import queue
import sys
import time

from . import __version__
from .control import request
from .launcher import queue_toggle, shutdown, start, stop, toggle
from .model import Model
from .transport import Rex, Stream
from .ui import App


def main():
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("--version", action="version", version=f"Agentodon {__version__}")
	parser.add_argument(
		"command",
		choices=[
			"setup",
			"unsetup",
			"start",
			"stop",
			"shutdown",
			"ui",
			"serve",
			"toggle",
			"queue-toggle",
			"picker",
			"queue-picker",
			"picker-ui",
			"picker-action",
			"picker-finish",
			"show",
			"hide",
			"watch-visibility",
			"next",
			"previous",
			"resolve-next",
			"resolve-previous",
			"inspect",
			"snapshot",
			"focus",
		],
	)
	parser.add_argument("--config-dir", type=Path)
	parser.add_argument("--no-reload", action="store_true")
	parser.add_argument("--session", default=os.environ.get("REX_SESSION"))
	parser.add_argument("--client", default=os.environ.get("REX_CLIENT"))
	parser.add_argument("--block", default=None)
	parser.add_argument("--replace")
	parser.add_argument("--width", type=float)
	parser.add_argument("--no-attach", action="store_true")
	parser.add_argument("--directory", type=Path)
	parser.add_argument("--picker-action", choices=["next", "previous", "refresh", "periodic"])
	parser.add_argument("--layer")
	parser.add_argument("--fzf")
	args = parser.parse_args()
	if args.command in {"setup", "unsetup"}:
		from .setup import configure

		print(
			json.dumps(
				configure(
					args.config_dir, remove=args.command == "unsetup", reload=not args.no_reload
				),
				indent=2,
			)
		)
		return
	if args.command == "picker-action":
		from .picker import Cache

		if not args.directory or not args.picker_action:
			parser.error("picker-action requires --directory and --picker-action")
		print(
			Cache(args.directory).action(
				args.picker_action, int(os.environ.get("FZF_IDLE_TIME_MS", "0"))
			)
		)
		return
	rex = Rex()
	if args.command == "snapshot":
		model, events = Model(args.session), queue.Queue()
		stream = Stream(rex, events)
		stream.thread.start()
		try:
			deadline = time.monotonic() + 30
			while True:
				remaining = deadline - time.monotonic()
				if remaining <= 0:
					raise RuntimeError("Timed out waiting for the initial Rex snapshot")
				event = events.get(timeout=remaining)
				model.apply(event)
				if event.get("type") == "ready":
					print(json.dumps(model.snapshot(), indent=2))
					return
		finally:
			stream.close()
	client = rex.client(args.client)
	if args.command == "watch-visibility":
		from .shared import watch_visibility

		watch_visibility(client, args.session)
		return
	if args.command in {"start", "ui", "serve"} and not args.session:
		parser.error("Use --session, or run inside the Rex session to attach to")
	if args.command == "ui":
		App(rex, args.session, client, remote=True).run()
		return
	if args.command == "serve":
		from .shared import serve

		serve(App(rex, args.session, client, attach_session=not args.no_attach))
		return
	if args.command == "start":
		result = start(rex, args.session, client, args.replace, args.width)
	elif args.command == "stop":
		result = stop(rex, client, args.session)
	elif args.command == "shutdown":
		result = shutdown(rex, client)
	elif args.command == "toggle":
		result = toggle(rex, client, args.session)
	elif args.command == "queue-toggle":
		result = queue_toggle(client, args.session)
	elif args.command in {"picker", "queue-picker", "picker-ui", "picker-finish"}:
		from .picker import finish_picker, open_picker, queue_picker, run_picker

		if args.command == "picker":
			result = open_picker(rex, args.session, client, args.block)
		elif args.command == "queue-picker":
			result = queue_picker(client, args.session, args.block)
		elif args.command == "picker-ui":
			run_picker(rex, args.session, client, args.fzf)
			return
		else:
			result = finish_picker(rex, args.session, client, args.layer, args.block)
	else:
		result = request(
			client, {"command": args.command, "block": args.block, "session": args.session}
		)
	if result is not None:
		print(json.dumps(result, indent=2))


def cli():
	try:
		main()
	except (RuntimeError, OSError, ValueError, queue.Empty) as error:
		print(f"agentodon: {error}", file=sys.stderr)
		sys.exit(1)


if __name__ == "__main__":
	cli()
