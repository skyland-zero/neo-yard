#!/usr/bin/env python3
"""Stable key for main-scoped release Rust target caches.

The cache key must stay identical across release version bumps (which only
change the workspace package version in Cargo.lock) but change whenever a
dependency or the Rust toolchain changes. Release tags can restore caches
saved on the default branch, so warming on main makes these artifacts reusable
by every later tag.
"""

from __future__ import annotations

import hashlib
import pathlib
import re
import subprocess
import sys

WORKSPACE_PACKAGES = ("neo-yard", "yard-mobile")
PACKAGE_VERSION_RE = re.compile(
    r'(?m)^(\[\[package\]\]\nname = "(?:neo-yard|yard-mobile)"\nversion = ")[^"]+(")'
)


def normalized_lock(path: str) -> str:
    text = pathlib.Path(path).read_text(encoding="utf-8")
    return PACKAGE_VERSION_RE.sub(r"\1<workspace>\2", text)


def main() -> None:
    mobile = "--mobile" in sys.argv[1:]
    parts = []
    if mobile:
        parts.append(normalized_lock("mobile/Cargo.lock"))
        parts.append(normalized_lock("mobile/rust/Cargo.lock"))
    else:
        parts.append(normalized_lock("Cargo.lock"))
    try:
        parts.append(subprocess.check_output(["rustc", "-vV"], text=True))
    except (OSError, subprocess.CalledProcessError):
        pass
    digest = hashlib.sha256("\n---\n".join(parts).encode("utf-8")).hexdigest()
    print(digest[:16])


if __name__ == "__main__":
    main()
