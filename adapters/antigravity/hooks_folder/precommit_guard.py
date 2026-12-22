#!/usr/bin/env python3
"""Antigravity PreToolUse hook: deterministic secret gate for git commits.

Wired in hooks.json (PreToolUse, matcher "run_command"). Before the agent runs
a command that creates a commit (commit, merge, cherry-pick, revert, am,
commit-tree), this hook runs secret_scan.py --staged in the repository
directory. Commands that stage inline (`git add x && git commit`,
`git commit -a`, pathspecs), use wrappers/aliases/substitutions, or attempt scan
bypasses (--no-verify, -n, core.hooksPath) are denied.

Output contract (Antigravity PreToolUse):
  Always exits 0 and prints strict camelCase JSON on stdout:
    {"decision": "allow"}
  or
    {"decision": "deny", "reason": "..."}
"""
import json
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path

SEPARATORS = "();<>|&\n"
GIT_NAMES = {"git", "git.exe"}
COMMIT_SUBS = {"commit", "merge", "cherry-pick", "revert", "am", "commit-tree"}
STAGING_SUBS = {"add", "rm", "mv", "stage", "update-index"}
BUILTINS = COMMIT_SUBS | STAGING_SUBS | {
    "apply", "archive", "bisect", "blame", "branch", "bundle", "cat-file",
    "check-ignore", "checkout", "cherry", "clean", "clone", "config",
    "count-objects", "describe", "diff", "diff-files", "diff-index",
    "diff-tree", "fetch", "for-each-ref", "format-patch", "fsck", "gc", "grep",
    "hash-object", "help", "init", "log", "ls-files", "ls-remote", "ls-tree",
    "merge-base", "name-rev", "notes", "pull", "push", "range-diff", "rebase",
    "reflog", "remote", "reset", "restore", "rev-list", "rev-parse", "show",
    "shortlog", "show-ref", "sparse-checkout", "stash", "status", "submodule",
    "switch", "symbolic-ref", "tag", "update-ref", "var", "version",
    "whatchanged", "worktree",
}
WRAPPERS = {"command", "env", "exec", "nohup", "time", "then", "do", "else",
            "{", "!"}
SHELLS = {"sh", "bash", "zsh", "dash", "ksh"}
GLOBAL_WITH_ARG = {"-C", "-c", "--git-dir", "--work-tree", "--namespace",
                   "--config-env", "--super-prefix"}
ASSIGNMENT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")

NO_VERIFY = ("do not bypass the pre-commit secret scan (--no-verify / -n). "
             "If a finding is a false positive, report it and let the user "
             "commit manually from their terminal.")
HOOKS_PATH = ("do not override core.hooksPath or git config for a commit; "
              "run a plain `git commit`.")
INDIRECT = ("git is invoked through an alias, variable, substitution or "
            "wrapper, so the commit cannot be checked; run a plain "
            "`git commit` command instead.")
STAGE_FIRST = ("stage with a separate command first (git add ...), then run "
               "`git commit` without -a/-i/-o/-p or pathspecs, so the secret "
               "scan sees the final index.")
UNKNOWN_CWD = ("cannot tell which repository the commit runs in; use a "
               "literal path with cd / git -C.")
UNPARSABLE = "cannot parse this command; run a simple `git commit` command."

COMMIT_LONG = {"--no-verify": ("--no-ver", NO_VERIFY),
               "--all": ("--all", STAGE_FIRST),
               "--include": ("--inc", STAGE_FIRST),
               "--interactive": ("--int", STAGE_FIRST),
               "--only": ("--o", STAGE_FIRST),
               "--patch": ("--pa", STAGE_FIRST),
               "--pathspec-from-file": ("--pathspec-f", STAGE_FIRST)}
COMMIT_LONG_WITH_ARG = ("--message", "--file", "--reuse-message",
                        "--reedit-message", "--fixup", "--squash", "--author",
                        "--date", "--template", "--cleanup", "--trailer",
                        "--pathspec-from-file")


def find_secret_scan(cwd=None, workspace_paths=None):
    """Return the path of secret_scan.py for this install, or None."""
    candidates = []
    seen = set()
    bases = []
    if cwd:
        bases.append(cwd)
    if isinstance(workspace_paths, list):
        for wp in workspace_paths:
            if isinstance(wp, str) and wp:
                bases.append(wp)
    for base in bases:
        if base in seen:
            continue
        seen.add(base)
        root = Path(base)
        candidates.append(root / ".agents" / "scripts" / "secret_scan.py")
        candidates.append(root / "scripts" / "security" / "secret_scan.py")
        candidates.append(root / "scripts" / "secret_scan.py")
    here = Path(__file__).resolve()
    candidates.append(here.parent.parent / "scripts" / "secret_scan.py")
    candidates.append(here.parent.parent / "scripts_folder" / "secret_scan.py")
    candidates.append(here.parent.parent.parent.parent / "scripts" / "security" / "secret_scan.py")
    for candidate in candidates:
        if candidate.exists():
            return candidate
    return None


