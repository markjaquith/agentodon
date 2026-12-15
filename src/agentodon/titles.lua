-- The single layout controller owns tab and pane labels, even with multiple Rex clients.
local function label_for(title)
	local name = title:match("^OC | (.*)") or title:match("^π %- (.*)")
	if not name then
		return ""
	end
	name = name:gsub("%c", ""):match("^%s*(.-)%s*$")
	-- Rex limits labels to 128 characters. LuaJIT lacks the utf8 library.
	local count = 0
	for pos in name:gmatch("()[^\128-\191]") do
		count = count + 1
		if count > 128 then
			return name:sub(1, pos - 1):gsub("%s+$", "")
		end
	end
	return name
end

return function(plan)
	local path = plan.titles_path
	-- A title must never turn a work pane into an Agentodon-owned sidebar.
	local excluded = {
		Agents = true,
		["Agents sidebar"] = true,
		Sidebar = true,
		["Sidebar slot"] = true,
		["Agentodon picker"] = true,
	}
	for _, bar in ipairs(plan.bars) do
		for _, label in ipairs(bar.labels or { bar.block.label }) do
			excluded[label] = true
		end
	end
	local function reserved(label)
		return excluded[label]
			or (plan.excluded_labels or {})[label]
			or label:match("^Agentodon sidebar:")
	end
	local owned, focus, cached = {}, {}, {}
	local file = io.open(path, "r")
	if file then
		local saved = rex.json.decode(file:read("*a"))
		file:close()
		if type(saved) == "table" then
			for id, label in pairs(saved) do
				owned[id] = label
			end
		end
	end
	local function save()
		local tmp = path .. ".tmp"
		local out = assert(io.open(tmp, "w"))
		local data = next(owned) and assert(rex.json.encode(owned)) or "{}"
		assert(out:write(data))
		assert(out:close())
		assert(os.rename(tmp, path))
	end
	local function rename(kind, id, label, record)
		-- Publish ownership before Rex emits the view change to sidebar readers.
		local previous = owned[id]
		owned[id] = record
		save()
		if
			not rex.call("session.set_" .. kind .. "_label", {
				session_id = rex.session_id,
				[kind .. "_id"] = id,
				label = label,
			})
		then
			owned[id] = previous
			save()
		end
	end
	local function pane(b)
		if b.creator_name ~= "com.superlogical.terminal" then
			return ""
		end
		local id, current = b.block_id, b.label or ""
		if cached[id] == nil then
			local result = rex.block.call(b.creator_name, "title", {
				session_id = rex.session_id,
				block_id = id,
			})
			if not result then
				return nil
			end
			cached[id] = label_for(result.title or "")
		end
		local name, record = cached[id], owned[id]
		local original = current
		if record and record.label == current then
			original = record.original
		elseif record then
			owned[id] = nil
			save()
		end
		if original == "shell" or original == "" or original == "Block " .. id:sub(-8) then
			if name == "" or reserved(name) or name == original then
				if current ~= original then
					rename("block", id, original, nil)
				end
			elseif name ~= current then
				rename("block", id, name, { label = name, original = original })
			end
		end
		return name
	end
	local function update(w, live)
		local id, current = w.window_id, w.label or ""
		local work = {}
		for _, layer in ipairs(w.layers or {}) do
			for _, b in ipairs(layer.blocks or {}) do
				if not reserved(b.label or "") then
					live[b.block_id] = true
					work[b.block_id] = pane(b)
				end
			end
		end
		if work[w.focused_block_id] ~= nil then
			focus[id] = w.focused_block_id
		end
		local default = "Window " .. id:sub(-8)
		if current ~= "" and current ~= default and current ~= owned[id] then
			if owned[id] then
				owned[id] = nil
				save()
			end
			return
		end
		local name = work[focus[id]]
		if not name or name == current then
			return
		end
		if name == "" or name == default then
			if current ~= default and current ~= "" then
				rename("window", id, "", nil)
			end
		else
			rename("window", id, name, name)
		end
	end
	local pending
	local function schedule()
		if pending then
			return
		end
		pending = rex.after(0.025, function()
			pending = nil
			local view = rex.session.view({})
			if not view then
				return
			end
			local live = {}
			for _, w in ipairs(view.windows or {}) do
				local ok, err = pcall(update, w, live)
				if not ok then
					io.stderr:write("Agentodon title: ", tostring(err), "\n")
					return
				end
				live[w.window_id] = true
			end
			for id in pairs(cached) do
				if not live[id] then
					cached[id] = nil
				end
			end
			for id in pairs(focus) do
				if not live[id] then
					focus[id] = nil
				end
			end
			local changed = false
			for id in pairs(owned) do
				if not live[id] then
					owned[id], changed = nil, true
				end
			end
			if changed then
				pcall(save)
			end
		end)
	end
	rex.on("terminal.title_changed", function(ctx)
		if cached[ctx.block_id] ~= nil then
			cached[ctx.block_id] = nil
			schedule()
		end
	end)
	rex.on("session_view_changed", schedule)
	schedule()
	return schedule
end
