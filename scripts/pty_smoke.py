#!/usr/bin/env python3
"""pty smoke: launch a TUI command, send 'q', assert clean exit.

Usage: pty_smoke.py [repo_path] [binary_path]
Env:   AI_BRIEFING_REPO, AI_BRIEFING_BIN
"""
import fcntl
import os
import pty
import select
import struct
import sys
import termios
import time

REPO = os.environ.get(
    "AI_BRIEFING_REPO",
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
)
BIN = os.environ.get("AI_BRIEFING_BIN", "./target/debug/ai-briefing")


def smoke(argv, send=b"q", wait=2.0):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(REPO)
        os.environ["TERM"] = "xterm-256color"
        os.execv(argv[0], argv)
        os._exit(127)
    # give the pty a real window size (default is 0x0 → empty frames)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    time.sleep(wait)
    os.write(fd, send)
    out = b""
    deadline = time.time() + 10
    while time.time() < deadline:
        r, _, _ = select.select([fd], [], [], 2)
        if not r:
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        out += chunk
    try:
        _, status = os.waitpid(pid, 0)
        code = os.waitstatus_to_exitcode(status)
    except ChildProcessError:
        code = -1
    text = out.decode(errors="replace")
    return code, text


def main():
    global REPO, BIN
    if len(sys.argv) > 1:
        REPO = sys.argv[1]
    if len(sys.argv) > 2:
        BIN = sys.argv[2]
    # 1. reader on a real briefing day
    code, text = smoke([BIN, "read", "--date", "2026-12-12"])
    print(f"reader exit={code}")
    print(f"  rendered header: {'AI Briefing' in text}")
    print(f"  rendered an entry: {'Paper' in text or 'Show HN' in text or 'Top story' in text}")
    # 2. sources menu
    code2, text2 = smoke([BIN, "sources"])
    print(f"sources exit={code2}")
    print(f"  rendered providers: {'newsapi' in text2 and 'needs key' in text2.lower() or 'enabled' in text2.lower()}")
    ok = code == 0 and code2 == 0
    print("SMOKE", "PASS" if ok else "FAIL")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()