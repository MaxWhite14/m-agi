#!/usr/bin/env python3
"""Scan a git diff for likely secrets.

Scope (identical for every engine — no mixed-scope results):
  default   : staged + unstaged changes vs HEAD, plus untracked non-ignored files
  --staged  : only what is about to be committed (used by the pre-commit hook)

Strategy:
1. Compute the diff once.
2. If `gitleaks` is installed, feed that same diff to it via stdin
   (supports both the new `gitleaks stdin` and the legacy `detect --pipe` CLI).
3. Always also run a lightweight regex fallback over the same diff,
   so the check still produces signal when gitleaks is absent.

Exit code: 0 = clean, 1 = potential secrets found, 2 = could not run.
"""
import os
import re
import shutil
import subprocess
import sys

MAX_UNTRACKED_BYTES = 1024 * 1024

PATTERNS = [
    ("AWS access key id", r"AKIA[0-9A-Z]{16}"),
    ("AWS secret access key", r"(?i)aws_secret_access_key\s*[:=]\s*['\"]?[A-Za-z0-9/+=]{40}"),
    ("Private key block", r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY( BLOCK)?-----"),
    ("PuTTY private key", r"PuTTY-User-Key-File-\d+:"),
    ("Slack token", r"xox[baprs]-[0-9A-Za-z-]{10,}"),
    ("Slack webhook", r"hooks\.slack\.com/services/[A-Za-z0-9_/]{20,}"),
    ("Google API key", r"AIza[0-9A-Za-z_\-]{35}"),
    ("GitHub token", r"gh[pousr]_[0-9A-Za-z]{36,}"),
    ("GitHub fine-grained token", r"github_pat_[0-9A-Za-z_]{22,}"),
    ("GitLab token", r"glpat-[0-9A-Za-z_\-]{20,}"),
    ("npm token", r"\bnpm_[A-Za-z0-9]{36}\b"),
    ("Stripe live key", r"[sr]k_live_[0-9a-zA-Z]{24,}"),
    ("Anthropic API key", r"sk-ant-[A-Za-z0-9_\-]{20,}"),
    ("OpenAI API key", r"sk-proj-[A-Za-z0-9_\-]{20,}|\bsk-[A-Za-z0-9]{48}\b"),
    ("Azure storage key", r"AccountKey=[A-Za-z0-9+/]{40,}={0,2}"),
    ("JWT", r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}"),
]

# Quotes are optional so .env (KEY=value) and YAML (key: value) assignments match;
# the lookahead stops identifiers such as `token = make_token()` from matching.
GENERIC = re.compile(
    r"""(?i)(?:api[_-]?key|secret|token|passwd|password)\w*['"]?\s*[:=]\s*['"]?"""
    r"""([^\s'"`,;()]{12,})(?=['"\s,;]|$)""")
URL_CREDENTIALS = re.compile(r"[A-Za-z][A-Za-z0-9+.-]*://[^/\s:@'\"]+:([^/\s@'\"]+)@[^\s/'\"]+")
PLACEHOLDER_WORDS = ("changeme", "change-me", "change_me", "example", "placeholder",
                     "xxxx", "your-", "your_", "dummy", "redacted", "****", "<", "${")
PLACEHOLDER_EXACT = {"pass", "password", "secret", "token"}


def is_placeholder(value):
    """Return True for template references and obvious example values."""
    low = value.lower()
    return (low[:1] in "$<%{" or low in PLACEHOLDER_EXACT
            or any(word in low for word in PLACEHOLDER_WORDS))


def line_findings(line):
    """Return the names of every rule that matches one added line."""
    names = [name for name, pat in PATTERNS if re.search(pat, line)]
    for match in GENERIC.finditer(line):
        value = match.group(1)
        # Require letters and digits: real credentials almost always mix them,
        # while config references and prose rarely do.
        if (not is_placeholder(value) and re.search(r"[A-Za-z]", value)
                and re.search(r"\d", value)):
            names.append("Generic API key/token")
            break
    if any(not is_placeholder(m.group(1)) for m in URL_CREDENTIALS.finditer(line)):
        names.append("Credentials in URL")
    return names


def run(cmd, **kwargs):
    """Run a command capturing text output; undecodable bytes never crash the scan."""
    return subprocess.run(cmd, text=True, encoding="utf-8", errors="replace",
                          capture_output=True, **kwargs)


def untracked_diff():
    """Return a synthetic unified diff for untracked non-ignored text files."""
    out = run(["git", "ls-files", "--others", "--exclude-standard", "-z"])
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip() or f"git exited {out.returncode}")
    chunks = []
    for rel_path in out.stdout.split("\0"):
        if not rel_path or os.path.islink(rel_path) or not os.path.isfile(rel_path):
            continue
        try:
            with open(rel_path, "rb") as fh:
                raw = fh.read(MAX_UNTRACKED_BYTES + 1)
        except OSError:
            continue
        if not raw or len(raw) > MAX_UNTRACKED_BYTES or b"\x00" in raw:
            continue
        lines = raw.decode("utf-8", errors="replace").splitlines()
        if not lines:
            continue
        header = (
            f"diff --git a/{rel_path} b/{rel_path}\n"
            "new file mode 100644\n"
            "--- /dev/null\n"
            f"+++ b/{rel_path}\n"
            f"@@ -0,0 +1,{len(lines)} @@\n"
        )
        body = "\n".join(f"+{line}" for line in lines) + "\n"
        chunks.append(header + body)
    return "".join(chunks)


