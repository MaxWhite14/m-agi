#!/usr/bin/env python3
"""Run dependency vulnerability audit for the detected stack.

Detects the package manager from lockfiles/manifests and runs the matching
audit command against the project's declared dependencies (never against the
interpreter or global environment the script happens to run in).

Modes:
  default   : advisory — missing audit tools are reported but do NOT fail
              the run (exit 0), so the check is safe to require in CI even
              on machines without every auditor installed.
  --strict  : missing tools for a detected stack are treated as a failure
              (exit 2) — use once your CI installs the auditors.

An auditor that is present but fails to produce a result (no lockfile,
network error, unsupported subcommand, crash) is reported as an AUDIT ERROR,
never as vulnerabilities and never as clean.

Exit code: 0 = clean / nothing to audit / tools missing (default mode),
1 = vulnerabilities reported, 2 = audit could not run (auditor error in any
mode, or tools missing with --strict).
"""
import re
import shutil
import subprocess
import sys
from pathlib import Path

# Output that means "the auditor ran and found something". A non-zero exit
# without such output is treated as a tool error, not as findings.
COUNT_RE = re.compile(r"\b[1-9]\d*\s+(?:\w+\s+)?(?:severity\s+)?vulnerabilit", re.I)
PIP_AUDIT_RE = re.compile(r"Found [1-9]\d* known vulnerabilit", re.I)
YARN_BERRY_RE = re.compile(r"^[\s│├└─]*(?:Issue|Severity):", re.M)

CLEAN, VULNS, ERROR = "clean", "vulns", "error"


def run(cmd, cwd):
    """Run cmd, echo its output, return (returncode, combined output)."""
    print(f"$ {' '.join(cmd)}")
    try:
        res = subprocess.run(cmd, text=True, capture_output=True, cwd=cwd)
    except OSError as exc:
        print(f"could not start: {exc}")
        return 127, str(exc)
    out = (res.stdout or "") + (res.stderr or "")
    print(out.strip() or "(no output)")
    return res.returncode, out


def classify(code, output, pattern=None, vuln_codes=()):
    if code == 0:
        return CLEAN
    if code in vuln_codes or (pattern is not None and pattern.search(output)):
        return VULNS
    return ERROR


def node_plan(root):
    """Return (cmd, pattern) for the Node project, or (None, missing-message)."""
    if (root / "pnpm-lock.yaml").exists():
        if not shutil.which("pnpm"):
            return None, "pnpm (pnpm-lock.yaml found) — npm install -g pnpm"
        return ["pnpm", "audit"], COUNT_RE
    if (root / "yarn.lock").exists():
        if not shutil.which("yarn"):
            return None, "yarn (yarn.lock found) — corepack enable"
        _, version = run(["yarn", "--version"], root)
        if version.strip().startswith("1."):
            return ["yarn", "audit"], COUNT_RE  # yarn v1 has no `yarn npm audit`
        return ["yarn", "npm", "audit"], YARN_BERRY_RE
    if (root / "package-lock.json").exists() or (root / "npm-shrinkwrap.json").exists():
        if not shutil.which("npm"):
            return None, "npm (package-lock.json found)"
        return ["npm", "audit"], COUNT_RE
    return None, ("lockfile for npm/pnpm/yarn (package.json has no lockfile; audits "
                  "need one) — npm install --package-lock-only")


def python_plan(root):
    """Return the pip-audit command for the project's declared dependencies."""
    reqs = sorted(p.name for p in root.glob("requirements*.txt") if p.is_file())
    if reqs:
        cmd = ["pip-audit"]
        for r in reqs:
            cmd += ["-r", r]
        return cmd
    return ["pip-audit", "."]  # pyproject.toml project


def audit(root):
    """Returns (ran_any, vulns_found, missing_tools, tool_errors)."""
    ran_any = False
    vulns = False
    missing = []
    errors = []

    def check(cmd, label, **kw):
        nonlocal vulns
        code, out = run(cmd, root)
        result = classify(code, out, **kw)
        if result == VULNS:
            vulns = True
        elif result == ERROR:
            errors.append(f"{label}: `{' '.join(cmd)}` exited {code} without a "
                          "vulnerability report (tool/network/lockfile error)")

    # --- Node ---
    if (root / "package.json").exists():
        ran_any = True
        cmd, extra = node_plan(root)
        if cmd:
            check(cmd, "Node", pattern=extra)
        else:
            missing.append(extra)

    # --- Python ---
    has_reqs = any(p.is_file() for p in root.glob("requirements*.txt"))
    if (root / "pyproject.toml").exists() or has_reqs:
        ran_any = True
        if shutil.which("pip-audit"):
            check(python_plan(root), "Python", pattern=PIP_AUDIT_RE)
        else:
            missing.append("pip-audit (Python project detected) — pip install pip-audit")

    # --- Rust ---
    if (root / "Cargo.toml").exists():
        ran_any = True
        if shutil.which("cargo") and run(["cargo", "audit", "--version"], root)[0] == 0:
            check(["cargo", "audit"], "Rust", pattern=COUNT_RE)
        else:
            missing.append("cargo-audit (Rust project detected) — cargo install cargo-audit")

    # --- Go ---
    if (root / "go.mod").exists():
        ran_any = True
        if shutil.which("govulncheck"):
            check(["govulncheck", "./..."], "Go", vuln_codes=(3,))  # 3 = vulns found
        else:
            missing.append("govulncheck (Go project detected) — "
                           "go install golang.org/x/vuln/cmd/govulncheck@latest")

    return ran_any, vulns, missing, errors


def main(argv=None, root=None):
    argv = sys.argv[1:] if argv is None else argv
    strict = "--strict" in argv
    root = Path(root) if root else Path.cwd()

    ran_any, vulns, missing, errors = audit(root)

    if not ran_any:
        print("No supported manifest found (package.json, pyproject.toml, "
              "requirements*.txt, Cargo.toml, go.mod).")
        return 0

    if missing:
        print("\nMISSING AUDIT TOOLS" + (" (strict: failing)" if strict else " (advisory)") + ":")
        for m in missing:
            print(f"  - {m}")

    if errors:
        print("\nAUDIT ERRORS (audit could not run; result unknown):")
        for e in errors:
            print(f"  - {e}")

    if vulns:
        print("\nRESULT: VULNERABILITIES REPORTED")
        return 1
    if errors:
        print("\nRESULT: audit error — could not run")
        return 2
    if missing:
        print("\nRESULT:", "tools missing" if strict else "tools missing (advisory — exit 0)")
        return 2 if strict else 0
    print("\nRESULT: clean")
    return 0


if __name__ == "__main__":
    sys.exit(main())
