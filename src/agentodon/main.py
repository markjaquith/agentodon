"""Migration bridge for already-running Python-backed Rex sessions, not a runtime."""

import os
from pathlib import Path
import sys


def cli():
	root = Path(__file__).resolve().parents[2]
	candidates = [
		os.environ.get("AGENTODON_BINARY"),
		root / "target/release/agentodon",
		root / "target/debug/agentodon",
	]
	for candidate in candidates:
		if candidate and Path(candidate).is_file() and os.access(candidate, os.X_OK):
			os.execv(str(candidate), [str(candidate), *sys.argv[1:]])
	raise SystemExit("Build the Rust runtime with `cargo build --release`, or set AGENTODON_BINARY")
