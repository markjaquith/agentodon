# Agentodon

Your agent sidebar and switcher for Rex. See which coding agents are working or
need your attention, and jump to their tabs and panes.

The sidebar, switcher, and navigation stay within the current session across its
tabs and panes. Agentodon never switches you to another session or native window.

macOS only. An unofficial Rex integration.

## Install

You'll need Rex with CLI/API and Lua support, Python 3.11+, and
[uv](https://docs.astral.sh/uv/). Install Apple's Command Line Tools with
`xcode-select --install` if you haven't already. The floating switcher also
requires fzf 0.74+ (`brew install fzf`).

```sh
git clone https://github.com/markjaquith/agentodon.git
cd agentodon
uv tool install .
agentodon setup
```

`setup` configures and reloads Rex, preserving your existing settings. Agentodon
isn't published to PyPI; install from this repository.

## Use

| Shortcut            | Action                            |
| ------------------- | --------------------------------- |
| Cmd-B               | Show or hide the sidebar          |
| Cmd-O               | Open the agent switcher           |
| Option-J / Option-K | Jump to the next / previous agent |
| `?` in the sidebar  | Show keyboard help                |

Click an agent to focus it. In the switcher, use Tab / Shift-Tab to cycle
Attention, Working, and All; type to filter; Enter to focus; Esc to cancel.

A solid green dot means a completed agent you haven't viewed yet. A hollow green
dot means idle or already viewed. Status reporting depends on the agent's Rex
integration.

## Configure

Edit `~/.config/rex/agentodon-config.lua` to override shortcuts:

```lua
require("agentodon").setup({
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
If Rex or fzf can't be found, set `AGENTODON_REX` or `AGENTODON_FZF` to its absolute
path. After reinstalling or moving Agentodon, run `agentodon setup` again.

To uninstall:

```sh
agentodon shutdown
agentodon unsetup
uv tool uninstall agentodon
```

## Development

Install [mise](https://mise.jdx.dev/), then set up the development tools and hooks:

```sh
mise install
mise exec -- hk install --mise
```

Pre-commit formats changed Python, Lua, and site/docs files. Pre-push checks
formatting and Python lint without changing files. Run `mise exec -- hk check --all`
to check everything, or `mise exec -- hk fix --all` to format it.

```sh
uv tool install --editable .
agentodon setup
python3 -m unittest discover -s tests -v
uv build
```

GitHub Actions runs lint, offline tests on Python 3.11 and 3.14, package builds,
and the site build/tests. Live Rex tests are manual only.

See [`site/README.md`](site/README.md) for the website.

### Sidebar internals

`layout.lua` registers the Agents sidebar with one `sidebar.register({...})` call.
`sidebar.lua` owns the event-driven per-tab layout, saved divider width, visibility
stream, and returning focus to the last work pane. Its configuration supplies the
Rex block (title and content command), ownership labels, excluded labels, state/log
paths, pointer helper, and visibility command. The content command owns rendering
and keyboard handling; agent tracking and shortcuts stay outside the layout module.

The registration accepts `placement = "left"` (the default), `"right"`, `"top"`,
or `"bottom"`. `size = 0.2` is the initial fraction occupied by the bar along that
axis; a saved divider size takes precedence. Right and bottom bars convert this
fraction to Rex's before-side split ratio automatically. These are internal Lua
registration options; the CLI and installed Agents configuration remain unchanged.

## License

[MIT](LICENSE)
