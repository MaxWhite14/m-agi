#!/usr/bin/env python3
"""Check metadata, references and generated parity across all kits."""
import fnmatch
import importlib.util
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def _adapter_folders():
    """Read the adapter list from scripts/sync_kit.py so it has a single definition."""
    spec = importlib.util.spec_from_file_location("kit_adapters", ROOT / "scripts" / "sync_kit.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return {name: ROOT / folder for name, folder in module.ADAPTERS.items()}


SETS = _adapter_folders()
REQUIRED_FILES = (
    "VERSION", "CHANGELOG.md", "LICENSE", "README.md", "scripts/sync_kit.py",
    "shared/WORKFLOW.md", "shared/DEFINITION_OF_DONE.md", "shared/QUALITY.md",
    "shared/scripts/run_checks.py", "shared/SKILL_ROUTING.md",
    "shared/THIRD_PARTY_SKILLS.md",
    "shared/profiles/ml-backend.md", "shared/profiles/frontend.md",
    "shared/templates/DESIGN.md", "shared/scripts/skill_catalog.py",
    "shared/SWARM.md", "shared/WORK.md", "shared/VERIFICATION.md", "shared/MEMORY.md",
    "adapters/glm/agents_folder/scout.md", "adapters/glm/agents_folder/developer.md",
    "adapters/glm/agents_folder/checker.md", "adapters/glm/hooks_folder/review_command.py",
    "adapters/glm/hooks_folder/policy.json", "adapters/glm/hooks_folder/config.example.json",
    "scripts/security/verify_diff.py",
    "adapters/antigravity/hooks_folder/hooks.example.json",
    "adapters/antigravity/hooks_folder/precommit_guard.py")
# Paths a project creates itself; references to them have no kit source.
LOCAL_REFS = {
    "checks.json", "kit.json", "loadout.json", "LOADOUT.md",
    "opencode", "opencode/", "evals/check_code_map.py",
}
MAX_DESCRIPTION = 1024  # Agent Skills specification limit
SCRATCH_PATTERNS = ("*.swp", "*~", ".#*", "*.orig", "*.rej", ".DS_Store", "*.pyc")
OBSOLETE_PATTERNS = (r"commands_folder", r"\.claude/commands", r"(?<![\w/])/review(?![\w-])")
errors = []


def err(message):
    errors.append(message)


def skill_names(base):
    """Validate each skill folder under base and return the set of skill names."""
    names = set()
    for folder in sorted((base / "skills_folder").glob("*")):
        if not folder.is_dir():
            continue
        names.add(folder.name)
        path = folder / "SKILL.md"
        if not path.exists():
            err(f"{folder}: missing SKILL.md")
            continue
        text = path.read_text(encoding="utf-8")
        match = re.match(r"^---\n(.*?)\n---\n(.*)", text, re.S)
        if not match:
            err(f"{path}: missing frontmatter")
            continue
        fields = dict(re.findall(r"^(name|description):[ \t]*(.*)$", match[1], re.M))
        description = fields.get("description", "").strip()
        if re.fullmatch(r"[>|][-+]?", description):
            err(f"{path}: folded/literal YAML description is not supported")
        elif fields.get("name") != folder.name or not description.strip(' "\''):
            err(f"{path}: name/description missing or invalid")
        body = match[2]
        # Check a procedure, not a minimum amount of prose.
        if not re.search(r"^## Procedure\n\S", body, re.M) or re.search(r"\[TODO[^\]]*\]", body):
            err(f"{path}: unfinished skill stub / missing procedure")
    return names


def check_descriptions(base, seen=None):
    """Require unique skill descriptions of at most MAX_DESCRIPTION characters."""
    if seen is None:
        seen = {}
    for path in sorted((base / "skills_folder").glob("*/SKILL.md")):
        found = re.search(r"^description:[ \t]*(.*)$", path.read_text(encoding="utf-8"), re.M)
        text = found[1].strip().strip('"\'').strip() if found else ""
        if len(text) > MAX_DESCRIPTION:
            err(f"{path}: description longer than {MAX_DESCRIPTION} characters ({len(text)})")
        if text and text in seen:
            err(f"{path}: duplicate description of {seen[text]}")
        seen.setdefault(text, path.parent.name)
    return seen


def check_compatibility(base):
    """Validate the optional compatibility field against the Agent Skills spec."""
    for path in sorted((base / "skills_folder").glob("*/SKILL.md")):
        text = path.read_text(encoding="utf-8")
        found = re.search(r"^compatibility:[ \t]*(.*)$", text, re.M)
        if not found:
            continue
        value = found[1].strip().strip('"\'')
        if not value:
            err(f"{path}: compatibility is present but empty")
        elif len(value) > 500:
            err(f"{path}: compatibility longer than 500 characters ({len(value)})")


def check_agent_workflow_refs(path, extra_roots=()):
    """Resolve backticked `.agent-workflow/<path>` references to shared/<path> or extra_roots."""
    for ref in re.findall(r"`\.agent-workflow/([^`\s]*)`", path.read_text(encoding="utf-8")):
        if not ref or ref in LOCAL_REFS or re.search(r"[<>*{]", ref):
            continue
        top = ref.split("/", 1)[0]
        exists = (ROOT / "shared" / ref).exists() or any((r / ref).exists() for r in extra_roots)
        if top in {"skills_folder", "DEFINITION_OF_DONE.md"} or not exists:
            err(f"{path}: missing .agent-workflow reference {ref}")


def _is_scratch_entry(path):
    """Return True for hidden, cache, or scratch entries."""
    return (path.name.startswith(".") or "__pycache__" in path.parts
            or any(fnmatch.fnmatch(path.name, pat) for pat in SCRATCH_PATTERNS))


def _check_obsolete_mechanisms(path):
    """Flag references to removed kit mechanisms inside markdown/rule files."""
    text = path.read_text(encoding="utf-8")
    for obsolete in OBSOLETE_PATTERNS:
        if re.search(obsolete, text):
            err(f"{path}: obsolete mechanism {obsolete}")


def check_packs(canonical, seen_descriptions):
    """Validate optional domain packs under ROOT/packs and return (pack_count, skill_count)."""
    packs_dir = ROOT / "packs"
    if not packs_dir.is_dir():
        return (0, 0)
    skill_owners = {name: "shared" for name in canonical}
    profile_owners = {}
    shared_profiles = ROOT / "shared" / "profiles"
    if shared_profiles.is_dir():
        for path in sorted(shared_profiles.rglob("*")):
            if path.is_file() and not _is_scratch_entry(path):
                profile_owners[path.relative_to(shared_profiles).as_posix()] = "shared"

    pack_count = 0
    total_pack_skills = 0
    for pack_dir in sorted(packs_dir.iterdir()):
        if not pack_dir.is_dir() or _is_scratch_entry(pack_dir):
            continue
        pack_count += 1
        manifest_path = pack_dir / "pack.json"
        if not manifest_path.is_file():
            err(f"{pack_dir}: missing pack.json")
        else:
            try:
                meta = json.loads(manifest_path.read_text(encoding="utf-8"))
            except (OSError, ValueError) as exc:
                err(f"{manifest_path}: invalid JSON ({exc})")
                meta = None
            if meta is not None:
                if not isinstance(meta, dict):
                    err(f"{manifest_path}: pack.json must be a JSON object")
                else:
                    if meta.get("name") != pack_dir.name:
                        err(f"{manifest_path}: name must equal {pack_dir.name!r}")
                    desc = meta.get("description")
                    if not isinstance(desc, str) or not desc.strip():
                        err(f"{manifest_path}: description must be a non-empty string")

        skills_dir = pack_dir / "skills_folder"
        if not skills_dir.is_dir():
            err(f"{pack_dir}: missing skills_folder")
        else:
            names = skill_names(pack_dir)
            check_descriptions(pack_dir, seen=seen_descriptions)
            check_compatibility(pack_dir)
            if not names:
                err(f"{skills_dir}: pack must contain at least one skill")
            for name in sorted(names):
                if name in skill_owners:
                    err(f"{skills_dir / name}: skill {name} collides with {skill_owners[name]}")
                else:
                    skill_owners[name] = f"pack:{pack_dir.name}"
            total_pack_skills += len(names)

        pack_profiles = pack_dir / "profiles"
        if pack_profiles.is_dir():
            for path in sorted(pack_profiles.rglob("*")):
                if not path.is_file() or _is_scratch_entry(path):
                    continue
                rel = path.relative_to(pack_profiles).as_posix()
                if rel in profile_owners:
                    err(f"{path}: profile {rel} collides with {profile_owners[rel]}")
                else:
                    profile_owners[rel] = f"pack:{pack_dir.name}"

        for md in sorted(pack_dir.rglob("*.md")):
            if not md.is_file() or _is_scratch_entry(md):
                continue
            check_agent_workflow_refs(md, extra_roots=(pack_dir,))
            _check_obsolete_mechanisms(md)

    return (pack_count, total_pack_skills)


def check_version():
    """Require CHANGELOG's top release and any README title version to equal VERSION."""
    try:
        version = (ROOT / "VERSION").read_text(encoding="utf-8").strip()
        changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
    except OSError:
        return  # reported as a missing kit file
    top = re.search(r"^## \[([^\]]+)\]", changelog, re.M)
    if not top or top[1] != version:
        err(f"CHANGELOG.md top release {top[1] if top else None} != VERSION {version}")
    title = re.search(r"^# .*$", readme, re.M)
    stated = re.search(r"\bv?(\d+\.\d+(?:\.\d+)?)\b", title[0]) if title else None
    if stated and not (version + ".").startswith(stated[1] + "."):
        err(f"README.md title version {stated[1]} != VERSION {version}")


def tree(folder, skip=()):
    """Map relative paths to bytes for real files under folder."""
    return {p.relative_to(folder).as_posix(): p.read_bytes() for p in folder.rglob("*")
            if p.is_file() and "__pycache__" not in p.parts and p.suffix != ".pyc"
            and p.name != ".DS_Store" and p.relative_to(folder).as_posix() not in skip}


def check_self_install(adapter):
    """Compare this repository's own Codex install with adapters/codex."""
    if not (ROOT / ".agent-workflow/WORKFLOW.md").is_file():
        return
    codex = SETS["codex"]
    pairs = ((".agent-workflow", codex / "common", LOCAL_REFS),
             (".agents/skills", codex / "skills_folder", ()),
             (".codex/scripts", codex / "scripts_folder", ()))
    for installed, source, skip in pairs:
        have, want = tree(ROOT / installed, skip), tree(source)
        for rel in sorted(set(have) | set(want)):
            if have.get(rel) != want.get(rel):
                err(f"installed copy drift: {installed}/{rel}")
    done = ROOT / "DEFINITION_OF_DONE.md"
    if not done.is_file() or done.read_bytes() != (codex / "DEFINITION_OF_DONE.md").read_bytes():
        err("installed copy drift: DEFINITION_OF_DONE.md")
    agents = ROOT / "AGENTS.md"
    if adapter is None or not agents.is_file() or not agents.read_bytes().startswith(adapter):
        err("installed copy drift: AGENTS.md")


def check_links(path):
    """Report markdown links whose local targets do not exist."""
    text = path.read_text(encoding="utf-8")
    for link in re.findall(r"\[[^\]]*\]\(([^)]+)\)", text):
        if "://" in link or link.startswith("#"):
            continue
        target = link.split("#", 1)[0]
        if not (path.parent / target).exists():
            err(f"{path}: broken local reference {target}")


def check_roles(base):
    """Check each ZCode role: ZCode loads it only from a valid flat frontmatter."""
    for path in sorted((base / "agents_folder").glob("*.md")):
        if path.name == "README.md":
            continue
        match = re.match(r"^---\n(.*?)\n---\n", path.read_text(encoding="utf-8"), re.S)
        if not match:
            err(f"{path}: missing frontmatter")
            continue
        fields = dict(re.findall(r"^(name|description|tools|injectAgentsMd):[ \t]*(.*)$",
                                 match[1], re.M))
        if fields.get("name") != path.stem:
            err(f"{path}: name must equal the file name")
        plain = fields.get("description", "").strip().strip("\"'")
        if not plain or plain[0] in "[{>|":
            err(f"{path}: description must be plain text on one line")
        tools = [tool.strip() for tool in fields.get("tools", "").split(",") if tool.strip()]
        if not tools or "Agent" in tools:
            err(f"{path}: tools must be listed and must not include Agent")
        if fields.get("injectAgentsMd") != "false":
            err(f"{path}: injectAgentsMd must be false")
        # The kit pins the worker model; ZCode starts a pinned model only with a thought level.
        model = re.search(r"^model:[ \t]*(\S+)$", match[1], re.M)
        level = re.search(r"^thoughtLevel:[ \t]*(\S+)$", match[1], re.M)
        if not (model and level):
            err(f"{path}: model and thoughtLevel must both be set")
        elif "/" not in model[1]:
            err(f"{path}: model must be <provider>/<model-id>")


def _parse_frontmatter(text):
    """Extract simple key-value and list fields from YAML frontmatter."""
    match = re.match(r"^---\n(.*?)\n---\n", text, re.S)
    if not match:
        return None
    fields = {}
    current_list_key = None
    for raw in match[1].splitlines():
        if not raw.strip() or raw.lstrip().startswith("#"):
            continue
        if current_list_key and re.match(r"^[ \t]+-\s+", raw):
            fields[current_list_key].append(raw.split("-", 1)[1].strip().strip("\"'"))
            continue
        if ":" not in raw or raw[0].isspace():
            return None
        key, value = raw.split(":", 1)
        key = key.strip()
        value = value.strip()
        if not key:
            return None
        if value == "":
            fields[key] = []
            current_list_key = key
        elif value.startswith("[") and value.endswith("]"):
            inner = value[1:-1].strip()
            fields[key] = [item.strip().strip("\"'") for item in inner.split(",") if item.strip()] if inner else []
            current_list_key = None
        else:
            fields[key] = value
            current_list_key = None
    return fields


def check_antigravity_roles(base):
    """Check each Antigravity role under agents_folder has valid frontmatter and bounds."""
    agents_dir = base / "agents_folder"
    for role in ("coordinator", "scout", "developer", "checker"):
        if not (agents_dir / f"{role}.md").is_file():
            err(f"{agents_dir}: missing {role}.md")
    if not agents_dir.is_dir():
        return
    for path in sorted(agents_dir.glob("*.md")):
        if path.name == "README.md":
            continue
        fields = _parse_frontmatter(path.read_text(encoding="utf-8"))
        if fields is None:
            err(f"{path}: invalid or missing frontmatter")
            continue
        if fields.get("name") != path.stem:
            err(f"{path}: name must equal the file name")
        desc = fields.get("description", "")
        if not isinstance(desc, str) or not desc.strip("\"'") or desc.strip()[0] in "[{>|":
            err(f"{path}: description must be non-empty plain text")
        allowed_models = {"inherit", "pro"} if path.stem == "coordinator" else {"flash"}
        if fields.get("model") not in allowed_models:
            err(f"{path}: model must be one of {sorted(allowed_models)}")
        tools = fields.get("tools")
        if isinstance(tools, str):
            tools = [t.strip() for t in tools.split(",") if t.strip()]
        if not isinstance(tools, list) or not tools:
            err(f"{path}: tools must be a non-empty list")
        elif path.stem == "coordinator" and any(t in {"edit_file", "write_file"} for t in tools):
            err(f"{path}: coordinator must not list edit_file or write_file in tools")
        if fields.get("subagent") != "true":
            err(f"{path}: subagent must be true")
        if fields.get("mainAgent") != "false":
            err(f"{path}: mainAgent must be false")


def _matcher_covers_run_command(matcher):
    """Return True when a hook matcher string targets run_command."""
    if not isinstance(matcher, str) or not matcher.strip():
        return False
    if matcher == "run_command":
        return True
    try:
        return bool(re.fullmatch(matcher, "run_command"))
    except re.error:
        return False


def _has_antigravity_precommit_hook(config):
    """Return True when config registers a PreToolUse run_command hook for precommit_guard.py."""
    if not isinstance(config, dict):
        return False
    candidates = list(config.values())
    if "PreToolUse" in config:
        candidates.append(config)
    for group in candidates:
        if not isinstance(group, dict):
            continue
        entries = group.get("PreToolUse")
        if not isinstance(entries, list):
            continue
        for entry in entries:
            if not isinstance(entry, dict) or not _matcher_covers_run_command(entry.get("matcher")):
                continue
            hooks = entry.get("hooks")
            if isinstance(hooks, list) and any(
                isinstance(hook, dict) and "precommit_guard.py" in str(hook.get("command", ""))
                for hook in hooks
            ):
                return True
    return False


def check_antigravity_hook(base):
    """Check the optional Antigravity PreToolUse hook config and local guard script."""
    folder = base / "hooks_folder"
    try:
        config = json.loads((folder / "hooks.example.json").read_text(encoding="utf-8"))
        text = (folder / "precommit_guard.py").read_text(encoding="utf-8")
    except (OSError, ValueError) as exc:
        err(f"antigravity hooks_folder: cannot read the hook files ({exc})")
        return
    if not _has_antigravity_precommit_hook(config):
        err("adapters/antigravity/hooks_folder/hooks.example.json: missing PreToolUse run_command hook for precommit_guard.py")
    for forbidden in ("urllib", "socket", "sqlite3", "http", "requests",
                      "os.system", "eval(", "exec(", "popen", "__import__"):
        if forbidden in text:
            err(f"adapters/antigravity/hooks_folder/precommit_guard.py contains {forbidden}")


def check_hook():
    """Check the optional ZCode permission hook: readable JSON, compiling patterns, local code only."""
    folder = SETS["zcode"] / "hooks_folder"
    try:
        policy = json.loads((folder / "policy.json").read_text(encoding="utf-8"))
        config = json.loads((folder / "config.example.json").read_text(encoding="utf-8"))
        text = (folder / "review_command.py").read_text(encoding="utf-8")
    except (OSError, ValueError) as exc:
        err(f"hooks_folder: cannot read the hook files ({exc})")
        return
    for group in ("deny", "sensitive"):
        for rule in policy.get(group, []):
            try:
                re.compile(rule["pattern"])
            except (KeyError, TypeError, re.error) as exc:
                err(f"hooks_folder/policy.json: bad {group} pattern ({exc})")
    hooks = config.get("hooks", {})
    entry = (hooks.get("events", {}).get("PreToolUse") or [{}])[0]
    run = (entry.get("hooks") or [{}])[0] if isinstance(entry, dict) else {}
    command = run.get("command", "") if isinstance(run, dict) else ""
    if hooks.get("enabled") is not True or "${ZCODE_PROJECT_DIR}/.zcode/hooks/review_command.py" not in command:
        err("hooks_folder/config.example.json: the hook is not registered for PreToolUse at user scope")
    for forbidden in ("urllib", "socket", "subprocess", "sqlite3", "http", "requests",
                      "os.system", "eval(", "exec(", "popen", "__import__"):
        if forbidden in text:
            err(f"hooks_folder/review_command.py contains {forbidden}")


def check_opencode():
    """Check the OpenCode adapter, whose roles live in run.py rather than skills."""
    base = ROOT / "adapters" / "opencode"
    required = ("run.py", "README.md", "smoke.md")
    for name in required:
        if not (base / name).is_file():
            err(f"adapters/opencode: missing {name}")
    run_py = base / "run.py"
    if not run_py.is_file():
        return
    text = run_py.read_text(encoding="utf-8")
    missing_prompts = [prompt for prompt in ("astra-planner", "glm-coordinator", "flash-scout",
                                              "flash-developer", "flash-checker")
                       if not (base / "prompts" / f"{prompt}.md").is_file()]
    for prompt in missing_prompts:
        err(f"adapters/opencode: missing prompts/{prompt}.md")
    configured_agents = None
    if not missing_prompts:
        try:
            spec = importlib.util.spec_from_file_location("opencode_run_check", run_py)
            mod = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(mod)
            configured_agents = mod.configuration(
                "a/b", "c/d", "e/f", "g/h", "i/j", "astra-planner")["agent"]
        except Exception as exc:
            err(f"adapters/opencode/run.py: cannot build configuration ({exc})")
            configured_agents = {}
    # The eight roles the README documents; run.py must define every one.
    for role in ("astra-planner", "sol-planner", "glm-planner", "gemini-planner",
                 "glm-coordinator", "flash-scout", "flash-developer", "flash-checker"):
        if f'"{role}"' not in text or (configured_agents is not None and role not in configured_agents):
            err(f"adapters/opencode/run.py: role {role} is not defined")
    if configured_agents is not None:
        checker = configured_agents.get("flash-checker")
        if checker and checker.get("permission", {}).get("edit") != {"*": "deny"}:
            err("adapters/opencode/run.py: flash-checker must be configured with read_only=True")
    elif not re.search(r'"flash-checker"\s*:\s*agent\([^)\n]*read_only\s*=\s*True', text):
        err("adapters/opencode/run.py: flash-checker must be configured with read_only=True")
    readme = base / "README.md"
    if readme.is_file():
        text = readme.read_text(encoding="utf-8").lower()
        # The caveat must be present, not a particular language: the README is Russian.
        if "песочницей" not in text and "not a sandbox" not in text:
            err("adapters/opencode/README.md: missing the caveat that shell pattern "
                "matching is not a sandbox")


def main():
    """Run every check, print errors and return a process exit code."""
    errors.clear()
    for name in REQUIRED_FILES:
        if not (ROOT / name).is_file():
            err(f"missing kit file: {name}")
    if (ROOT / "README_FINAL.md").exists():
        err("README_FINAL.md exists — use one root README")
    workflow = ROOT / "shared/WORKFLOW.md"
    if workflow.is_file() and "SWARM.md" not in workflow.read_text(encoding="utf-8"):
        err("shared/WORKFLOW.md does not reference the swarm policy (SWARM.md)")
    # The agreement is loaded every session; details are read only via its pointers.
    for detail in ("WORK.md", "VERIFICATION.md", "MEMORY.md"):
        if workflow.is_file() and f"`.agent-workflow/{detail}`" not in workflow.read_text(encoding="utf-8"):
            err(f"shared/WORKFLOW.md does not point to its details ({detail})")
    canonical = skill_names(ROOT / "shared")
    seen_descriptions = check_descriptions(ROOT / "shared")
    check_compatibility(ROOT / "shared")
    check_version()
    if SETS["zcode"].is_dir():
        check_roles(SETS["zcode"])
        check_hook()
    if "antigravity" in SETS and SETS["antigravity"].is_dir():
        check_antigravity_roles(SETS["antigravity"])
        check_antigravity_hook(SETS["antigravity"])
    for name, base in SETS.items():
        if not base.is_dir():
            err(f"missing set: {name}")
        names = skill_names(base)
        if canonical - names:
            err(f"skills missing in {name}: {sorted(canonical - names)}")
        if names - canonical:
            err(f"skills only in {name}: {sorted(names - canonical)}")
        for script in ("secret_scan.py", "dependency_audit.py", "verify_diff.py"):
            if not (base / "scripts_folder" / script).exists():
                err(f"{name}: missing {script}")
        for path in base.rglob("*"):
            if path.suffix not in {".md", ".mdc"} or path.name == "plan.md":
                continue
            _check_obsolete_mechanisms(path)
    settings = SETS["claude"] / "settings_folder/settings.json"
    try:
        data = json.loads(settings.read_text(encoding="utf-8"))
        if not all(key in data for key in ("permissions", "hooks")):
            err("settings.json missing hooks/permissions")
    except (OSError, ValueError):
        err("settings.json missing or invalid")
    for path in (SETS["cursor"] / "rules_folder").glob("*.mdc"):
        if not re.match(r"^---\n.*?\n---\n", path.read_text(), re.S):
            err(f"{path}: missing frontmatter")
    adapter = None
    if (ROOT / "scripts" / "sync_kit.py").exists():
        spec = importlib.util.spec_from_file_location("kit_sync_check", ROOT / "scripts" / "sync_kit.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        try:
            for path in module.sync(ROOT, check=True):
                err(f"generated content drift: {path}")
            adapter = module.expected_files(ROOT).get(SETS["codex"] / "AGENTS.md")
        except OSError as exc:
            err(f"cannot verify generated copies: {exc}")
    check_self_install(adapter)
    check_opencode()
    # Every markdown file in the kit, not just the root README and shared/:
    # a broken link in a kit's readme.md is as bad as one in the root README.
    for path in sorted(ROOT.rglob("*.md")):
        if ".git" in path.parts or not path.is_file():
            continue
        check_links(path)
    for path in (ROOT / "shared").rglob("*.md"):
        check_agent_workflow_refs(path)
    pack_count, pack_skill_count = check_packs(canonical, seen_descriptions)
    if errors:
        print("\n".join(errors))
        print(f"FAILED: {len(errors)} errors")
        return 1
    if pack_count > 0:
        print(
            f"OK: kit is consistent; {len(canonical)} skills x {len(SETS)} tools, "
            f"{pack_count} packs ({pack_skill_count} skills), opencode checked separately"
        )
    else:
        print(f"OK: kit is consistent; {len(canonical)} skills x {len(SETS)} tools, opencode checked separately")
    return 0


if __name__ == "__main__":
    sys.exit(main())
