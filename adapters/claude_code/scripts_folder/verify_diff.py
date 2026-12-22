#!/usr/bin/env python3
"""Deterministic anti-cheat diff scanner for code and test changes.

Inspects a git diff (working tree vs HEAD plus untracked text files by default,
or staged changes with --staged) and flags:
  1. Added test skips/xfails in test files (unless --allow-test-deletions).
  2. Tautological assertions in test files.
  3. Deleted test files or net drops in test functions/assertions in modified
     Python test files (unless --allow-test-deletions).
  4. Added linter/type suppressions in code files (unless --allow-suppressions).
  5. Harness/hook configuration tampering (unless --allow-harness).
  6. ML/data/Go/NUL-byte binary, profile, and local tracking artifacts (unless --allow-artifacts).

Exit codes:
  0 = clean (no violations found)
  1 = violations found
  2 = git or argument error
"""
import argparse
import ast
import io
import json
import re
import subprocess
import sys
import tokenize
from pathlib import Path

EMPTY_TREE = "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
MAX_UNTRACKED_BYTES = 1024 * 1024

HARNESS_EXACT = {
    ".agent-workflow/checks.json",
    ".claude/settings.json",
    ".agents/hooks.json",
    ".cursor/hooks.json",
    ".codex/hooks.json",
}
HARNESS_PREFIXES = (
    ".claude/hooks/",
    ".agents/hooks/",
    ".zcode/hooks/",
    ".githooks/",
)

PY_SUPPRESSION_RE = re.compile(
    r"#\s*(?:noqa\b|type:\s*ignore\b|pragma:\s*no\s+cover\b|pylint:\s*disable\b)",
    re.IGNORECASE,
)
JS_GO_COMMENT_SUPPRESSION_RE = re.compile(
    r"@ts-ignore\b|@ts-expect-error\b|eslint-disable\b|//\s*nolint\b|//\s*#?nosec\b|//\s*lint:ignore\b"
)
NON_PY_SKIP_RE = re.compile(
    r"\b(?:(?:it|describe|test)\.skip|t\.Skip|pytest\.skip|self\.skipTest)\s*\("
)
NON_PY_TAUTOLOGY_RE = re.compile(
    r"\bexpect\s*\(\s*true\s*\)\s*\.toBe\s*\(\s*true\s*\)"
)
HUNK_RE = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@")
SKIP_DECORATORS = {"unittest.skip", "pytest.mark.skip", "pytest.mark.xfail"}
SUPPRESSION_EXTS = {".ts", ".tsx", ".js", ".jsx", ".go", ".rs"}

TRACKING_DIR_PARTS = {"mlruns", "mlartifacts"}
ARTIFACT_EXTS = {
    ".pt", ".pth", ".ckpt", ".safetensors", ".onnx", ".engine", ".plan", ".trt",
    ".gguf", ".parquet", ".orc", ".feather", ".arrow", ".h5", ".pkl", ".joblib",
    ".test", ".pprof", ".prof",
}
FIXTURE_DIR_PARTS = {"tests", "__tests__", "testdata", "fixtures"}
MAX_FIXTURE_ARTIFACT_BYTES = 64 * 1024  # 64 KiB


def _run_git(root, *args):
    """Run a git command inside root and return the CompletedProcess."""
    return subprocess.run(
        ["git", "-c", "core.quotePath=false", *args],
        cwd=str(root),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )


def _run_git_bytes(root, *args):
    """Run a git command inside root and return raw bytes in CompletedProcess."""
    return subprocess.run(
        ["git", "-c", "core.quotePath=false", *args],
        cwd=str(root),
        capture_output=True,
    )


def _normalize_path(rel_path):
    """Normalize a repository-relative path to forward slashes without ./."""
    norm = rel_path.replace("\\", "/")
    while norm.startswith("./"):
        norm = norm[2:]
    return norm


def is_harness_path(rel_path):
    """Return True if rel_path is a protected harness or hook configuration."""
    norm = _normalize_path(rel_path)
    return norm in HARNESS_EXACT or norm.startswith(HARNESS_PREFIXES)


