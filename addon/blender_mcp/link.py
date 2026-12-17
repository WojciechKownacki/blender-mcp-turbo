"""Socket side of the add-on: framing, authentication and the session file.

A frame is a 16 byte prefix (magic, header length, body length), a JSON header and a
binary body. Meshes and images travel in the body, so they are never turned into text.

Threads: one accepts connections, one per client reads frames. They only queue work
and wake the main thread. bpy is never touched here.
"""

import hmac
import json
import os
import secrets
import socket
import struct
import sys
import threading
import time

from . import jobs

MAGIC = b"BMC1"
PROTOCOL = 1
PREFIX = struct.Struct("<4sIQ")
MAX_HELLO = 4096
MAX_HEADER = 64 * 1024 * 1024
MAX_BODY = 1024 * 1024 * 1024
MAX_CLIENTS = 16
HELLO_TIMEOUT = 5.0  # seconds a new connection has to prove that it knows the token
SEND_TIMEOUT = 10.0  # replies are sent from the main thread, so a stuck client must not hold it
DRAIN_TIME = 1.0  # seconds that a client may go on sending after it was told that its frame is wrong

_listener = None
_token = ""
_session_file = None


class FrameError(Exception):
    pass


def _receive(sock, size):
    data = bytearray(size)
    view = memoryview(data)
    while view:
        count = sock.recv_into(view, min(len(view), 4 * 1024 * 1024))
        if count == 0:
            raise ConnectionError("connection closed")
        view = view[count:]
    return data


def read_frame(sock, max_header, max_body):
    magic, header_size, body_size = PREFIX.unpack(_receive(sock, PREFIX.size))
    if magic != MAGIC:
        raise FrameError("not a blender-mcp frame")
    if header_size > max_header or body_size > max_body:
        raise FrameError(f"frame too large: header {header_size} bytes, body {body_size} bytes")
    try:
        header = json.loads(_receive(sock, header_size))
    except ValueError as exc:
        raise FrameError(f"header is not valid JSON: {exc}") from None
    if not isinstance(header, dict):
        raise FrameError("header must be a JSON object")
    return header, _receive(sock, body_size)


class Client:
    def __init__(self, sock):
        self.sock = sock
        self.alive = True
        self.name = "MCP client"  # the program behind it, for people to read
        self.owner = id(self)  # whose changes these are; stays the same when a server reconnects
        self._lock = threading.Lock()

    def send(self, header, body=b""):
        """Send one frame. A client that cannot take it is dropped, never waited for."""
        text = json.dumps(header, separators=(",", ":"), ensure_ascii=False, default=str).encode("utf-8", "replace")
        try:
            with self._lock:
                self.sock.sendall(PREFIX.pack(MAGIC, len(text), len(body)) + text)
                if len(body):
                    self.sock.sendall(body)
        except OSError:
            self.close()

    def close(self):
        self.alive = False
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.sock.close()


def _limit_send_time(sock):
    if sys.platform == "win32":
        value = int(SEND_TIMEOUT * 1000)
    else:
        value = struct.pack("ll", int(SEND_TIMEOUT), 0)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_SNDTIMEO, value)


def _drain(client):
    """Read what a client still sends, so that the error message reaches it.

    Windows answers a socket that is closed with unread data by resetting the connection, and the
    client may then lose the message that was sent just before, in the same way as with
    `HTTP/1.1` sent by a browser.
    """
    deadline = time.monotonic() + DRAIN_TIME
    try:
        client.sock.shutdown(socket.SHUT_WR)
        while (left := deadline - time.monotonic()) > 0:
            client.sock.settimeout(left)
            if not client.sock.recv(65536):
                break
    except OSError:
        pass


def _authenticate(client):
    client.sock.settimeout(HELLO_TIMEOUT)
    header, _ = read_frame(client.sock, MAX_HELLO, 0)
    supplied = header.get("token")
    if not isinstance(supplied, str) or not hmac.compare_digest(supplied.encode(), _token.encode()):
        client.send({"error": "unauthorized"})
        return False
    client.name = str(header.get("client") or client.name)[:40]
    client.owner = (client.name, header.get("server"))
    client.sock.settimeout(None)
    _limit_send_time(client.sock)
    client.send({"hello": {"protocol": PROTOCOL, "pid": os.getpid(), **jobs.facts}})
    return True


def _serve(client):
    try:
        if not _authenticate(client):
            _drain(client)
            return
        jobs.client_joined(client)
        while True:
            header, body = read_frame(client.sock, MAX_HEADER, MAX_BODY)
            if "cancel" in header:
                jobs.cancel(client, header["cancel"])
            elif "ping" in header:
                client.send({"pong": header["ping"], **jobs.health()})
            else:
                jobs.submit(client, header, body)
    except FrameError as exc:
        client.send({"error": str(exc)})
        _drain(client)
    except (OSError, ValueError):
        pass  # the client went away, or never authenticated in time
    finally:
        client.close()
        jobs.client_left(client)


def _accept(listener):
    while True:
        try:
            sock, _ = listener.accept()
        except OSError:  # closed by stop()
            return
        if jobs.client_count() >= MAX_CLIENTS:
            sock.close()
            continue
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        threading.Thread(target=_serve, args=(Client(sock),), name="blender-mcp-client", daemon=True).start()


# --- session file -----------------------------------------------------------------


def home():
    """Per-user directory shared with the server. Both sides must compute the same path."""
    override = os.environ.get("BLENDER_MCP_HOME")
    if override:
        return override
    if sys.platform == "win32":
        return os.path.join(os.environ["LOCALAPPDATA"], "blender-mcp")
    if sys.platform == "darwin":
        return os.path.expanduser("~/Library/Application Support/blender-mcp")
    return os.path.expanduser("~/.local/state/blender-mcp")


def _write_session(port):
    folder = os.path.join(home(), "sessions")
    os.makedirs(folder, mode=0o700, exist_ok=True)
    path = os.path.join(folder, f"{os.getpid()}.json")
    data = {"protocol": PROTOCOL, "pid": os.getpid(), "port": port, "token": _token, "started": time.time()}
    partial = f"{path}.{secrets.token_hex(4)}.tmp"
    with open(os.open(partial, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w", encoding="utf-8") as fh:
        json.dump(data, fh)
    os.replace(partial, path)
    return path


# --- lifecycle --------------------------------------------------------------------


def is_running():
    return _listener is not None


def port():
    return _listener.getsockname()[1] if _listener else None


def start():
    """Listen on a free localhost port and announce it. Call on the main thread."""
    global _listener, _token, _session_file
    if _listener is not None:
        return
    _token = secrets.token_urlsafe(32)
    _listener = socket.create_server(("127.0.0.1", 0))
    try:
        _session_file = _write_session(port())
    except OSError:
        _listener.close()
        _listener = None
        raise
    threading.Thread(target=_accept, args=(_listener,), name="blender-mcp-accept", daemon=True).start()


def stop():
    global _listener, _session_file
    if _session_file:
        try:
            os.remove(_session_file)
        except OSError:
            pass
        _session_file = None
    if _listener is not None:
        _listener.close()
        _listener = None
    jobs.drop_clients()
