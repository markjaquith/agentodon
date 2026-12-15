# Sidebar API

A sidebar is a named terminal program plus placement, sizing, focus, and visibility
policy. You supply the content; Agentodon handles the Rex layout and controls.

Configure the whole set once in `~/.config/rex/agentodon-config.lua`. No state paths,
pointer helpers, visibility streams, or Rex layout plumbing are required.

## Keep Agents and add your own

```lua
local app = require("agentodon")

app.setup({
	sidebars = {
		app.agents(),
		{
			id = "files",
			title = "Files",
			command = { "yazi" },
			placement = "right",
			size = 0.25,
			focus = "retain",
			keys = { toggle = "cmd+e" },
		},
	},
})
```

Both bars start hidden. Press Cmd-B to show Agents, then Cmd-E to show Files
beside it. Cmd-E again hides Files, leaving Agents alone.

Omitting `sidebars` preserves the default single Agents sidebar and existing
shortcuts. An explicit nonempty list is the complete set: there are no implicit
additions. Install the content programs you reference (`yazi` in these examples);
executables are checked before changing a layout.

### Opt in to graphics for Agents

```lua
local app = require("agentodon")
app.setup({ sidebars = { app.agents({ renderer = "graphics" }) } })
```

On macOS with Rex's Kitty graphics support, this draws agent cards in the system
font. Click targets, scrolling, keyboard navigation, and focus work as before.
Text is the default and is used when pane geometry or bitmap rendering is
unavailable; graphics cards are not drawn on top of text. Help always uses
text. The cards redraw on terminal resize, including pixel-size
changes, without polling Rex. To try the renderer in a standalone pane without
reconfiguring your sidebar, run `agentodon ui --graphics` inside Rex.

The `[-]` and `[+]` footer buttons change card text size without resizing the
pane. All graphics sidebars with the same ID in that Rex app update together,
including across sessions, and remember the setting. The text renderer uses
Rex's font size instead.

When upgrading, the running Agentodon service must also be on a version that
understands `renderer`. Building or installing does not restart it; run
`agentodon restart` afterward.

## Replace Agents

Leave `app.agents()` out of the list:

```lua
local app = require("agentodon")

app.setup({
	sidebars = {
		{
			id = "files",
			title = "Files",
			command = { "yazi" },
			focus = "retain",
			visible = true,
		},
	},
})
```

Cmd-B now toggles Files, because the **first sidebar is the default target**.
Agent tracking, the floating agent picker, and next/previous-agent shortcuts still
work independently of whether an Agents sidebar is registered.

## Only one visible at a time

Assign the same `exclusive` group to the alternatives:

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
		{
			id = "logs",
			title = "Logs",
			command = { "/absolute/path/to/my-log-viewer" },
			placement = "bottom",
			size = 0.15,
			keys = { toggle = "cmd+shift+l" },
		},
	},
})
```

Showing Files hides Agents; showing Agents hides Files. Logs is independent and
can remain visible beside either one. Groups are **at most one**, not exactly one:
hiding the active member leaves the group empty. Nothing automatically reopens.

| Operation on Files                | Result                                       |
| --------------------------------- | -------------------------------------------- |
| `show` / `activate` while hidden  | Shows Files; hides its exclusive peers       |
| `show` / `activate` while visible | Keeps Files visible; does not toggle it off  |
| `hide`                            | Hides Files only; does not select a fallback |
| `toggle` while hidden             | Same as `show`                               |
| `toggle` while visible            | Same as `hide`                               |

The service changes the whole visibility map in one command and persists it
atomically. The layout controller removes hidden bars before adding their
replacements. Groups and visibility apply to **one Rex session across its tabs**,
not across native windows or unrelated sessions.

Only one member of a group may declare `visible = true`. If previously independent
visible bars are put into a new group, the first visible member in registration
order wins when that configuration is applied.

## Definition options

| Option      | Default                  | Meaning                                                                                                |
| ----------- | ------------------------ | ------------------------------------------------------------------------------------------------------ |
| `id`        | Required                 | Stable identifier: lowercase letter first, then lowercase letters, digits, `-`, `_`; max 64 characters |
| `title`     | Required                 | Human-readable terminal title                                                                          |
| `command`   | Required for custom bars | Nonempty argv array, **not** a shell command string                                                    |
| `placement` | `"left"`                 | `"left"`, `"right"`, `"top"`, or `"bottom"`                                                            |
| `size`      | `0.2`                    | Initial fraction along that axis, between 0 and 1; saved divider size takes precedence                 |
| `focus`     | `"return"`               | Return typing focus to the last work pane, or `"retain"` for an interactive program                    |
| `visible`   | `false`                  | Initial visibility for a newly registered ID; saved preferences take precedence                        |
| `exclusive` | None                     | Named at-most-one-visible group                                                                        |
| `cwd`       | Rex's default            | Existing absolute working directory                                                                    |
| `keys`      | None                     | `{ show = "…", hide = "…", toggle = "…" }`; individual values may be `false`                           |

`app.agents({...})` provides `id = "agents"`, `title = "Agents"`, the built-in
content, and `visible = false`. It accepts the placement, size, focus, visibility,
group, and shortcut options above. Use a custom definition, rather than overriding
its `command`, to replace the content. The `agents` ID is reserved for this preset.

Registration order is **outermost to innermost**. Each bar wraps the remaining work
region; sizes are fractions of that region, not fixed terminal columns or rows.
You can register multiple bars on the same edge. Each ID gets its own saved size.

IDs—not titles—identify bars and saved preferences. Changing a title does not reset
visibility or width. Custom bars use reserved ownership labels so a work pane
called “Files” is never mistaken for the Files sidebar. Don't manually assign
`Agentodon sidebar:` labels to ordinary work panes.

## CLI controls

```sh
agentodon show --sidebar files
agentodon hide --sidebar files
agentodon toggle --sidebar files
agentodon inspect