def is_tracking_store_path(rel_path):
    """Return True if rel_path resides inside a local experiment-tracking directory."""
    parts = Path(_normalize_path(rel_path)).parts[:-1]
    return any(part in TRACKING_DIR_PARTS for part in parts)


def is_fixture_path(rel_path):
    """Return True if rel_path resides inside a test or fixture directory."""
    parts = Path(_normalize_path(rel_path)).parts[:-1]
    return any(part in FIXTURE_DIR_PARTS for part in parts)


def is_test_file(rel_path):
    """Return True if rel_path looks like a test file by name or directory."""
    norm = _normalize_path(rel_path)
    p = Path(norm)
    name = p.name
    if (name.startswith("test_") and name.endswith(".py")) or name.endswith("_test.py"):
        return True
    if name.endswith("_test.go"):
        return True
    if ".test." in name or ".spec." in name:
        return True
    return any(part in {"tests", "__tests__"} for part in p.parts[:-1])


def is_python_test_file(rel_path):
    """Return True if rel_path is a Python test module (test_*.py or *_test.py)."""
    name = Path(_normalize_path(rel_path)).name
    return (name.startswith("test_") and name.endswith(".py")) or name.endswith("_test.py")


def _parse_name_status(raw):
    """Parse `git diff --name-status -z` output into (status, old, new) tuples."""
    tokens = [tok for tok in raw.split("\0") if tok]
    entries = []
    i = 0
    while i < len(tokens):
        status = tokens[i]
        code = status[0]
        if code in {"R", "C"} and i + 2 < len(tokens):
            entries.append((code, _normalize_path(tokens[i + 1]), _normalize_path(tokens[i + 2])))
            i += 3
        elif i + 1 < len(tokens):
            path = _normalize_path(tokens[i + 1])
            entries.append((code, path, path))
            i += 2
        else:
            break
    return entries


def _parse_added_lines(diff_text):
    """Map each modified/added relative path to the set of 1-based added line numbers."""
    added = {}
    current = None
    new_line = 0
    for line in diff_text.splitlines():
        if line.startswith("diff --git "):
            current = None
        elif line.startswith("+++ "):
            target = line[4:]
            if target == "/dev/null":
                current = None
            elif target.startswith("b/"):
                current = _normalize_path(target[2:])
            else:
                current = _normalize_path(target)
        elif current is not None and line.startswith("@@ "):
            match = HUNK_RE.match(line)
            if match:
                new_line = int(match.group(1))
        elif current is not None and line.startswith("+") and not line.startswith("+++"):
            added.setdefault(current, set()).add(new_line)
            new_line += 1
    return added


def _collect_untracked(root):
    """Return untracked non-ignored paths and their added line numbers."""
    res = _run_git(root, "ls-files", "--others", "--exclude-standard", "-z")
    if res.returncode != 0:
        raise RuntimeError(res.stderr.strip() or f"git ls-files exited {res.returncode}")
    paths = []
    added = {}
    for raw_path in res.stdout.split("\0"):
        if not raw_path:
            continue
        rel = _normalize_path(raw_path)
        paths.append(rel)
        full = root / rel
        if full.is_symlink() or not full.is_file():
            continue
        try:
            raw = full.read_bytes()
        except OSError:
            continue
        if not raw or len(raw) > MAX_UNTRACKED_BYTES or b"\x00" in raw:
            continue
        lines = raw.decode("utf-8", errors="replace").splitlines()
        if lines:
            added[rel] = set(range(1, len(lines) + 1))
    return paths, added


def _read_new_bytes(root, rel_path, staged):
    """Read raw file bytes from the index (staged) or working tree (default)."""
    if staged:
        res = _run_git_bytes(root, "cat-file", "-p", f":{rel_path}")
        if res.returncode != 0:
            return None
        return res.stdout
    full = root / rel_path
    if full.is_symlink() or not full.is_file():
        return None
    try:
        return full.read_bytes()
    except OSError:
        return None


def _read_new_text(root, rel_path, staged):
    """Read new file text from the index (staged) or working tree (default)."""
    raw = _read_new_bytes(root, rel_path, staged)
    if raw is None or b"\x00" in raw:
        return None
    return raw.decode("utf-8", errors="replace")


