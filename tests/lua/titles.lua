local register = assert(loadfile(arg[1]))()
local default = "Window abcdef00"
local function block(id, label)
	return { block_id = id, label = label or "shell", creator_name = "com.superlogical.terminal" }
end
local w = {
	window_id = "window:abcdef00",
	label = default,
	focused_block_id = "one",
	layers = { { blocks = { block("one"), block("two"), block("bar", "Agents") } } },
}
local titles = { one = "OC | Initial", two = "π - Other" }
local one, two = w.layers[1].blocks[1], w.layers[1].blocks[2]
local handler, view_changed, timer, saved, pending
local writes = 0
local plan = { titles_path = "labels", bars = { { block = { label = "Agents" } } } }
io.open = function(path, mode)
	if mode == "r" then
		return saved
			and {
				read = function()
					return saved
				end,
				close = function() end,
			}
	end
	assert(path == "labels.tmp")
	return {
		write = function(_, data)
			pending = data
			return true
		end,
		close = function()
			return true
		end,
	}
end
os.rename = function()
	saved = pending
	return true
end
rex = {
	session_id = "s",
	json = {
		encode = function(data)
			local snapshot = {}
			for k, v in pairs(data) do
				snapshot[k] = v
			end
			return snapshot
		end,
		decode = function(data)
			return data == "{}" and {} or data
		end,
	},
	session = {
		view = function()
			return { windows = { w } }
		end,
	},
	block = {
		call = function(_, method, args)
			assert(method == "title" and titles[args.block_id])
			return { title = titles[args.block_id] }
		end,
	},
	on = function(name, fn)
		if name == "session_view_changed" then
			view_changed = fn
			return
		end
		assert(name == "terminal.title_changed")
		handler = fn
	end,
	after = function(_, fn)
		assert(not timer)
		timer = fn
		return true
	end,
	call = function(method, args)
		if method == "session.set_block_label" then
			for _, b in ipairs({ one, two }) do
				if b.block_id == args.block_id then
					assert(b.label ~= args.label)
					b.label = args.label
					return {}
				end
			end
			error("Unexpected block")
		end
		assert(method == "session.set_window_label" and args.window_id == w.window_id)
		writes = writes + 1
		w.label = args.label ~= "" and args.label or default
		return {}
	end,
}
local function tick()
	local fn = assert(timer)
	timer = nil
	fn()
end
local refresh = register(plan)
tick()
assert(w.label == "Initial")
assert(one.label == "Initial" and two.label == "Other")
refresh()
tick()
assert(writes == 1)
titles.one = "OC | Renamed"
handler({ block_id = "one" })
tick()
assert(w.label == "Renamed" and one.label == "Renamed")
-- Tab naming follows focus from view changes on its own, without a sidebar.
w.focused_block_id = "two"
view_changed()
tick()
assert(w.label == "Other")
w.focused_block_id = "bar"
refresh()
tick()
assert(w.label == "Other")
w.focused_block_id = "one"
refresh = register(plan)
tick()
assert(w.label == "Renamed")
w.label = "Manual"
titles.one = "OC | New"
handler({ block_id = "one" })
tick()
assert(w.label == "Manual" and not saved[w.window_id] and one.label == "New")
two.label = "My pane"
titles.two = "π - Background"
handler({ block_id = "two" })
tick()
assert(two.label == "My pane" and not saved.two)
two.label = "Block two"
refresh()
tick()
assert(two.label == "Background")
titles.two = "OC | Agents"
handler({ block_id = "two" })
tick()
assert(two.label == "Block two" and w.label == "Manual")
w.label = default
refresh()
tick()
assert(w.label == "New")
titles.one = "OC | " .. string.rep("界", 130)
handler({ block_id = "one" })
tick()
assert(w.label == string.rep("界", 128))
titles.one = "shell"
handler({ block_id = "one" })
tick()
assert(w.label == default and one.label == "shell")
