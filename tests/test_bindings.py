from pathlib import Path
import shutil
import subprocess
import unittest

LUA = shutil.which("luajit") or shutil.which("lua")
ACTIONS = Path(__file__).resolve().parents[1] / "src/agentodon/actions.lua"
HARNESS = """
local actions, bindings, registrations = {}, {}, 0
rex = {
	action = function(action)
		assert(not actions[action.name], "duplicate action")
		actions[action.name] = action
		registrations = registrations + 1
	end,
	bind = function(key, action) bindings[key] = action end,
	unbind = function(key, action)
		if bindings[key] == action then bindings[key] = nil end
	end,
}
local module = assert(loadfile(arg[1]))({module = true, python = "/configured/python", main = "/configured/runtime.py"})
"""


@unittest.skipUnless(LUA, "Lua or LuaJIT is required for binding tests")
class BindingTests(unittest.TestCase):
	def check_lua(self, code):
		result = subprocess.run(
			[LUA, "-", str(ACTIONS)],
			input=HARNESS + code,
			capture_output=True,
			text=True,
			timeout=10,
		)
		self.assertEqual(result.returncode, 0, result.stderr)

	def test_module_is_lazy_and_setup_binds_defaults(self):
		self.check_lua("""
assert(registrations == 0 and next(bindings) == nil)
module.setup()
assert(registrations == 4)
assert(bindings["cmd+b"] == "agents_toggle")
assert(bindings["cmd+o"] == "agents_choose")
assert(bindings["alt+j"] == "agents_next")
assert(bindings["alt+k"] == "agents_previous")
""")

	def test_partial_override_and_individual_disable(self):
		self.check_lua("""
module.setup({keys = {toggle = "cmd+shift+b", next = false}})
assert(bindings["cmd+b"] == nil)
assert(bindings["cmd+shift+b"] == "agents_toggle")
assert(bindings["alt+j"] == nil)
assert(bindings["alt+k"] == "agents_previous")
""")

	def test_disabling_all_defaults_still_registers_actions(self):
		self.check_lua("""
module.setup({keys = false})
assert(registrations == 4 and next(bindings) == nil)
rex.bind("cmd+shift+b", "agents_toggle")
assert(bindings["cmd+shift+b"] == "agents_toggle")
""")

	def test_repeated_setup_removes_old_keys_without_duplicate_actions(self):
		self.check_lua("""
module.setup()
rex.bind("cmd+b", "another_action")
module.setup({keys = {toggle = "cmd+shift+b"}})
assert(registrations == 4)
assert(bindings["cmd+b"] == "another_action")
assert(bindings["cmd+shift+b"] == "agents_toggle")
module.setup({keys = false})
assert(bindings["cmd+b"] == "another_action")
assert(bindings["cmd+shift+b"] == nil and bindings["alt+j"] == nil)
""")

	def test_bad_options_fail_before_changing_bindings(self):
		self.check_lua("""
local invalid = {false, {key = {}}, {keys = true}, {keys = {toogle = "cmd+b"}},
	{keys = {next = 42}}, {keys = {toggle = ""}}, {keys = {previous = "   "}}}
for _, options in ipairs(invalid) do
	assert(not pcall(function() module.setup(options) end))
	assert(registrations == 0 and next(bindings) == nil)
end
""")

	def test_custom_keys_use_the_configured_runtime(self):
		self.check_lua("""
module.setup({keys = {toggle = "cmd+shift+b"}})
rex.exec = function(argv)
	assert(argv[1] == "/configured/python")
	assert(argv[2] == "/configured/runtime.py" and argv[3] == "queue-toggle")
	assert(argv[4] == "--session" and argv[5] == "session")
	assert(argv[6] == "--client" and argv[7] == "client")
	return {ok = true, stdout = "queued"}
end
rex.json = {decode = function(value) assert(value == "queued"); return {queued = true} end}
assert(actions.agents_toggle.run({session_id = "session", client_id = "client"}).queued)
""")

	def test_picker_binding_can_be_overridden_and_receives_pane_context(self):
		self.check_lua("""
module.setup({keys = {picker = "cmd+shift+o"}})
assert(bindings["cmd+o"] == nil and bindings["cmd+shift+o"] == "agents_choose")
rex.exec = function(argv)
	assert(argv[3] == "queue-picker")
	assert(argv[4] == "--session" and argv[5] == "session")
	assert(argv[8] == "--block" and argv[9] == "pane")
	return {ok = true, stdout = "queued"}
end
rex.json = {decode = function() return {queued = true} end}
assert(actions.agents_choose.run({session_id="session", client_id="client", block_id="pane"}).queued)
module.setup({keys = {picker = false}})
assert(bindings["cmd+o"] == nil and bindings["cmd+shift+o"] == nil)
""")

	def test_navigation_passes_session_and_rejects_foreign_targets(self):
		self.check_lua("""
module.setup({})
rex.exec = function(argv)
	assert(argv[3] == "resolve-next")
	assert(argv[4] == "--session" and argv[5] == "local-session")
	return {ok = true, stdout = "target"}
end
rex.json = {decode = function() return {session_id = "other-session", block_id = "foreign"} end}
rex.session = {focus_block = function() error("must not focus a foreign agent") end}
local ok, err = pcall(actions.agents_next.run, {session_id = "local-session"})
assert(not ok and tostring(err):match("cannot leave this session"))
assert(not pcall(actions.agents_next.run, {}))
""")


if __name__ == "__main__":
	unittest.main()
