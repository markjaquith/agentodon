-- Persistent per-tab sidebar views. Content and integration belong to the caller.
local module = {}

function module.register(config)
	local placements = {
		left = { direction = "horizontal", side = "before", other = "after" },
		right = { direction = "horizontal", side = "after", other = "before" },
		top = { direction = "vertical", side = "before", other = "after" },
		bottom = { direction = "vertical", side = "after", other = "before" },
	}
	local placement = assert(placements[config.placement or "left"], "Invalid bar placement")
	local function split_ratio(size)
		return placement.side == "before" and size or 1 - size
	end
	local client = assert(config.client)
	local output = assert(io.open(config.log, "a"))
	local function log(value)
		output:write(assert(rex.json.encode(value)), "\n")
		output:flush()
	end
	local function view()
		return assert(rex.session.view({}))
	end
	local width = config.size or 0.2
	assert(type(width) == "number" and width > 0 and width < 1, "Invalid bar size")
	local state_path = assert(config.state)
	local saved = io.open(state_path, "r")
	if saved then
		local state = assert(rex.json.decode(saved:read("*a")))
		saved:close()
		assert(type(state.ratio) == "number" and state.ratio > 0 and state.ratio < 1)
		width = state.ratio
	end
	local function save_width()
		local file = assert(io.open(state_path .. ".tmp", "w"))
		assert(file:write(assert(rex.json.encode({ ratio = width })), "\n"))
		assert(file:close())
		assert(os.rename(state_path .. ".tmp", state_path))
	end
	local function managed(b)
		for _, label in ipairs(config.labels) do
			if b.label == label then
				return true
			end
		end
		return false
	end
	local function window_by_id(id)
		for _, w in ipairs(view().windows or {}) do
			if w.window_id == id then
				return w
			end
		end
	end
	local function slot(w)
		for _, b in ipairs(w.layers[1].blocks or {}) do
			if managed(b) then
				return b.block_id
			end
		end
	end
	local function work(w)
		local result = {}
		for _, layer in ipairs(w.layers or {}) do
			for _, b in ipairs(layer.blocks or {}) do
				if not managed(b) and not config.excluded_labels[b.label] then
					result[#result + 1] = b.block_id
				end
			end
		end
		return result
	end
	local function first(node)
		if node.block_id then
			return node.block_id
		end
		return first(node.split.before)
	end
	local function structure(node)
		if node.block_id then
			return node.block_id
		end
		local s = node.split
		return { s.split_id, s.direction, s.ratio, structure(s.before), structure(s.after) }
	end
	local function splits()
		local result = {}
		for _, w in ipairs(view().windows or {}) do
			local s = w.layers[1].layout.split
			if
				s
				and s.direction == placement.direction
				and s[placement.side].block_id == slot(w)
			then
				result[w.window_id] = {
					split = s.split_id,
					ratio = split_ratio(s.ratio),
					work = assert(rex.json.encode(structure(s[placement.other]))),
				}
			end
		end
		return result
	end
	local function new_view(anchor)
		return assert(rex.session.new_split({
			anchor_id = anchor,
			direction = placement.direction,
			side = placement.side,
			ratio = split_ratio(width),
			focus = false,
			layout = rex.layout.block(config.block),
		})).block_ids[1]
	end
	local last_splits = {}
	local initializing = {}
	local now = 0
	local last_focus = {}
	local repairs = 0
	local function normalize()
		for _, initial in ipairs(view().windows or {}) do
			local w = window_by_id(initial.window_id)
			if w then
				local id = slot(w)
				local work_ids = work(w)
				if id and #work_ids == 0 then
					assert(rex.session.close_window({ window_id = w.window_id }))
					log({ kind = "empty-tab-closed", window = w.window_id })
				else
					local root = w.layers[1].layout
					local s = root.split
					local valid = id
						and (
							#w.layers[1].blocks == 1
							or (
								s
								and s.direction == placement.direction
								and s[placement.side].block_id == id
							)
						)
					if valid and s and math.abs(s.ratio - split_ratio(width)) > 0.000001 then
						assert(rex.session.resize_pane({
							before_block_id = first(s.before),
							after_block_id = first(s.after),
							direction = placement.direction,
							ratio = split_ratio(width),
						}))
						log({ kind = "width-synced", window = w.window_id, ratio = width })
					elseif not valid then
						repairs = repairs + 1
						assert(repairs <= 100, "repair safety limit reached")
						local focus = w.focused_block_id
						if id then
							assert(rex.session.detach_block({ block_id = id }))
						end
						w = assert(window_by_id(w.window_id))
						root = w.layers[1].layout
						local temp = new_view(root.block_id or root.split.split_id)
						-- The app can equalize a newly realized split after this RPC.
						-- That initialization is not a user divider resize.
						initializing[w.window_id] = now + 0.75
						if id then
							-- Repair a malformed sidebar within its own tab only.
							assert(rex.session.move_block({
								block_id = id,
								anchor_block_id = temp,
								direction = placement.direction,
								side = placement.side,
								ratio = 0.5,
							}))
							assert(
								rex.call(
									"block.close",
									{ session_id = rex.session_id, block_id = temp }
								)
							)
						end
						if focus then
							assert(rex.session.focus_block({ block_id = focus }))
						end
						log({
							kind = "view-created-or-repaired",
							window = w.window_id,
							block = id or temp,
						})
					end
				end
			end
		end
	end
	local maintain
	local timer
	local mouse_down = false
	local released_at
	local visible
	local function defer()
		if timer then
			return
		end
		timer = rex.after(0.05, function()
			timer = nil
			maintain()
		end)
	end
	maintain = function()
		if visible == nil then
			return
		end
		local pointer, err = rex.exec({ assert(config.pointer) }, { timeout = 1 })
		assert(pointer and pointer.ok, err or "pointer query failed")
		local p = assert(rex.json.decode(pointer.stdout))
		now = p.time
		if p.down then
			mouse_down = true
			defer()
			return
		end
		if mouse_down then
			mouse_down = false
			released_at = p.time
		end
		if released_at and p.time - released_at < 0.1 then
			defer()
			return
		end
		released_at = nil
		if not visible then
			last_splits = {}
			initializing = {}
			for _, w in ipairs(view().windows or {}) do
				for _, layer in ipairs(w.layers or {}) do
					for _, b in ipairs(layer.blocks or {}) do
						if layer.kind ~= "floating" and managed(b) then
							assert(
								rex.call(
									"block.close",
									{ session_id = rex.session_id, block_id = b.block_id }
								)
							)
						end
					end
				end
			end
			return
		end
		-- Observe every existing tab's divider, not just the server's active tab.
		for id, live in pairs(splits()) do
			local previous = last_splits[id]
			if
				previous
				and (not initializing[id] or now >= initializing[id])
				and live.split == previous.split
				and live.work == previous.work
				and math.abs(live.ratio - previous.ratio) > 0.000001
			then
				width = live.ratio
				save_width()
				log({ kind = "canonical-width-changed", window = id, ratio = width })
				break
			end
		end
		local active = view().active_window_id
		for _, w in ipairs(view().windows or {}) do
			for _, id in ipairs(work(w)) do
				if id == w.focused_block_id then
					last_focus[w.window_id] = id
				end
			end
		end
		normalize()
		if active and window_by_id(active) and view().active_window_id ~= active then
			assert(rex.session.focus_window({ window_id = active }))
		end
		-- Clicking the list must not strand typing focus in a sidebar.
		for _, w in ipairs(view().windows or {}) do
			if w.window_id == active and w.focused_block_id == slot(w) then
				local ids = work(w)
				local target = ids[1]
				for _, id in ipairs(ids) do
					if id == last_focus[w.window_id] then
						target = id
					end
				end
				if target then
					assert(rex.session.focus_block({ block_id = target }))
				end
			end
		end
		last_splits = splits()
		for id, deadline in pairs(initializing) do
			if not last_splits[id] or now >= deadline then
				initializing[id] = nil
			else
				-- Recheck after client realization even if no further event arrives.
				defer()
			end
		end
	end
	rex.on("session_view_changed", defer)
	rex.on("active_window_changed", defer)
	rex.on("terminal.size_changed", function(ctx, ev)
		if ev.owner == client then
			defer()
		end
	end)
	local buffered = ""
	assert(rex.exec.start(config.visibility_command, {
		detach = true,
		stdout = function(data)
			buffered = buffered .. data
			while buffered:find("\n", 1, true) do
				local line, rest = buffered:match("^([^\n]*)\n(.*)$")
				buffered = rest
				local state = assert(rex.json.decode(line))
				if type(state.visible) == "boolean" then
					visible = state.visible
					last_splits = {}
					repairs = 0
					defer()
					log({ kind = "visibility-changed", visible = visible })
				end
			end
		end,
	}))
	log({ kind = "ready", session = rex.session_id })
end

return module