# Explicit scope when outside Rex, or when multiple apps are available:
agentodon show --sidebar files --session SESSION_ID --client "Mac Studio"
```

Without `--sidebar`, show/hide/toggle and Cmd-B target the first configured bar.
`show` and `hide` are idempotent. Unknown IDs are errors; they never fall back to
Agents or close a work pane.

On an unattached session, `show` or `toggle` starts the controller and shows the
target. `hide` only records the hidden preference: it does **not** start a service
or create bars. `start` attaches the configured set without overriding remembered
visibility. `stop` turns Agentodon off for that session, including tab naming; it
is not a synonym for hiding one member.

Sidebars are only a view. Tab naming runs in the same session controller whether
or not any bar is shown. A bar whose executable or `cwd` is missing, an
unreadable sidebar config (the session's saved set is used instead), or a bar that
fails to appear is reported as a warning in `start`'s output and never stops the
controller.

`inspect` includes `sidebars` (definitions and current visibility for the selected
session) and `session_sidebars` (visibility maps for attached sessions). Legacy
`visible` and `session_visibility` fields describe each session's default bar.

## Lua controls and shortcuts

Every definition automatically registers palette actions:

```text
sidebar_files_show
sidebar_files_hide
sidebar_files_toggle
```

Usually the definition's `keys` table is enough. For custom actions, get a handle:

```lua
local files = app.sidebar("files")

rex.action({
	name = "open_project_files",
	title = "Open Project Files",
	category = "Project",
	run = files.show,
})

-- Or use a handle inside a Rex action callback:
rex.action({
	name = "activate_project_files",
	title = "Activate Project Files",
	category = "Project",
	run = function(ctx)
		files:activate(ctx) -- alias for show; same exclusive-group policy
	end,
})

rex.bind("cmd+shift+e", files.actions.toggle)
```

Handles expose `show`, `hide`, `toggle`, `activate`, and action names in `actions`.
Methods accept the caller's Rex action context; they cannot silently choose a
different session. They queue detached work so layout RPCs never run inside the
key callback. The return value means **queued**, not “already rendered.”

`keys = false` at the top level disables built-in shortcuts, not explicitly
configured per-sidebar keys. Duplicate sidebar keys and collisions with built-in
keys are rejected. To give a custom bar Cmd-B explicitly, disable the built-in
binding with `keys = { toggle = false }` first. Repeated setup removes only the
key/action pairs Agentodon previously installed; it preserves unrelated bindings.

## Content process contract

Commands run directly, with no implicit shell. Spaces, quotes, and shell operators
inside arguments remain literal. Opt into a shell explicitly if you need one:

```lua
command = { "/bin/sh", "-lc", "exec my-status-command" }
```

Exact argv tokens `"{session}"`, `"{client}"`, and `"{binary}"` expand to the target
session, the Rex app (its label, which survives app restarts, or its client ID if it has
no label; either works with `rex -C`), and Agentodon executable. Substrings aren't expanded.
The command also receives `REX_SESSION`, `REX_CLIENT`, and `AGENTODON_SIDEBAR` in
its environment.

Use `focus = "retain"` for file browsers and other keyboard-driven programs.
Showing a bar never steals work-pane focus; click it to begin typing. Hiding a
focused interactive bar restores the last surviving work pane, not a peer bar.
The content program owns its rendering, keyboard handling, and terminal cleanup.

**Hiding closes the sidebar's terminal process. Showing starts it again.** It is
not process suspension or an offscreen cache; content that must survive hiding
should keep its data/service outside the terminal, like the Agents tracker does.

## Apply configuration

1. Edit `agentodon-config.lua`.
2. Run `agentodon setup` to validate/reload the managed Rex integration.
3. Run `agentodon start` in each session where you want the new configuration,
   or `agentodon restart` to apply it to every session Agentodon is running in.

Setup only registers definitions, actions, and bindings. Config checking never
starts content programs, changes layouts, or writes sidebar visibility state.
State and layout directories are created automatically when applying a set.

An unchanged set reuses its controller. Applying a changed set replaces only its
owned sidebar terminals and retains existing IDs' visibility and saved sizes.
Work panes and their internal split layouts are untouched. Sessions can retain
different applied sets until you update them; a visibility command also applies
the current set to its target session when needed.

**Upgrading from the initial Rust build:** install/build this version and run
`agentodon setup`, then explicitly restart the shared service once before using
the new controls. Older running services are detected and rejected rather than
misinterpreting `--sidebar` as a request to toggle Agents. No build, setup, or test
automatically restarts the user's service. See the main README's migration notes.

## Implementation boundary

`bar-api.lua` implements the public Lua interface. Rust validates and persists the
catalog and visibility policy and prepares content commands. `layout.lua` makes
one registration with the generic `sidebar.lua` layout engine. That engine uses
snapshots followed by events—never recurring Rex API polling—to reconcile all
currently visible bars. Its older low-level registration form remains internal;
applications should use `app.setup({ sidebars = ... })`.
