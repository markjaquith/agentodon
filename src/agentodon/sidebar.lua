-- One event-driven controller composes ordered bars around untouched work layouts.
local module = {}
local placements = {
	left = { direction = "horizontal", side = "before", other = "after" },
	right = { direction = "horizontal", side = "after", other = "before" },
	top = { direction = "vertical", side = "before", other = "after" },
	bottom = { direction = "vertical", side = "after", other = "before" },
}

local function split_ratio(bar, size)
	return bar.placement.side == "before" and size or 1 - size
end

local function first(node)
	return node.block_id or first(node.split.before)
end

local function structure(node)
	if node.block_id then
		return node.block_id
	end
	local s = node.split
	return { s.split_id, s.direction, s.ratio, structure(s.before), structure(s.after) }
end

function module.register(config)
	local client = assert(config.client)
	local bars, owners, paths = {}, {}, {}
	local definitions = config.bars or { config }
	assert(#definitions > 0, "Register at least one bar")
	-- Validate the entire group before opening files, starting streams, or changing panes.
	for _, definition in ipairs(definitions) do
		local bar = {
			id = definition.id or tostring(#bars + 1),
			visible = false,
			block = assert(definition.block, "Bar needs a block"),
			placement = assert(placements[definition.placement or "left"], "Invalid bar placement"),
			width = definition.size or 0.2,
			state = assert(definition.state, "Bar needs a state path"),
			focus = definition.focus or "return",
			labels = {},
			last_splits = {},
			initializing = {},
		}
		assert(type(bar.width) == "number" and bar.width > 0 and bar.width < 1, "Invalid bar size")
		assert(bar.focus == "return" or bar.focus == "retain", "Invalid bar focus policy")
		assert(not paths[bar.state], "Bars need distinct state paths")
		paths[bar.state] = true
		for _, label in ipairs(definition.labels or { bar.block.label }) do
			assert(type(label) == "string" and label ~= "", "Bar needs ownership labels")
			assert(not owners[label], "Bars need distinct ownership labels")
			owners[label], bar.labels[label] = bar, true
		end
		assert(bar.labels[bar.block.label], "Bar title must be an ownership label")
		bars[#bars + 1] = bar
	end
	local all_bars = bars
	for _, bar in ipairs(bars) do
		local saved = io.open(bar.state, "r")
		if saved then
			local state = assert(rex.json.decode(saved:read("*a")))
			saved:close()
			assert(type(state.ratio) == "number" and state.ratio > 0 and state.ratio < 1)
			bar.width = state.ratio
		end
	end
	local output = assert(io.open(config.log, "a"))
	local function log(value)
		output:write(assert(rex.json.encode(value)), "\n")
		output:flush()
	end
	local function view()
		return assert(rex.session.view({}))
	end
	local function window_by_id(id)
		for _, w in ipairs(view().windows or {}) do
			if w.window_id == id then
				return w
			end
		end
	end
	local function slot(w, bar)
		for _, b in ipairs(w.layers[1].blocks or {}) do
			if bar.labels[b.label] then
				return b.block_id
			end
		end
	end
	local function work(w)
		local result = {}
		for _, layer in ipairs(w.layers or {}) do
			for _, b in ipairs(layer.blocks or {}) do
				if not owners[b.label] and not (config.excluded_labels or {})[b.label] then
					result[#result + 1] = b.block_id
				end
			end
		end
		return result
	end
	local function valid_split(node, id, bar)
		local s = node and node.split
		return id
			and s
			and s.direction == bar.placement.direction
			and s[bar.placement.side].block_id == id
	end
	-- Registration order is outermost to innermost. Never reparent the work subtree.
	local function root_for(w, index)
		local node = w.layers[1].layout
		for i = 1, index - 1 do
			local bar = bars[i]
			if not valid_split(node, slot(w, bar), bar) then
				return nil
			end
			node = node.split[bar.placement.other]
		end
		return node
	end
	local function splits(bar, index)
		local result = {}
		for _, w in ipairs(view().windows or {}) do
			local node = root_for(w, index)
			if valid_split(node, slot(w, bar), bar) then
				local s = node.split
				result[w.window_id] = {
					split = s.split_id,
					ratio = split_ratio(bar, s.ratio),
					work = assert(rex.json.encode(structure(s[bar.placement.other]))),
				}
			end
		end
		return result
	end
	local function new_view(anchor, bar)
		return assert(rex.session.new_split({
			anchor_id = anchor,
			direction = bar.placement.direction,
			side = bar.placement.side,
			ratio = split_ratio(bar, bar.width),
			focus = false,
			layout = rex.layout.block(bar.block),
		})).block_ids[1]
	end
	local now, repairs = 0, 0
	local last_focus = {}
	-- Where focus returns when it leaves a bar: the work pane it came from, else the
	-- first work pane in the tiled layout, else any work pane (such as a floating one).
	local function restore_target(w)
		local ids, set = work(w), {}
		for _, id in ipairs(ids) do
			set[id] = true
		end
		if set[last_focus[w.window_id]] then
			return last_focus[w.window_id]
		end
		local function leaf(node)
			if not node then
				return nil
			end
			if node.block_id then
				return set[node.block_id] and node.block_id or nil
			end
			return leaf(node.split.before) or leaf(node.split.after)
		end
		return leaf(w.layers[1] and w.layers[1].layout) or ids[1]
	end
	-- The visible return-focus bar holding this tab's focus, if any. Every tiled block
	-- with a bar's label counts, not only the first, so a duplicate left behind by a
	-- repair cannot keep focus.
	local function focused_return_bar(w)
		for _, b in ipairs(w.layers[1] and w.layers[1].blocks or {}) do
			local bar = owners[b.label]
			if
				b.block_id == w.focused_block_id
				and bar
				and bar.visible
				and bar.focus == "return"
			then
				return bar
			end
		end
	end
	-- `active` is the tab the user is on. rex.session.focus_block also makes the block's
	-- tab active, so focus is only ever restored there: visiting other tabs would flash
	-- them and mark their focused agents as viewed.
	local function normalize(active)
		for _, initial in ipairs(view().windows or {}) do
			local w = window_by_id(initial.window_id)
			if w then
				local has_bar = false
				for _, bar in ipairs(bars) do
					has_bar = has_bar or slot(w, bar) ~= nil
				end
				if has_bar and #work(w) == 0 then
					assert(rex.session.close_window({ window_id = w.window_id }))
					log({ kind = "empty-tab-closed", window = w.window_id })
				else
					for index, bar in ipairs(bars) do
						w = assert(window_by_id(initial.window_id))
						local id = slot(w, bar)
						local root = assert(root_for(w, index), "Missing outer bar")
						local s = root.split
						local valid = id and (root.block_id == id or valid_split(root, id, bar))
						if
							valid
							and s
							and math.abs(s.ratio - split_ratio(bar, bar.width)) > 0.000001
						then
							assert(rex.session.resize_pane({
								before_block_id = first(s.before),
								after_block_id = first(s.after),
								direction = bar.placement.direction,
								ratio = split_ratio(bar, bar.width),
							}))
							log({ kind = "width-synced", window = w.window_id, ratio = bar.width })
						elseif not valid then
							repairs = repairs + 1
							assert(repairs <= 100 * #bars, "repair safety limit reached")
							local focus = w.focused_block_id
							if id then
								assert(rex.session.detach_block({ block_id = id }))
							end
							w = assert(window_by_id(w.window_id))
							root = assert(root_for(w, index))
							local temp = new_view(root.block_id or root.split.split_id, bar)
							-- Client equalization during realization is not a user divider resize.
							bar.initializing[w.window_id] = now + 0.75
							if id then
								assert(rex.session.move_block({
									block_id = id,
									anchor_block_id = temp,
									direction = bar.placement.direction,
									side = bar.placement.side,
									ratio = 0.5,
								}))
								assert(
									rex.call(
										"block.close",
										{ session_id = rex.session_id, block_id = temp }
									)
								)
							end
							local after = window_by_id(w.window_id)
							if
								focus
								and w.window_id == active
								and after
								and after.focused_block_id ~= focus
							then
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
	end
	local maintain, timer, released_at
	local initialized = false
	local mouse_down = false
	local function defer()
		if not timer then
			timer = rex.after(0.05, function()
				timer = nil
				maintain()
			end)
		end
	end
	local function pass()
		if not initialized then
			return
		end
		local pointer, err =
			rex.exec(config.pointer_command or { assert(config.pointer) }, { timeout = 1 })
		assert(
			pointer and pointer.ok,
			err or (pointer and pointer.stderr ~= "" and pointer.stderr) or "pointer query failed"
		)
		local p = assert(rex.json.decode(pointer.stdout))
		now = p.time
		if p.down then
			mouse_down = true
			defer()
			return
		end
		if mouse_down then
			mouse_down, released_at = false, p.time
		end
		if released_at and p.time - released_at < 0.1 then
			defer()
			return
		end
		released_at = nil
		local active = view().active_window_id
		-- Remember work focus before removing a focused interactive bar. A hidden
		-- retain-focus bar must never bounce typing into another sidebar.
		for _, w in ipairs(view().windows or {}) do
			for _, id in ipairs(work(w)) do
				if id == w.focused_block_id then
					last_focus[w.window_id] = id
				end
			end
		end
		for _, w in ipairs(view().windows or {}) do
			local ids, owned, hidden_focus = {}, false, false
			for _, layer in ipairs(w.layers or {}) do
				for _, b in ipairs(layer.blocks or {}) do
					local bar = owners[b.label]
					if layer.kind ~= "floating" and bar then
						owned = true
						if not bar.visible then
							ids[#ids + 1] = b.block_id
							hidden_focus = hidden_focus or w.focused_block_id == b.block_id
						end
					end
				end
			end
			local work_ids = work(w)
			if owned and #work_ids == 0 then
				assert(rex.session.close_window({ window_id = w.window_id }))
				log({ kind = "empty-tab-closed", window = w.window_id })
			else
				for _, id in ipairs(ids) do
					assert(rex.call("block.close", { session_id = rex.session_id, block_id = id }))
				end
				if hidden_focus and w.window_id == active then
					local target = restore_target(assert(window_by_id(w.window_id)))
					if target then
						assert(rex.session.focus_block({ block_id = target }))
					end
				end
			end
		end
		for index, bar in ipairs(bars) do
			for id, live in pairs(splits(bar, index)) do
				local previous = bar.last_splits[id]
				if
					previous
					and (not bar.initializing[id] or now >= bar.initializing[id])
					and live.split == previous.split
					and live.work == previous.work
					and math.abs(live.ratio - previous.ratio) > 0.000001
				then
					bar.width = live.ratio
					local file = assert(io.open(bar.state .. ".tmp", "w"))
					assert(file:write(assert(rex.json.encode({ ratio = bar.width })), "\n"))
					assert(file:close())
					assert(os.rename(bar.state .. ".tmp", bar.state))
					log({ kind = "canonical-width-changed", window = id, ratio = bar.width })
					break
				end
			end
		end
		normalize(active)
		if active and window_by_id(active) and view().active_window_id ~= active then
			assert(rex.session.focus_window({ window_id = active }))
		end
		local w = active and window_by_id(active)
		if w and focused_return_bar(w) then
			local target = restore_target(w)
			if target then
				assert(rex.session.focus_block({ block_id = target }))
			end
		end
		for index, bar in ipairs(bars) do
			bar.last_splits = splits(bar, index)
			for id, deadline in pairs(bar.initializing) do
				if not bar.last_splits[id] or now >= deadline then
					bar.initializing[id] = nil
				else
					defer()
				end
			end
		end
	end
	-- The controller runs with --fail-fast, so one uncaught error would end focus
	-- return, empty-tab closing, and bar creation for the rest of the session. Rex
	-- state can change between a snapshot and a call (a pane closes, the pointer
	-- query times out), so log failures and retry a few times; later events retry too.
	local failures, retrying = 0, false
	local function guarded(name, fn)
		local ok, err = pcall(fn)
		if ok then
			failures = 0
			return
		end
		failures = failures + 1
		pcall(log, { kind = "maintenance-failed", step = name, error = tostring(err) })
		if failures <= 3 and not retrying then
			retrying = true
			rex.after(0.25 * failures, function()
				retrying = false
				maintain()
			end)
		end
	end
	maintain = function()
		guarded("maintain", pass)
	end
	-- The app autobalances a split it has just shown, briefly widening a new bar to half
	-- the tab. Undo that as soon as the view changes instead of after the deferred,
	-- pointer-checked maintenance pass. Only bars still initializing are touched, so a
	-- user's divider drag is never fought.
	local function settle_new_bars()
		for index, bar in ipairs(bars) do
			for id in pairs(bar.initializing) do
				local w = window_by_id(id)
				local root = w and root_for(w, index)
				local s = root and root.split
				local target = split_ratio(bar, bar.width)
				if
					s
					and valid_split(root, slot(w, bar), bar)
					and math.abs(s.ratio - target) > 0.000001
				then
					assert(rex.session.resize_pane({
						before_block_id = first(s.before),
						after_block_id = first(s.after),
						direction = bar.placement.direction,
						ratio = target,
					}))
					log({ kind = "autobalance-undone", window = id, ratio = bar.width })
				end
			end
		end
	end
	rex.on("session_view_changed", function()
		if config.refresh_titles then
			config.refresh_titles()
		end
		guarded("settle", settle_new_bars)
		defer()
	end)
	rex.on("active_window_changed", defer)
	-- `client` is the app's label, which survives app restarts; events name a live client ID.
	local owner_labels = {}
	local function owned(owner)
		if owner == client then
			return true
		end
		if type(owner) ~= "string" or owner == "" then
			return false
		end
		if owner_labels[owner] == nil then
			local resolved =
				rex.call("target.resolve", { kinds = { "client" }, queries = { owner } })
			local match = type(resolved) == "table" and resolved.results and resolved.results[1]
			owner_labels[owner] = match
					and match.status == "resolved"
					and match.target
					and match.target.label
				or false
		end
		return owner_labels[owner] == client
	end
	rex.on("terminal.size_changed", function(ctx, ev)
		if owned(ev.owner) then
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
				if type(state.visible) == "boolean" or type(state.sidebars) == "table" then
					initialized, repairs = true, 0
					bars = {}
					for _, bar in ipairs(all_bars) do
						bar.visible = state.sidebars and state.sidebars[bar.id] == true
							or (not state.sidebars and state.visible == true)
						bar.last_splits = {}
						if bar.visible then
							bars[#bars + 1] = bar
						else
							bar.initializing = {}
						end
					end
					defer()
					log({
						kind = "visibility-changed",
						visible = state.visible,
						sidebars = state.sidebars,
					})
				end
			end
		end,
	}))
	log({ kind = "ready", session = rex.session_id })
end

return module
