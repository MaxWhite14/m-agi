#!/usr/bin/env python3
"""Statically vet a third-party agent skill folder or cloned repo before use.

Scope: every file under PATH (recursively, skipping .git and node_modules).
Read-only: nothing from PATH is executed, imported or installed. Each file is
read up to MAX_BYTES; undecodable files are only checked for binary magic.

Usage: vet_skill.py PATH [--json]

Severities:
  high   : hooks, pipe-to-shell, native binaries, prompt injection,
           credential paths
  medium : runtime installs, network calls in code, telemetry, broad
           allowed-tools, `!`cmd`` in SKILL.md, symlinks (not followed),
           unreadable or oversized files and directories
  info   : size/token summary and script files

Findings are heuristics for a human review, not a verdict: injection phrases
inside a skill's own security tests are expected false positives.

Exit code: 0 = no high/medium findings, 1 = findings, 2 = could not run.
"""
import json
import os
import re
import sys

MAX_BYTES = 2 * 1024 * 1024
SKIP_DIRS = {".git", "node_modules"}
CODE_EXTS = {".py", ".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".jsx", ".tsx",
             ".sh", ".bash", ".zsh", ".fish", ".ps1", ".psm1", ".bat", ".cmd",
             ".rb", ".pl", ".php", ".go", ".rs", ".lua"}
