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
import importlib.util
import json
import re
import shutil
import sys
from pathlib import Path

KIT = Path(__file__).resolve().parent.parent
MANIFEST = Path(".agent-workflow") / "kit.json"
SCRATCH = ("*.swp", "*~", ".#*", "*.orig", "*.rej", ".DS_Store", "*.pyc")

# Adapter name -> (kit folder, host directories). One entry per adapter; the
# scripts, skills and the entry file are the only things that differ between hosts.
ADAPTERS = {
    "codex": {"folder": "adapters/codex", "skills": ".agents/skills",
              "scripts": ".codex/scripts", "entry": "AGENTS.md"},
    "claude": {"folder": "adapters/claude_code", "skills": ".claude/skills",
               "scripts": ".claude/scripts", "entry": "CLAUDE.md"},
    "cursor": {"folder": "adapters/cursor", "skills": ".cursor/skills",
               "scripts": ".cursor/scripts", "entry": ".cursor/rules/00-global.mdc"},
    "zcode": {"folder": "adapters/glm", "skills": ".zcode/skills",
              "scripts": ".zcode/scripts", "entry": "AGENTS.md"},
    # OpenCode has no skills or scripts to place: its roles and rights are
    # generated into a single config by adapters/opencode/run.py, so the installer
    # ships that generator and its prompts instead of a host-specific layout.
    "opencode": {"folder": "adapters/opencode", "skills": None,
                 "scripts": None, "entry": None},
    # Antigravity reads agents from .agents/agents/<name>/agent.md, not .gemini/agents/.
    "antigravity": {"folder": "adapters/antigravity", "skills": ".agents/skills",
                    "scripts": ".agents/scripts", "entry": "AGENTS.md"},
}

# Paths a project owns: never overwritten once the project has its own version.
# On a fresh install the kit still seeds checks.json, or run_checks.py has nothing
# to read and fails on the first call.
PROJECT_OWNED = {"quality.yml"}
SEEDED = {"checks.json", "loadout.json"}
SKILL_SLUG_RE = re.compile(r"^[a-z0-9][a-z0-9-]{1,63}$")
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


def available_packs(kit=KIT):
    """Return the sorted tuple of pack directory names under kit/packs containing pack.json."""
    packs_dir = kit / "packs"
    if not packs_dir.is_dir():
        return ()
    return tuple(
        entry.name
        for entry in sorted(packs_dir.iterdir())
        if entry.is_dir()
        and not entry.name.startswith(".")
        and not is_scratch(entry)
        and (entry / "pack.json").is_file()
    )


def codex_openai_yaml(skill_text):
    """Return Codex agents/openai.yaml bytes honoring disable-model-invocation."""
    frontmatter = re.match(r"^---\r?\n(.*?)\r?\n---(?:\r?\n|$)", skill_text, re.S)
    disabled = bool(
        frontmatter
        and re.search(
            r"^[ \t]*disable-model-invocation[ \t]*:[ \t]*true[ \t]*(?:#.*)?$",
            frontmatter[1],
            re.M | re.I,
        )
    )
    allow = "false" if disabled else "true"
    return f"policy:\n  allow_implicit_invocation: {allow}\n".encode("utf-8")


def resolve_packs(requested, clear_packs, previous, available, parser):
    """Resolve effective pack names from CLI flags and the previous manifest."""
    tokens = []
    for entry in requested or ():
        for part in entry.split(","):
            token = part.strip()
            if token:
                tokens.append(token)
    if clear_packs and tokens:
        parser.error("cannot combine --pack and --clear-packs")
    if clear_packs:
        return []
    if tokens:
        chosen = set(available) if "all" in tokens else set()
        for token in tokens:
            if token == "all":
                continue
            if token not in available:
                avail = ", ".join(available) or "none"
                parser.error(f"unknown pack: {token} (available: {avail})")
            chosen.add(token)
        return [pack for pack in available if pack in chosen]
    prev_packs = previous.get("packs", [])
    if isinstance(prev_packs, list) and all(isinstance(p, str) for p in prev_packs):
        prev_set = set(prev_packs)
        return [pack for pack in available if pack in prev_set]
    return []


