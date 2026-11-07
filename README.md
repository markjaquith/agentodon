# Agentodon

Your agent sidebar and switcher for Rex. See which coding agents are working or
need your attention, and jump to their tabs and panes.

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

```sh
uv tool install --editable .
agentodon setup
python3 -m unittest discover -s tests -v
uv build
```

See [`site/README.md`](site/README.md) for the website.

## License

[MIT](LICENSE)