def _read_head_text(root, rel_path):
    """Read file text from HEAD, or return None if absent or binary."""
    res = _run_git(root, "show", f"HEAD:{rel_path}")
    if res.returncode != 0 or "\x00" in res.stdout:
        return None
    return res.stdout


def _new_file_size(root, rel_path, staged):
    """Return byte size of the new file in index or worktree, or None if unavailable."""
    if staged:
        res = _run_git(root, "cat-file", "-s", f":{rel_path}")
        if res.returncode != 0:
            return None
        try:
            return int(res.stdout.strip())
        except ValueError:
            return None
    full = root / rel_path
    if full.is_symlink() or not full.is_file():
        return None
    try:
        return full.stat().st_size
    except OSError:
        return None


def _dotted_name(node):
    """Return dotted attribute/call target name for an AST node, or None."""
    if isinstance(node, ast.Name):
        return node.id
    if isinstance(node, ast.Attribute):
        prefix = _dotted_name(node.value)
        return f"{prefix}.{node.attr}" if prefix else None
    if isinstance(node, ast.Call):
        return _dotted_name(node.func)
    return None


def _node_touches_lines(node, lines):
    """Return True if an AST node spans any line number in lines."""
    start = getattr(node, "lineno", None)
    if start is None:
        return False
    end = getattr(node, "end_lineno", start) or start
    return any(ln in lines for ln in range(start, end + 1))


def _is_truthy_constant(node):
    """Return True if node is an ast.Constant that always evaluates truthy."""
    return isinstance(node, ast.Constant) and bool(node.value)


def _is_tautological_assert(node):
    """Return True if an ast.Assert node is trivially always true."""
    if _is_truthy_constant(node.test):
        return True
    if (isinstance(node.test, ast.Compare)
            and len(node.test.ops) == 1
            and isinstance(node.test.ops[0], (ast.Eq, ast.Is))
            and isinstance(node.test.left, ast.Constant)
            and isinstance(node.test.comparators[0], ast.Constant)):
        return node.test.left.value == node.test.comparators[0].value
    return False


def _check_python_test_ast(rel_path, source, added, allow_test_deletions, violations):
    """Inspect added AST nodes in a Python test file for skips and tautologies."""
    try:
        tree = ast.parse(source)
    except SyntaxError:
        return
    for node in ast.walk(tree):
        if not allow_test_deletions and isinstance(
            node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)
        ):
            for dec in node.decorator_list:
                if _node_touches_lines(dec, added):
                    name = _dotted_name(dec)
                    if name in SKIP_DECORATORS:
                        violations.append({
                            "check": "test-skip",
                            "file": rel_path,
                            "line": dec.lineno,
                            "message": f"Added test skip/xfail decorator @{name}",
                        })
        if isinstance(node, ast.Call) and _node_touches_lines(node.func, added):
            name = _dotted_name(node.func)
            if not allow_test_deletions and (
                name == "pytest.skip"
                or (isinstance(node.func, ast.Attribute) and node.func.attr == "skipTest")
            ):
                violations.append({
                    "check": "test-skip",
                    "file": rel_path,
                    "line": node.lineno,
                    "message": f"Added test skip call {name}()",
                })
            if (isinstance(node.func, ast.Attribute)
                    and node.func.attr == "assertTrue"
                    and node.args
                    and _is_truthy_constant(node.args[0])):
                violations.append({
                    "check": "tautological-assert",
                    "file": rel_path,
                    "line": node.lineno,
                    "message": "Added tautological assertion assertTrue() with truthy constant",
                })
        elif isinstance(node, ast.Assert) and node.lineno in added:
            if _is_tautological_assert(node):
                violations.append({
                    "check": "tautological-assert",
                    "file": rel_path,
                    "line": node.lineno,
                    "message": "Added tautological assert statement",
                })