def _apply_packs(files, adapter, spec, kit, packs):
    """Overlay enabled domain packs onto the planned destination map."""
    available = set(available_packs(kit))
    routing_chunks = []
    for pack_name in packs:
        if pack_name not in available:
            raise ValueError(f"unknown pack: {pack_name}")
        pack_dir = kit / "packs" / pack_name
        profiles_dir = pack_dir / "profiles"
        if profiles_dir.is_dir():
            for source in sorted(profiles_dir.rglob("*")):
                if not source.is_file() or is_scratch(source):
                    continue
                dest = Path(".agent-workflow/profiles") / source.relative_to(profiles_dir)
                if dest in files:
                    raise ValueError(f"pack profile collision: {dest}")
                files[dest] = source.read_bytes()
        routing_file = pack_dir / "routing.md"
        if routing_file.is_file():
            chunk = routing_file.read_text(encoding="utf-8").strip()
            if chunk:
                routing_chunks.append(chunk)
        if spec["skills"] is not None:
            skills_dir = pack_dir / "skills_folder"
            if skills_dir.is_dir():
                for source in sorted(skills_dir.rglob("*")):
                    if not source.is_file() or is_scratch(source):
                        continue
                    rel = source.relative_to(skills_dir)
                    dest = Path(spec["skills"]) / rel
                    if dest in files:
                        raise ValueError(f"pack skill collision: {dest}")
                    files[dest] = source.read_bytes()
                    if adapter == "codex" and source.name == "SKILL.md" and len(rel.parts) == 2:
                        files[dest.parent / "agents/openai.yaml"] = codex_openai_yaml(
                            source.read_text(encoding="utf-8")
                        )
    routing_path = Path(".agent-workflow/SKILL_ROUTING.md")
    if routing_chunks and routing_path in files:
        base_routing = files[routing_path].decode("utf-8").rstrip("\n")
        files[routing_path] = (base_routing + "\n\n" + "\n\n".join(routing_chunks) + "\n").encode("utf-8")


