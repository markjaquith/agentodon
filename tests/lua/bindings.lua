-- Offline regression scenarios ported from the original Python test runner.
local harness = [====[
local actions, bindings, registrations = {}, {}, 0
rex = {
	action = function(action)
		assert(not actions[action.name], "duplicate action")
		actions[action.name] = action
		registrations = registrations + 1
	end,
	bind = function(key, action) bindings[key] = action end,
	unbind = function(key, action)
		if bindings[key] == action then bindings[key] = nil end
	end,
}
local module = assert(loadfile(arg[1]))({module = true, binary = "/configured/agentodon"})
]====]
local cases = {
	[====[
-- Presses in one device must not cancel navigation in another device.
module.setup()
local calls, focused = 0, {}
rex.exec = function()
	calls = calls + 1
	local call = calls
	if call == 1 then
		actions.agents_next.run({session_id = "s", client_id = "client:b"})
	end
	return {ok = true, stdout = tostring(call)}
end
rex.json = {decode = function(value)
	return {session_id = "s", window_id = "w", block_id = value}
end}
rex.session = {focus_block = function(args) focused[#focused + 1] = args.block_id; return {} end}
rex.client = {queue = function() end}
actions.agents_next.run({session_id = "s", client_id = "client:a"})
assert(#focused == 2 and focused[1] == "2" and focused[2] == "1")
]====],
	[====[
local invalid = {false, {key = {}}, {keys = true}, {keys = {toogle = "cmd+b"}},
	{keys = {next = 42}}, {keys = {toggle = ""}}, {keys = {previous = "   "}}}
for _, options in ipairs(invalid) do
	assert(not pcall(function() module.setup(options) end))
	assert(registrations == 0 and next(bindings) == nil)
end
]====],
	[====[
module.setup({keys = {toggle = "cmd+shift+b"}})
rex.exec = function(argv)
	assert(argv[1] == "/configured/agentodon")
	assert(argv[2] == "queue-toggle")
	assert(argv[3] == "--session" and argv[4] == "session")
	assert(argv[5] == "--client" and argv[6] == "client")
	return {ok = true, stdout = "queued"}
end
rex.json = {decode = function(value) assert(value == "queued"); return {queued = true} end}
assert(actions.agents_toggle.run({session_id = "session", client_id = "client"}).queued)
]====],
	[====[
module.setup({keys = false})
assert(registrations == 9 and next(bindings) == nil)
rex.bind("cmd+shift+b", "agents_toggle")
assert(bindings["cmd+shift+b"] == "agents_toggle")
]====],
	[====[
assert(registrations == 0 and next(bindings) == nil)
module.setup()
assert(registrations == 9)
assert(bindings["cmd+b"] == "agents_toggle")
assert(bindings["cmd+o"] == "agents_choose")
assert(bindings["alt+j"] == "agents_next")
assert(bindings["alt+k"] == "agents_previous")
]====],
	[====[
module.setup({})
rex.exec = function(argv)
	assert(argv[2] == "resolve-next")
	assert(argv[3] == "--session" and argv[4] == "local-session")
	return {ok = true, stdout = "target"}
end
-- Navigation follows the next agent into another session.
rex.json = {decode = function()
	return {session_id = "other-session", window_id = "w", block_id = "foreign"}
end}
local focused, selected
rex.session = {focus_block = function(args) focused = args; return {} end}
rex.client = {queue = function(name, args) selected = {name = name, args = args} end}
actions.agents_next.run({session_id = "local-session"})
assert(focused.session_id == "other-session" and focused.block_id == "foreign")
assert(selected.name == "session.select" and selected.args.session_id == "other-session")
assert(not pcall(actions.agents_next.run, {}))
]====],
	[====[
-- Leaving a tab focused on its sidebar settles that tab first, while it is active.
module.setup({})
rex.exec = function() return {ok = true, stdout = "target"} end
rex.json = {decode = function()
	return {session_id = "s", window_id = "w2", block_id = "agent", return_block_id = "work"}
end}
local order = {}
rex.session = {focus_block = function(args) order[#order + 1] = args.block_id; return {} end}
rex.client = {queue = function() end}
actions.agents_next.run({session_id = "s"})
assert(order[1] == "work" and order[2] == "agent" and #order == 2)
]====],
	[====[
-- A press overtaken while it waits for its target leaves focus to the newer press.
module.setup({})
local calls, focused, queued = 0, {}, {}
rex.exec = function(argv)
	calls = calls + 1
	local call = calls
	if call == 1 then
		-- Rex runs the next key press while this one waits. Navigation crosses
		-- sessions, so a press from the session it moved to overtakes this one too.
		actions.agents_next.run({session_id = "other", block_id = "x"})
	end
	return {ok = true, stdout = tostring(call)}
end
rex.json = {decode = function(value)
	return {session_id = "other", window_id = "w" .. value, block_id = "agent" .. value}
end}
rex.session = {focus_block = function(args) focused[#focused + 1] = args.block_id; return {} end}
rex.client = {queue = function(_, args) queued[#queued + 1] = args.window_id end}
actions.agents_next.run({session_id = "s", block_id = "a"})
assert(#focused == 1 and focused[1] == "agent2")
assert(#queued == 1 and queued[1] == "w2")
-- Sequential presses are never treated as overtaken.
focused, queued = {}, {}
rex.exec = function() return {ok = true, stdout = "4"} end
actions.agents_next.run({session_id = "s", block_id = "agent2"})
actions.agents_previous.run({session_id = "s", block_id = "agent4"})
assert(#focused == 2 and #queued == 2)
]====],
	[====[
module.setup({keys = {toggle = "cmd+shift+b", next = false}})
assert(bindings["cmd+b"] == nil)
assert(bindings["cmd+shift+b"] == "agents_toggle")
assert(bindings["alt+j"] == nil)
assert(bindings["alt+k"] == "agents_previous")
]====],
	[====[
module.setup({keys = {picker = "cmd+shift+o"}})
assert(bindings["cmd+o"] == nil and bindings["cmd+shift+o"] == "agents_choose")
rex.exec = function(argv)
	assert(argv[2] == "queue-picker")
	assert(argv[3] == "--session" and argv[4] == "session")
	assert(argv[7] == "--block" and argv[8] == "pane")
	return {ok = true, stdout = "queued"}
end
rex.json = {decode = function() return {queued = true} end}
assert(actions.agents_choose.run({session_id="session", client_id="client", block_id="pane"}).queued)
module.setup({keys = {picker = false}})
assert(bindings["cmd+o"] == nil and bindings["cmd+shift+o"] == nil)
]====],
	[====[
-- With a known state directory and cached fzf, the picker opens in-process.
local fast = assert(loadfile(arg[1]))({module = true, binary = "/configured/agentodon", state = "/state"})
fast.setup()
io.open = function(path)
	assert(path == "/state/fzf-path")
	return {read = function() return "/bin/fzf\n" end, close = function() end}
end
os.rename = function(from, to) return from == to end
rex.exec = function() error("the fast path must not launch a process") end
local created
rex.call = function(method, args)
	if method == "target.resolve" then
		assert(args.queries[1] == "client:live" or args.queries[1] == "client:other")
		return {results = {{status = "resolved", target = {kind = "client", client_id = args.queries[1], label = "Mac"}}}}
	end
	assert(method == "session.new_layer")
	created = args
	return {layer_id = "popup", block_ids = {"picker"}}
end
rex.session = {list_clients = function() return {clients = {{info = {kind = "app"}}}} end, view = function(args)
	assert(args.session_id == "session")
	return {active_window_id = "w2", windows = {
		{window_id = "w1", layers = {{kind = "tiled", blocks = {{block_id = "other", creator_name = "com.superlogical.terminal"}}}}},
		{window_id = "w2", focused_block_id = "pane", layers = {{kind = "tiled",
			layout = {split = {before = {block_id = "bar", rect = {0, 0, 0.2, 1}}, after = {block_id = "pane", rect = {0.2, 0, 0.8, 1}}}},
			blocks = {
				{block_id = "bar", label = "Agents", creator_name = "com.superlogical.terminal"},
				{block_id = "pane", label = "shell", creator_name = "com.superlogical.terminal"},
			}}}},
	}}
end}
rex.block = {call = function(creator, method, args)
	assert(creator == "com.superlogical.terminal" and args.block_id == "pane")
	if method == "size" then return {columns = 160, rows = 40} end
	assert(method == "process")
	return {foreground = {cwd = "/work"}}
end}
assert(actions.agents_choose.run({session_id = "session", client_id = "client:live", block_id = "pane"}).layer_id == "popup")
assert(created.window_id == "w2" and created.focus == true)
local command = created.layout.block.options.command
assert(table.concat(command, " ") == "/configured/agentodon picker-ui --session session --client client:live --window w2 --fzf /bin/fzf")
assert(created.layout.block.options.cwd == "/work")
-- Two work terminals (the sidebar is excluded) in a 200x40 window.
local bounds = created.bounds
assert(math.abs(bounds[3] - 60 / 200) < 1e-9 and math.abs(bounds[4] - 10 / 40) < 1e-9)
-- An open picker must be checked against the caller's registry, not adopted.
local base = rex.session.view
rex.session.view = function(args)
	local view = base(args)
	table.insert(view.windows[2].layers, {kind = "floating", layer_id = "open", blocks = {{block_id = "existing", label = "Agents"}}})
	return view
end
rex.exec = function(argv)
	assert(argv[2] == "queue-picker" and argv[6] == "client:live")
	return {ok = true, stdout = "queued"}
end
rex.json = {decode = function() return {queued = true} end}
assert(actions.agents_choose.run({session_id = "session", client_id = "client:live", block_id = "pane"}).queued)
-- With two devices, the registry-aware launcher must select this caller's picker.
rex.session.list_clients = function()
	return {clients = {{info = {kind = "app"}}, {info = {kind = "app"}}}}
end
rex.exec = function(argv)
	assert(argv[2] == "queue-picker" and argv[6] == "client:other")
	return {ok = true, stdout = "queued"}
end
rex.json = {decode = function() return {queued = true} end}
assert(actions.agents_choose.run({session_id = "session", client_id = "client:other"}).queued)
]====],
	[====[
module.setup()
rex.bind("cmd+b", "another_action")
module.setup({keys = {toggle = "cmd+shift+b"}})
assert(registrations == 9)
assert(bindings["cmd+b"] == "another_action")
assert(bindings["cmd+shift+b"] == "agents_toggle")
module.setup({keys = false})
assert(bindings["cmd+b"] == "another_action")
assert(bindings["cmd+shift+b"] == nil and bindings["alt+j"] == nil)
]====],
}
local original_open, original_rename = io.open, os.rename
for index, code in ipairs(cases) do
	local chunk = assert((loadstring or load)(harness .. code, "scenario " .. index))
	chunk()
	io.open, os.rename = original_open, original_rename
end
