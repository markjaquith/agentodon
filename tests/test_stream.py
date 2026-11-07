from pathlib import Path
import shutil
import subprocess
import unittest

LUA = shutil.which("luajit") or shutil.which("lua")
STREAM = Path(__file__).resolve().parents[1] / "src/agentodon/stream.lua"


@unittest.skipUnless(LUA, "Lua or LuaJIT required")
class StreamTests(unittest.TestCase):
	def test_initial_snapshot_attaches_before_reading_each_session(self):
		program = """
local attached, handlers, calls = {}, {}, {}
rex = {
	json = {encode = function(value) return value.type end},
	on = function(name, fn) handlers[name] = fn end,
	after = function(_, fn) fn() end,
	call = function(name)
		assert(name == "session.list")
		return {sessions = {{session_id = "first"}, {session_id = "second"}}}
	end,
	session = {
		attach = function(args)
			assert(not attached[args.session_id], "only attach once per session")
			attached[args.session_id] = true
			calls[#calls + 1] = args.session_id
			return true
		end,
		view = function(args)
			assert(attached[args.session_id], "snapshot read before attach")
			return {session_id = args.session_id, windows = {}}
		end,
	},
}
dofile(arg[1])
assert(#calls == 2)
handlers.session_view_changed({session_id = "first"})
assert(#calls == 2, "layout events must not reattach")
handlers.session_created({}, {session = {session_id = "third"}})
assert(#calls == 3 and calls[3] == "third")
"""
		result = subprocess.run(
			[LUA, "-", str(STREAM)], input=program, capture_output=True, text=True, timeout=10
		)
		self.assertEqual(result.returncode, 0, result.stderr)
		self.assertEqual(result.stdout.splitlines()[:4], ["reset", "session", "session", "ready"])