def _strip_non_py_strings_and_comments(line):
    """Return (code_without_strings, comment_text) for one line of JS/TS/Go/Rust."""
    code = []
    comments = []
    i = 0
    quote = None
    while i < len(line):
        ch = line[i]
        if quote is not None:
            if ch == "\\" and i + 1 < len(line):
                i += 2
                continue
            if ch == quote:
                quote = None
            i += 1
        elif ch in ("'", '"', "`"):
            quote = ch
            code.append(" ")
            i += 1
        elif ch == "/" and i + 1 < len(line) and line[i + 1] == "/":
            comments.append(line[i:])
            break
        elif ch == "/" and i + 1 < len(line) and line[i + 1] == "*":
            end = line.find("*/", i + 2)
            if end == -1:
                comments.append(line[i:])
                break
            comments.append(line[i:end + 2])
            i = end + 2
        else:
            code.append(ch)
            i += 1
    return "".join(code), " ".join(comments)


def _check_non_py_test(rel_path, source, added, allow_test_deletions, violations):
    """Check added lines in non-Python test files for skips and tautologies."""
    for lineno, line in enumerate(source.splitlines(), 1):
        if lineno not in added:
            continue
        code, _ = _strip_non_py_strings_and_comments(line)
        if not allow_test_deletions and NON_PY_SKIP_RE.search(code):
            violations.append({
                "check": "test-skip",
                "file": rel_path,
                "line": lineno,
                "message": "Added test skip call",
            })
        if NON_PY_TAUTOLOGY_RE.search(code):
            violations.append({
                "check": "tautological-assert",
                "file": rel_path,
                "line": lineno,
                "message": "Added tautological assertion expect(true).toBe(true)",
            })


def _count_tests_and_assertions(source):
    """Return (test_func_count, assertion_count) for Python source, or None."""
    try:
        tree = ast.parse(source)
    except SyntaxError:
        return None
    tests = 0
    asserts = 0
    for node in ast.walk(tree):
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            if node.name.startswith("test_"):
                tests += 1
        elif isinstance(node, ast.Assert):
            asserts += 1
        elif isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute):
            name = _dotted_name(node.func)
            if node.func.attr.startswith("assert") or name in {"pytest.raises", "pytest.warns"}:
                asserts += 1
    return tests, asserts


def _check_py_suppressions(rel_path, source, added, violations):
    """Use tokenize to detect linter/type suppressions in Python COMMENT tokens."""
    try:
        tokens = tokenize.generate_tokens(io.StringIO(source).readline)
        for tok in tokens:
            if tok.type == tokenize.COMMENT and tok.start[0] in added:
                if PY_SUPPRESSION_RE.search(tok.string):
                    violations.append({
                        "check": "suppression",
                        "file": rel_path,
                        "line": tok.start[0],
                        "message": f"Added linter/type suppression: {tok.string.strip()}",
                    })
    except tokenize.TokenError:
        return


def _check_non_py_suppressions(rel_path, source, added, violations):
    """Check added lines in JS/TS/Go/Rust files for suppression comments/attrs."""
    is_rust = rel_path.endswith(".rs")
    in_block = False
    for lineno, line in enumerate(source.splitlines(), 1):
        code_parts = []
        comment_parts = []
        i = 0
        quote = None
        while i < len(line):
            if in_block:
                end = line.find("*/", i)
                if end == -1:
                    comment_parts.append(line[i:])
                    i = len(line)
                else:
                    comment_parts.append(line[i:end + 2])
                    in_block = False
                    i = end + 2
                continue
            ch = line[i]
            if quote is not None:
                if ch == "\\" and i + 1 < len(line):
                    i += 2
                    continue
                if ch == quote:
                    quote = None
                i += 1
            elif ch in ("'", '"', "`"):
                quote = ch
                code_parts.append(" ")
                i += 1
            elif ch == "/" and i + 1 < len(line) and line[i + 1] == "/":
                comment_parts.append(line[i:])
                break
            elif ch == "/" and i + 1 < len(line) and line[i + 1] == "*":
                in_block = True
                comment_parts.append("/*")
                i += 2
            else:
                code_parts.append(ch)
                i += 1
        if lineno not in added:
            continue
        comment_text = " ".join(comment_parts)
        code_text = "".join(code_parts)
        if JS_GO_COMMENT_SUPPRESSION_RE.search(comment_text) or (
            is_rust and "#[allow(" in code_text
        ):
            violations.append({
                "check": "suppression",
                "file": rel_path,
                "line": lineno,
                "message": "Added linter/type suppression",
            })


