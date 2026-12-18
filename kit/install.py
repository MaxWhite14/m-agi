#!/usr/bin/env python3
"""Install one adapter of the kit into a target project, idempotently.

Every installed file is recorded with its hash in .agent-workflow/kit.json. On the
next run that record tells a kit-owned file (same hash: safe to update) from one
the user edited (different hash: a conflict, left alone and reported).

    python3 -B kit/install.py --target /path/to/project --adapter codex
    python3 -B kit/install.py --target . --adapter codex --dry-run

Exit codes: 0 installed (possibly with conflicts), 1 a conflict or a failed check,
2 bad arguments. Conflicts never block the rest of the installation.
"""
import argparse
import fnmatch
import hashlib
import json
import sys
from pathlib import Path

KIT = Path(__file__).resolve().parent.parent
MANIFEST = Path(".agent-workflow") / "kit.json"
SCRATCH = ("*.swp", "*~", ".#*", "*.orig", "*.rej", ".DS_Store", "*.pyc")

# Adapter name -> (kit folder, host directories). One entry per adapter; the
# scripts, skills and the entry file are the only things that differ between hosts.
ADAPTERS = {
    "codex": {"folder": "codex_workflow", "skills": ".agents/skills",
              "scripts": ".codex/scripts", "entry": "AGENTS.md"},
    "claude": {"folder": "claude_code_workflow", "skills": ".claude/skills",
               "scripts": ".claude/scripts", "entry": "CLAUDE.md"},
    "cursor": {"folder": "cursor_workflow", "skills": ".cursor/skills",
               "scripts": ".cursor/scripts", "entry": ".cursor/rules/00-global.mdc"},
    "zcode": {"folder": "glm_workflow", "skills": ".zcode/skills",
              "scripts": ".zcode/scripts", "entry": "AGENTS.md"},
    # OpenCode has no skills or scripts to place: its roles and rights are
    # generated into a single config by opencode_workflow/run.py, so the installer
    # ships that generator and its prompts instead of a host-specific layout.
    "opencode": {"folder": "opencode_workflow", "skills": None,
                 "scripts": None, "entry": None},
    # Antigravity reads agents from .agents/agents/<name>/agent.md, not .gemini/agents/.
    "antigravity": {"folder": "antigravity_workflow", "skills": ".agents/skills",
                    "scripts": ".agents/scripts", "entry": "AGENTS.md"},
}

# Paths a project owns: never overwritten once the project has its own version.
# On a fresh install the kit still seeds checks.json, or run_checks.py has nothing
# to read and fails on the first call.
PROJECT_OWNED = {"quality.yml"}
SEEDED = {"checks.json"}
HOST_LABELS = {
    "claude": "Claude Code",
    "codex": "Codex",
    "cursor": "Cursor",
    "zcode": "ZCode",
    "antigravity": "Antigravity",
    "opencode": "OpenCode",
}


def filter_swarm_for_host(text, tool):
    """Return SWARM.md text with Host mechanics narrowed to tool and its fallback."""
    label = HOST_LABELS.get(tool)
    if label is None:
        return text
    heading = "## Host mechanics\n"
    if text.startswith(heading):
        heading_start = 0
    else:
        idx = text.find("\n" + heading)
        if idx == -1:
            return text
        heading_start = idx + 1
    body_start = heading_start + len(heading)
    next_heading = text.find("\n## ", body_start)
    body = text[body_start:] if next_heading == -1 else text[body_start:next_heading]
    suffix = "" if next_heading == -1 else text[next_heading:]

    core = body.rstrip("\n")
    trailing = body[len(core):]
    preamble, blocks = [], []
    for line in core.splitlines(keepends=True):
        if line.startswith("- "):
            blocks.append([line])
        elif blocks:
            blocks[-1].append(line)
        else:
            preamble.append(line)

    rendered = ["".join(block).rstrip("\n") for block in blocks]
    target_prefix = f"- {label}:"
    if not any(block.startswith(target_prefix) for block in rendered):
        return text
    kept = [
        block for block in rendered
        if block.startswith(target_prefix) or block.startswith("- Delegation disabled")
    ]
    return text[:body_start] + "".join(preamble) + "\n".join(kept) + trailing + suffix

