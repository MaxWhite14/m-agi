#!/usr/bin/env python3
"""Execute configured project checks; missing configuration fails closed."""
import argparse
import json
import math
import subprocess
import sys
from pathlib import Path

DEFAULT_TIMEOUT = 1800


def read_checks(root):
    config = root / ".agent-workflow/checks.json"
    data = json.loads(config.read_text(encoding="utf-8"))
    checks = data.get("checks") if isinstance(data, dict) else None
    if not isinstance(checks, list) or not checks:
        raise ValueError("checks must be a nonempty list")
    seen = set()
    for check in checks:
        if not isinstance(check, dict):
            raise ValueError("each check must be an object")
        ident, command = check.get("id"), check.get("command")
        if not isinstance(ident, str) or not ident.strip() or ident in seen:
            raise ValueError("check ids must be nonempty and unique")
        if not isinstance(command, list) or not command or any(
            not isinstance(arg, str) or not arg for arg in command
        ):
            raise ValueError(f"{ident}: command must be a nonempty string array")
        cwd = check.get("cwd", ".")
        if not isinstance(cwd, str) or Path(cwd).is_absolute():
            raise ValueError(f"{ident}: cwd must be relative")
        directory = (root / cwd).resolve()
        if not directory.is_relative_to(root) or not directory.is_dir():
            raise ValueError(f"{ident}: cwd must be an existing directory inside root")
        timeout = check.get("timeout", DEFAULT_TIMEOUT)
        if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) \
                or not math.isfinite(timeout) or timeout <= 0:
            raise ValueError(f"{ident}: timeout must be a positive number of seconds")
        seen.add(ident)
    return checks


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--check", action="append", default=[])
    args = parser.parse_args(argv)
    root = args.root.resolve()
    try:
        checks = read_checks(root)
        unknown = set(args.check) - {c["id"] for c in checks}
        if unknown:
            raise ValueError("unknown checks: " + ", ".join(sorted(unknown)))
    except (OSError, ValueError) as exc:
        print(f"Invalid project checks: {exc}", file=sys.stderr)
        return 2
    failed = False
    for check in checks:
        if args.check and check["id"] not in args.check:
            continue
        print(f"Running {check['id']}", flush=True)
        timeout = check.get("timeout", DEFAULT_TIMEOUT)
        try:
            result = subprocess.run(check["command"], cwd=root / check.get("cwd", "."), timeout=timeout)
            code, detail = result.returncode, f"exit {result.returncode}"
        except subprocess.TimeoutExpired:
            code, detail = 124, f"timeout after {timeout}s"
        except OSError as exc:
            print(f"{check['id']}: {exc}", file=sys.stderr)
            code, detail = 127, "exit 127"
        print(f"{check['id']}: {'Passed' if code == 0 else 'Failed'} ({detail})", flush=True)
        failed = failed or code != 0
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
