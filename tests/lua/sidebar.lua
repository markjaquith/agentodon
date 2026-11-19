-- Offline regression scenarios ported from the original Python test runner.
local harness =
	[====[-- Offline Rex layout model: never connects to or changes a running Rex session.
local callbacks, timers, sequence = {}, {}, 0
local windows = {
	{
		window_id = "tab",
		focused_block_id = "work",
		layers = {
			{
				kind = "tiled",
				layout = { block_id = "work" },
				blocks = { { block_id = "work", label = "shell" } },
			},
		},
	},
}
local active = "tab"
local activations = {}
local visibility
local visibility_command
local created = {}
local clock = 0
local detached = {}
local function encode(value)
	if type(value) ~= "table" then
		return tostring(value)
	end
	local parts = {}
	for _, item in ipairs(value) do
		parts[#parts + 1] = encode(item)
	end
	return "[" .. table.concat(parts, ",") .. "]"
end
local function replace(node, id, replacement)
	if node.block_id == id or (node.split and node.split.split_id == id) then
		return replacement, true
	end
	if node.split then
		local found
		node.split.before, found = replace(node.split.before, id, replacement)
		if found then
			return node, true
		end
		node.split.after, found = replace(node.split.after, id, replacement)
		return node, found
	end
	return node, false
end
local function remove(node, id)
	if node.block_id == id then
		return nil
	end
	if node.split then
		local s = node.split
		s.before, s.after = remove(s.before, id), remove(s.after, id)
		if not s.before then
			return s.after
		end
		if not s.after then
			return s.before
		end
	end
	return node
end
local saved = {}
io.open = function(path, mode)
	if mode == "r" then
		return nil
	end
	return {
		write = function(_, ...)
			saved[path] = { ... }
			return true
		end,
		flush = function() end,
		close = function()
			return true
		end,
	}
end
os.rename = function()
	return true
end
rex = {
	session_id = "session",
	json = {
		encode = encode,
		decode = function(value)
			return value
		end,
	},
	layout = {
		block = function(block)
			return block
		end,
	},
	on = function(event, callback)
		callbacks[event] = callback
	end,
	after = function(_, callback)
		timers[#timers + 1] = callback
		return true
	end,
	session = {
		detach_block = function(options)
			for _, w in ipairs(windows) do
				local layer = w.layers[1]
				for i, b in ipairs(layer.blocks) do
					if b.block_id == options.block_id then
						detached[b.block_id] = b
						table.remove(layer.blocks, i)
						layer.layout = remove(layer.layout, b.block_id)
						return true
					end
				end
			end
			error("unknown block")
		end,
		move_block = function(options)
			local block = assert(detached[options.block_id])
			for _, w in ipairs(windows) do
				local layer = w.layers[1]
				local node = {
					split = {
						split_id = "repair",
						direction = options.direction,
						ratio = options.ratio,
						before = {
							block_id = options.side == "before" and block.block_id
								or options.anchor_block_id,
						},
						after = {
							block_id = options.side == "before" and options.anchor_block_id
								or block.block_id,
						},
					},
				}
				local found
				layer.layout, found = replace(layer.layout, options.anchor_block_id, node)
				if found then
					layer.blocks[#layer.blocks + 1] = block
					detached[block.block_id] = nil
					return true
				end
			end
			error("unknown anchor")
		end,
		view = function()
			return { windows = windows, active_window_id = active }
		end,
		new_split = function(options)
			created[#created + 1] = options
			sequence = sequence + 1
			local id = "bar" .. sequence
			for _, w in ipairs(windows) do
				local layer = w.layers[1]
				local function insert(node)
					if
						node.block_id == options.anchor_id
						or (node.split and node.split.split_id == options.anchor_id)
					then
						local bar = { block_id = id }
						return {
							split = {
								split_id = "split" .. sequence,
								direction = options.direction,
								ratio = options.ratio,
								before = options.side == "before" and bar or node,
								after = options.side == "before" and node or bar,
							},
						},
							true
					end
					if node.split then
						local found
						node.split.before, found = insert(node.split.before)
						if found then
							return node, true
						end
						node.split.after, found = insert(node.split.after)
						return node, found
					end
					return node, false
				end
				local found
				layer.layout, found = insert(layer.layout)
				if found then
					layer.blocks[#layer.blocks + 1] =
						{ block_id = id, label = options.layout.label }
					return { block_ids = { id } }
				end
			end
			error("unknown anchor")
		end,
		-- Like Rex, focusing a block also makes its tab the active tab.
		focus_block = function(options)
			for _, w in ipairs(windows) do
				for _, b in ipairs(w.layers[1].blocks) do
					if b.block_id == options.block_id then
						w.focused_block_id = b.block_id
						if active ~= w.window_id then
							active = w.window_id
							activations[#activations + 1] = active
						end
					end
				end
			end
			return true
		end,
		focus_window = function(options)
			if active ~= options.window_id then
				active = options.window_id
				activations[#activations + 1] = active
			end
			return true
		end,
		close_window = function(options)
			for i, w in ipairs(windows) do
				if w.window_id == options.window_id then
					table.remove(windows, i)
					break
				end
			end
			return true
		end,
		resize_pane = function(options)
			local function resize(node)
				if not node.split then
					return
				end
				local s = node.split
				if
					s.before.block_id == options.before_block_id
					or s.after.block_id == options.after_block_id
				then
					s.ratio = options.ratio
				else
					resize(s.before)
					resize(s.after)
				end
			end
			for _, w in ipairs(windows) do
				resize(w.layers[1].layout)
			end
			return true
		end,
	},
	call = function(method, options)
		if method == "client.set_label" then
			assert(options.label == "agentodon-layout:" .. rex.session_id)
			return {}
		end
		assert(method == "block.close")
		for _, w in ipairs(windows) do
			local layer = w.layers[1]
			layer.layout = remove(layer.layout, options.block_id)
			for i, b in ipairs(layer.blocks) do
				if b.block_id == options.block_id then
					table.remove(layer.blocks, i)
					break
				end
			end
		end
		return true
	end,
}
rex.exec = setmetatable({
	start = function(command, options)
		visibility_command = command
		visibility = options.stdout
		return true
	end,
}, {
	__call = function()
		clock = clock + 1
		return { ok = true, stdout = { time = clock, down = false } }
	end,
})
local sidebar = assert(loadfile(arg[1]))()
local config = {
	client = "client",
	log = "log",
	state = "state",
	pointer = "pointer",
	labels = { "Custom" },
	excluded_labels = { Picker = true },
	block = { label = "Custom", options = { command = { "custom-ui" } } },
	visibility_command = { "custom-visibility" },
}
local function tick()
	local pending = timers
	timers = {}
	for _, callback in ipairs(pending) do
		callback()
	end
end
local function show(value)
	-- The harness decoder accepts tables; model the newline-delimited stream.
	local decode = rex.json.decode
	rex.json.decode = function()
		return { visible = value }
	end
	visibility("state\n")
	rex.json.decode = decode
	tick()
end
]====]
local cases = {
	[====[
rex.args = {client = "client", log = "log", state = "state", binary = "/agentodon"}
assert(loadfile((arg[1]:gsub("sidebar.lua$", "layout.lua"))))()
assert(visibility_command[1] == "/agentodon" and visibility_command[2] == "watch-visibility")
show(true)
assert(#created == 1 and created[1].layout.label == "Agents")
local command = created[1].layout.options.command
assert(command[1] == "/agentodon" and command[2] == "ui")
assert(command[3] == "--session" and command[4] == "session")
assert(command[5] == "--client" and command[6] == "client")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Status"}, placement = "bottom", state = "bottom"},
}
sidebar.register(config)
show(true); tick()
rex.call("block.close", {block_id = "work"})
callbacks.session_view_changed(); tick()
assert(#windows == 0)
]====],
	[====[
config.placement = "left"
config.size = 0.15
sidebar.register(config)
show(true)
local s = windows[1].layers[1].layout.split
assert(s.direction == "horizontal" and s["before"].block_id == "bar1")
assert(math.abs(s.ratio - 0.15) < 0.000001)
tick()
s.ratio = 0.4
callbacks.session_view_changed()
tick()
assert(saved["state.tmp"] and s.ratio == 0.4)
assert(windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.placement = "right"
config.size = 0.15
sidebar.register(config)
show(true)
local s = windows[1].layers[1].layout.split
assert(s.direction == "horizontal" and s["after"].block_id == "bar1")
assert(math.abs(s.ratio - 0.85) < 0.000001)
tick()
s.ratio = 0.4
callbacks.session_view_changed()
tick()
assert(saved["state.tmp"] and s.ratio == 0.4)
assert(windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.placement = "top"
config.size = 0.15
sidebar.register(config)
show(true)
local s = windows[1].layers[1].layout.split
assert(s.direction == "vertical" and s["before"].block_id == "bar1")
assert(math.abs(s.ratio - 0.15) < 0.000001)
tick()
s.ratio = 0.4
callbacks.session_view_changed()
tick()
assert(saved["state.tmp"] and s.ratio == 0.4)
assert(windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.placement = "bottom"
config.size = 0.15
sidebar.register(config)
show(true)
local s = windows[1].layers[1].layout.split
assert(s.direction == "vertical" and s["after"].block_id == "bar1")
assert(math.abs(s.ratio - 0.85) < 0.000001)
tick()
s.ratio = 0.4
callbacks.session_view_changed()
tick()
assert(saved["state.tmp"] and s.ratio == 0.4)
assert(windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.placement = "middle"
assert(not pcall(sidebar.register, config))
config.placement = "left"
config.size = 1
assert(not pcall(sidebar.register, config))
assert(#windows[1].layers[1].blocks == 1)
]====],
	[====[
config.placement = "left"
sidebar.register(config)
show(true); tick()
local s = windows[1].layers[1].layout.split
s.before, s.after = s.after, s.before
callbacks.session_view_changed(); tick(); tick()
assert(#windows[1].layers[1].blocks == 2)
local found = false
for _, b in ipairs(windows[1].layers[1].blocks) do
	if b.block_id == "bar1" then found = true end
end
assert(found and windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.placement = "right"
sidebar.register(config)
show(true); tick()
local s = windows[1].layers[1].layout.split
s.before, s.after = s.after, s.before
callbacks.session_view_changed(); tick(); tick()
assert(#windows[1].layers[1].blocks == 2)
local found = false
for _, b in ipairs(windows[1].layers[1].blocks) do
	if b.block_id == "bar1" then found = true end
end
assert(found and windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.placement = "top"
sidebar.register(config)
show(true); tick()
local s = windows[1].layers[1].layout.split
s.before, s.after = s.after, s.before
callbacks.session_view_changed(); tick(); tick()
assert(#windows[1].layers[1].blocks == 2)
local found = false
for _, b in ipairs(windows[1].layers[1].blocks) do
	if b.block_id == "bar1" then found = true end
end
assert(found and windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.placement = "bottom"
sidebar.register(config)
show(true); tick()
local s = windows[1].layers[1].layout.split
s.before, s.after = s.after, s.before
callbacks.session_view_changed(); tick(); tick()
assert(#windows[1].layers[1].blocks == 2)
local found = false
for _, b in ipairs(windows[1].layers[1].blocks) do
	if b.block_id == "bar1" then found = true end
end
assert(found and windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Status"}, placement = "bottom", state = "bottom"},
}
sidebar.register(config)
show(true); tick()
rex.call("block.close", {block_id = "bar2"})
callbacks.session_view_changed(); tick()
assert(windows[1].layers[1].layout.split.before.block_id == "bar1")
assert(windows[1].layers[1].layout.split.after.split.after.block_id == "bar3")
assert(#windows[1].layers[1].blocks == 3)
]====],
	[====[
config.bars = {
	{block = {label = "Header"}, placement = "top", size = 0.1, state = "header"},
	{block = {label = "Custom"}, placement = "left", state = "left"},
	{block = {label = "Details"}, placement = "right", state = "right", focus = "retain"},
	{block = {label = "Status"}, placement = "bottom", size = 0.1, state = "bottom"},
}
sidebar.register(config)
show(true)
tick()
local w = windows[1]
assert(#w.layers[1].blocks == 5 and w.focused_block_id == "work")
local header = w.layers[1].layout.split
assert(header.direction == "vertical" and header.before.block_id == "bar1")
local left = header.after.split
assert(left.direction == "horizontal" and left.before.block_id == "bar2")
local right = left.after.split
assert(right.after.block_id == "bar3" and right.ratio == 0.8)
local bottom = right.before.split
assert(bottom.direction == "vertical" and bottom.after.block_id == "bar4")
assert(bottom.before.block_id == "work")
w.focused_block_id = "bar3"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "bar3")
w.focused_block_id = "bar4"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "work")
right.ratio = 0.7
callbacks.session_view_changed(); tick()
assert(saved["right.tmp"] and not saved["left.tmp"] and not saved["header.tmp"])
show(false)
assert(#w.layers[1].blocks == 1 and w.layers[1].layout.block_id == "work")
show(true)
assert(#w.layers[1].blocks == 5)
assert(math.abs(w.layers[1].layout.split.after.split.after.split.ratio - 0.7) < 0.000001)
]====],
	[====[
local w = windows[1]
w.layers[1].blocks[2] = {block_id = "editor", label = "editor"}
w.layers[1].layout = {split = {split_id = "work-split", direction = "vertical", ratio = 0.6,
	before = {block_id = "work"}, after = {block_id = "editor"}}}
local work_tree = w.layers[1].layout
w.focused_block_id = "editor"
windows[2] = {window_id = "background", focused_block_id = "work2", layers = {{
	kind = "tiled", layout = {block_id = "work2"}, blocks = {{block_id = "work2", label = "shell"}},
}}}
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Status"}, placement = "bottom", state = "bottom"},
}
sidebar.register(config)
show(true); tick()
assert(active == "tab" and w.focused_block_id == "editor")
assert(w.layers[1].layout.split.after.split.before == work_tree)
assert(work_tree.split.split_id == "work-split" and work_tree.split.ratio == 0.6)
windows[2].layers[1].layout.split.after.split.ratio = 0.65
callbacks.session_view_changed(); tick()
assert(w.layers[1].layout.split.after.split.ratio == 0.65)
assert(w.layers[1].layout.split.ratio == 0.2)
w.focused_block_id = "bar1"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "editor" and active == "tab")
show(false)
assert(w.layers[1].layout == work_tree and #w.layers[1].blocks == 2)
assert(windows[2].layers[1].layout.block_id == "work2")
]====],
	[====[
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Custom"}, state = "right"},
}
assert(not pcall(sidebar.register, config))
config.bars[2].block.label = "Status"
config.bars[2].state = "left"
assert(not pcall(sidebar.register, config))
config.bars[2].state = "right"
config.bars[2].focus = "unknown"
assert(not pcall(sidebar.register, config))
assert(next(callbacks) == nil and #windows[1].layers[1].blocks == 1)
]====],
	[====[
sidebar.register(config)
assert(#windows[1].layers[1].blocks == 1)
show(true)
local w = windows[1]
assert(#w.layers[1].blocks == 2)
assert(w.layers[1].blocks[2].label == "Custom")
assert(w.layers[1].layout.split.before.block_id == "bar1")
assert(w.layers[1].layout.split.after.block_id == "work")
assert(w.layers[1].layout.split.ratio == 0.2)
assert(w.focused_block_id == "work" and active == "tab")
tick()
w.focused_block_id = "bar1"
callbacks.session_view_changed()
tick()
assert(w.focused_block_id == "work")
show(false)
assert(#w.layers[1].blocks == 1 and w.layers[1].layout.block_id == "work")
show(true)
assert(#w.layers[1].blocks == 2)
]====],
	[====[
config.bars = {
	{block = {label = "Custom"}, state = "outer"},
	{block = {label = "Inner"}, state = "inner"},
}
local floating = {kind = "floating", blocks = {{block_id = "popup", label = "Custom"}}}
windows[1].layers[2] = floating
sidebar.register(config)
show(true); tick()
local root = windows[1].layers[1].layout.split
assert(root.before.block_id == "bar1" and root.after.split.before.block_id == "bar2")
assert(root.after.split.after.block_id == "work" and sequence == 2)
show(false)
assert(windows[1].layers[2] == floating and floating.blocks[1].block_id == "popup")
assert(windows[1].layers[1].layout.block_id == "work")
]====],
	[====[
sidebar.register(config)
show(true)
rex.call("block.close", {block_id = "work"})
callbacks.session_view_changed()
tick()
assert(#windows == 0)
]====],
	[====[
sidebar.register(config)
show(true)
tick()
windows[1].layers[1].layout.split.ratio = 0.3
callbacks.session_view_changed()
tick()
assert(saved["state.tmp"])
assert(windows[1].layers[1].layout.split.ratio == 0.3)
]====],
	[====[
config.bars = {
 {id="agents",block={label="Custom"},state="agents"},
 {id="files",block={label="Files"},state="files",placement="right",focus="retain"},
 {id="status",block={label="Status"},state="status",placement="bottom"},
}
sidebar.register(config)
local function show_bars(values)
 local decode=rex.json.decode
 rex.json.decode=function() return {sidebars=values} end
 visibility("state\n")
 rex.json.decode=decode
 tick(); tick()
end
show_bars({agents=true,status=true})
local w=windows[1]
assert(#w.layers[1].blocks==3 and w.layers[1].layout.split.before.block_id=="bar1")
local status=w.layers[1].layout.split.after.split.after.block_id
show_bars({files=true,status=true})
assert(#w.layers[1].blocks==3)
assert(w.layers[1].layout.split.after.block_id=="bar3")
assert(w.layers[1].layout.split.before.split.after.block_id==status,"Unchanged bar recreated")
w.focused_block_id="bar3"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id=="bar3")
show_bars({status=true})
assert(w.focused_block_id=="work","Hiding interactive bar must restore work focus")
assert(w.layers[1].layout.split.after.block_id==status)
show_bars({})
assert(w.layers[1].layout.block_id=="work" and #w.layers[1].blocks==1)
assert(active=="tab")
]====],
	[====[
-- The app autobalances a split it has just shown. A new bar is restored to its width on
-- the view change itself, without waiting for the deferred maintenance pass.
config.placement = "left"
config.size = 0.2
sidebar.register(config)
show(true)
local s = windows[1].layers[1].layout.split
assert(s.before.block_id == "bar1" and math.abs(s.ratio - 0.2) < 0.000001)
s.ratio = 0.5
callbacks.session_view_changed()
assert(math.abs(s.ratio - 0.2) < 0.000001, "autobalanced bar was not restored at once")
assert(not saved["state.tmp"], "autobalance must not become the saved width")
-- Once the bar has settled, a divider change is the user's and is kept.
tick(); tick()
s.ratio = 0.3
callbacks.session_view_changed()
assert(s.ratio == 0.3)
tick()
assert(saved["state.tmp"])
]====],
	[====[
-- Showing or hiding bars must never visit background tabs: activating one marks the
-- agent focused there as viewed, clearing its done state.
windows[2] = {window_id = "background", focused_block_id = "agent", layers = {{
	kind = "tiled",
	layout = {split = {split_id = "bg", direction = "vertical", ratio = 0.5,
		before = {block_id = "shell2"}, after = {block_id = "agent"}}},
	blocks = {{block_id = "shell2", label = "shell"}, {block_id = "agent", label = "shell"}},
}}}
sidebar.register(config)
show(true); tick()
assert(#windows[1].layers[1].blocks == 2 and #windows[2].layers[1].blocks == 3)
show(false); tick()
show(true); tick()
-- A bar focused in a background tab is hidden without visiting that tab.
for _, b in ipairs(windows[2].layers[1].blocks) do
	if b.label == "Custom" then windows[2].focused_block_id = b.block_id end
end
show(false); tick()
assert(#activations == 0, "visited background tab " .. tostring(activations[1]))
assert(active == "tab" and windows[1].focused_block_id == "work")
assert(#windows[2].layers[1].blocks == 2)
]====],
	[====[
-- A failed pass (here, the pointer query) must not end the controller: later events
-- still return focus and close emptied tabs.
sidebar.register(config)
show(true); tick()
local w = windows[1]
local exec = getmetatable(rex.exec).__call
getmetatable(rex.exec).__call = function()
	return {ok = false, stderr = "timed out"}
end
w.focused_block_id = "bar1"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "bar1")
getmetatable(rex.exec).__call = exec
tick()
assert(w.focused_block_id == "work", "retry did not return focus")
rex.session.focus_block = function() error("block vanished") end
w.focused_block_id = "bar1"
callbacks.session_view_changed(); tick(); tick(); tick(); tick()
rex.call("block.close", {block_id = "work"})
callbacks.session_view_changed(); tick()
assert(#windows == 0, "controller stopped after an error")
]====],
	[====[
-- With no remembered origin, focus returns to the first work pane in layout order,
-- never to a block listed earlier or to a floating pane.
local w = windows[1]
w.focused_block_id = nil
w.layers[1].blocks = {{block_id = "late", label = "shell"}, {block_id = "work", label = "shell"}}
w.layers[1].layout = {split = {split_id = "work-split", direction = "horizontal", ratio = 0.5,
	before = {block_id = "work"}, after = {block_id = "late"}}}
w.layers[2] = {kind = "floating", blocks = {{block_id = "float", label = "shell"}}}
sidebar.register(config)
show(true); tick()
w.focused_block_id = "bar1"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "work", "returned to " .. tostring(w.focused_block_id))
-- A remembered origin still wins.
w.focused_block_id = "late"
callbacks.session_view_changed(); tick()
w.focused_block_id = "bar1"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "late")
]====],
}
local original_open, original_rename = io.open, os.rename
for index, code in ipairs(cases) do
	local chunk = assert((loadstring or load)(harness .. code, "scenario " .. index))
	chunk()
	io.open, os.rename = original_open, original_rename
end
