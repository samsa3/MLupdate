#!/usr/bin/env python3
"""Verify pushed files against local blobs via the public GitHub API.

Usage: verify_push.py <file> [<file> ...]   (paths relative to repo root)
Reads the repo root from AI_BRIEFING_REPO (default: parent of this script).
"""
import base64
import hashlib
import json
import os
import sys
import urllib.parse
import urllib.request

REPO = os.environ.get(
    "AI_BRIEFING_REPO",
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
)
API = "https://api.github.com/repos/samsa3/MLupdate/contents/{}?ref=main"


def blob_sha(data: bytes) -> str:
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def main() -> int:
    ok = True
    for path in sys.argv[1:]:
        req = urllib.request.Request(
            API.format(urllib.parse.quote(path)),
            headers={"User-Agent": "ai-briefing-verify"},
        )
        with urllib.request.urlopen(req, timeout=30) as resp:
            d = json.load(resp)
        remote = base64.b64decode(d["content"])
        local = open(os.path.join(REPO, path), "rb").read()
        lr, ll = blob_sha(remote), blob_sha(local)
        status = "MATCH" if lr == ll else "MISMATCH"
        print(f"{path}: {status} (remote {lr[:12]} len {len(remote)} | local {ll[:12]} len {len(local)})")
        if lr != ll:
            ok = False
            for i in range(min(len(remote), len(local))):
                if remote[i] != local[i]:
                    print(f"  first diff at byte {i}")
                    print(f"  remote: {remote[max(0, i - 40):i + 40]!r}")
                    print(f"  local : {local[max(0, i - 40):i + 40]!r}")
                    break
            else:
                print("  prefix identical, length differs")
                print(f"  remote tail: {remote[-60:]!r}")
                print(f"  local tail : {local[-60:]!r}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
