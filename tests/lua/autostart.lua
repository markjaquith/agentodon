local handlers, timers, output = {}, {}, {}
local windows = {}
local clients = {}
local snapshots = 0
local resets = {}
rex = {
	args = { uid = "501" },
	on = function(name, fn)
		handlers[name] = fn
	end,
	after = function(delay, fn)
		timers[#timers + 1] = { delay = delay, fn = fn }
		return {}
	end,
	call = function(method)
		if method == "client.list" then
			return { clients = {} }
		end
		assert(method == "session.list")
		assert(
			handlers.session_view_changed and handlers.client_connected and handlers.keymap_changed
		)
		snapshots = snapshots + 1
		return { sessions = { { session_id = "restored" }, { session_id = "empty" } } }
	end,
	session = {
		view = function(args)
			return { windows = windows[args.session_id] or {} }
		end,
		list_clients = function(args)
			return { clients = clients[args.session_id] or {} }
		end,
	},
	json = {
		encode = function(value)
			if value.reset_session then
				resets[#resets + 1] = value.reset_session
				return "reset"
			end
			output[#output + 1] = value
			return "event"
		end,
	},
}
local function app(id, overrides)
	local value = {
		client_id = id,
		info = { kind = "app", platform = "macos" },
		principal = { kind = "peer", uid = 501 },
	}
	for key, item in pairs(overrides or {}) do
		value[key] = item
	end
	return value
end
local function flush()
	local batch = timers
	timers = {}
	for _, timer in ipairs(batch) do
		timer.fn()
	end
end
windows.restored = { {} }
clients.restored = {
	app("local"),
	app("lost", { connection_state = "lost" }),
	app("remote", { principal = { kind = "tailscale" } }),
	app("other-user", { principal = { kind = "peer", uid = 502 } }),
	app("cli", { info = { kind = "cli", platform = "macos" } }),
	app("ios", { info = { kind = "app", platform = "ios" } }),
}
assert(loadfile(arg[1]))()
assert(#output == 0 and snapshots == 1)
flush()
assert(#output == 2 and output[1].client == "local" and output[1].session == "restored")
assert(output[2].client == "remote" and #resets == 1)
flush() -- two finite retries, not a recurring timer or API snapshot
assert(#output == 6 and #timers == 0 and snapshots == 1)
handlers.session_view_changed({ session_id = "empty" })
handlers.session_view_changed({ session_id = "empty" })
assert(#timers == 1)
flush()
assert(#output == 6)
windows.empty = { {} }
clients.empty = { app("later") }
handlers.client_connected({ session_id = "empty" })
flush()
assert(output[7].client == "later")
flush()
assert(#timers == 0)
-- Losing an app reopens the remaining app's finite attempts for a handoff.
local before = #resets
clients.restored[1].connection_state = "lost"
handlers.client_disconnected({ session_id = "restored" })
flush()
assert(#resets == before + 1 and output[#output].client == "remote")
flush()
assert(#timers == 0)
-- Controller process exits are events too, not a polling timer.
handlers.client_changed(
	{},
	{
		client = {
			client_id = "controller",
			info = { label = "agentodon-layout:session:test" },
		},
	}
)
windows["session:test"] = { {} }
clients["session:test"] = { app("successor") }
handlers.client_left({}, { client_id = "controller" })
assert(resets[#resets] == "session:test")
flush()
assert(output[#output].client == "successor")
flush()
handlers.keymap_changed()
assert(output[#output].reset and snapshots == 2)
flush()
flush()
assert(#timers == 0)
