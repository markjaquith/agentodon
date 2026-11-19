# Verification

`cargo test --all-targets --locked` is offline: runtime tests use a private Rex
shim and test-owned sockets/processes, never the user's Rex service. Install Lua
or LuaJIT and fzf 0.74+ to include Lua and picker/PTY checks; those checks report a
skip when their optional executable is unavailable.

- `fixtures/model.jsonl`: 44 complete model histories captured from the original
  37 Python model/completion tests. Rust replays every event, navigation,
  acknowledgement, and history restoration against the expected snapshots and
  persisted history, not just final output.
- `lua/`: native Lua ports of the original action, stream, and sidebar regression
  scenarios (including all four placements and multi-bar repairs).
- `core.rs`, `runtime.rs`: IPC, persistence, scoping, bounded requests, setup
  rollback, cold snapshots, and the absence of recurring Rex API polling.
- `setup.rs`, `picker.rs`, `ui.rs`: pure behavior and isolated filesystem checks.
- `sidebars.rs`, `lua/api.lua`, and runtime/layout scenarios: replacement,
  coexistence, exclusive groups, session isolation, persistence failure, custom
  command execution, individual controls, and focus restoration when hiding.
- `terminal.rs`: real PTYs for mouse/keyboard behavior, readline filtering, fzf
  view changes, Ctrl-C, SIGTERM, and terminal restoration.
- `coordination.rs`: simultaneous-device election, visibility forwarding,
  app-targeted navigation, ownership handoff, follower shutdown, preserved
  catalog/visibility/width, and picker/duplicate-label isolation. Lua tests
  exercise topology and controller-exit events; PTY tests reject ambiguous
  multi-device sidebar input.

The old Python live scripts are replaced by an explicit, ignored Rust smoke test:

```sh
cargo build --example protocol-fixture
cargo test --test live -- --ignored --nocapture
```

This requires an already-running Agentodon service and creates disposable Rex
sessions. It stops only its own session controllers and never stops/restarts the
shared service. It does not replace the former live scripts' full native-window
and popup coverage; those interactions still need manual verification after a
runtime migration. Never run live tests automatically during development.
