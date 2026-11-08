-- The shared tracker owns agent order; every shortcut stays in its caller's session.
local config = ...
if type(config) ~= "table" then
	config = {}
end
local binary = config.binary or "agentodon"
local source = debug.getinfo(1, "S").source:gsub("^@", "")
local directory = assert(source:match("^(.*)/"))
local bars = assert(loadfile(directory .. "/bar-api.lua"))({ binary = binary })
local function navigate(command)
	return function(ctx)
		local argv = { binary, "resolve-" .. command }
		assert(ctx.session_id, "Choose a Rex session for agent navigation")
		argv[#argv + 1] = "--session"
		argv[#argv + 1] = ctx.session_id
		if ctx.client_id then
			argv[#argv + 1] = "--client"
			argv[#argv + 1] = ctx.client_id
		end
		if ctx.block_id then
			argv[#argv + 1] = "--block"
			argv[#argv + 1] = ctx.block_id
		end
		local result, err = rex.exec(argv, { timeout = 15 })
		assert(result and result.ok, err or (result and result.stderr) or "Agent navigation failed")
		if result.stdout:match("^%s*$") then
			return
		end
		local target = assert(rex.json.decode(result.stdout))
		assert(target.session_id == ctx.session_id, "Agent navigation cannot leave this session")
		local focused, focus_err = rex.session.focus_block({
			session_id = target.session_id,
			block_id = target.block_id,
		})
		assert(focused, focus_err)
		-- Queue app work until the key action returns, avoiding an RPC cycle.
		rex.client.queue(
			"session.select",
			{ session_id = target.session_id, window_id = target.window_id }
		)
	end
end
local function queued(command)
	return function(ctx)
		local argv = { binary, command }
		if ctx.session_id then
			argv[#argv + 1] = "--session"
			argv[#argv + 1] = ctx.session_id
		end
		if ctx.client_id then
			argv[#argv + 1] = "--client"
			argv[#argv + 1] = ctx.client_id
		end
		if command == "queue-picker" and ctx.block_id then
			argv[#argv + 1] = "--block"
			argv[#argv + 1] = ctx.block_id
		end
		local result, err = rex.exec(argv, { timeout = 15 })
		assert(result and result.ok, err or (result and result.stderr) or "Agentodon action failed")
		return assert(rex.json.decode(result.stdout))
	end
end
local function register_actions()
	rex.action({
		name = "agents_next",
		title = "Focus Next Agent",
		category = "Agents",
		run = navigate("next"),
	})
	rex.action({
		name = "agents_previous",
		title = "Focus Previous Agent",
		category = "Agents",
		run = navigate("previous"),
	})
	rex.action({
		name = "agents_toggle",
		title = "Toggle Sidebar",
		category = "Sidebars",
		run = queued("queue-toggle"),
	})
	rex.action({
		name = "agents_choose",
		title = "Choose Agent",
		category = "Agents",
		run = queued("queue-picker"),
	})
end

local module = {}
module.agents = bars.agents
module.sidebar = bars.handle
local registered = false
local bound = {}
local defaults = { toggle = "cmd+b", picker = "cmd+o", next = "alt+j", previous = "alt+k" }
local actions = {
	toggle = "agents_toggle",
	picker = "agents_choose",
	next = "agents_next",
	previous = "agents_previous",
}
local order = { "toggle", "picker", "next", "previous" }

function module.setup(options)
	if options == nil then
		options = {}
	end
	assert(type(options) == "table", "Agentodon setup expects a table")
	for name in pairs(options) do
		assert(name == "keys" or name == "sidebars", "Unknown Agentodon option: " .. tostring(name))
	end
	local keys = options.keys
	assert(
		keys == nil or keys == false or type(keys) == "table",
		"Agentodon keys must be a table or false"
	)
	if type(keys) == "table" then
		for name, key in pairs(keys) do
			assert(defaults[name], "Unknown Agentodon key: " .. tostring(name))
			assert(
				key == false or (type(key) == "string" and key:match("%S")),
				"Agentodon key " .. name .. " must be a nonempty string or false"
			)
		end
	end
	local definitions = options.sidebars
	if definitions == nil then
		definitions = { bars.agents() }
	end
	local prepared = bars.prepare(definitions)
	if keys ~= false then
		local reserved = {}
		for name, default in pairs(defaults) do
			local key = default
			if keys and keys[name] ~= nil then
				key = keys[name]
			end
			if key ~= false then
				reserved[key] = name
			end
		end
		for _, binding in ipairs(prepared.bindings) do
			assert(
				not reserved[binding[1]],
				"Sidebar key "
					.. binding[1]
					.. " conflicts with keys."
					.. tostring(reserved[binding[1]])
					.. "; disable or remap that built-in key"
			)
		end
	end
	if not registered then
		register_actions()
		registered = true
	end
	bars.install(prepared)
	-- Reconfiguration removes only our previous key/action pairs, not another
	-- action a user may have since bound to the same key.
	for name, key in pairs(bound) do
		rex.unbind(key, actions[name])
	end
	bound = {}
	if keys ~= false then
		for _, name in ipairs(order) do
			local key = defaults[name]
			if keys and keys[name] ~= nil then
				key = keys[name]
			end
			if key ~= false then
				rex.bind(key, actions[name])
				bound[name] = key
			end
		end
	end
	return module
end

if config.module then
	return module
end
return module.setup({ keys = config.keys })
