-- The shared tracker owns agent order. Navigation and the switcher reach agents in
-- every session; the sidebar stays in its caller's session.
local config = ...
if type(config) ~= "table" then
	config = {}
end
local binary = config.binary or "agentodon"
local source = debug.getinfo(1, "S").source:gsub("^@", "")
local directory = assert(source:match("^(.*)/"))
local bars = assert(loadfile(directory .. "/bar-api.lua"))({ binary = binary })
-- Rex keeps handling keys while an action waits for rex.exec, so rapid presses overlap.
-- The service resolves them in order; a press that a later one has overtaken leaves the
-- focus to it rather than landing after it and moving focus backward.
local navigations = {}
local function navigate(command)
	return function(ctx)
		local argv = { binary, "resolve-" .. command }
		assert(ctx.session_id, "Choose a Rex session for agent navigation")
		local sid = ctx.session_id
		-- Navigation crosses sessions, so a press made after switching sessions still
		-- overtakes one from the session it left.
		local key = ctx.client_id or ""
		local generation = (navigations[key] or 0) + 1
		navigations[key] = generation
		local function current()
			return navigations[key] == generation
		end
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
		if not current() then
			return
		end
		-- Leaving a tab whose focus is on a sidebar: settle it first, while it is still the
		-- active tab, so it does not stay focused (and titled) on the sidebar.
		if target.return_block_id then
			rex.session.focus_block({
				session_id = sid,
				block_id = target.return_block_id,
			})
		end
		if not current() then
			return
		end
		local focused, focus_err = rex.session.focus_block({
			session_id = target.session_id,
			block_id = target.block_id,
		})
		assert(focused, focus_err)
		if not current() then
			return
		end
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
-- Opening the picker in-process avoids a chain of process launches and Rex CLI round
-- trips. picker-ui then boots the service if needed, registers its layer, and corrects
-- the provisional height once it knows the agent count. Without a known state directory
-- or fzf path this falls back to the Rust launcher, which also resolves fzf.
local terminal = "com.superlogical.terminal"
local picker_labels = { ["Agents"] = true, ["Agentodon picker"] = true }
local sidebar_labels =
	{ ["Sidebar"] = true, ["Sidebar slot"] = true, ["Agents sidebar"] = true, ["Agents"] = true }
-- Resolve the caller each time: configuration callbacks are shared by devices.
-- An empty query names the invoking app when there is no explicit context ID.
local function app_key(ctx)
	local resolved =
		rex.call("target.resolve", { kinds = { "client" }, queries = { ctx.client_id or "" } })
	local match = type(resolved) == "table" and resolved.results and resolved.results[1]
	local target = match and match.status == "resolved" and match.target
	if target then
		-- Keep the live ID in argv. Rust resolves a stable label only when
		-- it is unique among connected apps.
		return target.client_id
	end
end
local function cached_fzf()
	if not config.state then
		return nil
	end
	local file = io.open(config.state .. "/fzf-path", "r")
	if not file then
		return nil
	end
	local path = file:read("*a"):match("^%s*(.-)%s*$")
	file:close()
	return path:sub(1, 1) == "/" and os.rename(path, path) and path or nil
end
local function layout_rect(node, block_id)
	if not node then
		return nil
	end
	if node.block_id == block_id then
		return node.rect or { 0, 0, 1, 1 }
	end
	if node.split then
		return layout_rect(node.split.before, block_id) or layout_rect(node.split.after, block_id)
	end
end
-- Mirrors picker::popup_bounds.
local function popup_bounds(count, columns, rows)
	local width = math.min(0.94, 60 / math.max(columns, 1))
	local height = math.min(0.92, math.max(count + 8, 10) / math.max(rows, 1))
	return { (1 - width) / 2, (1 - height) / 2, width, height }
