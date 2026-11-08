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

	def test_agents_registration_keeps_existing_commands_and_ownership(self):
		self.check_lua("""
rex.args = {client = "client", log = "log", state = "state", pointer = "pointer",
	python = "/python", main = "/runtime.py"}
assert(loadfile((arg[1]:gsub("sidebar.lua$", "layout.lua"))))()
assert(visibility_command[1] == "/python" and visibility_command[3] == "watch-visibility")
show(true)
assert(#created == 1 and created[1].layout.label == "Agents")
local command = created[1].layout.options.command
assert(command[1] == "/python" and command[2] == "/runtime.py" and command[3] == "ui")
assert(command[4] == "--session" and command[5] == "session")
assert(command[6] == "--client" and command[7] == "client")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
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

	def test_all_placements_keep_size_as_the_bar_fraction(self):
		for placement, direction, side, ratio in (
			("left", "horizontal", "before", 0.15),
			("right", "horizontal", "after", 0.85),
			("top", "vertical", "before", 0.15),
			("bottom", "vertical", "after", 0.85),
		):
			with self.subTest(placement=placement):
				self.check_lua(f"""
config.placement = "{placement}"
config.size = 0.15
sidebar.register(config)
show(true)
local s = windows[1].layers[1].layout.split
assert(s.direction == "{direction}" and s["{side}"].block_id == "bar1")
assert(math.abs(s.ratio - {ratio}) < 0.000001)
tick()
s.ratio = 0.4
callbacks.session_view_changed()
tick()
assert(saved["state.tmp"] and s.ratio == 0.4)
assert(windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
""")

	def test_invalid_placement_and_size_fail_before_mutation(self):
		self.check_lua("""
config.placement = "middle"
assert(not pcall(sidebar.register, config))
config.placement = "left"
config.size = 1
assert(not pcall(sidebar.register, config))
assert(#windows[1].layers[1].blocks == 1)
""")

	def test_multiple_bars_compose_in_order_and_hide_without_closing_work(self):
		self.check_lua("""
config.bars = {
	{block = {label = "Header"}, placement = "top", size = 0.1, state = "header"},
	{block = {label = "Custom"}, placement = "left", state = "left"},
	{block = {label = "Details"}, placement = "right", state = "right", focus = "retain"},
	{block = {label = "Status"}, placement = "bottom", size = 0.1, state = "bottom"},
}
sidebar.register(config)
show(true)
tick()
local w = windows[1]
assert(#w.layers[1].blocks == 5 and w.focused_block_id == "work")
local header = w.layers[1].layout.split
assert(header.direction == "vertical" and header.before.block_id == "bar1")
local left = header.after.split
assert(left.direction == "horizontal" and left.before.block_id == "bar2")
local right = left.after.split
assert(right.after.block_id == "bar3" and right.ratio == 0.8)
local bottom = right.before.split
assert(bottom.direction == "vertical" and bottom.after.block_id == "bar4")
assert(bottom.before.block_id == "work")
w.focused_block_id = "bar3"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "bar3")
w.focused_block_id = "bar4"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "work")
right.ratio = 0.7
callbacks.session_view_changed(); tick()
assert(saved["right.tmp"] and not saved["left.tmp"] and not saved["header.tmp"])
show(false)
assert(#w.layers[1].blocks == 1 and w.layers[1].layout.block_id == "work")
show(true)
assert(#w.layers[1].blocks == 5)
assert(math.abs(w.layers[1].layout.split.after.split.after.split.ratio - 0.7) < 0.000001)
""")

	def test_multiple_tabs_sync_each_bar_independently_and_preserve_work_tree(self):
		self.check_lua("""
local w = windows[1]
w.layers[1].blocks[2] = {block_id = "editor", label = "editor"}
w.layers[1].layout = {split = {split_id = "work-split", direction = "vertical", ratio = 0.6,
	before = {block_id = "work"}, after = {block_id = "editor"}}}
local work_tree = w.layers[1].layout
w.focused_block_id = "editor"
windows[2] = {window_id = "background", focused_block_id = "work2", layers = {{
	kind = "tiled", layout = {block_id = "work2"}, blocks = {{block_id = "work2", label = "shell"}},
}}}
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Status"}, placement = "bottom", state = "bottom"},
}
sidebar.register(config)
show(true); tick()
assert(active == "tab" and w.focused_block_id == "editor")
assert(w.layers[1].layout.split.after.split.before == work_tree)
assert(work_tree.split.split_id == "work-split" and work_tree.split.ratio == 0.6)
windows[2].layers[1].layout.split.after.split.ratio = 0.65
callbacks.session_view_changed(); tick()
assert(w.layers[1].layout.split.after.split.ratio == 0.65)
assert(w.layers[1].layout.split.ratio == 0.2)
w.focused_block_id = "bar1"
callbacks.session_view_changed(); tick()
assert(w.focused_block_id == "editor" and active == "tab")
show(false)
assert(w.layers[1].layout == work_tree and #w.layers[1].blocks == 2)
assert(windows[2].layers[1].layout.block_id == "work2")
""")

	def test_overlapping_ownership_or_state_paths_are_rejected(self):
		self.check_lua("""
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Custom"}, state = "right"},
}
assert(not pcall(sidebar.register, config))
config.bars[2].block.label = "Status"
config.bars[2].state = "left"
assert(not pcall(sidebar.register, config))
config.bars[2].state = "right"
config.bars[2].focus = "unknown"
assert(not pcall(sidebar.register, config))
assert(next(callbacks) == nil and #windows[1].layers[1].blocks == 1)
""")

	def test_missing_inner_bar_is_recreated_without_recreating_outer_bar(self):
		self.check_lua("""
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Status"}, placement = "bottom", state = "bottom"},
}
sidebar.register(config)
show(true); tick()
rex.call("block.close", {block_id = "bar2"})
callbacks.session_view_changed(); tick()
assert(windows[1].layers[1].layout.split.before.block_id == "bar1")
assert(windows[1].layers[1].layout.split.after.split.after.block_id == "bar3")
assert(#windows[1].layers[1].blocks == 3)
""")

	def test_same_edge_bars_have_distinct_slots_and_floating_content_is_untouched(self):
		self.check_lua("""
config.bars = {
	{block = {label = "Custom"}, state = "outer"},
	{block = {label = "Inner"}, state = "inner"},
}
local floating = {kind = "floating", blocks = {{block_id = "popup", label = "Custom"}}}
windows[1].layers[2] = floating
sidebar.register(config)
show(true); tick()
local root = windows[1].layers[1].layout.split
assert(root.before.block_id == "bar1" and root.after.split.before.block_id == "bar2")
assert(root.after.split.after.block_id == "work" and sequence == 2)
show(false)
assert(windows[1].layers[2] == floating and floating.blocks[1].block_id == "popup")
assert(windows[1].layers[1].layout.block_id == "work")
""")

	def test_all_bar_tab_closes_only_after_last_work_pane_closes(self):
		self.check_lua("""
config.bars = {
	{block = {label = "Custom"}, state = "left"},
	{block = {label = "Status"}, placement = "bottom", state = "bottom"},
}
sidebar.register(config)
show(true); tick()
rex.call("block.close", {block_id = "work"})
callbacks.session_view_changed(); tick()
assert(#windows == 0)
""")

	def test_misplaced_bar_is_repaired_without_replacing_its_content(self):
		for placement in ("left", "right", "top", "bottom"):
			with self.subTest(placement=placement):
				self.check_lua(f"""
config.placement = "{placement}"
sidebar.register(config)
show(true); tick()
local s = windows[1].layers[1].layout.split
s.before, s.after = s.after, s.before
callbacks.session_view_changed(); tick(); tick()
assert(#windows[1].layers[1].blocks == 2)
local found = false
for _, b in ipairs(windows[1].layers[1].blocks) do
	if b.block_id == "bar1" then found = true end
end
assert(found and windows[1].focused_block_id == "work")
show(false)
assert(windows[1].layers[1].layout.block_id == "work")
""")
