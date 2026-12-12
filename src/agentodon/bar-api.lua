-- Public declarative API. Configuration is data; Rex config checks have no I/O side effects.
local config = ...
local binary = assert(config.binary)
local module = {}
local current, registered, bound = {}, {}, {}
local catalog = { bars = {} }
local operations = { "show", "hide", "toggle" }
local allowed = {
	id = true,
	title = true,
	kind = true,
	renderer = true,
	command = true,
	cwd = true,
	placement = true,
	size = true,
	focus = true,
	visible = true,
	exclusive = true,
	keys = true,
}
local function valid_id(id)
	return type(id) == "string" and #id <= 64 and id:match("^[a-z][a-z0-9_-]*$")
end
local function action_name(id, operation)
	return "sidebar_" .. id .. "_" .. operation
end
local function array(value, name)
	assert(type(value) == "table" and #value > 0, name .. " must be a nonempty array")
	for index in pairs(value) do
		assert(
			type(index) == "number" and index % 1 == 0 and index >= 1 and index <= #value,
			name .. " must be an array"
		)
	end
	for index = 1, #value do
		assert(value[index] ~= nil, name .. " must not contain holes")
	end
end

function module.agents(options)
	assert(options == nil or type(options) == "table", "agents() expects an options table")
	local value = { id = "agents", title = "Agents", kind = "agents", visible = false }
	for name, item in pairs(options or {}) do
		value[name] = item
	end
	return value
end

function module.prepare(definitions)
	array(definitions, "sidebars")
	local result, ids, groups, keys = { bars = {} }, {}, {}, {}
	local bindings = {}
	for _, definition in ipairs(definitions) do
		assert(type(definition) == "table", "Each sidebar must be an options table")
		for name in pairs(definition) do
			assert(allowed[name], "Unknown sidebar option: " .. tostring(name))
		end
		local id = definition.id
		assert(
			valid_id(id),
			"Sidebar id must start with a lowercase letter and contain only lowercase letters, digits, '-' or '_' (max 64)"
		)
		assert(not ids[id], "Duplicate sidebar id: " .. id)
		ids[id] = true
		local title = definition.title
		assert(
			type(title) == "string" and title:match("%S") and not title:find("%c"),
			"Sidebar " .. id .. " needs a title"
		)
		local kind = definition.kind or "command"
		assert(kind == "agents" or kind == "command", "Invalid sidebar kind: " .. tostring(kind))
		assert(id ~= "agents" or kind == "agents", "The agents id is reserved for agents()")
		local renderer = definition.renderer
		assert(
			renderer == nil or renderer == "text" or renderer == "graphics",
			"Invalid sidebar renderer"
		)
		assert(
			renderer ~= "graphics" or kind == "agents",
			"The graphics renderer is only available for Agents"
		)
		local placement = definition.placement or "left"
		assert(
			({ left = true, right = true, top = true, bottom = true })[placement],
			"Invalid sidebar placement"
		)
		local size = definition.size or 0.2
		assert(
			type(size) == "number" and size > 0 and size < 1,
			"Sidebar size must be between zero and one"
		)
		local focus = definition.focus or "return"
		assert(focus == "return" or focus == "retain", "Sidebar focus must be return or retain")
		assert(
			definition.visible == nil or type(definition.visible) == "boolean",
			"Sidebar visible must be boolean"
		)
		local visible = definition.visible == true
		local exclusive = definition.exclusive
		assert(exclusive == nil or valid_id(exclusive), "Invalid exclusive group")
		if exclusive and visible then
			assert(
				not groups[exclusive],
				"Only one sidebar per exclusive group may initially be visible"
			)
			groups[exclusive] = id
		end
		local command
		if kind == "command" then
			array(definition.command, "Sidebar " .. id .. " command")
			command = {}
			for index, arg in ipairs(definition.command) do
				assert(
					type(arg) == "string" and not arg:find("%z") and (index > 1 or arg:match("%S")),
					"Sidebar command arguments must be strings"
				)
				command[index] = arg
			end
		else
			assert(definition.command == nil, "Use a custom sidebar to replace Agents content")
		end
		assert(
			definition.cwd == nil
				or (type(definition.cwd) == "string" and definition.cwd:sub(1, 1) == "/"),
			"Sidebar cwd must be absolute"
		)
		local bar_keys = definition.keys
		assert(
			bar_keys == nil or bar_keys == false or type(bar_keys) == "table",
			"Sidebar keys must be a table or false"
		)
		if type(bar_keys) == "table" then
			for operation, key in pairs(bar_keys) do
				assert(
					operation == "show" or operation == "hide" or operation == "toggle",
					"Unknown sidebar key: " .. tostring(operation)
				)
				assert(
					key == false or (type(key) == "string" and key:match("%S")),
					"Sidebar key must be nonempty or false"
				)
				if key ~= false then
					assert(not keys[key], "Duplicate sidebar key: " .. key)
					keys[key] = true
					bindings[#bindings + 1] = { key, action_name(id, operation) }
				end
			end
		end
		result.bars[#result.bars + 1] = {
			id = id,
			title = title,
			kind = kind,
			renderer = renderer == "graphics" and renderer or nil,
			command = command,
			cwd = definition.cwd,
			placement = placement,
			size = size,
			focus = focus,
			visible = visible,
			exclusive = exclusive,
		}
	end
	return { catalog = result, bindings = bindings }
end

function module.handle(id)
	assert(valid_id(id), "Invalid sidebar id")
	local handle = { actions = {} }
	for _, operation in ipairs(operations) do
		handle.actions[operation] = action_name(id, operation)
		handle[operation] = function(first, second)
			local ctx = second or first
			assert(current[id], "Sidebar is not registered: " .. id)
			assert(
				type(ctx) == "table" and ctx.session_id,
				"Sidebar controls need a Rex action context"
			)
			local argv = {
				binary,
				"queue-sidebar",
				"--operation",
				operation,
				"--sidebar",
				id,
				"--session",
				ctx.session_id,
			}
			if ctx.client_id then
				argv[#argv + 1] = "--client"
				argv[#argv + 1] = ctx.client_id
			end
			local result, err = rex.exec(argv, { timeout = 15 })
			assert(
				result and result.ok,
				err or (result and result.stderr) or "Sidebar action failed"
			)
			return assert(rex.json.decode(result.stdout))
		end
	end
	handle.activate = handle.show
	return handle
end

function module.install(prepared)
	catalog = prepared.catalog
	current = {}
	for _, bar in ipairs(catalog.bars) do
		current[bar.id] = bar
	end
	if not registered.config then
		rex.action({
			name = "agentodon_sidebar_config",
			title = "Sidebar Configuration",
			category = "Sidebars",
			run = function()
				return catalog
			end,
		})
		registered.config = true
	end
	for _, bar in ipairs(catalog.bars) do
		local handle = module.handle(bar.id)
		for _, operation in ipairs(operations) do
			local name = handle.actions[operation]
			if not registered[name] then
				rex.action({
					name = name,
					title = operation:sub(1, 1):upper() .. operation:sub(2) .. " " .. bar.title,
					category = "Sidebars",
					run = handle[operation],
				})
				registered[name] = true
			end
		end
	end
	for _, binding in ipairs(bound) do
		rex.unbind(binding[1], binding[2])
	end
	bound = prepared.bindings
	for _, binding in ipairs(bound) do
		rex.bind(binding[1], binding[2])
	end
end

return module