# Minimal project checks: the kit's own tests do not belong here, they test the kit.
# A project fills this in with its own commands.
CHECKS_TEMPLATE = {
    "checks": [
        {"id": "code-map",
         "command": ["python3", "-B", ".agent-workflow/evals/check_code_map.py"],
         "cwd": "."},
    ],
}


def sha256(data):
    """Return the hex digest of a file's bytes."""
    return hashlib.sha256(data).hexdigest()


def is_scratch(path):
    """Return True for editor/scratch artefacts that should not be installed."""
    return "__pycache__" in path.parts or any(fnmatch.fnmatch(path.name, p) for p in SCRATCH)


def is_seeded(relative):
    """Return True when relative is a kit-seeded user-editable file under .agent-workflow/."""
    return (len(relative.parts) > 1 and relative.parts[0] == ".agent-workflow"
            and relative.relative_to(".agent-workflow").as_posix() in SEEDED)


def plan(adapter, kit=KIT):
    """Map every destination path inside the target to its source bytes."""
    spec = ADAPTERS[adapter]
    base = kit / spec["folder"]
    files = {}

    def add(source, relative):
        if source.is_file():
            files[Path(relative)] = source.read_bytes()

    files[Path(".agent-workflow/checks.json")] = (json.dumps(CHECKS_TEMPLATE, indent=2) + "\n").encode()

    # Shared rules go to .agent-workflow/ for every adapter. OpenCode carries no
    # common/ folder, so fall back to shared/ (excluding skills and DOD).
    common_root = base / "common" if (base / "common").is_dir() else kit / "shared"
    for source in sorted(common_root.rglob("*")):
        if not source.is_file() or is_scratch(source):
            continue
        rel = source.relative_to(common_root)
        name = rel.as_posix()
        if common_root == kit / "shared" and (rel.parts[0] == "skills_folder" or name == "DEFINITION_OF_DONE.md"):
            continue
        if name not in PROJECT_OWNED:
            if adapter == "opencode" and name == "SWARM.md":
                filtered = filter_swarm_for_host(source.read_text(encoding="utf-8"), "opencode")
                files[Path(".agent-workflow") / name] = filtered.encode("utf-8")
            else:
                add(source, Path(".agent-workflow") / name)

    # A project needs the map check even on a fresh install: run_checks.py reads
    # checks.json on the first call, and the template above points at this file.
    add(kit / "evals" / "check_code_map.py", ".agent-workflow/evals/check_code_map.py")

    # OpenCode carries no common/ folder: run.py generates the config from the
    # kit's own prompts, so the installer places the generator and its inputs.
    if spec["skills"] is None:
        for source in sorted(base.rglob("*")):
            if source.is_file() and not is_scratch(source):
                add(source, Path(".agent-workflow/opencode") / source.relative_to(base))
        return files
    add(base / "DEFINITION_OF_DONE.md", "DEFINITION_OF_DONE.md")
    add(base / spec["entry"].replace(".cursor/rules/", "rules_folder/"),
        spec["entry"]) if adapter == "cursor" else add(base / spec["entry"], spec["entry"])
    for source in sorted((base / "skills_folder").rglob("*")):
        if source.is_file() and not is_scratch(source):
            add(source, Path(spec["skills"]) / source.relative_to(base / "skills_folder"))
    for source in sorted((base / "scripts_folder").rglob("*")):
        if source.is_file() and not is_scratch(source):
            add(source, Path(spec["scripts"]) / source.relative_to(base / "scripts_folder"))
    # Antigravity ships worker roles as .agents/agents/<name>/agent.md; Claude's
    # agents_folder is an optional library.
    roles = base / "agents_folder"
    if roles.is_dir() and adapter in {"zcode", "antigravity"}:
        for source in sorted(roles.glob("*.md")):
            if source.name != "README.md":
                if adapter == "antigravity":
                    add(source, Path(".agents/agents") / source.stem / "agent.md")
                else:
                    add(source, Path(".zcode/agents") / source.name)
    if adapter == "claude":
        swarm = sorted(roles.glob("swarm-*.md")) if roles.is_dir() else []
        for source in swarm:
            add(source, Path(".claude/agents") / source.name)
    return files


def load_manifest(target):
    """Read the manifest of a previous run, or an empty one."""
    path = target / MANIFEST
    if not path.is_file():
        return {"files": {}}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {"files": {}}
    if not isinstance(data, dict) or not isinstance(data.get("files"), dict):
        return {"files": {}}
    return data