def git_diff(staged=False):
    """Return the diff text for the requested scope; raise if git fails."""
    if staged:
        out = run(["git", "diff", "--cached"])
    else:
        out = run(["git", "diff", "HEAD"])
        if out.returncode != 0:
            # repo with no commits yet — fall back to plain worktree diff
            out = run(["git", "diff"])
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip() or f"git exited {out.returncode}")
    diff = out.stdout
    if not staged:
        extra = untracked_diff()
        if extra:
            if diff and not diff.endswith("\n"):
                diff += "\n"
            diff += extra
    return diff


def gitleaks_scan(diff):
    """Run gitleaks over the given diff text. Returns True if leaks found,
    None if gitleaks could not be used."""
    if not shutil.which("gitleaks"):
        return None
    # gitleaks >= 8.19: `gitleaks stdin`; older: `gitleaks detect --pipe`
    for cmd in (["gitleaks", "stdin", "--no-banner", "--redact"],
                ["gitleaks", "detect", "--pipe", "--no-banner", "--redact"]):
        res = run(cmd, input=diff)
        combined = (res.stdout or "") + (res.stderr or "")
        if res.returncode == 0:
            print(combined or "(no output)")
            return False
        if res.returncode == 1 and "unknown command" not in combined.lower() \
                and "unknown flag" not in combined.lower():
            print(combined or "(no output)")
            return True
        # CLI shape not supported by this gitleaks version — try the next one
    print("gitleaks present but no supported CLI mode worked — regex fallback only")
    return None


def regex_scan(diff):
    findings = []
    for line in diff.splitlines():
        # only inspect added lines, skip the +++ file header
        if not line.startswith("+") or line.startswith("+++"):
            continue
        for name in line_findings(line):
            findings.append((name, line.strip()[:120]))
    return findings


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    staged = "--staged" in argv
    try:
        diff = git_diff(staged=staged)
    except Exception as exc:  # noqa: BLE001
        print(f"secret_scan: could not read git diff: {exc}")
        return 2

    scope = "staged changes" if staged else "staged + unstaged changes vs HEAD + untracked files"
    print(f"scope: {scope}")

    found = False

    print("\n== gitleaks ==")
    leaks = gitleaks_scan(diff)
    if leaks is None:
        if not shutil.which("gitleaks"):
            print("gitleaks not installed — regex fallback only")
            print("install: https://github.com/gitleaks/gitleaks")
    elif leaks:
        found = True

    print("\n== regex fallback (added lines in diff) ==")
    findings = regex_scan(diff)
    if findings:
        found = True
        for name, snippet in findings:
            print(f"  [{name}] {snippet}")
    else:
        print("  no regex matches")

    print("\nRESULT:", "POTENTIAL SECRETS FOUND" if found else "clean")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
