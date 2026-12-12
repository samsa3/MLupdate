#!/usr/bin/env python3
"""Repair Cargo.lock checksums and source URLs using the crates.io sparse index.

Reads Cargo.lock, looks up the authoritative checksum for every pinned package
version, and rewrites any mismatched checksum line or non-canonical registry
source line. Prints the number of repaired lines.
"""
import json
import re
import sys
import urllib.request

INDEX = "https://index.crates.io"
CANONICAL_SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
UA = {"User-Agent": "ai-briefing-lock-fixer/0.1 (local mirror repair)"}


def index_path(name: str) -> str:
    n = len(name)
    if n == 1:
        return f"1/{name}"
    if n == 2:
        return f"2/{name}"
    if n == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def checksums_for(name: str) -> dict:
    """Return {version: checksum} for a crate, from the sparse index."""
    url = f"{INDEX}/{index_path(name)}"
    req = urllib.request.Request(url, headers=UA)
    out = {}
    with urllib.request.urlopen(req, timeout=30) as resp:
        for line in resp.read().decode("utf-8").splitlines():
            line = line.strip()
            if not line:
                continue
            obj = json.loads(line)
            vers = obj.get("vers")
            ck = obj.get("cksum") or obj.get("ck")
            if vers and ck:
                out[vers] = ck
    return out


def main() -> int:
    try:
        with open("Cargo.lock", "r", encoding="utf-8") as fh:
            lines = fh.read().split("\n")
    except OSError as exc:
        print(f"cannot read Cargo.lock: {exc}", file=sys.stderr)
        return 1

    cache = {}
    name = version = None
    fixed = 0
    for i, line in enumerate(lines):
        m = re.match(r'^name = "(.+)"$', line)
        if m:
            name = m.group(1)
            continue
        m = re.match(r'^version = "(.+)"$', line)
        if m:
            version = m.group(1)
            continue
        m = re.match(r'^source = "(registry\+https://github\.com/[^"]+)"$', line)
        if m:
            if m.group(1) != CANONICAL_SOURCE:
                lines[i] = f'source = "{CANONICAL_SOURCE}"'
                fixed += 1
            continue
        m = re.match(r'^checksum = "([0-9a-f]+)"$', line)
        if m and name and version:
            if name not in cache:
                cache[name] = checksums_for(name)
            want = cache[name].get(version)
            if want and want != m.group(1):
                lines[i] = f'checksum = "{want}"'
                fixed += 1

    with open("Cargo.lock", "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines))
    print(f"repaired {fixed} line(s)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
