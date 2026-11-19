-- Subscribe before the initial snapshot; restored sessions may arrive later.
local pending = {}
local retries = {}
local topologies = {}
local controllers = {}
local function emit(value)
	io.stdout:write(assert(rex.json.encode(value)), "\n")
	io.stdout:flush()
end
local function session(sid)
	local view = rex.session.view({ session_id = sid })
	if not view or #(view.windows or {}) == 0 then
		return
	end
	local clients = rex.session.list_clients({ session_id = sid })
	local apps, topology = {}, {}
	for _, client in ipairs(clients and clients.clients or {}) do
		local info = client.info or {}
		local principal = client.principal or {}
		if
			info.kind == "app"
			and info.platform == "macos"
			and client.connection_state ~= "lost"
			and (
				(principal.kind == "peer" and principal.uid == tonumber(rex.args.uid))
				or (principal.kind == "tailscale" and #(principal.tags or {}) == 0)
			)
		then
			apps[#apps + 1] = client
			topology[#topology + 1] = client.client_id
		end
	end
	table.sort(topology)
	local signature = table.concat(topology, "/")
	if topologies[sid] ~= signature then
		topologies[sid] = signature
		retries = {}
		emit({ reset_session = sid })
	end
	for _, client in ipairs(apps) do
		local event = { client = client.client_id, session = sid }
		emit(event)
		local key = client.client_id .. "/" .. sid
		if not retries[key] then
			retries[key] = true
			-- Bounded retries for an app whose config is not ready at attachment.
			for _, delay in ipairs({ 0.5, 2 }) do
				rex.after(delay, function()
					emit(event)
				end)
			end
		end
	end
end
local function later(sid)
	if not sid or pending[sid] then
		return
	end
	pending[sid] = rex.after(0.1, function()
		pending[sid] = nil
		session(sid)
	end)
end
local function snapshot()
	local connected = assert(rex.call("client.list", {}))
	for _, client in ipairs(connected.clients or {}) do
		local sid = ((client.info or {}).label or ""):match("^agentodon%-layout:(session:.+)$")
		if sid then
			controllers[client.client_id] = sid
		end
	end
	local sessions, err = rex.call("session.list", {})
	assert(sessions, err)
	for _, item in ipairs(sessions.sessions or {}) do
		later(item.session_id)
	end
end
rex.on("client_changed", function(_, ev)
	local client = ev.client or {}
	local sid = ((client.info or {}).label or ""):match("^agentodon%-layout:(session:.+)$")
	if sid then
		controllers[client.client_id] = sid
	end
end)
rex.on("client_left", function(_, ev)
	local sid = controllers[ev.client_id]
	if sid then
		controllers[ev.client_id] = nil
		retries = {}
		emit({ reset_session = sid })
		later(sid)
	end
end)
rex.on("session_view_changed", function(ctx)
	later(ctx.session_id)
end)
rex.on("client_connected", function(ctx)
	later(ctx.session_id)
end)
rex.on("client_connection_changed", function(ctx)
	later(ctx.session_id)
end)
rex.on("client_disconnected", function(ctx)
	later(ctx.session_id)
end)
rex.on("session_created", function(_, ev)
	later(ev.session.session_id)
end)
rex.on("keymap_changed", function()
	retries = {}
	emit({ reset = true })
	snapshot()
end)
snapshot()
