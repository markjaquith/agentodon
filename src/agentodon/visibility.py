"""Persist visibility independently from the event service and saved width."""

import json

from .control import state_root


class Visibility:
	def __init__(self, session, path=None):
		self.path = path or state_root() / session.replace(":", "-") / "visibility.json"
		self.visible = True
		try:
			value = json.loads(self.path.read_text())["visible"]
			if not isinstance(value, bool):
				raise ValueError("Invalid sidebar visibility")
			self.visible = value
		except FileNotFoundError:
			pass

	def set(self, visible):
		self.path.parent.mkdir(parents=True, exist_ok=True)
		temporary = self.path.with_suffix(".tmp")
		temporary.write_text(json.dumps({"visible": visible}) + "\n")
		temporary.replace(self.path)
		self.visible = visible
		return {"visible": visible}
