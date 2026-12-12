local actions, bindings, registrations = {}, {}, 0
local executed = 0
rex = {
	action = function(action)
		assert(not actions[action.name])
		actions[action.name] = action
		registrations = registrations + 1
	end,
	bind = function(key, action)
		bindings[key] = action
	end,
	unbind = function(key, action)
		if bindings[key] == action then
			bindings[key] = nil
		end
	end,
	exec = function(argv)
		executed = executed + 1
		assert(argv[1] == "/binary" and argv[2] == "queue-sidebar")
		assert(argv[3] == "--operation" and argv[5] == "--sidebar" and argv[6] == "files")
		assert(argv[7] == "--session" and argv[8] == "session")
		assert(argv[9] == "--client" and argv[10] == "client")
		return { ok = true, stdout = "queued" }
	end,
	json = {
		decode = function()
			return { queued = true }
		end,
	},
}
local app = assert(loadfile(arg[1]))({ module = true, binary = "/binary" })
assert(registrations == 0)
local invalid = {
	false,
	{},
	{ { id = "files", title = "Files", command = "cat" } },
	{ { id = "files", title = "Files", command = { "cat" }, renderer = "graphics" } },
	{ app.agents({ renderer = "invalid" }) },
	{ { id = "../bad", title = "Bad", command = { "cat" } } },
	{ { id = "files", title = "Files", command = { "cat" }, typo = true } },
	{
		app.agents({ exclusive = "primary", visible = true }),
		{
			id = "files",
			title = "Files",
			command = { "cat" },
			exclusive = "primary",
			visible = true,
		},
	},
	{ { id = "files", title = "Files", command = { "cat" }, keys = { next = "cmd+e" } } },
	{ { id = "files", title = "Files", command = { "cat" }, keys = { toggle = "cmd+b" } } },
	{
		{ id = "files", title = "Files", command = { "cat" } },
		{
			id = "files",
			title = "Files",
			command = { "cat" },
		},
	},
}
for _, sidebars in ipairs(invalid) do
	assert(not pcall(app.setup, { sidebars = sidebars }))
	assert(registrations == 0 and next(bindings) == nil and executed == 0)
end
app.setup({
	sidebars = {
		app.agents({ exclusive = "primary", renderer = "graphics" }),
		{
			id = "files",
			title = "Files",
			command = { "yazi", "{session}" },
			placement = "right",
			size = 0.3,
			focus = "retain",
			exclusive = "primary",
			keys = { toggle = "cmd+e" },
		},
	},
})
assert(executed == 0, "Configuration must never spawn work, even during config checks")
assert(actions.agentodon_autostart_config.run().enabled)
assert(bindings["cmd+b"] == "agents_toggle" and bindings["cmd+e"] == "sidebar_files_toggle")
local catalog = actions.agentodon_sidebar_config.run()
assert(#catalog.bars == 2 and catalog.bars[1].kind == "agents")
assert(catalog.bars[1].renderer == "graphics")
assert(catalog.bars[1].visible == false)
assert(
	catalog.bars[2].id == "files"
		and catalog.bars[2].visible == false
		and catalog.bars[2].focus == "retain"
)
local files = app.sidebar("files")
local ctx = { session_id = "session", client_id = "client" }
assert(files:show(ctx).queued and files.hide(ctx).queued and files.activate(ctx).queued)
assert(actions.sidebar_files_toggle.run(ctx).queued)
assert(files.actions.toggle == "sidebar_files_toggle" and executed == 4)
rex.bind("cmd+e", "someone_else")
app.setup({ sidebars = { app.agents() } })
assert(actions.agentodon_sidebar_config.run().bars[1].renderer == nil)
assert(bindings["cmd+e"] == "someone_else")
assert(not pcall(files.show, ctx), "Removed handles must not control stale service registrations")
local count = registrations
app.setup({
	sidebars = { { id = "files", title = "Files", command = { "cat" } } },
	keys = {
		toggle = false,
	},
})
assert(#actions.agentodon_sidebar_config.run().bars == 1)
assert(actions.agentodon_sidebar_config.run().bars[1].id == "files")
assert(bindings["cmd+b"] == nil and registrations == count)
assert(executed == 4)
app.setup({ autostart = false })
assert(not actions.agentodon_autostart_config.run().enabled)
assert(not pcall(app.setup, { autostart = "yes" }))
app.setup()
assert(actions.agentodon_autostart_config.run().enabled)
assert(executed == 4, "Autostart configuration must not spawn during config checks")
