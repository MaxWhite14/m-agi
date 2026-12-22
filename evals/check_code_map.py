#!/usr/bin/env python3
"""Report a stale code map.

A map that disagrees with the code is worse than no map: the agent trusts it and
answers confidently about code that moved. This check fails when a map exists but
was built against a commit that is no longer HEAD.

    python3 -B evals/check_code_map.py [--root DIR]

Exit codes: 0 no map or map is current, 1 a map is stale, 2 the map is malformed.
A missing map is not an error: small projects do not need one.
"""
import argparse
import re
import subprocess
import sys
from pathlib import Path

MAP = Path(".project-context/code-map.md")
# First line of a map names the commit it was built against.
BUILT_AGAINST = re.compile(r"built against ([0-9a-f]{7,40})", re.IGNORECASE)
URL_RE = re.compile(r"[a-zA-Z][a-zA-Z0-9+.-]*://\S+")
PATH_REF = re.compile(
    r"(?<![A-Za-z0-9_./:-])("
    r"(?:[A-Za-z0-9_.-]+/)*[A-Za-z0-9_.-]+\.(?:py|md|json|ya?ml|sh|mdc|toml|tsx?|jsx?|rs|go|txt|cfg|ini)"
    r"|[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)+"
    r"):(\d+)"
)


def missing_paths(root, text):
    """Return sorted mapped file paths in code-map.md that do not exist under root."""
    refs = set()
    in_fence = False
    for line in text.splitlines():
        if line.lstrip().startswith("```"):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        cleaned = URL_RE.sub("", line)
        for match in PATH_REF.finditer(cleaned):
            refs.add(match.group(1))
    return sorted(rel for rel in refs if not (root / rel).exists())


def head_commit(root):
    """Return HEAD's commit hash, or None when the root is not a git repository."""
    try:
        result = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"],
                                capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return None
    return result.stdout.strip() if result.returncode == 0 else None


def only_map_changed_since(root, built):
    """Return True when built is an ancestor of HEAD and only MAP changed since built."""
    try:
        anc = subprocess.run(
            ["git", "-C", str(root), "merge-base", "--is-ancestor", built, "HEAD"],
            capture_output=True, text=True, timeout=10,
        )
        if anc.returncode != 0:
            return False
        diff = subprocess.run(
            ["git", "-C", str(root), "diff", "--name-only", f"{built}..HEAD"],
            capture_output=True, text=True, timeout=10,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    if diff.returncode != 0:
        return False
    changed = [line.strip() for line in diff.stdout.splitlines() if line.strip()]
    return all(rel == MAP.as_posix() for rel in changed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path("."),
                        help="project root to check (default: current directory)")
    args = parser.parse_args()
    path = args.root / MAP

    if not path.is_file():
        print("no code map: not required for this project")
        return 0

    text = path.read_text(encoding="utf-8")
    match = BUILT_AGAINST.search(text.splitlines()[0] if text else "")
    if not match:
        print(f"{path}: first line must say which commit it was built against, "
              f"for example: '# code map — built against <commit>'")
        return 2

    built = match.group(1)
    head = head_commit(args.root)
    if head is not None:
        head_l = head.lower()
        built_l = built.lower()
        if not (head_l.startswith(built_l) or built_l.startswith(head_l)
                or only_map_changed_since(args.root, built)):
            print(f"{path}: STALE — built against {built[:12]}, HEAD is {head[:12]}. "
                  f"Rebuild the map before relying on it.")
            return 1

    missing = missing_paths(args.root, text)
    if missing:
        print(f"{path}: missing mapped file(s):")
        for rel in missing:
            print(f"  {rel}")
        return 1

    if head is None:
        print(f"{path}: built against {built[:12]}, but HEAD is unknown "
              f"(not a git repository) — cannot tell whether it is stale")
        return 0

    print(f"{path}: current (built against {built[:12]})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
