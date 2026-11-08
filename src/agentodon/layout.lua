-- Register the Agents content with the shared per-tab sidebar controller.
local source = debug.getinfo(1, "S").source
if source:sub(1, 1) == "@" then
	source = source:sub(2)
end
local directory = assert(source:match("^(.*)/"))
local sidebar = assert(loadfile(directory .. "/sidebar.lua"))()
local python = assert(rex.args.python)
local main = assert(rex.args.main)
local client = assert(rex.args.client)

sidebar.register({
	client = client,
	log = assert(rex.args.log),
	state = assert(rex.args.state),
	pointer = assert(rex.args.pointer),
	placement = "left",
	focus = "return",
	labels = { "Agents", "Agents sidebar", "Sidebar slot" },
	excluded_labels = { ["Agentodon picker"] = true },
	block = {
		flavor = "com.superlogical.terminal.shell",
		label = "Agents",
		options = {
			shell = "none",
			command = { python, main, "ui", "--session", rex.session_id, "--client", client },
		},
	},
	visibility_command = {
		python,
		main,
		"watch-visibility",
		"--client",
		client,
		"--session",
		rex.session_id,
	},
})