def classify(target, files, previous):
    """Split destinations into create, update, remove, conflict and same by recorded hash."""
    result = {"create": [], "update": [], "conflict": [], "same": [], "remove": []}
    for relative, data in sorted(files.items()):
        digest = sha256(data)
        destination = target / relative
        recorded = previous["files"].get(relative.as_posix())
        if not destination.exists():
            result["create"].append(relative)
        elif is_seeded(relative) and destination.is_file():
            result["same"].append(relative)
        elif destination.is_file() and sha256(destination.read_bytes()) == digest:
            result["same"].append(relative)
        elif recorded is None:
            # Present but never installed by us: the user's own file.
            result["conflict"].append(relative)
        elif destination.is_file() and recorded == sha256(destination.read_bytes()):
            result["update"].append(relative)
        else:
            result["conflict"].append(relative)
    for rel_str, recorded_hash in sorted(previous["files"].items()):
        relative = Path(rel_str)
        if relative in files or is_seeded(relative):
            continue
        destination = target / relative
        if not destination.exists():
            continue
        if destination.is_file() and sha256(destination.read_bytes()) == recorded_hash:
            result["remove"].append(relative)
        else:
            result["conflict"].append(relative)
    return result


def apply(target, files, actions, dry_run=False):
    """Write planned files, remove unedited orphans, and return the new manifest entries."""
    written = {}
    for relative in actions["create"] + actions["update"]:
        data = files[relative]
        written[relative.as_posix()] = sha256(data)
        if dry_run:
            continue
        destination = target / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes(data)
    for relative in actions["same"]:
        written[relative.as_posix()] = sha256(files[relative])
    if not dry_run:
        for relative in actions.get("remove", []):
            destination = target / relative
            if destination.is_file():
                destination.unlink()
            parent = destination.parent
            while parent != target and parent.is_relative_to(target) and parent.is_dir():
                if any(parent.iterdir()):
                    break
                parent.rmdir()
                parent = parent.parent
    return written


def main():
    """Install one adapter and print what happened."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, required=True, help="Project to install into")
    parser.add_argument("--adapter", choices=sorted(ADAPTERS), required=True)
    parser.add_argument("--dry-run", action="store_true", help="Report without writing")
    parser.add_argument("--json", action="store_true", help="Print the report as JSON")
    args = parser.parse_args()

    target = args.target.expanduser().resolve()
    if not target.is_dir():
        parser.error(f"--target must be a directory: {target}")

    files = plan(args.adapter)
    previous = load_manifest(target)
    actions = classify(target, files, previous)
    written = apply(target, files, actions, dry_run=args.dry_run)

    # Keep entries for conflicted and seeded files so later runs still track
    # them, while dropping unedited orphans and already-missing entries.
    conflicts_set = set(actions["conflict"])
    merged = {k: v for k, v in previous["files"].items()
              if Path(k) in conflicts_set or is_seeded(Path(k))}
    merged.update(written)

    version = (KIT / "VERSION").read_text(encoding="utf-8").strip()
    if not args.dry_run:
        manifest = target / MANIFEST
        manifest.parent.mkdir(parents=True, exist_ok=True)
        manifest.write_text(json.dumps(
            {"kit_version": version, "adapter": args.adapter, "files": merged},
            indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    report = {
        "adapter": args.adapter, "kit_version": version, "dry_run": args.dry_run,
        "created": [p.as_posix() for p in actions["create"]],
        "updated": [p.as_posix() for p in actions["update"]],
        "removed": [p.as_posix() for p in actions["remove"]],
        "unchanged": len(actions["same"]),
        "conflicts": [p.as_posix() for p in actions["conflict"]],
    }
    if args.json:
        print(json.dumps(report, indent=2, ensure_ascii=False))
    else:
        state = " (dry run)" if args.dry_run else ""
        print(f"{args.adapter} {version}{state}: "
              f"{len(report['created'])} created, {len(report['updated'])} updated, "
              f"{len(report['removed'])} removed, "
              f"{report['unchanged']} unchanged, {len(report['conflicts'])} conflicts")
        for path in report["conflicts"]:
            print(f"  conflict: {path} — kept as is, resolve before declaring done")
        if not args.dry_run:
            print(f"  manifest: {MANIFEST}")
    return 1 if report["conflicts"] else 0


if __name__ == "__main__":
    sys.exit(main())
