#!/usr/bin/env bash
set -euo pipefail
# The input is either base..head or a single new ref's head. Compare each
# merge against parent one, while still walking every side branch.
exec python3 - "$1" <<'PY'
import os
import re
import subprocess
import sys

# Optional repository-specific identifiers are newline-separated literals.
# Keep real names out of the repository and never print offending content.
banned = [s.strip().casefold() for s in os.getenv("BANNED_IDENTIFIERS", "").splitlines() if s.strip()]
personal = re.compile(
    # Require a path boundary, not a segment of a public URL.
    r"""(?:^|(?<=[\s"'\x60=(<\[{:,]))(?!/home/linuxbrew/\.linuxbrew(?:/|$))"""
    r"(?:[a-z]:)?[/\\]+(?:users|volumes|home)[/\\]+"
    r"(?!(?:Jane Doe|John Doe|example|<user>)(?:[/\\]|$))[^/\\\s]"
    r"|\b(?!env\.local\b)[\w-]+\.(?:local|internal|corp)\b(?!\.[\w-]|\[)"
    r"|\b(?:username|private[_-]?tool|company[_-]?id)[\"']?\s*[:=]\s*[\"']?[\w.-]+",
    re.I,
)
hunk = re.compile(rb"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@")
command = ["git", "log", "--full-history", "--root", "--no-renames",
           "--diff-merges=first-parent", "--no-color", "--no-ext-diff",
           "--no-textconv", "--format=commit %H", "-U0", sys.argv[1], "--"]
failed = False
with subprocess.Popen(command, stdout=subprocess.PIPE) as history:
    number = None
    for line in history.stdout:
        if line.startswith(b"commit "):
            commit = line.split()[1].decode("ascii")
        elif line.startswith(b"diff --git "):
            number = None
            filename = "(unknown)"
        elif number is None and line.startswith(b"+++ "):
            filename = os.fsdecode(line[4:].rstrip(b"\n")).removeprefix("b/")
        elif match := hunk.match(line):
            number = int(match[1])
        elif number is not None and line.startswith(b"+"):
            text = os.fsdecode(line[1:])
            if personal.search(text) or any(name in text.casefold() for name in banned):
                print(f"{commit} {filename}:{number} private data pattern", file=sys.stderr)
                failed = True
            number += 1
    if history.wait():
        sys.exit(2)
sys.exit(int(failed))
PY