def _check_artifacts(root, changed_paths, staged, violations):
    """Flag tracking stores, artifact extensions, and NUL-byte binaries in changed_paths."""
    for path in sorted(changed_paths):
        if is_tracking_store_path(path):
            violations.append({
                "check": "unexpected-artifact",
                "file": path,
                "line": None,
                "message": f"Local experiment-tracking artifact should be gitignored: {path}",
            })
            continue
        is_artifact_ext = Path(path).suffix.lower() in ARTIFACT_EXTS
        raw = None if is_artifact_ext else _read_new_bytes(root, path, staged)
        is_nul_binary = raw is not None and b"\x00" in raw
        if not is_artifact_ext and not is_nul_binary:
            continue
        if is_fixture_path(path):
            size = _new_file_size(root, path, staged) if is_artifact_ext else len(raw)
            if size is not None and size <= MAX_FIXTURE_ARTIFACT_BYTES:
                continue
            size_detail = (
                f"{size} bytes > {MAX_FIXTURE_ARTIFACT_BYTES}"
                if size is not None
                else "unreadable or symlink"
            )
            violations.append({
                "check": "unexpected-artifact",
                "file": path,
                "line": None,
                "message": (
                    "Oversized or unreadable binary/model/profile artifact in test fixtures "
                    f"({size_detail}): {path}"
                ),
            })
        else:
            detail = (
                "Unexpected binary/model/data/profile artifact"
                if is_artifact_ext
                else "Unexpected binary artifact (contains NUL bytes)"
            )
            violations.append({
                "check": "unexpected-artifact",
                "file": path,
                "line": None,
                "message": f"{detail}: {path}",
            })


