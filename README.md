# Agentodon

Your agent sidebar and switcher for Rex. See which coding agents are working or
need your attention, and jump to their tabs and panes.

The sidebar, switcher, and navigation stay within the current session across its
tabs and panes. Agentodon never switches you to another session or native window.

macOS only. An unofficial Rex integration.

## Install

You'll need Rex with CLI/API and Lua support and a stable
[Rust toolchain](https://rustup.rs/). Install Apple's Command Line Tools with
`xcode-select --install` if you haven't already. The floating switcher also
requires fzf 0.74+ (`brew install fzf`).

```sh
git clone https://github.com/markjaquith/agentodon.git
cd agentodon
cargo install --path . --locked
agentodon setup
```

`setup` configures and reloads Rex, preserving your existing settings. Add
`~/.cargo/bin` to your PATH. Agentodon isn't published to crates.io; install from
this repository. The installed executable embeds its Lua resources and does not
require Python or a separate C helper.

On macOS, `setup` also installs a login service that starts Agentodon when the
local or authenticated remote macOS Rex app attaches to a session, including after a reboot. It restores saved
sidebar visibility and sizes without switching tabs or taking focus. Hidden
sidebars stay hidden. The service takes a startup snapshot and then listens for
events; it does not poll Rex. `setup --no-reload` only writes the Rex integration
and does not install or change the login service.

## Use

| Shortcut            | Action                            |
| ------------------- | --------------------------------- |
| Cmd-B               | Show or hide the sidebar          |
| Cmd-O               | Open the agent switcher           |
| Option-J / Option-K | Jump to the next / previous agent |
| `?` in the sidebar  | Show keyboard help                |

In Kitty graphics mode, click `[-]` or `[+]` at the bottom of the Agents pane
to change the card text size, or press `-` or `+` while the pane has keyboard
focus. The setting is saved and shared across sidebars with the same ID in the
same Rex app. It does not change the pane size or the font in other terminals.
In text mode, the sidebar uses Rex's terminal font size.

Click an agent to focus it. In the switcher, use Tab / Shift-Tab to cycle
Attention, Working, and All; type to filter; Enter to focus; Esc to cancel.

A solid green dot means a completed agent you haven't viewed yet. A hollow green
dot means idle or already viewed. Three pulsing dots mean the agent is working.
Status reporting depends on the agent's Rex integration.

### Connected devices

Devices viewing the same Rex session share **one sidebar layout controller**.
Other devices join that controller instead of creating competing sidebars.
Visibility, sidebar definitions, and sizes are shared; the first device's
configuration remains authoritative until it is deliberately reconfigured.
Completion/viewed history and navigation tracking remain per app.

Shortcuts and switchers target the app that invoked them. Rex layouts, pane
focus, and floating picker terminals are still session-wide—not private device
overlays. Agentodon never reuses another app's picker. Shared sidebar terminal
input has no device identity: when multiple apps are attached, click/keyboard
navigation in the sidebar displays a message instead of guessing a device.
Use the agent switcher or navigation shortcuts on your device instead.

When the coordinating app disconnects, a remaining enabled macOS app takes over.
Controller exits also trigger recovery. Handoff keeps the saved catalog,
visibility, and sizes; only Agentodon sidebar content is rebound, never work
panes. Reconnecting devices join the current coordinator without taking it back.
All reconciliation is event-driven, with bounded startup retries, not polling.
If no enabled app remains, there is no handoff until one attaches.

Agentodon runs on the **macOS Rex server host**, where the Rex configuration,
session locks, and state directory live. Connected Macs do not need to share
their home directories or synchronize state. Install on each Rex server you
use; separate servers remain independent. On a host, use the same state
directory for all Agentodon commands. Remote autostart accepts authenticated,
untagged Tailscale macOS app connections; anonymous connections and other local
users are not automatically started.

`agentodon stop` stops the session's shared sidebar and suspends its autostart
until an explicit `start`, `show`, or `toggle`. Shutting down a follower app's
tracker leaves the shared sidebar alone; shutting down its coordinator stops
that session's sidebar too.

After upgrading from an older version, restart Agentodon once before enabling
coordination. Existing trackers are version-checked rather than silently
mixed with the new protocol; existing controllers are discovered rather than
duplicated:

```sh
agentodon shutdown
agentodon setup
agentodon start
```

Run `start` in each session you want to resume. Work panes stay running.

## Configure

Edit `~/.config/rex/agentodon-config.lua` to override shortcuts:

```lua
require("agentodon").setup({
	autostart = true, -- Set false to disable automatic startup.
	keys = {
		toggle = "cmd+shift+b",
		picker = "cmd+shift+o",
	},
})
```

Omitted keys keep their defaults; set a key to `false` to disable it. Run
`agentodon setup` after editing to reload Rex.

## Maintenance

Run these inside Rex:

```sh
agentodon stop       # Detach this session's sidebar
agentodon inspect    # Inspect current state
agentodon shutdown   # Stop Agentodon everywhere; leave work panes intact
```

Logs and state live in `~/.local/state/agentodon/` (or `$XDG_STATE_HOME/agentodon/`).
Startup failures are logged in `autostart.log` there. The login service is
`~/Library/LaunchAgents/com.agentodon.autostart.plist`; `unsetup` removes it.
Set `AGENTODON_STATE_DIR` to use a different directory for Agentodon alone.
If Rex or fzf can't be found, set `AGENTODON_REX` or `AGENTODON_FZF` to its absolute
path. After reinstalling or moving Agentodon, run `agentodon setup` again.

To uninstall:

```sh
agentodon shutdown
agentodon unsetup
cargo uninstall agentodon
```

## Development

Install [mise](https://mise.jdx.dev/), then set up the development tools and hooks:

```sh
mise install
mise exec -- hk install --mise
```

Pre-commit formats Rust, Lua, and site/docs files. Pre-push checks formatting and
Clippy without changing files. Run `mise exec -- hk check --all`
to check everything, or `mise exec -- hk fix --all` to format it.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
cargo build --release --locked
```

GitHub Actions runs lint, offline tests on macOS and Linux, release-profile builds,
and the site build/tests. macOS remains the supported runtime host. See
[`tests/README.md`](tests/README.md) for regression coverage and opt-in live checks.

See [`site/README.md`](site/README.md) for the website.

## Custom sidebars

Edit `~/.config/rex/agentodon-config.lua`. Include `agents()` to keep Agents;
omit it to replace Agents with your own content. Give bars the same `exclusive`
name if showing one should hide the other:

```lua
local app = require("agentodon")

app.setup({
	sidebars = {
		app.agents({ exclusive = "primary" }),
		{
			id = "files",
			title = "Files",
			command = { "yazi" },
			focus = "retain",
			exclusive = "primary",
			keys = { toggle = "cmd+e" },
		},
	},
})
```

Omit `exclusive` to allow both bars at once. The first configured sidebar is the
default target for Cmd-B and commands without `--sidebar`.

```sh
agentodon show --sidebar files
agentodon hide --sidebar files
agentodon toggle --sidebar files
```

Visibility and size are remembered per sidebar, per Rex session. Read the
[sidebar API guide](docs/sidebars.md) for replacement/coexistence recipes, Lua
handles, all four placements, lifecycle behavior, and how to apply configuration.

### Migrating a running Python installation

Build with `cargo build --release --locked`, install with Cargo, and run
`~/.cargo/bin/agentodon setup`. Existing socket messages, completion history,
visibility, widths, and Rex settings remain compatible. Setup does not restart
your service or replace existing panes.

The four small Python entrypoint files in `src/agentodon/` are migration bridges
only: old absolute-path pane commands and old console entrypoints exec the Rust
binary from `target/release` (or `AGENTODON_BINARY`). There is no Python runtime
implementation. Keep the bridges and the built binary while old sessions still
reference this checkout. A running Python tracker remains Python until you
explicitly stop it; it is not hot-replaced during a build or installation.

When ready, inspect the attached sessions, run `agentodon shutdown`, then run
`agentodon start` in each session you want attached. This briefly removes
Agentodon's bars/pickers, not your work panes. Confirm `command -v agentodon`
points at the Cargo-installed binary before removing an old uv installation.

## License

[MIT](LICENSE)
