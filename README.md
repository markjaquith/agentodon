# Agentodon

A live agent sidebar for **Rex**. Keep an eye on coding agents across your
windows, jump to the one that needs you, and tuck the sidebar away when you
want the space back.

Agentodon is an independent, unofficial integration, not affiliated with or
endorsed by Rex's developers. Initial support is **macOS**.

## Install

Requirements:

- Rex, with its CLI/API and Lua configuration support.
- Python **3.11+**.
- Apple's Command Line Tools (`xcode-select --install`), for the small read-only
  mouse-button helper. It needs no Accessibility permission.
- Recommended: [uv](https://docs.astral.sh/uv/).

From a checkout of this repository:

```sh
uv tool install .
agentodon setup
```

Alternatively, install with `pipx install .`. This project has no Python runtime
dependencies. It has not been published to a package index yet; install from
source or a built wheel, not `pip install agentodon` from an unrelated index.

`setup` adds a small managed block to `~/.config/rex/init.lua` and generates
`~/.config/rex/agentodon.lua`. It also creates an editable
`~/.config/rex/agentodon-config.lua` settings file **only if absent**.
It preserves your other settings and symlinks,
backs up an edited init file, validates the result, and reloads Rex. Its loader
uses absolute interpreter/package paths, so Rex does not need your shell's PATH.

For another config directory, or to configure before launching Rex:

```sh
agentodon setup --config-dir /path/to/rex --no-reload
```

## Configure keybindings

Edit **`~/.config/rex/agentodon-config.lua`**, not the generated `agentodon.lua`
module or the managed block in `init.lua`. Running `agentodon setup` again
refreshes the integration without overwriting your settings.

The default settings register all actions and bind Cmd-B, Option-J, and Option-K:

```lua
require("agentodon").setup({})
```

Override just the keys you want; omitted keys keep their defaults:

```lua
require("agentodon").setup({
	keys = {
		toggle = "cmd+shift+b",
		next = "alt+n",
		previous = "alt+p",
	},
})
```

Set an individual key to `false` to leave that action unbound. Or disable all
default bindings and bind the registered actions yourself:

```lua
require("agentodon").setup({ keys = false })

rex.bind("cmd+shift+b", "agents_toggle")
rex.bind("alt+n", "agents_next")
rex.bind("alt+p", "agents_previous")
```

Run `agentodon setup` to reload Rex after editing. The `?` help in the sidebar
reads the current Rex keymap when opened, so it reflects remapped or disabled
shortcuts. Calling `.setup()` again in the same config updates Agentodon's
bindings without registering duplicate actions or removing unrelated bindings.

## Use

Press **Cmd-B** in a Rex window. That's the boot button: it starts the shared
service if necessary, attaches the current session, and shows Agents.

| Control             | Behavior                                                |
| ------------------- | ------------------------------------------------------- |
| Cmd-B               | Start/show Agents if unattached; otherwise hide/show it |
| Option-J / Option-K | Focus the next / previous agent                         |
| Click an agent      | Focus its actual tab and pane                           |
| Mouse wheel         | Scroll the list                                         |
| `?` in the sidebar  | Show contextual keyboard help                           |

All opted-in sessions share **one background service per connected Rex app**,
one initial snapshot, and one live event feed. Agents are sorted by session/window
name, then tab and pane order. Names, status, and selection update from events,
not periodic API polling. Highlighting reflects current agent focus, not the
last agent you visited.

Each attached session has a persistent view in every tab, including new tabs.
Dragging a divider synchronizes the width across that session's tabs. Visibility
and saved width are independent between sessions. Hiding removes the views but
keeps the service tracking agents, so showing them restores current state.

Rex's layouts are session-scoped: **two native windows showing the same session
share its sidebar settings**. Separate sessions can opt in independently.

```sh
agentodon start       # attach this window/session, without toggling visibility
agentodon hide
agentodon show
agentodon toggle      # also starts/attaches if necessary
agentodon stop        # detach here; leave work panes and other sidebars running
agentodon inspect    # current service model and attached-session visibility
agentodon snapshot   # one-off server snapshot; no running service required
agentodon shutdown   # detach everywhere and stop the service
```

These commands use `REX_SESSION` and `REX_CLIENT` inside Rex. From another
terminal, specify targets explicitly, for example:

```sh
agentodon start --session SESSION_ID --client APP_LABEL_OR_ID
```

If multiple Rex app clients are connected, choose one with `--client`.

## Status and appearance

Agentodon recognizes OpenCode, Pi, Claude, Codex, Gemini, Aider, Amp, and Goose.
Status comes from Rex's **OSC 7501 program-status records**, not tab names or
guesses based on screen contents. A recognized agent that does not report status
appears gray/unknown. Support for lifecycle states depends on the agent's reports.

The default palette is Catppuccin Macchiato. If you use Herdr, compatible color
overrides in `~/.config/herdr/config.toml` are picked up automatically; Herdr is
not required. Explicitly renamed tabs keep their names; unnamed tabs use live
terminal titles instead of internal `Window …` identifiers.

## State and troubleshooting

- State/logs: `${XDG_STATE_HOME:-~/.local/state}/agentodon/`.
- Compiled mouse helper: `${XDG_CACHE_HOME:-~/.cache}/agentodon/`.
- Private local sockets: a user-only `agentodon-UID` directory under `$TMPDIR`.
- If the Rex CLI is not discoverable, set `AGENTODON_REX=/absolute/path/to/rex`.
  The standard macOS bundled-server location is also detected automatically.
- Key-triggered startup errors are recorded in `agentodon/toggle.log` under the
  state directory. Run `agentodon start` directly for an immediate error message.
- After moving/reinstalling the package, run `agentodon setup` again to refresh
  Rex's interpreter/package paths. Shut down the service before upgrading it.

To remove the integration:

```sh
agentodon shutdown
agentodon unsetup
uv tool uninstall agentodon
```

`unsetup` removes only Agentodon's managed config block/loader. It leaves your
editable `agentodon-config.lua`, other Rex settings, backups, and saved state
intact, so a later setup can reuse your preferences.

## Development and verification

```sh
uv tool install --editable .
agentodon setup
python3 -m unittest discover -s tests -v
uv build
```

Binding tests use Lua or LuaJIT (and skip when neither is installed). CI installs
Lua to run them; this is not an Agentodon runtime dependency.

Explicit live tests require a running Rex server. The visibility test owns an
isolated session and socket. The multiwindow test requires a running Agentodon
service and only attaches/detaches its own disposable sessions:

```sh
python3 tests/agentodon-visibility-live.py
python3 tests/agentodon-multiwindow-live.py
```

`tests/agentodon-live.py` is an additional window-opening integration test. It
refuses before mutation if a sidebar service is already running. Protocol
fixtures are labeled test programs, not real coding agents. Live tests must not
stop or replace a user's existing service.
