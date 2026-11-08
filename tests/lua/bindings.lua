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
assert(registrations == 4 and next(bindings) == nil)
rex.bind("cmd+shift+b", "agents_toggle")
assert(bindings["cmd+shift+b"] == "agents_toggle")
]====],
	[====[
assert(registrations == 0 and next(bindings) == nil)
module.setup()
assert(registrations == 4)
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
rex.json = {decode = function() return {session_id = "other-session", block_id = "foreign"} end}
rex.session = {focus_block = function() error("must not focus a foreign agent") end}
local ok, err = pcall(actions.agents_next.run, {session_id = "local-session"})
assert(not ok and tostring(err):match("cannot leave this session"))
assert(not pcall(actions.agents_next.run, {}))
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
module.setup()
rex.bind("cmd+b", "another_action")
module.setup({keys = {toggle = "cmd+shift+b"}})
assert(registrations == 4)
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