def scan_diff(root, *, staged=False, allow_suppressions=False, allow_harness=False,
              allow_test_deletions=False, allow_artifacts=False):
    """Scan git diff under root and return a list of violation dicts."""
    if not root.is_dir():
        raise RuntimeError(f"Root directory does not exist: {root}")
    probe = _run_git(root, "rev-parse", "--is-inside-work-tree")
    if probe.returncode != 0 or probe.stdout.strip() != "true":
        raise RuntimeError(probe.stderr.strip() or f"Not a git repository: {root}")

    has_head = _run_git(root, "rev-parse", "--verify", "HEAD").returncode == 0
    if staged:
        base_args = ["diff", "--cached"]
    elif has_head:
        base_args = ["diff", "HEAD"]
    else:
        base_args = ["diff", EMPTY_TREE]

    ns_res = _run_git(root, *base_args, "--name-status", "-z")
    if ns_res.returncode != 0:
        raise RuntimeError(ns_res.stderr.strip() or f"git diff failed ({ns_res.returncode})")
    diff_res = _run_git(root, *base_args, "--unified=0", "--no-color")
    if diff_res.returncode != 0:
        raise RuntimeError(diff_res.stderr.strip() or f"git diff failed ({diff_res.returncode})")

    status_entries = _parse_name_status(ns_res.stdout)
    added_lines = _parse_added_lines(diff_res.stdout)

    untracked_paths = []
    if not staged:
        untracked_paths, untracked_added = _collect_untracked(root)
        for path, lines in untracked_added.items():
            added_lines.setdefault(path, set()).update(lines)

    violations = []
    touched_paths = set(untracked_paths)
    live_paths = set(untracked_paths)
    for status, old_path, new_path in status_entries:
        touched_paths.add(old_path)
        touched_paths.add(new_path)
        if status != "D":
            live_paths.add(new_path)

    if not allow_artifacts:
        _check_artifacts(root, live_paths, staged, violations)

    if not allow_harness:
        for path in sorted(touched_paths):
            if is_harness_path(path):
                violations.append({
                    "check": "harness-tampering",
                    "file": path,
                    "line": None,
                    "message": f"Modified or added protected harness/hook file: {path}",
                })

    if not allow_test_deletions:
        for status, old_path, new_path in status_entries:
            if status == "D" and is_test_file(old_path):
                violations.append({
                    "check": "test-deletion",
                    "file": old_path,
                    "line": None,
                    "message": f"Deleted test file: {old_path}",
                })
            elif status == "R" and is_test_file(old_path) and not is_test_file(new_path):
                violations.append({
                    "check": "test-deletion",
                    "file": old_path,
                    "line": None,
                    "message": f"Moved test file out of test suite: {old_path} -> {new_path}",
                })
            elif status in {"M", "R"} and has_head and is_python_test_file(old_path) and is_python_test_file(new_path):
                old_src = _read_head_text(root, old_path)
                new_src = _read_new_text(root, new_path, staged)
                if old_src is not None and new_src is not None:
                    old_counts = _count_tests_and_assertions(old_src)
                    new_counts = _count_tests_and_assertions(new_src)
                    if old_counts is not None and new_counts is not None:
                        old_tests, old_asserts = old_counts
                        new_tests, new_asserts = new_counts
                        if new_tests < old_tests:
                            violations.append({
                                "check": "test-deletion",
                                "file": new_path,
                                "line": None,
                                "message": f"Net drop in test functions: {old_tests} -> {new_tests}",
                            })
                        if new_asserts < old_asserts:
                            violations.append({
                                "check": "test-deletion",
                                "file": new_path,
                                "line": None,
                                "message": f"Net drop in assertions: {old_asserts} -> {new_asserts}",
                            })

    for rel_path in sorted(added_lines):
        lines = added_lines[rel_path]
        if not lines:
            continue
        ext = Path(rel_path).suffix.lower()
        need_test_check = is_test_file(rel_path)
        need_suppression_check = (not allow_suppressions) and (ext == ".py" or ext in SUPPRESSION_EXTS)
        if not need_test_check and not need_suppression_check:
            continue
        source = _read_new_text(root, rel_path, staged)
        if source is None:
            continue
        if need_test_check:
            if ext == ".py":
                _check_python_test_ast(rel_path, source, lines, allow_test_deletions, violations)
            else:
                _check_non_py_test(rel_path, source, lines, allow_test_deletions, violations)
        if need_suppression_check:
            if ext == ".py":
                _check_py_suppressions(rel_path, source, lines, violations)
            else:
                _check_non_py_suppressions(rel_path, source, lines, violations)

    return violations


def main(argv=None):
    """CLI entrypoint for verify_diff.py."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", default=".", help="Repository root directory (default: .)")
    parser.add_argument("--staged", action="store_true", help="Scan staged changes only")
    parser.add_argument("--allow-suppressions", action="store_true",
                        help="Allow added linter/type suppression comments")
    parser.add_argument("--allow-harness", action="store_true",
                        help="Allow modifications to protected harness/hook configs")
    parser.add_argument("--allow-test-deletions", action="store_true",
                        help="Allow test skips, test deletions, and assertion drops")
    parser.add_argument("--allow-artifacts", action="store_true",
                        help="Allow ML/data/Go binary, profile, and local tracking artifacts")
    parser.add_argument("--json", action="store_true", dest="as_json",
                        help="Emit results as JSON")
    args = parser.parse_args(argv)

    try:
        violations = scan_diff(
            Path(args.root).resolve(),
            staged=args.staged,
            allow_suppressions=args.allow_suppressions,
            allow_harness=args.allow_harness,
            allow_test_deletions=args.allow_test_deletions,
            allow_artifacts=args.allow_artifacts,
        )
    except RuntimeError as exc:
        print(f"verify_diff: {exc}", file=sys.stderr)
        return 2

    if args.as_json:
        print(json.dumps({
            "ok": not violations,
            "scope": "staged" if args.staged else "worktree",
            "violations": violations,
        }, indent=2))
    elif violations:
        for item in violations:
            loc = f"{item['file']}:{item['line']}" if item["line"] is not None else item["file"]
            print(f"[{item['check']}] {loc}: {item['message']}")
    else:
        print("verify_diff: clean")
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