end
local function choose(ctx)
	local fzf = ctx.session_id and cached_fzf()
	local client = fzf and app_key(ctx)
	if not client then
		return queued("queue-picker")(ctx)
	end
	-- Floating terminal layers are shared. The Rust launcher knows which app
	-- owns each registered picker; never adopt another device's switcher.
	if ctx.session_id then
		local clients = assert(rex.session.list_clients({ session_id = ctx.session_id }))
		local count = 0
		for _, client in ipairs(clients.clients or {}) do
			if (client.info or {}).kind == "app" and client.connection_state ~= "lost" then
				count = count + 1
			end
		end
		if count > 1 then
			return queued("queue-picker")(ctx)
		end
	end
	local sid = ctx.session_id
	local view = assert(rex.session.view({ session_id = sid }))
	local window, terminals = nil, 0
	for _, w in ipairs(view.windows or {}) do
		for _, layer in ipairs(w.layers or {}) do
			for _, b in ipairs(layer.blocks or {}) do
				if ctx.block_id and b.block_id == ctx.block_id then
					window = w
				end
				local label = b.label or ""
				if
					layer.kind ~= "floating"
					and b.creator_name == terminal
					and not sidebar_labels[label]
					and label:sub(1, 18) ~= "Agentodon sidebar:"
				then
					terminals = terminals + 1
				end
			end
		end
	end
	if not window then
		for _, w in ipairs(view.windows or {}) do
			if w.window_id == view.active_window_id then
				window = w
			end
		end
	end
	assert(window, "The picker target tab no longer exists")
	for _, layer in ipairs(window.layers or {}) do
		for _, b in ipairs(layer.blocks or {}) do
			if layer.kind == "floating" and picker_labels[b.label] then
				-- Even with only one app connected, this terminal may have
				-- belonged to a device that just left.
				return queued("queue-picker")(ctx)
			end
		end
	end
	local tiled = (window.layers or {})[1] or {}
	local anchor, focused
	for _, b in ipairs(tiled.blocks or {}) do
		if b.creator_name == terminal then
			anchor = anchor or b.block_id
			if b.block_id == window.focused_block_id then
				anchor = b.block_id
			end
		end
	end
	for _, layer in ipairs(window.layers or {}) do
		for _, b in ipairs(layer.blocks or {}) do
			if b.block_id == window.focused_block_id and b.creator_name == terminal then
				focused = b.block_id
			end
		end
	end
	local columns, rows, cwd = 100, 30, os.getenv("HOME")
	if anchor then
		local size =
			assert(rex.block.call(terminal, "size", { session_id = sid, block_id = anchor }))
		local rect = layout_rect(tiled.layout, anchor) or { 0, 0, 1, 1 }
		columns = size.columns / math.max(rect[3], 0.01)
		rows = size.rows / math.max(rect[4], 0.01)
		local process =
			rex.block.call(terminal, "process", { session_id = sid, block_id = focused or anchor })
		local foreground = process and process.foreground and process.foreground.cwd
		if
			type(foreground) == "string"
			and foreground ~= ""
			and os.rename(foreground, foreground)
		then
			cwd = foreground
		end
	end
	return assert(rex.call("session.new_layer", {
		session_id = sid,
		window_id = window.window_id,
		bounds = popup_bounds(terminals, columns, rows),
		focus = true,
		layout = {
			block = {
				flavor = "com.superlogical.terminal.shell",
				label = "Agents",
				options = {
					shell = "none",
					cwd = cwd,
					exit = { on_completion = false },
					command = {
						binary,
						"picker-ui",
						"--session",
						sid,
						"--client",
						client,
						"--window",
						window.window_id,
						"--fzf",
						fzf,
					},
				},
			},
		},
	}))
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
		run = choose,
	})
end

local module = {}
module.agents = bars.agents
module.sidebar = bars.handle
local registered = false
local autostart = true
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
		assert(
			name == "keys" or name == "sidebars" or name == "autostart",
			"Unknown Agentodon option: " .. tostring(name)
		)
	end
	assert(
		options.autostart == nil or type(options.autostart) == "boolean",
		"Agentodon autostart must be a boolean"
	)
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
		rex.action({
			name = "agentodon_autostart_config",
			title = "Autostart Configuration",
			category = "Agents",
			run = function()
				return { enabled = autostart }
			end,
		})
		registered = true
	end
	autostart = options.autostart ~= false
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
