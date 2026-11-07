-- Attach once, hydrate once, then refresh only resources changed by events.
local terminal = "com.superlogical.terminal"
local known = {}
local pending = {}
local function emit(value)
	io.stdout:write(assert(rex.json.encode(value)), "\n")
	io.stdout:flush()
end
local function block(sid, bid)
	local process = rex.block.call(terminal, "process", { session_id = sid, block_id = bid })
	local status = rex.block.call(terminal, "program_status", { session_id = sid, block_id = bid })
	local title = rex.block.call(terminal, "title", { session_id = sid, block_id = bid })
	if process and status then
		emit({
			type = "block",
			session_id = sid,
			block_id = bid,
			info = { process = process, status = status, title = title },
		})
	end
end
local function session(sid)
	if not known[sid] then
		assert(rex.session.attach({ session_id = sid }))
		known[sid] = {}
	end
	local view = rex.session.view({ session_id = sid })
	if not view then
		return
	end
	emit({ type = "session", view = view })
	local present = {}
	for _, window in ipairs(view.windows or {}) do
		for _, layer in ipairs(window.layers or {}) do
			for _, b in ipairs(layer.blocks or {}) do
				if b.creator_name == terminal then
					present[b.block_id] = true
					if not (known[sid] or {})[b.block_id] then
						block(sid, b.block_id)
					end
				end
			end
		end
	end
	known[sid] = present
end
local function later(key, fn)
	if pending[key] then
		return
	end
	pending[key] = rex.after(0.025, function()
		pending[key] = nil
		fn()
	end)
end
rex.on("session_created", function(ctx, ev)
	local sid = ev.session.session_id
	later(sid, function()
		session(sid)
	end)
end)
rex.on("session_destroyed", function(ctx, ev)
	known[ev.session_id] = nil
	emit({ type = "session_removed", session_id = ev.session_id })
end)
rex.on("session_view_changed", function(ctx)
	local sid = ctx.session_id
	later(sid, function()
		session(sid)
	end)
end)
rex.on("block_event", function(ctx, ev)
	if ev.creator_name ~= terminal then
		return
	end
	if
		ev.name ~= "process_changed"
		and ev.name ~= "child_exited"
		and ev.name ~= "program_status_changed"
		and ev.name ~= "program_status_removed"
		and ev.name ~= "title_changed"
	then
		return
	end
	local sid, bid = ctx.session_id, ctx.block_id
	later(sid .. bid, function()
		block(sid, bid)
	end)
end)
emit({ type = "reset" })
local sessions, err = rex.call("session.list", {})
assert(sessions, err)
for _, item in ipairs(sessions.sessions or {}) do
	session(item.session_id)
end
emit({ type = "ready" })
