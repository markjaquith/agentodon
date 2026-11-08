-- Offline Rex layout model: never connects to or changes a running Rex session.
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
		focus_block = function(options)
			for _, w in ipairs(windows) do
				for _, b in ipairs(w.layers[1].blocks) do
					if b.block_id == options.block_id then
						w.focused_block_id = b.block_id
					end
				end
			end
			return true
		end,
		focus_window = function(options)
			active = options.window_id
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
