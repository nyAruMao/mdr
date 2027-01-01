"""Optional Linux Kitty watcher for mdr's O key. No remote control needed."""
import os
import re
import socket
import struct

from kitty.fast_data_types import run_with_activation_token


def on_set_user_var(boss, window, data):
    if data.get("key") != "mdr_activation" or not window.is_focused:
        return
    request = data.get("value") or ""
    match = re.fullmatch(r"([1-9][0-9]{0,9})\.[0-9a-f]{32}", request)
    if not match or window is not boss.active_window:
        return
    pid = int(match[1])
    if not any(p["pid"] == pid for p in window.child.foreground_processes):
        return

    # Only answer the requesting foreground reader. The escape sequence
    # carries a one-use socket name, never a command, URL or token.
    try:
        if os.path.basename(os.readlink(f"/proc/{pid}/exe")) != "mdr":
            return
        peer = socket.socket(socket.AF_UNIX)
        peer.setblocking(False)
        peer.connect("\0mdr." + request)
        creds = peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
        if struct.unpack("3i", creds)[:2] != (pid, os.getuid()):
            peer.close()
            return
    except OSError:
        return

    def deliver(token):
        with peer:
            if token and window.is_focused and window is boss.active_window:
                try:
                    peer.sendall(token.encode("utf-8"))
                except OSError:
                    pass  # The request timed out or the reader closed.

    if not run_with_activation_token(deliver):
        peer.close()
