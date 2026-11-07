"""Small atomic checkpoint of the service's completion/recency tracking."""

import hashlib
import json

from .control import state_root


class History:
	def __init__(self, client):
		key = hashlib.sha256(client.encode()).hexdigest()[:16]
		self.path = state_root() / "history" / (key + ".json")
		self.last = None

	def load(self, model):
		try:
			value = json.loads(self.path.read_text())
		except FileNotFoundError:
			return
		model.restore_tracking(value)
		self.last = json.dumps(model.tracking(), sort_keys=True)

	def save(self, model):
		value = json.dumps(model.tracking(), sort_keys=True)
		if value == self.last:
			return
		self.path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
		temporary = self.path.with_suffix(".tmp")
		temporary.write_text(value + "\n")
		temporary.chmod(0o600)
		temporary.replace(self.path)
		self.last = value
