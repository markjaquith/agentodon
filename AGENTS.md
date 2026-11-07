# Agentodon

Standalone Python package with Rex Lua integration; macOS is the supported host.

- `src/agentodon/` is the runtime and packaged Lua/C resources.
- Use relative package imports. Rex launches `runtime.py` by absolute path.
- `python3 -m unittest discover -s tests -v` runs the offline tests.
- `uv build` builds a wheel and source distribution.
- Live tests are explicit; never run a test that stops a user's active service.
- Preserve work panes, tab focus, visibility, and width during runtime changes.
- Do not add recurring Rex API polling; use snapshots followed by events.
- Installation must preserve unrelated Rex config, symlinks, and backups.
- Use tabs for Python/Lua indentation and keep existing conventions.
- No publishing, remote creation, or release without explicit authorization.
