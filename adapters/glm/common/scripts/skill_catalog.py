#!/usr/bin/env python3
"""Read local skill metadata without loading bodies or registering/executing skills.

Host catalogs/configuration are authoritative for availability. Filesystem entries
are candidates only. Unknown metadata or invocation policy requires review.
No third-party YAML parser is needed: supported scalar/block forms are parsed
conservatively; more complex YAML is marked for review instead of auto-enabled.
"""
import argparse
import json
import os
import re
import stat
import sys
from pathlib import Path

SKIP = {".git", ".system", "node_modules", "__pycache__", ".venv", "venv"}
MAX_HEADER = 65536
MAX_FILE = 2 * 1024 * 1024


def check_regular(path):
    """Reject devices, FIFOs and oversized files before opening them."""
    info = os.stat(path)
    if not stat.S_ISREG(info.st_mode):
        raise ValueError(f"not a regular file: {path.name}")
    if info.st_size > MAX_FILE:
        raise ValueError(f"file too large: {path.name}")


def read_limited(path):
    """Read a small regular text file; growth after stat is still bounded."""
    check_regular(path)
    with path.open(encoding="utf-8") as stream:
        text = stream.read(MAX_FILE + 1)
    if len(text) > MAX_FILE:
        raise ValueError(f"file too large: {path.name}")
    return text


def header(path):
    lines = []
    check_regular(path)
    with path.open(encoding="utf-8") as stream:
        if stream.readline(MAX_HEADER + 1).strip() != "---":
            raise ValueError("missing frontmatter")
        size = 0
        while True:
            line = stream.readline(MAX_HEADER + 1)
            if not line:
                break
            size += len(line)
            if size > MAX_HEADER:
                raise ValueError("frontmatter too large")
            if line.strip() == "---":
                return lines
            lines.append(line.rstrip("\n"))
    raise ValueError("unterminated frontmatter")


def scalar(value):
    value = value.strip()
    if value.startswith('"'):
        return json.loads(value)
    if value.startswith("'"):
        if not value.endswith("'"):
            raise ValueError("unsupported quoted scalar")
        return value[1:-1].replace("''", "'")
    if not value or value[0] in "[{@&*!>|" or ": " in value:
        raise ValueError("unsupported scalar")
    return value.split(" #", 1)[0].strip()


def field(lines, key):
    matches = [i for i, line in enumerate(lines) if line.startswith(key + ":")]
    if len(matches) != 1:
        raise ValueError(f"missing or duplicate {key}")
    index = matches[0]
    value = lines[index].split(":", 1)[1].strip()
    if value in {">", "|", ">-", "|-", ">+", "|+"}:
        block = []
        for line in lines[index + 1:]:
            if line and not line[0].isspace():
                break
            block.append(line.strip())
        value = " ".join(block).strip()
        if not value:
            raise ValueError(f"empty {key}")
        return value
    value = scalar(value)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"invalid {key}")
    return value


def invocation_policy(lines, sidecar):
    # Check both formats even when discovered from another tool's directory.
    state = "candidate"
    for line in lines + sidecar.splitlines():
        match = re.match(r"\s*(disable-model-invocation|allow_implicit_invocation)\s*:\s*(.*?)\s*$", line)
        if not match:
            if any(key in line for key in ("disable-model-invocation", "allow_implicit_invocation")) and state != "explicit-only":
                state = "review-required"
            continue
        key, raw = match.groups()
        raw = raw.split(" #", 1)[0].strip().lower()
        if raw not in {"true", "false"}:
            state = "review-required" if state != "explicit-only" else state
        elif (key == "disable-model-invocation" and raw == "true") or (key == "allow_implicit_invocation" and raw == "false"):
            state = "explicit-only"
    # Inline/more complex YAML policy must not silently become eligible.
    if re.search(r"^policy:[ \t]*\S", sidecar, re.M) and state == "candidate":
        state = "review-required"
    return state


def inspect_skill(path):
    record = {"path": str(path), "availability": "filesystem-only; check host", "selection": "review-required"}
    try:
        lines = header(path)
        record["name"] = field(lines, "name")
        record["description"] = field(lines, "description")
        sidecar = path.parent / "agents/openai.yaml"
        text = read_limited(sidecar) if sidecar.exists() else ""
        record["selection"] = invocation_policy(lines, text)
    except (OSError, ValueError, UnicodeError) as exc:
        record["issue"] = str(exc)
    return record


def roots_for(project, home, codex_home=None):
    roots = []
    # Do not scan arbitrary sibling projects. Include ancestor skill libraries
    # only through the nearest git root; if none, inspect this project only.
    levels = [project]
    for candidate in [project, *project.parents]:
        if (candidate / ".git").exists():
            levels = [project]
            while levels[-1] != candidate:
                levels.append(levels[-1].parent)
            break
    for base in levels:
        roots.extend(base / name / "skills" for name in (".zcode", ".agents", ".claude", ".cursor", ".codex"))
    roots.extend(home / name / "skills" for name in (".zcode", ".agents", ".claude", ".cursor"))
    roots.append((codex_home or home / ".codex") / "skills")
    return roots


def discover(roots):
    records, seen_files, seen_dirs, seen_roots = [], set(), set(), set()
    for root in roots:
        root_real = root.resolve()
        if root_real in seen_roots:
            continue
        seen_roots.add(root_real)
        if root.is_file() and root.name == "SKILL.md":
            paths = [root]
        elif root.is_dir():
            paths = []
            for directory, dirs, names in os.walk(root, followlinks=True):
                real = Path(directory).resolve()
                if real in seen_dirs:
                    dirs[:] = []
                    continue
                seen_dirs.add(real)
                # A top-level link is an installed skill entry (skills CLI installs
                # by symlink); deeper links are followed only inside this root.
                top = real == root_real
                dirs[:] = sorted(
                    d for d in dirs if d not in SKIP
                    and (top or not os.path.islink(os.path.join(directory, d))
                         or (real / d).resolve().is_relative_to(root_real)))
                if "SKILL.md" in names:
                    paths.append(Path(directory) / "SKILL.md")
                    # Resources inside a skill are not separate installed skills.
                    dirs[:] = []
        else:
            continue
        for path in paths:
            real = path.resolve()
            if real not in seen_files:
                seen_files.add(real)
                records.append(inspect_skill(path))
    return records


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project-root", type=Path, default=Path.cwd())
    parser.add_argument("--extra-root", type=Path, action="append", default=[])
    parser.add_argument("--query", default="", help="Optional OR search over names/descriptions; not semantic ranking")
    args = parser.parse_args(argv)
    project = args.project_root.resolve()
    if not project.is_dir():
        parser.error("project root must be an existing directory")
    custom = os.environ.get("CODEX_HOME")
    roots = roots_for(project, Path.home(), Path(custom) if custom else None)
    for extra in args.extra_root:
        if not extra.expanduser().exists():
            parser.error(f"extra root does not exist: {extra}")
    roots += [p.expanduser().resolve() for p in args.extra_root]
    terms = args.query.casefold().split()
    for record in discover(roots):
        haystack = (record.get("name", "") + " " + record.get("description", "")).casefold()
        if not terms or any(term in haystack for term in terms):
            print(json.dumps(record, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
