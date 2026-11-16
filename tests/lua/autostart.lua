local handlers, timers, output = {}, {}, {}
local windows = {}
local clients = {}
local snapshots = 0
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
assert(#output == 1 and output[1].client == "local" and output[1].session == "restored")
flush() -- two finite retries, not a recurring timer or API snapshot
assert(#output == 3 and #timers == 0 and snapshots == 1)
handlers.session_view_changed({ session_id = "empty" })
handlers.session_view_changed({ session_id = "empty" })
assert(#timers == 1)
flush()
assert(#output == 3)
windows.empty = { {} }
clients.empty = { app("later") }
handlers.client_connected({ session_id = "empty" })
flush()
assert(output[4].client == "later")
flush()
assert(#timers == 0)
handlers.keymap_changed()
assert(output[#output].reset and snapshots == 2)
flush()
flush()
assert(#timers == 0)
