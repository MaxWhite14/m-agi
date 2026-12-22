#!/usr/bin/env python3
"""Claude Code PreToolUse hook: deterministic secret gate for git commits.

Wired in settings.json (hooks.PreToolUse, matcher "Bash"). Before the agent
runs a Bash command that creates a commit (commit, merge, cherry-pick, revert,
am, commit-tree), this hook runs secret_scan.py --staged in the directory the
commit will run in. The prompt-level gates rely on the model following
instructions; this hook does not.

The scan runs before the command, so it only sees the index as it is now.
Commands that change the index on the way to the commit (`git add x && git
commit`, `git commit -a`, pathspecs) are blocked: stage first, then commit.
Forms that hide the commit from this parser (aliases, variables, wrappers)
are blocked too, as are scan bypasses (--no-verify, core.hooksPath).

Exit codes (Claude Code hook contract):
  0 = allow the tool call;
  2 = block the tool call; stderr is fed back to the model.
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

# commit options git lets you abbreviate: full name -> shortest prefix we treat
# as that option (shorter prefixes are ambiguous and rejected by git itself)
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


def find_secret_scan():
    """Return the path of secret_scan.py for this install, or None."""
    candidates = []
    project_dir = os.environ.get("CLAUDE_PROJECT_DIR")
    if project_dir:
        root = Path(project_dir)
        candidates += [
            root / ".claude" / "scripts" / "secret_scan.py",
            root / "scripts" / "secret_scan.py",
        ]
    # installed layout: .claude/hooks/precommit_guard.py -> .claude/scripts/
    here = Path(__file__).resolve()
    candidates.append(here.parent.parent / "scripts" / "secret_scan.py")
    for c in candidates:
        if c.exists():
            return c
    return None


def split_segments(command):
    """Split a shell command into simple-command token lists.

    Raises ValueError on unbalanced quotes.
    """
    lex = shlex.shlex(command, posix=True, punctuation_chars=SEPARATORS)
    lex.whitespace = " \t\r"  # newline separates commands, like `;`
    lex.whitespace_split = True
    lex.commenters = ""
    segments, cur, skip_target = [], [], False
    for tok in lex:
        if skip_target:
            skip_target = False
        elif tok and set(tok) <= set(SEPARATORS):
            if "<" in tok or ">" in tok:  # redirection: drop fd and target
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
    """Walk a Bash command and collect block reasons and scan targets."""

    def __init__(self, command):
        self.reasons = []
        self.targets = []  # (cwd, extra_env) pairs to scan
        self.staged = False
        self.mentions_commit = bool(re.search(r"\bcommit\b", command))

    def block(self, reason):
        if reason not in self.reasons:
            self.reasons.append(reason)

    def run(self, command, cwd):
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
            self.block(INDIRECT)  # sudo/find -exec/xargs git commit ...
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
                self.block(NO_VERIFY)  # merge/am honour --no-verify too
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
                    elif ch in "mFcCt":  # value is the rest or the next token
                        i += j == len(tok)
                        break
                    elif ch in "uS":  # optional value, attached only
                        break
            else:
                self.block(STAGE_FIRST)  # pathspec


def analyze(command, cwd):
    """Return the Analysis of a Bash command run from cwd."""
    result = Analysis(command)
    result.run(command, cwd)
    return result


def is_git_commit(command):
    """Return True if the command would create a git commit."""
    a = analyze(command, os.getcwd())
    return bool(a.targets or a.reasons)


def scan(scanner, cwd, extra_env):
    """Run the scanner; return (exit code, output). Exit 2 = could not run."""
    try:
        res = subprocess.run(
            [sys.executable, str(scanner), "--staged"], cwd=cwd,
            env={**os.environ, **extra_env}, text=True, capture_output=True,
            timeout=300)
    except (OSError, subprocess.SubprocessError) as exc:
        return 2, str(exc)
    return res.returncode, (res.stdout or "") + (res.stderr or "")


def main():
    """Read the hook payload from stdin and return the hook exit code."""
    try:
        payload = json.load(sys.stdin)
        command = (payload.get("tool_input") or {}).get("command", "")
        tool = payload.get("tool_name")
    except Exception:  # noqa: BLE001
        # Without a readable command we cannot tell whether it commits;
        # blocking every malformed payload would break all Bash use.
        return 0
    if tool != "Bash" or not isinstance(command, str):
        return 0

    a = analyze(command, payload.get("cwd") or os.getcwd())
    if a.reasons:
        sys.stderr.write("BLOCKED: " + "\nBLOCKED: ".join(a.reasons) + "\n")
        return 2
    if not a.targets:
        return 0

    scanner = find_secret_scan()
    if scanner is None:
        sys.stderr.write(
            "BLOCKED: secret_scan.py not found, so the commit cannot be "
            "checked. Reinstall the kit, or let the user commit manually.\n")
        return 2
    for cwd, extra_env in a.targets:
        code, out = scan(scanner, cwd, extra_env)
        if code == 1:
            sys.stderr.write(
                "BLOCKED: potential secrets in staged changes — commit "
                "refused.\n\n" + out
                + "\nRemove the secrets (or unstage the offending lines) "
                "and retry.\n")
            return 2
        if code != 0:
            sys.stderr.write(
                f"BLOCKED: secret scan could not run in {cwd} (exit {code}); "
                "commit refused.\n\n" + out
                + "\nFix the scan error, or let the user commit manually.\n")
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