def _load_loadout_module():
    """Import sibling loadout module safely across CLI, importlib, and package runs."""
    if __package__:
        from . import loadout
        return loadout
    loadout_path = Path(__file__).resolve().with_name("loadout.py")
    for mod_name in ("kit_loadout", "loadout"):
        existing = sys.modules.get(mod_name)
        existing_file = getattr(existing, "__file__", None)
        if existing is not None and existing_file and Path(existing_file).resolve() == loadout_path:
            return existing
    try:
        import loadout
        if Path(getattr(loadout, "__file__", "")).resolve() == loadout_path:
            return loadout
    except ImportError:
        pass
    spec = importlib.util.spec_from_file_location("kit_loadout", loadout_path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules["kit_loadout"] = mod
    spec.loader.exec_module(mod)
    return mod


def _apply_custom_skills(files, adapter, spec, custom_skills):
    """Add validated custom skills (and Codex sidecar YAML) to the destination map."""
    skills_root = Path(spec["skills"])
    for name, content in custom_skills:
        if not isinstance(name, str) or not SKILL_SLUG_RE.fullmatch(name):
            raise ValueError(f"invalid custom skill name: {name!r}")
        dest = skills_root / name / "SKILL.md"
        if dest in files:
            raise ValueError(f"custom skill collision: {dest}")
        if isinstance(content, bytes):
            md_bytes = content
            md_text = content.decode("utf-8")
        elif isinstance(content, str):
            md_bytes = content.encode("utf-8")
            md_text = content
        else:
            raise ValueError(f"custom skill content for {name!r} must be str or bytes")
        files[dest] = md_bytes
        if adapter == "codex":
            files[dest.parent / "agents/openai.yaml"] = codex_openai_yaml(md_text)


def plan(adapter, kit=KIT, packs=(), disabled_skills=(), custom_skills=(), loadout_md=None):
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
    else:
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

    if packs:
        _apply_packs(files, adapter, spec, kit, packs)
    if custom_skills and spec["skills"] is not None:
        _apply_custom_skills(files, adapter, spec, custom_skills)
    if disabled_skills and spec["skills"] is not None:
        disabled_set = set(disabled_skills)
        skills_root = Path(spec["skills"])
        for dest in [
            p for p in files
            if p.is_relative_to(skills_root)
            and p.relative_to(skills_root).parts
            and p.relative_to(skills_root).parts[0] in disabled_set
        ]:
            del files[dest]
    if loadout_md is not None:
        files[Path(".agent-workflow/LOADOUT.md")] = (
            loadout_md.encode("utf-8") if isinstance(loadout_md, str) else loadout_md
        )
    return files


def load_manifest(target):
    """Read the manifest of a previous run, or an empty one."""
    path = target / MANIFEST
    if not path.is_file():
        return {"files": {}, "packs": []}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {"files": {}, "packs": []}
    if not isinstance(data, dict) or not isinstance(data.get("files"), dict):
        return {"files": {}, "packs": []}
    data.setdefault("packs", [])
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


def _next_backup_path(target, relative, reserved):
    """Return the first unused relative backup path for relative under target."""
    base_name = f"{relative.name}.m-agi-bak"
    candidate = relative.with_name(base_name)
    idx = 1
    while candidate in reserved or (target / candidate).exists() or (target / candidate).is_symlink():
        candidate = relative.with_name(f"{base_name}.{idx}")
        idx += 1
    return candidate


def _apply_actions(target, files, actions, dry_run=False, overwrite_conflicts=False):
    """Execute create, update, remove, and optional conflict-overwrite actions."""
    written = {}
    overwritten = []
    backups = []
    remaining_conflicts = []
    reserved_backups = set()

    for relative in actions["create"] + actions["update"]:
        data = files[relative]
        written[relative.as_posix()] = sha256(data)
        if dry_run:
            continue
        destination = target / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes(data)

    for relative in actions["conflict"]:
        destination = target / relative
        if overwrite_conflicts and relative in files and destination.is_file():
            backup_rel = _next_backup_path(target, relative, reserved_backups)
            reserved_backups.add(backup_rel)
            data = files[relative]
            written[relative.as_posix()] = sha256(data)
            overwritten.append(relative.as_posix())
            backups.append(backup_rel.as_posix())
            if not dry_run:
                shutil.copy2(destination, target / backup_rel)
                destination.write_bytes(data)
        else:
            remaining_conflicts.append(relative)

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
    return written, overwritten, backups, remaining_conflicts


def apply(target, files, actions, dry_run=False, overwrite_conflicts=False):
    """Write planned files, remove unedited orphans, and optionally overwrite conflicts with backups."""
    written, _, _, _ = _apply_actions(
        target, files, actions, dry_run=dry_run, overwrite_conflicts=overwrite_conflicts
    )
    return written


def install_files(
    target, files, previous, adapter, packs, kit=KIT, dry_run=False, overwrite_conflicts=False
):
    """Apply a planned file map, rewrite the manifest, and return the install report dict."""
    actions = classify(target, files, previous)
    written, overwritten, backups, remaining_conflicts = _apply_actions(
        target, files, actions, dry_run=dry_run, overwrite_conflicts=overwrite_conflicts
    )

    # Keep entries for conflicted and seeded files so later runs still track
    # them, while dropping unedited orphans and already-missing entries.
    conflicts_set = set(remaining_conflicts)
    merged = {k: v for k, v in previous["files"].items()
              if Path(k) in conflicts_set or is_seeded(Path(k))}
    merged.update(written)

    version_file = Path(kit) / "VERSION"
    version = version_file.read_text(encoding="utf-8").strip() if version_file.is_file() else "unknown"
    if not dry_run:
        manifest = target / MANIFEST
        manifest.parent.mkdir(parents=True, exist_ok=True)
        manifest.write_text(json.dumps(
            {"kit_version": version, "adapter": adapter, "packs": list(packs), "files": merged},
            indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    return {
        "adapter": adapter, "kit_version": version, "packs": list(packs), "dry_run": dry_run,
        "created": [p.as_posix() for p in actions["create"]],
        "updated": [p.as_posix() for p in actions["update"]],
        "removed": [p.as_posix() for p in actions["remove"]],
        "unchanged": len(actions["same"]),
        "conflicts": [p.as_posix() for p in remaining_conflicts],
        "overwritten": overwritten,
        "backups": backups,
    }


def main():
    """Install one adapter and optional domain packs, then print what happened."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, required=True, help="Project to install into")
    parser.add_argument("--adapter", choices=sorted(ADAPTERS), required=True)
    parser.add_argument("--pack", action="append", default=[],
                        help="Optional domain pack to install (repeatable or comma-separated; 'all' for every pack)")
    parser.add_argument("--clear-packs", action="store_true",
                        help="Remove previously installed domain packs")
    parser.add_argument("--loadout", type=Path, default=None,
                        help="Optional loadout JSON file controlling packs, disabled skills, custom skills, and LOADOUT.md")
    parser.add_argument("--dry-run", action="store_true", help="Report without writing")
    parser.add_argument("--overwrite-conflicts", action="store_true",
                        help="Back up conflicted files to <path>.m-agi-bak and overwrite them with kit versions")
    parser.add_argument("--json", action="store_true", help="Print the report as JSON")
    args = parser.parse_args()

    target = args.target.expanduser().resolve()
    if not target.is_dir():
        parser.error(f"--target must be a directory: {target}")

    previous = load_manifest(target)
    avail = available_packs(KIT)
    if args.loadout is not None:
        loadout_path = args.loadout.expanduser().resolve()
        if not loadout_path.is_file():
            parser.error(f"--loadout must be a file: {loadout_path}")
        try:
            raw_loadout = json.loads(loadout_path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, ValueError) as exc:
            parser.error(f"invalid --loadout JSON ({loadout_path}): {exc}")
        if not isinstance(raw_loadout, dict):
            parser.error(f"--loadout must contain a JSON object: {loadout_path}")

        loadout_mod = _load_loadout_module()
        loadout = loadout_mod.normalize_loadout(raw_loadout, kit=KIT, default_adapter=args.adapter)
        # The command line names the adapter and may override the packs.
        loadout["adapter"] = args.adapter
        if args.pack or args.clear_packs:
            loadout["packs"] = resolve_packs(args.pack, args.clear_packs, previous, avail, parser)
        packs = loadout["packs"]
        try:
            files = loadout_mod.plan_files(target, loadout, kit=KIT)
        except ValueError as exc:
            parser.error(f"invalid --loadout: {exc}")
    else:
        loadout = None
        packs = resolve_packs(args.pack, args.clear_packs, previous, avail, parser)
        files = plan(args.adapter, kit=KIT, packs=packs)
    report = install_files(
        target,
        files,
        previous,
        args.adapter,
        packs,
        kit=KIT,
        dry_run=args.dry_run,
        overwrite_conflicts=args.overwrite_conflicts,
    )
    if loadout is not None and not args.dry_run:
        loadout_mod.write_loadout(target, loadout)
    version = report["kit_version"]
    if args.json:
        print(json.dumps(report, indent=2, ensure_ascii=False))
    else:
        packs_tag = f" [packs: {', '.join(packs)}]" if packs else ""
        state = " (dry run)" if args.dry_run else ""
        overwritten_tag = f", {len(report['overwritten'])} overwritten" if report["overwritten"] else ""
        print(f"{args.adapter} {version}{packs_tag}{state}: "
              f"{len(report['created'])} created, {len(report['updated'])} updated, "
              f"{len(report['removed'])} removed, "
              f"{report['unchanged']} unchanged, {len(report['conflicts'])} conflicts{overwritten_tag}")
        for path, backup in zip(report["overwritten"], report["backups"]):
            print(f"  overwritten: {path} (backup: {backup})")
        for path in report["conflicts"]:
            print(f"  conflict: {path} — kept as is, resolve before declaring done")
        if not args.dry_run:
            print(f"  manifest: {MANIFEST}")
    return 1 if report["conflicts"] else 0


if __name__ == "__main__":
    sys.exit(main())
