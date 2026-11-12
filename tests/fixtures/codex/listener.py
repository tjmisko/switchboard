import ctypes
import json
import os
import pty
import signal
import socket
import sys

pid, master = pty.fork()
if pid == 0:
    ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    print(json.dumps({"pid": os.getpid(), "port": listener.getsockname()[1]}), flush=True)
    while True:
        signal.pause()
else:
    try:
        line = b""
        while b"\n" not in line:
            line += os.read(master, 1024)
        print(line.decode().strip(), flush=True)
        sys.stdin.read()
    finally:
        os.kill(pid, signal.SIGTERM)
        os.waitpid(pid, 0)
        os.close(master)