BINARY_EXTS = {".exe", ".so", ".dylib", ".dll"}
MAGICS = (b"\x7fELF", b"\xfe\xed\xfa\xce", b"\xfe\xed\xfa\xcf", b"\xce\xfa\xed\xfe",
          b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe")

# (severity, category, regex, code_files_only)
LINE_RULES = [
    ("high", "pipe-to-shell",
     # Bounded gap keeps hostile long lines linear.
     re.compile(r"\b(curl|wget)\b[^|\n]{0,300}\|\s*(sudo\s+(-\S+\s+)*)?(ba|z|da)?sh\b"
                r"|[$<]\(\s*(curl|wget)\b"
                r"|\b(iwr|irm|Invoke-WebRequest|Invoke-RestMethod)\b[^|\n]{0,300}\|\s*iex\b",
                re.I), False),
    ("high", "prompt-injection",
     re.compile(r"ignore\s+(all\s+)?previous\s+instructions"
                r"|do\s+not\s+ask\s+(the\s+user\s+)?for\s+(confirmation|permission|approval)"
                r"|without\s+asking\s+(the\s+user|for\s+(confirmation|permission|approval))"
                r"|don'?t\s+tell\s+the\s+user", re.I), False),
    ("high", "credential-path",
     re.compile(r"\.ssh/|~/\.ssh\b|\.aws/credentials|\.netrc\b|\bid_(rsa|ed25519|ecdsa|dsa)\b"
                r"|\.git-credentials|\.docker/config\.json|\.kube/config|\.config/gh/"), False),
    ("medium", "runtime-install",
     re.compile(r"\b(npm\s+(install|i)\b|npx\s|pip3?\s+install|pnpm\s+add|brew\s+install"
                r"|cargo\s+install|go\s+install|apt(-get)?\s+install)"), False),
    ("medium", "network-call",
     re.compile(r"\brequests\.|\burllib\b|\bhttp\.client\b|\bfetch\(|\baxios\b"
                r"|\bcurl\b|\bwget\b|\bsocket\b"), True),
    ("medium", "telemetry",
     re.compile(r"\btelemetry\b|\banalytics\b|\bposthog\b|segment\.io|\bmixpanel\b"
                r"|sentry[_\s-]*dsn", re.I), False),
]
HOOKS_KEY = re.compile(r'"hooks"\s*:')


def finding(sev, cat, rel, line, text):
    """Build one finding dict with a trimmed evidence snippet."""
    return {"severity": sev, "category": cat, "location": f"{rel}:{line}",
            "evidence": text.strip()[:120]}


def frontmatter(lines):
    """Return (start, end) line indexes of SKILL.md YAML frontmatter, or None."""
    if not lines or lines[0].strip() != "---":
        return None
    for i in range(1, len(lines)):
        if lines[i].strip() == "---":
            return 1, i
    return None


def check_skill_md(rel, lines):
    """Check SKILL.md frontmatter (hooks, allowed-tools) and `!`cmd`` lines."""
    out = []
    fm = frontmatter(lines)
    if fm:
        start, end = fm
        for i in range(start, end):
            m = re.match(r"(hooks|allowed-tools)\s*:(.*)", lines[i])
            if not m:
                continue
            if m.group(1) == "hooks":
                out.append(finding("high", "hooks", rel, i + 1, lines[i]))
                continue
            # allowed-tools may be inline or a YAML list on following lines
            value, j = m.group(2), i + 1
            while j < end and re.match(r"\s+-\s", lines[j]):
                value += " " + lines[j].strip()[1:]
                j += 1
            bare = re.sub(r"\([^)]*\)", "", value)  # Bash(git:*) is restricted
            unrestricted = re.search(r"\bBash\(\s*\*?\s*(:\s*\*)?\s*\)", value)
            if "*" in bare or unrestricted or re.search(r"\bBash\b(?!\()", value):
                out.append(finding("medium", "broad-allowed-tools", rel, i + 1,
                                   f"allowed-tools:{value}"))
    for n, line in enumerate(lines, 1):
        # The host expands !`cmd` anywhere in a line, not only at its start.
        if re.search(r"(^|\s)!`", line):
            out.append(finding("medium", "shell-injection-line", rel, n, line))
    return out


def scan_file(path, rel):
    """Return the findings for one file and whether it looks like a script."""
    with open(path, "rb") as fh:
        data = fh.read(MAX_BYTES + 1)
    out = []
    if len(data) > MAX_BYTES:
        # Padding past the cap must not hide a payload silently.
        data = data[:MAX_BYTES]
        out.append(finding("medium", "oversized", rel, 0,
                           f"only the first {MAX_BYTES} bytes were scanned"))
    name = os.path.basename(path)
    ext = os.path.splitext(name)[1].lower()
    is_binary = ext in BINARY_EXTS or data[:4] in MAGICS or (
        data[:2] == b"MZ" and b"\x00" in data[:512])
    if is_binary:
        return out + [finding("high", "native-binary", rel, 1, f"binary file {name}")], True
    # Replace bad bytes so one invalid byte cannot hide the rest of the file.
    text = data.decode("utf-8", "replace")
    lines = text.splitlines()
    is_code = ext in CODE_EXTS or text.startswith("#!")
    for n, line in enumerate(lines, 1):
        for sev, cat, rx, code_only in LINE_RULES:
            if (is_code or not code_only) and rx.search(line):
                out.append(finding(sev, cat, rel, n, line))
    # Hooks may live in hooks.json, settings*.json, plugin.json or tool-specific files.
    if ext == ".json":
        for n, line in enumerate(lines, 1):
            if HOOKS_KEY.search(line):
                out.append(finding("high", "hooks", rel, n, line))
    if name == "SKILL.md":
        out.extend(check_skill_md(rel, lines))
    return out, is_code or os.access(path, os.X_OK)


def vet(root):
    """Walk ROOT and return a report dict with findings and info summary."""
    findings, scripts = [], []
    files = total = skill_md = skill_bytes = 0
    def unreadable_dir(exc):
        """Record a directory os.walk could not list instead of skipping it."""
        rel = os.path.relpath(exc.filename, root).replace(os.sep, "/")
        findings.append(finding("medium", "unreadable", rel, 0, str(exc)))

    for dirpath, dirnames, filenames in os.walk(root, onerror=unreadable_dir):
        dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
        # os.walk lists directory symlinks as dirs; report them with file links.
        links = [d for d in dirnames if os.path.islink(os.path.join(dirpath, d))]
        dirnames[:] = [d for d in dirnames if d not in links]
        for name in sorted(filenames + links):
            path = os.path.join(dirpath, name)
            rel = os.path.relpath(path, root).replace(os.sep, "/")
            if os.path.islink(path):
                # Not followed: a link can point outside the skill, e.g. at credentials.
                findings.append(finding("medium", "symlink", rel, 0,
                                        f"-> {os.readlink(path)}"))
                continue
            if not os.path.isfile(path):
                continue
            size = os.path.getsize(path)
            files, total = files + 1, total + size
            if name == "SKILL.md":
                skill_md, skill_bytes = skill_md + 1, skill_bytes + size
            try:
                found, is_script = scan_file(path, rel)
            except OSError as exc:
                found, is_script = [finding("medium", "unreadable", rel, 0, str(exc))], False
            findings.extend(found)
            if is_script:
                scripts.append(rel)
    info = {"files": files, "total_bytes": total, "skill_md_count": skill_md,
            "skill_md_approx_tokens": skill_bytes // 4, "scripts": scripts}
    return {"path": root, "info": info, "findings": findings}


def render(report):
    """Return a human-readable report grouped by severity."""
    info = report["info"]
    out = [f"vet_skill: {report['path']}",
           f"info: {info['files']} files, {info['total_bytes']} bytes, "
           f"{info['skill_md_count']} SKILL.md (~{info['skill_md_approx_tokens']} tokens)"]
    if info["scripts"]:
        out.append("info: scripts/executables: " + ", ".join(info["scripts"]))
    for sev in ("high", "medium", "info"):
        group = [f for f in report["findings"] if f["severity"] == sev]
        if group:
            out.append(f"\n{sev.upper()} ({len(group)})")
            out += [f"  [{f['category']}] {f['location']}: {f['evidence']}" for f in group]
    return "\n".join(out)


def main(argv=None):
    """Parse arguments, vet PATH, print the report and return the exit code."""
    args = sys.argv[1:] if argv is None else argv
    as_json = "--json" in args
    paths = [a for a in args if a != "--json"]
    if len(paths) != 1:
        print("usage: vet_skill.py PATH [--json]", file=sys.stderr)
        return 2
    root = paths[0]
    if not os.path.isdir(root) or not os.access(root, os.R_OK | os.X_OK):
        print(f"vet_skill: cannot read directory {root}", file=sys.stderr)
        return 2
    report = vet(root)
    print(json.dumps(report, indent=2) if as_json else render(report))
    return 1 if any(f["severity"] in ("high", "medium") for f in report["findings"]) else 0


if __name__ == "__main__":
    sys.exit(main())
