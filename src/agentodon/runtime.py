"""Legacy absolute-path entry point; existing Rex panes hand off to Rust."""

from pathlib import Path
import sys

if __package__ in {None, ""}:
	sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from agentodon.main import cli

if __name__ == "__main__":
	cli()
