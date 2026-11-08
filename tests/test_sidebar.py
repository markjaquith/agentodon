from pathlib import Path
import shutil
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]
LUA = shutil.which("luajit") or shutil.which("lua")
HARNESS = (ROOT / "tests/fixtures/sidebar.lua").read_text()


@unittest.skipUnless(LUA, "Lua or LuaJIT is required for sidebar tests")
class SidebarTests(unittest.TestCase):
	def check_lua(self, code):
		result = subprocess.run(
			[LUA, "-", str(ROOT / "src/agentodon/sidebar.lua")],
			input=HARNESS + code,
			capture_output=True,
			text=True,
			timeout=10,
		)
		self.assertEqual(result.returncode, 0, result.stderr)

	def test_registration_waits_for_visibility_and_preserves_work_and_focus(self):
		self.check_lua("""
sidebar.register(config)
assert(#windows[1].layers[1].blocks == 1)
show(true)
local w = windows[1]
assert(#w.layers[1].blocks == 2)
assert(w.layers[1].blocks[2].label == "Custom")
assert(w.layers[1].layout.split.before.block_id == "bar1")
assert(w.layers[1].layout.split.after.block_id == "work")
assert(w.layers[1].layout.split.ratio == 0.2)
assert(w.focused_block_id == "work" and active == "tab")
tick()
w.focused_block_id = "bar1"
callbacks.session_view_changed()
tick()
assert(w.focused_block_id == "work")
show(false)
assert(#w.layers[1].blocks == 1 and w.layers[1].layout.block_id == "work")
show(true)
assert(#w.layers[1].blocks == 2)
""")

	def test_user_width_is_saved(self):
		self.check_lua("""
sidebar.register(config)
show(true)
tick()
windows[1].layers[1].layout.split.ratio = 0.3
callbacks.session_view_changed()
tick()
assert(saved["state.tmp"])
assert(windows[1].layers[1].layout.split.ratio == 0.3)
""")

	def test_sidebar_only_tab_is_closed(self):
		self.check_lua("""
sidebar.register(config)
show(true)
rex.call("block.close", {block_id = "work"})
callbacks.session_view_changed()
tick()
assert(#windows == 0)
""")
