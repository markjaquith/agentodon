"""Private local command socket, shared by sidebar clicks and Rex shortcuts."""

import json
import os
from pathlib import Path
import queue
import socket
import threading


def state_root():
	root = Path(os.environ.get("XDG_STATE_HOME", str(Path.home() / ".local/state"))) / "agentodon"
	root.mkdir(mode=0o700, parents=True, exist_ok=True)
	return root


def socket_path(client):
	# Keep Unix socket paths below macOS's small sockaddr_un limit.
	import hashlib

	key = hashlib.sha256(client.encode()).hexdigest()[:16]
	root = Path(os.environ.get("TMPDIR", "/tmp")) / f"agentodon-{os.getuid()}"
	root.mkdir(mode=0o700, parents=True, exist_ok=True)
	if root.stat().st_uid != os.getuid():
		raise RuntimeError("Agent socket directory belongs to another user")
	root.chmod(0o700)
	return root / f"{key}.sock"


def request(client, command):
	with socket.socket(socket.AF_UNIX) as connection:
		connection.settimeout(10)
		try:
			connection.connect(str(socket_path(client)))
		except OSError as error:
			raise RuntimeError("Agentodon is not running; use agentodon start or Cmd-B") from error
		connection.sendall(json.dumps(command).encode() + b"\n")
		data = connection.makefile("rb").readline(65536)
		if not data:
			raise RuntimeError("Agents sidebar disconnected")
		result = json.loads(data)
		if not result.get("ok"):
			raise RuntimeError(result.get("error", "Sidebar command failed"))
		return result.get("result")


class Server:
	def __init__(self, client, commands):
		self.path = socket_path(client)
		self.commands = commands
		self.stopped = threading.Event()
		self.subscribers = set()
		self.lock = threading.Lock()
		self.latest = None
		self.socket = socket.socket(socket.AF_UNIX)
		if self.path.exists():
			try:
				request(client, {"command": "inspect"})
			except (RuntimeError, OSError):
				self.path.unlink(missing_ok=True)
			else:
				raise RuntimeError("An Agents sidebar is already running for this Rex app")
		self.socket.bind(str(self.path))
		self.path.chmod(0o600)
		self.socket.listen(8)
		self.socket.settimeout(0.25)
		self.thread = threading.Thread(target=self.run, daemon=True)

	def run(self):
		while not self.stopped.is_set():
			try:
				connection, _ = self.socket.accept()
			except socket.timeout:
				continue
			except OSError:
				break
			threading.Thread(target=self.handle, args=(connection,), daemon=True).start()

	def publish(self, snapshot):
		with self.lock:
			self.latest = snapshot
			for subscriber in self.subscribers:
				try:
					subscriber.get_nowait()
				except queue.Empty:
					pass
				subscriber.put_nowait(snapshot)

	def handle(self, connection):
		subscriber = None
		with connection:
			connection.settimeout(10)
			try:
				with connection.makefile("rb") as reader:
					command = json.loads(reader.readline(65536))
				if command.get("command") == "subscribe":
					subscriber = queue.Queue(maxsize=1)
					with self.lock:
						self.subscribers.add(subscriber)
						if self.latest is not None:
							subscriber.put_nowait(self.latest)
					while not self.stopped.is_set():
						try:
							snapshot = subscriber.get(timeout=0.25)
						except queue.Empty:
							continue
						connection.sendall(json.dumps(snapshot).encode() + b"\n")
				else:
					response = queue.Queue(maxsize=1)
					self.commands.put((command, response))
					connection.sendall(json.dumps(response.get(timeout=9)).encode() + b"\n")
			except (OSError, ValueError, queue.Empty):
				pass
			finally:
				if subscriber is not None:
					with self.lock:
						self.subscribers.discard(subscriber)

	def close(self):
		self.stopped.set()
		self.socket.close()
		self.thread.join(timeout=1)
		self.path.unlink(missing_ok=True)
