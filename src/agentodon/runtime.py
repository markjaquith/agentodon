"""Absolute-path entry point used by Rex, independent of its PATH or cwd."""

from pathlib import Path
import sys

if __package__ in {None, ""}:
	sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from agentodon.main import cli

if __name__ == "__main__":
	cli()
