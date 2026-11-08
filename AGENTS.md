# Agentodon

Standalone Rust executable with Rex Lua integration; macOS is the supported host.

- `src/*.rs` is the runtime; `src/agentodon/*.lua` is the Rex-native integration.
- Lua resources are embedded in the executable and materialized to a content-addressed state directory.
- `cargo test --all-targets` runs offline Rust/Lua/PTY tests (Rex is always a test shim).
- `cargo build --release --locked` builds the executable; `cargo install --path . --locked` installs it.
- Live tests are explicit; never run a test that stops a user's active service.
- Preserve work panes, tab focus, visibility, and width during runtime changes.
- Do not add recurring Rex API polling; use snapshots followed by events.
- Installation must preserve unrelated Rex config, symlinks, and backups.
- Use rustfmt for Rust and tabs for Lua; run `cargo clippy --all-targets -- -D warnings`.
- The four small Python entrypoint files are migration bridges for existing live sessions, not a second implementation. Do not add Python runtime logic.
- No publishing, remote creation, or release without explicit authorization.