def split_segments(command):
    """Split a shell command into simple-command token lists."""
    lex = shlex.shlex(command, posix=True, punctuation_chars=SEPARATORS)
    lex.whitespace = " \t\r"
    lex.whitespace_split = True
    lex.commenters = ""
    segments, cur, skip_target = [], [], False
    for tok in lex:
        if skip_target:
            skip_target = False
        elif tok and set(tok) <= set(SEPARATORS):
            if "<" in tok or ">" in tok:
                if cur and cur[-1].isdigit():
                    cur.pop()
                skip_target = True
            elif cur:
                segments.append(cur)
                cur = []
        else:
            cur.append(tok)
    if cur:
        segments.append(cur)
    return segments


def resolve(cwd, path):
    """Resolve a cd / -C target against cwd; None when it is not literal."""
    if cwd is None or "$" in path or "`" in path:
        return None
    return os.path.normpath(os.path.join(cwd, os.path.expanduser(path)))


def alias_is_commit(cwd, name):
    """Return True if `git <name>` is a user alias that may create a commit."""
    try:
        res = subprocess.run(["git", "config", "--get", "alias." + name],
                             cwd=cwd, text=True, capture_output=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return False
    out = res.stdout.strip()
    return res.returncode == 0 and (out.startswith("!")
                                    or bool(COMMIT_SUBS & set(out.split())))


class Analysis:
    """Walk a shell command and collect block reasons and scan targets."""

    def __init__(self, command):
        """Initialize analysis state for command."""
        self.reasons = []
        self.targets = []
        self.staged = False
        self.mentions_commit = bool(re.search(r"\bcommit\b", command))

    def block(self, reason):
        """Record a unique block reason."""
        if reason not in self.reasons:
            self.reasons.append(reason)

    def run(self, command, cwd):
        """Parse command into segments and analyze each."""
        try:
            segments = split_segments(command)
        except ValueError:
            if re.search(r"\bgit\b", command):
                self.block(UNPARSABLE)
            return
        for seg in segments:
            cwd = self.segment(seg, cwd)

    def segment(self, seg, cwd):
        """Check one simple command; return the cwd for the next one."""
        env, i = {}, 0
        while i < len(seg) and (ASSIGNMENT.match(seg[i]) or seg[i] in WRAPPERS
                                or (i and seg[i].startswith("-"))):
            if ASSIGNMENT.match(seg[i]):
                key, _, val = seg[i].partition("=")
                env[key] = val
            i += 1
        if i == len(seg):
            return cwd
        word, args = seg[i], seg[i + 1:]
        if word in ("cd", "pushd"):
            return resolve(cwd, args[0] if args else "~")
        if word in SHELLS and "-c" in args[:-1]:
            self.run(args[args.index("-c") + 1], cwd)
        elif word == "eval":
            self.run(" ".join(args), cwd)
        elif "$" in word or "`" in word:
            if self.mentions_commit:
                self.block(INDIRECT)
        elif os.path.basename(word) in GIT_NAMES:
            self.git(env, args, cwd)
        elif any(os.path.basename(a) in GIT_NAMES for a in args) and (
                word == "xargs" or COMMIT_SUBS & set(args)):
            self.block(INDIRECT)
        return cwd

    def git(self, env, args, cwd):
        """Check one git invocation (args exclude the `git` word)."""
        extra = {k: v for k, v in env.items() if k.startswith("GIT_")}
        if any(k.startswith("GIT_CONFIG") for k in extra):
            self.block(HOOKS_PATH)
        i = 0
        while i < len(args) and args[i].startswith("-"):
            name, eq, val = args[i].partition("=")
            if name in GLOBAL_WITH_ARG and not eq:
                val = args[i + 1] if i + 1 < len(args) else ""
                i += 1
            if name == "-C":
                cwd = resolve(cwd, val)
            elif name in ("-c", "--config-env"):
                key = val.split("=", 1)[0].lower()
                if key.startswith("alias."):
                    self.block(INDIRECT)
                elif key == "core.hookspath":
                    self.block(HOOKS_PATH)
            elif name in ("--git-dir", "--work-tree"):
                var = "GIT_DIR" if name == "--git-dir" else "GIT_WORK_TREE"
                extra[var] = resolve(cwd, val) or val
            i += 1
        if i == len(args):
            return
        sub, rest = args[i], args[i + 1:]
        if sub in STAGING_SUBS:
            self.staged = True
        elif sub not in COMMIT_SUBS:
            if sub not in BUILTINS and (self.mentions_commit
                                        or alias_is_commit(cwd, sub)):
                self.block(INDIRECT)
        else:
            if self.staged:
                self.block(STAGE_FIRST)
            self.commit_options(sub, rest)
            if cwd is None:
                self.block(UNKNOWN_CWD)
            elif (cwd, extra) not in self.targets:
                self.targets.append((cwd, extra))

    def commit_options(self, sub, rest):
        """Flag scan bypasses and index-changing options of a commit."""
        if sub != "commit":
            if any(len(t) >= 8 and "--no-verify".startswith(t) for t in rest):
                self.block(NO_VERIFY)
            return
        i = 0
        while i < len(rest):
            tok = rest[i]
            i += 1
            if tok == "--":
                if rest[i:]:
                    self.block(STAGE_FIRST)
                return
            if tok.startswith("--"):
                name = tok.split("=", 1)[0]
                for full, (shortest, reason) in COMMIT_LONG.items():
                    if full.startswith(name) and name.startswith(shortest):
                        self.block(reason)
                if "=" not in tok and any(n.startswith(name)
                                          for n in COMMIT_LONG_WITH_ARG):
                    i += 1
            elif tok.startswith("-") and len(tok) > 1:
                for j, ch in enumerate(tok[1:], 2):
                    if ch == "n":
                        self.block(NO_VERIFY)
                    elif ch in "aiop":
                        self.block(STAGE_FIRST)
                    elif ch in "mFcCt":
                        i += j == len(tok)
                        break
                    elif ch in "uS":
                        break
            else:
                self.block(STAGE_FIRST)


def analyze(command, cwd):
    """Return the Analysis of a shell command run from cwd."""
    result = Analysis(command)
    result.run(command, cwd)
    return result


def scan(scanner, cwd, extra_env):
    """Run secret_scan.py --staged; return (exit code, output)."""
    try:
        res = subprocess.run(
            [sys.executable, "-B", str(scanner), "--staged"],
            cwd=cwd,
            env={**os.environ, **extra_env},
            text=True,
            capture_output=True,
            timeout=300,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        return 2, str(exc)
    return res.returncode, (res.stdout or "") + (res.stderr or "")


def _allow():
    """Emit strict allow decision JSON and return 0."""
    print(json.dumps({"decision": "allow"}))
    return 0


def _deny(reason):
    """Emit strict deny decision JSON with reason and return 0."""
    print(json.dumps({"decision": "deny", "reason": reason}))
    return 0


def main():
    """Read Antigravity PreToolUse payload from stdin and emit JSON decision."""
    try:
        payload = json.load(sys.stdin)
    except Exception:
        return _allow()
    if not isinstance(payload, dict):
        return _allow()
    tool_call = payload.get("toolCall")
    if not isinstance(tool_call, dict) or tool_call.get("name") != "run_command":
        return _allow()
    args = tool_call.get("args")
    if not isinstance(args, dict):
        return _allow()
    command = args.get("CommandLine")
    if not isinstance(command, str):
        return _allow()

    workspace_paths = payload.get("workspacePaths")
    if not isinstance(workspace_paths, list):
        workspace_paths = []
    cwd = payload.get("cwd")
    if not isinstance(cwd, str) or not cwd:
        first_ws = next((w for w in workspace_paths if isinstance(w, str) and w), None)
        cwd = first_ws or os.getcwd()

    analysis = analyze(command, cwd)
    if analysis.reasons:
        return _deny("BLOCKED: " + "; ".join(analysis.reasons))
    if not analysis.targets:
        return _allow()

    for target_cwd, extra_env in analysis.targets:
        scanner = find_secret_scan(target_cwd, [cwd, *workspace_paths])
        if scanner is None:
            return _deny(
                "BLOCKED: secret_scan.py not found, so the commit cannot be "
                "checked. Reinstall the kit, or let the user commit manually."
            )
        code, out = scan(scanner, target_cwd, extra_env)
        if code == 1:
            return _deny(
                "BLOCKED: potential secrets in staged changes — commit refused.\n"
                + out.strip()
            )
        if code != 0:
            return _deny(
                f"BLOCKED: secret scan could not run in {target_cwd} (exit {code}); "
                "commit refused.\n" + out.strip()
            )
    return _allow()


if __name__ == "__main__":
    sys.exit(main())
