-- The per-session controller. Tab naming runs whether or not any sidebar is shown;
-- sidebars are an optional view and their failures never stop it.
local source = debug.getinfo(1, "S").source
if source:sub(1, 1) == "@" then
	source = source:sub(2)
end
local directory = assert(source:match("^(.*)/"))
local sidebar = assert(loadfile(directory .. "/sidebar.lua"))()
local binary = assert(rex.args.binary)
local client = assert(rex.args.client)
-- Publish only our controller identity, never take ownership of work terminals.
assert(rex.call("client.set_label", { label = "agentodon-layout:" .. rex.session_id }))

if rex.args.config then
	local file = assert(io.open(rex.args.config, "r"))
	local plan = assert(rex.json.decode(file:read("*a")))
	file:close()
	plan.client = client
	plan.log = assert(rex.args.log)
	plan.pointer_command = { binary, "pointer-state" }
	plan.visibility_command = {
		binary,
		"watch-visibility",
		"--all-sidebars",
		"--client",
		client,
		"--session",
		rex.session_id,
	}
	if plan.titles_path then
		assert(loadfile(directory .. "/titles.lua"))()(plan)
	end
	local ok, err = pcall(sidebar.register, plan)
	if not ok then
		io.stderr:write("Agentodon sidebars: ", tostring(err), "\n")
	end
	return
end

sidebar.register({
	client = client,
	log = assert(rex.args.log),
	state = assert(rex.args.state),
	pointer_command = { binary, "pointer-state" },
	placement = "left",
	focus = "return",
	labels = { "Agents", "Agents sidebar", "Sidebar slot" },
	excluded_labels = { ["Agentodon picker"] = true },
	block = {
		flavor = "com.superlogical.terminal.shell",
		label = "Agents",
		options = {
			shell = "none",
			command = { binary, "ui", "--session", rex.session_id, "--client", client },
		},
	},
	visibility_command = {
		binary,
		"watch-visibility",
		"--client",
		client,
		"--session",
		rex.session_id,
	},
})
