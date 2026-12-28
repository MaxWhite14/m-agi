#!/usr/bin/env python3
"""Headless loadout engine for target-project workflow configuration and TUI."""
import importlib.util
import json
import os
import re
import sys
from pathlib import Path

KIT = Path(__file__).resolve().parent.parent
LOADOUT_PATH = Path(".agent-workflow") / "loadout.json"
LOADOUT_MD_PATH = Path(".agent-workflow") / "LOADOUT.md"
WORKING_CONTEXT_PATH = Path(".project-context") / "working-context.md"
SKILL_SLUG_RE = re.compile(r"^[a-z0-9][a-z0-9-]{1,63}$")
SOFT_STARTUP_CEILING = 12000

RULE_DEFS = (
    {"key": "plan_first", "label": "Plan First", "default": True,
     "description": "Show an interleaved plan and open questions before multi-step edits."},
    {"key": "autonomous_execution", "label": "Autonomous Execution", "default": True,
     "description": "Execute all approved stages end-to-end without mid-stage pauses."},
    {"key": "verify_diff_gate", "label": "verify_diff Anti-Cheat Gate", "default": True,
     "description": "Require verify_diff.py anti-cheat and artifact scan before done."},
    {"key": "stop_on_green", "label": "Stop-on-Green Guard", "default": True,
     "description": "Stop editing immediately once planned scope and checks pass."},
    {"key": "two_strike_reset", "label": "2-Strike Hypothesis Reset", "default": True,
     "description": "Revert and switch root-cause hypothesis after 2 failed attempts."},
    {"key": "swarm_delegation", "label": "Swarm Delegation", "default": True,
     "description": "Split substantive work into bounded small-model worker slices."},
    {"key": "project_structure_guard", "label": "Project Structure Guard", "default": True,
     "description": "Maintain Vertical Slice + Shared Core layout on new projects and map-first restructuring on existing repos."},
)

CONTEXT_DEFS = (
    {"key": "opencode_context_limit", "label": "OpenCode Context Cap", "default": 200000,
     "choices": (64000, 128000, 200000, 300000, 400000), "unit": "tok",
     "description": "Auto-compaction ceiling passed via --context-limit in OpenCode."},
    {"key": "working_context_max_lines", "label": "working-context.md Max", "default": 50,
     "choices": (30, 40, 50, 60, 80, 100), "unit": "lines",
     "description": "Target line ceiling for .project-context/working-context.md."},
    {"key": "task_file_max_lines", "label": "Task Checkpoint Max", "default": 80,
     "choices": (50, 60, 80, 100, 120), "unit": "lines",
     "description": "Target line ceiling for active local task checkpoint files."},
    {"key": "worker_digest_max_lines", "label": "Worker Digest Max", "default": 60,
     "choices": (30, 40, 50, 60, 80), "unit": "lines",
     "description": "Max structured report lines returned from each worker to head."},
    {"key": "m_agi_risk_threshold", "label": "M-AGI Risk Threshold", "default": 60,
     "choices": (30, 40, 50, 60, 70, 80, 90), "unit": "%",
     "description": "Risk score percentage threshold at which the m-agi 3-node consensus auto-triggers."},
    {"key": "auto_compact_pct", "label": "Auto-Compact Trigger", "default": 75,
     "choices": (50, 60, 70, 75, 80, 90), "unit": "%",
     "description": "Context window fill percentage at which Tier-3 auto-compaction triggers."},
    {"key": "m_agi_idle_timeout_secs", "label": "M-AGI Idle Timeout", "default": 1800,
     "choices": (180, 300, 600, 1200, 1800, 3600, 0), "unit": "sec",
     "description": "Max seconds of stream silence before timeout (0 = unlimited; env M_AGI_IDLE_TIMEOUT_SECS)."},
)

CORE_GROUPS = (
    {
        "id": "CODE",
        "title": "Code & Implementation",
        "description": "Core coding, TDD, refactoring, multi-slice loops, worktrees and UI.",
        "skills": ("develop", "tdd", "refactor", "task-loop", "git-worktree", "frontend-design"),
    },
    {
        "id": "PLAN",
        "title": "Planning & Architecture",
        "description": "Project kickoff, context onboarding, code maps, interviews and research.",
        "skills": ("start", "project-context", "code-map", "project-structure", "grill-me", "browse"),
    },
    {
        "id": "QUALITY",
        "title": "Quality, Debug & Security",
        "description": "Root-cause debugging, testing, performance, code/PR review and security audits.",
        "skills": (
            "debug", "test", "performance", "review-code",
            "pr-review", "review-triage", "security-audit", "dependency-update",
        ),
    },
    {
        "id": "DATA",
        "title": "Backend, API & Data",
        "description": "API contracts, stateful backend integration, data contracts and migrations.",
        "skills": ("api-contract", "backend-integration", "data-contracts", "migration"),
    },
    {
        "id": "ROLES",
        "title": "Agents, Swarm & Eval",
        "description": "Head/worker swarm orchestration, agent tools, LLM evaluation and tracing.",
        "skills": ("swarm", "m-agi", "agent-tool", "agent-evaluation", "agent-observability"),
    },
    {
        "id": "TEXT",
        "title": "Text, Docs & Handoff",
        "description": "Prose polish, plain-language explanations, project docs, handoffs and kit help.",
        "skills": ("prose", "humanize", "docs", "handoff", "workflow-help"),
    },
    {
        "id": "GIT",
        "title": "Git, CI & Releases",
        "description": "Conventional commits, pull requests, CI/CD gates and authorized releases.",
        "skills": ("commit-message", "pr", "ci-cd", "release"),
    },
)

CORE_CATEGORIES = {skill: grp["id"] for grp in CORE_GROUPS for skill in grp["skills"]}

MINIMAL_CORE_SKILLS = frozenset({
    "start", "code-map", "develop", "debug", "test", "review-code",
    "pr-review", "security-audit", "commit-message", "docs", "handoff", "workflow-help",
})

PRESETS = (
    {"id": "minimal-core", "name": "Minimal Core",
     "tagline": "Lean 12-skill core loadout for minimal prompt token cost",
     "packs": (), "enabled_core": MINIMAL_CORE_SKILLS},
    {"id": "standard-core", "name": "Standard Core",
     "tagline": "All core engineering skills, zero domain packs",
     "packs": (), "enabled_core": None},
    {"id": "ml-serving", "name": "ML & Triton Engineer",
     "tagline": "Core + ML pack (NVIDIA Triton, MLflow, big-data, charts)",
     "packs": ("ml",), "enabled_core": None},
    {"id": "go-systems", "name": "Go Systems Architect",
     "tagline": "Core + Golang pack (concurrency, services/DB, pprof)",
     "packs": ("golang",), "enabled_core": None},
    {"id": "polyglot-full", "name": "Polyglot Full-Stack",
     "tagline": "Core + all available domain packs",
     "packs": "all", "enabled_core": None},
)


def _install_module():
    """Import sibling install.py safely across CLI, importlib and package runs."""
    if __package__:
        from . import install
        return install
    install_path = Path(__file__).resolve().with_name("install.py")
    for mod_name in ("kit_install", "install"):
        existing = sys.modules.get(mod_name)
        existing_file = getattr(existing, "__file__", None)
        if existing is not None and existing_file and Path(existing_file).resolve() == install_path:
            return existing
    spec = importlib.util.spec_from_file_location("kit_install", install_path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules["kit_install"] = mod
    spec.loader.exec_module(mod)
    return mod


def estimate_tokens(text):
    """Return a deterministic ~4-bytes-per-token estimate for text."""
    if not text:
        return 0
    return max(1, (len(text.encode("utf-8")) + 3) // 4)


def _parse_scalar(raw):
    """Unquote a single-line YAML scalar value conservatively."""
    val = raw.strip()
    if val.startswith('"'):
        try:
            return json.loads(val)
        except ValueError:
            return val.strip('"')
    if val.startswith("'") and val.endswith("'") and len(val) >= 2:
        return val[1:-1].replace("''", "'")
    return val.split(" #", 1)[0].strip()


def parse_skill_file(path, branch, category=None):
    """Parse one SKILL.md into structured catalog metadata with token estimates."""
    path = Path(path)
    text = path.read_text(encoding="utf-8")
    fm_match = re.match(r"^---\r?\n(.*?)\r?\n---\r?\n?(.*)", text, re.S)
    fm_text = fm_match[1] if fm_match else ""
    body = fm_match[2] if fm_match else text

    name = path.parent.name
    description = ""
    disabled = False
    for line in fm_text.splitlines():
        if line.startswith("name:"):
            name = _parse_scalar(line.split(":", 1)[1]) or name
        elif line.startswith("description:"):
            description = _parse_scalar(line.split(":", 1)[1])
        elif re.match(r"^[ \t]*disable-model-invocation[ \t]*:[ \t]*true\b", line, re.I):
            disabled = True

    steps = []
    proc = re.search(r"^## Procedure\s*\n(.*)", body, re.M | re.S)
    if proc:
        for line in proc[1].splitlines():
            if line.startswith("## "):
                break
            match = re.match(r"^(\d+)\.\s+(.*)", line)
            if match:
                steps.append(match[2].strip())
                if len(steps) >= 5:
                    break

    if category is None:
        category = CORE_CATEGORIES.get(name, "CORE") if branch == "core" else branch.upper()
    return {
        "name": name,
        "branch": branch,
        "category": category,
        "description": description,
        "procedure_steps": steps,
        "disable_model_invocation": disabled,
        "catalog_tokens": estimate_tokens(f"{name}: {description}"),
        "body_tokens": estimate_tokens(text),
        "path": str(path),
    }


def user_skills_dir():
    """Return the root directory containing personal user skills."""
    override = os.environ.get("M_AGI_USER_SKILLS_DIR", "").strip()
    if override:
        return Path(override).expanduser()
    return Path.home() / ".config" / "m-agi" / "skills"


def _sanitize_user_group(raw_group):
    """Sanitize a user skill folder name into an uppercase group identifier."""
    cleaned = re.sub(r"[^A-Z0-9_-]", "", raw_group.upper())
    return cleaned or "CUSTOM"


def load_user_skills(root=None):
    """Load personal skills from <root>/<GROUP>/<slug>/SKILL.md or <root>/<slug>/SKILL.md."""
    root = Path(root) if root is not None else user_skills_dir()
    if not root.is_dir():
        return []
    skills = []
    for child in sorted(root.iterdir()):
        if not child.is_dir():
            continue
        direct_skill = child / "SKILL.md"
        if direct_skill.is_file():
            skills.append(parse_skill_file(direct_skill, "user", category="CUSTOM"))
            continue
        group = _sanitize_user_group(child.name)
        for sub in sorted(child.iterdir()):
            skill_md = sub / "SKILL.md"
            if sub.is_dir() and skill_md.is_file():
                skills.append(parse_skill_file(skill_md, "user", category=group))
    return skills


def _pack_synergies(pack_name, profiles):
    """Build concise synergy callouts shown in the TUI inspector for a pack."""
    if pack_name == "ml":
        return [
            "MLflow Signature <-> NVIDIA Triton config.pbtxt parity",
            "verify_diff.py Artifact Guard (mlruns/, weights, parquet)",
            "Profile: .agent-workflow/profiles/ml-data.md",
        ]
    if pack_name == "golang":
        return [
            "verify_diff.py Go Guard (//nolint, //#nosec, //lint:ignore, *.pprof)",
            "dependency_audit.py govulncheck ./... integration",
            "Profile: .agent-workflow/profiles/golang.md",
        ]
    if pack_name == "office":
        return [
            "Visual Render Gate (LibreOffice + pdftoppm / PyMuPDF)",
            "Formula & Cyrillic Font Check (zero #REF!/#DIV/0!)",
            "Profile: .agent-workflow/profiles/office-docs.md",
        ]
    return [f"Profile: .agent-workflow/profiles/{p}" for p in profiles]


def load_catalog(kit=KIT):
    """Load all core and domain-pack skills with metadata and token costs."""
    kit = Path(kit)
    inst = _install_module()
    core = []
    all_skills = {}
    core_dir = kit / "shared" / "skills_folder"
    if core_dir.is_dir():
        for folder in sorted(core_dir.iterdir()):
            skill_md = folder / "SKILL.md"
            if folder.is_dir() and skill_md.is_file():
                entry = parse_skill_file(skill_md, "core")
                core.append(entry)
                all_skills[entry["name"]] = entry

    packs = {}
    for pack_name in inst.available_packs(kit):
        pack_dir = kit / "packs" / pack_name
        try:
            meta = json.loads((pack_dir / "pack.json").read_text(encoding="utf-8"))
        except (OSError, ValueError):
            meta = {"name": pack_name, "description": ""}
        skills = []
        sdir = pack_dir / "skills_folder"
        if sdir.is_dir():
            for folder in sorted(sdir.iterdir()):
                skill_md = folder / "SKILL.md"
                if folder.is_dir() and skill_md.is_file():
                    entry = parse_skill_file(skill_md, pack_name)
                    skills.append(entry)
                    all_skills[entry["name"]] = entry
        profiles = []
        pdir = pack_dir / "profiles"
        if pdir.is_dir():
            profiles = [p.relative_to(pdir).as_posix() for p in sorted(pdir.rglob("*"))
                        if p.is_file() and not inst.is_scratch(p)]
        packs[pack_name] = {
            "meta": meta,
            "skills": skills,
            "profiles": profiles,
            "synergies": _pack_synergies(pack_name, profiles),
        }

    for usk in load_user_skills():
        if usk["name"] not in all_skills:
            core.append(usk)
            all_skills[usk["name"]] = usk

    return {"core": core, "packs": packs, "all_skills": all_skills}


def core_groups_for_catalog(catalog):
    """Return ordered CORE_GROUPS populated from catalog, appending custom user folders and OTHER."""
    core_skills = catalog.get("core", [])
    by_name = {sk["name"]: sk for sk in core_skills}
    assigned = set()
    groups = []
    for grp in CORE_GROUPS:
        skills = [by_name[name] for name in grp["skills"] if name in by_name]
        skill_names = {sk["name"] for sk in skills}
        for sk in core_skills:
            if sk.get("branch") == "user" and sk.get("category") == grp["id"] and sk["name"] not in skill_names:
                skills.append(sk)
                skill_names.add(sk["name"])
        if skills:
            assigned.update(skill_names)
            groups.append({
                "id": grp["id"],
                "title": grp["title"],
                "description": grp["description"],
                "skills": skills,
            })

    custom_user_groups = {}
    for sk in core_skills:
        if sk["name"] not in assigned and sk.get("branch") == "user":
            cat = sk.get("category") or "CUSTOM"
            custom_user_groups.setdefault(cat, []).append(sk)
            assigned.add(sk["name"])
    for cat in sorted(custom_user_groups):
        groups.append({
            "id": cat,
            "title": f"{cat} (Custom)",
            "description": "Personal skills from ~/.config/m-agi/skills/",
            "skills": custom_user_groups[cat],
        })

    unmapped = [sk for sk in core_skills if sk["name"] not in assigned]
    if unmapped:
        groups.append({
            "id": "OTHER",
            "title": "Other Core Skills",
            "description": "Unmapped core skills not yet assigned to a module group.",
            "skills": unmapped,
        })
    return groups


def default_loadout(adapter="antigravity", kit=KIT):
    """Return a clean Core-only default loadout dictionary."""
    inst = _install_module()
    valid_adapter = adapter if adapter in inst.ADAPTERS else "antigravity"
    return {
        "schema_version": 1,
        "adapter": valid_adapter,
        "preset": "standard-core",
        "packs": [],
        "disabled_skills": [],
        "rules": {d["key"]: d["default"] for d in RULE_DEFS},
        "context": {d["key"]: d["default"] for d in CONTEXT_DEFS},
        "custom_skills": [],
        "custom_rules": [],
    }


def normalize_loadout(data, kit=KIT, default_adapter="antigravity"):
    """Normalize a raw or partial loadout dict into the full validated schema."""
    inst = _install_module()
    base = default_loadout(adapter=default_adapter, kit=kit)
    if not isinstance(data, dict):
        return base
    if isinstance(data.get("adapter"), str) and data["adapter"] in inst.ADAPTERS:
        base["adapter"] = data["adapter"]
    if isinstance(data.get("preset"), str) and data["preset"].strip():
        base["preset"] = data["preset"].strip()

    avail = set(inst.available_packs(kit))
    raw_packs = data.get("packs")
    if isinstance(raw_packs, list):
        base["packs"] = sorted({p for p in raw_packs if isinstance(p, str) and p in avail})

    raw_disabled = data.get("disabled_skills")
    if isinstance(raw_disabled, list):
        base["disabled_skills"] = sorted({s.strip() for s in raw_disabled if isinstance(s, str) and s.strip()})

    raw_rules = data.get("rules")
    if isinstance(raw_rules, dict):
        for d in RULE_DEFS:
            if isinstance(raw_rules.get(d["key"]), bool):
                base["rules"][d["key"]] = raw_rules[d["key"]]

    raw_ctx = data.get("context")
    if isinstance(raw_ctx, dict):
        for d in CONTEXT_DEFS:
            val = raw_ctx.get(d["key"])
            if isinstance(val, int) and not isinstance(val, bool) and val > 0:
                base["context"][d["key"]] = val

    raw_custom = data.get("custom_skills")
    if isinstance(raw_custom, list):
        cleaned = []
        for item in raw_custom:
            if not isinstance(item, dict):
                continue
            proc = item.get("procedure")
            steps = [s.strip() for s in proc if isinstance(s, str) and s.strip()] if isinstance(proc, list) else []
            cleaned.append({
                "name": str(item.get("name", "")).strip(),
                "description": str(item.get("description", "")).strip(),
                "disable_model_invocation": bool(item.get("disable_model_invocation", False)),
                "procedure": steps,
            })
        base["custom_skills"] = cleaned

    raw_crules = data.get("custom_rules")
    if isinstance(raw_crules, list):
        seen = set()
        rules_out = []
        for r in raw_crules:
            if isinstance(r, str):
                text = " ".join(r.split())
                if text and text not in seen:
                    seen.add(text)
                    rules_out.append(text)
        base["custom_rules"] = rules_out
    return base


def load_project_loadout(target, kit=KIT, default_adapter=None):
    """Load loadout.json from target, or initialize from kit.json / clean Core defaults."""
    target = Path(target)
    inst = _install_module()
    fallback_adapter = default_adapter if default_adapter in inst.ADAPTERS else "antigravity"
    loadout_file = target / LOADOUT_PATH
    if loadout_file.is_file():
        try:
            raw = json.loads(loadout_file.read_text(encoding="utf-8"))
            if isinstance(raw, dict):
                return normalize_loadout(raw, kit=kit, default_adapter=fallback_adapter)
        except (OSError, ValueError):
            pass
    manifest = inst.load_manifest(target)
    seed_adapter = default_adapter or manifest.get("adapter") or "antigravity"
    seed = default_loadout(adapter=seed_adapter, kit=kit)
    avail = set(inst.available_packs(kit))
    seed["packs"] = sorted({p for p in manifest.get("packs", []) if isinstance(p, str) and p in avail})
    if seed["packs"]:
        seed["preset"] = "custom"
    return seed


def apply_preset(loadout, preset_id, catalog, kit=KIT):
    """Apply a named RPG build preset to a copy of loadout and return it."""
    preset = next((p for p in PRESETS if p["id"] == preset_id), None)
    if preset is None:
        raise ValueError(f"unknown preset: {preset_id}")
    updated = normalize_loadout(loadout, kit=kit, default_adapter=loadout.get("adapter", "antigravity"))
    inst = _install_module()
    avail = list(inst.available_packs(kit))
    if preset["packs"] == "all":
        updated["packs"] = avail
    else:
        updated["packs"] = [p for p in avail if p in preset["packs"]]

    if preset["enabled_core"] is None:
        updated["disabled_skills"] = []
    else:
        keep = set(preset["enabled_core"])
        updated["disabled_skills"] = sorted(
            s["name"] for s in catalog["core"] if s["name"] not in keep
        )
    updated["preset"] = preset_id
    return updated


def validate_custom_skill(skill, reserved_names):
    """Validate a custom skill dict and return a list of error strings (empty if valid)."""
    errors = []
    if not isinstance(skill, dict):
        return ["custom skill must be an object"]
    name = skill.get("name", "")
    if not isinstance(name, str) or not SKILL_SLUG_RE.fullmatch(name):
        errors.append("name must match ^[a-z0-9][a-z0-9-]{1,63}$ (kebab-case, 2..64 chars)")
    elif name in reserved_names:
        errors.append(f"name '{name}' collides with an existing skill")

    desc = skill.get("description", "")
    if not isinstance(desc, str) or not desc.strip():
        errors.append("description must be non-empty")
    elif "\n" in desc or "\r" in desc:
        errors.append("description must be a single line")
    elif desc.strip()[0] in ">|":
        errors.append("description must not start with YAML block indicator '>' or '|'")
    elif len(desc.strip()) > 1024:
        errors.append("description must be <= 1024 characters")

    proc = skill.get("procedure")
    if not isinstance(proc, list) or not [s for s in proc if isinstance(s, str) and s.strip()]:
        errors.append("procedure must include at least one non-empty step")
    else:
        for step in proc:
            if isinstance(step, str) and "[todo" in step.lower():
                errors.append("procedure must not contain [TODO] placeholders")
                break
    return errors


def render_custom_skill_md(skill):
    """Render a validated custom skill dict into a spec-compliant SKILL.md string."""
    name = skill["name"].strip()
    desc = json.dumps(skill["description"].strip(), ensure_ascii=False)
    lines = ["---", f"name: {name}", f"description: {desc}"]
    if skill.get("disable_model_invocation"):
        lines.append("disable-model-invocation: true")
    lines += [
        "---",
        "",
        f"# {name}",
        "Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).",
        "",
        "## Procedure",
    ]
    steps = [s.strip() for s in skill.get("procedure", []) if isinstance(s, str) and s.strip()]
    for idx, step in enumerate(steps, 1):
        lines.append(f"{idx}. {step}")
    return "\n".join(lines) + "\n"


def render_loadout_md(loadout, working_context_lines=0):
    """Render the active loadout overrides into .agent-workflow/LOADOUT.md."""
    packs = ", ".join(loadout.get("packs") or ()) or "none (core only)"
    disabled = loadout.get("disabled_skills") or []
    custom_names = [s["name"] for s in (loadout.get("custom_skills") or []) if s.get("name")]
    rules = loadout.get("rules") or {}
    ctx = loadout.get("context") or {}

    lines = [
        "# Active workflow loadout",
        "",
        "Generated from `.agent-workflow/loadout.json` (edit via `m-agi`).",
        "",
        f"- Adapter: `{loadout.get('adapter', 'antigravity')}`",
        f"- Build preset: `{loadout.get('preset', 'custom')}`",
        f"- Enabled domain packs: `{packs}`",
        f"- Disabled skills: `{len(disabled)}`" + (f" ({', '.join(disabled)})" if disabled else ""),
        f"- Custom skills: `{len(custom_names)}`" + (f" ({', '.join(custom_names)})" if custom_names else ""),
        "",
        "## Rules and guards",
        "| Rule | State | Effect |",
        "|---|---|---|",
    ]
    for d in RULE_DEFS:
        state = "ON" if rules.get(d["key"], d["default"]) else "OFF (disabled by loadout)"
        lines.append(f"| {d['label']} | {state} | {d['description']} |")

    oc_cap = ctx.get("opencode_context_limit", 200000)
    wc_cap = ctx.get("working_context_max_lines", 50)
    lines += [
        "",
        "## Context budgets",
        f"- OpenCode context cap: `{oc_cap}` tokens (`--context-limit {oc_cap}`)",
        f"- `working-context.md` ceiling: `{wc_cap}` lines (current: `{working_context_lines}`)",
        f"- Task checkpoint ceiling: `{ctx.get('task_file_max_lines', 80)}` lines",
        f"- Worker digest ceiling: `{ctx.get('worker_digest_max_lines', 60)}` lines",
        f"- M-AGI auto-consensus risk threshold: `{ctx.get('m_agi_risk_threshold', 60)}%`",
    ]
    custom_rules = loadout.get("custom_rules") or []
    if custom_rules:
        lines += ["", "## Project custom rules"]
        for rule in custom_rules:
            lines.append(f"- {rule}")
    return "\n".join(lines) + "\n"


def compute_budget(loadout, catalog, working_context_text="", kit=KIT):
    """Calculate live startup token cost and RPG Context Mana status for loadout."""
    kit = Path(kit)
    disabled = set(loadout.get("disabled_skills") or ())
    active_packs = set(loadout.get("packs") or ())
    enabled_core = [s for s in catalog["core"] if s["name"] not in disabled]
    pack_skills = [s for pname, pdata in catalog["packs"].items()
                   if pname in active_packs for s in pdata["skills"]]
    enabled_pack = [s for s in pack_skills if s["name"] not in disabled]
    custom_skills = [s for s in (loadout.get("custom_skills") or ())
                     if s.get("name") and s["name"] not in disabled]

    catalog_tokens = (
        sum(s["catalog_tokens"] for s in enabled_core)
        + sum(s["catalog_tokens"] for s in enabled_pack)
        + sum(estimate_tokens(f"{s['name']}: {s.get('description', '')}") for s in custom_skills)
    )
    inst = _install_module()
    policy_tokens = 0
    for rel in ("WORKFLOW.md", "SWARM.md", "SKILL_ROUTING.md"):
        p = kit / "shared" / rel
        if p.is_file():
            raw = p.read_text(encoding="utf-8")
            if rel == "SWARM.md":
                raw = inst.filter_swarm_for_host(raw, loadout.get("adapter", "antigravity"))
            policy_tokens += estimate_tokens(raw)
    for pname in sorted(active_packs):
        routing = kit / "packs" / pname / "routing.md"
        if routing.is_file():
            policy_tokens += estimate_tokens(routing.read_text(encoding="utf-8"))

    wc_lines = len(working_context_text.splitlines()) if working_context_text else 0
    wc_tokens = estimate_tokens(working_context_text)
    custom_rules_tokens = estimate_tokens("\n".join(loadout.get("custom_rules") or ()))
    total = catalog_tokens + policy_tokens + wc_tokens + custom_rules_tokens
    ratio = min(1.0, total / SOFT_STARTUP_CEILING)
    status = "green" if ratio <= 0.60 else ("yellow" if ratio <= 0.85 else "red")
    return {
        "enabled_core": len(enabled_core),
        "total_core": len(catalog["core"]),
        "enabled_pack_skills": len(enabled_pack),
        "total_pack_skills": len(pack_skills),
        "custom_skills": len(custom_skills),
        "catalog_tokens": catalog_tokens,
        "policy_tokens": policy_tokens,
        "working_context_tokens": wc_tokens,
        "working_context_lines": wc_lines,
        "total_startup_tokens": total,
        "soft_ceiling": SOFT_STARTUP_CEILING,
        "fill_ratio": ratio,
        "status": status,
    }


def read_working_context(target):
    """Read target/.project-context/working-context.md, returning '' if absent."""
    path = Path(target) / WORKING_CONTEXT_PATH
    if not path.is_file():
        return ""
    try:
        return path.read_text(encoding="utf-8")
    except OSError:
        return ""


def write_working_context(target, text):
    """Write target/.project-context/working-context.md, creating parents as needed."""
    path = Path(target) / WORKING_CONTEXT_PATH
    path.parent.mkdir(parents=True, exist_ok=True)
    normalized = text if (not text or text.endswith("\n")) else text + "\n"
    path.write_text(normalized, encoding="utf-8")
    return path


def write_loadout(target, loadout):
    """Persist normalized loadout.json inside target/.agent-workflow/."""
    path = Path(target) / LOADOUT_PATH
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(loadout, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return path


def plan_files(target, loadout, kit=KIT, working_context_text=None):
    """Validate loadout custom skills and return the install.plan() file map."""
    kit = Path(kit)
    inst = _install_module()
    normalized = normalize_loadout(loadout, kit=kit, default_adapter=loadout.get("adapter", "antigravity"))
    catalog = load_catalog(kit=kit)
    reserved = set(catalog["all_skills"].keys())
    custom_pairs = []
    for skill in normalized["custom_skills"]:
        errs = validate_custom_skill(skill, reserved)
        if errs:
            raise ValueError(f"invalid custom skill '{skill.get('name', '')}': {'; '.join(errs)}")
        reserved.add(skill["name"])
        custom_pairs.append((skill["name"], render_custom_skill_md(skill)))

    disabled_set = set(normalized["disabled_skills"])
    custom_names = {name for name, _ in custom_pairs}
    for sk in catalog["core"]:
        if sk.get("branch") == "user" and sk["name"] not in disabled_set and sk["name"] not in custom_names:
            raw_md = Path(sk["path"]).read_text(encoding="utf-8")
            custom_pairs.append((sk["name"], raw_md))
            custom_names.add(sk["name"])

    wc_text = read_working_context(target) if working_context_text is None else working_context_text
    wc_lines = len(wc_text.splitlines()) if wc_text else 0
    loadout_md = render_loadout_md(normalized, working_context_lines=wc_lines)
    return inst.plan(
        normalized["adapter"],
        kit=kit,
        packs=normalized["packs"],
        disabled_skills=normalized["disabled_skills"],
        custom_skills=custom_pairs,
        loadout_md=loadout_md,
    )


def preview_loadout(target, loadout, kit=KIT, working_context_text=None, overwrite_conflicts=False):
    """Compute a non-destructive diff preview for applying loadout to target."""
    target = Path(target)
    kit = Path(kit)
    inst = _install_module()
    normalized = normalize_loadout(loadout, kit=kit, default_adapter=loadout.get("adapter", "antigravity"))
    files = plan_files(target, normalized, kit=kit, working_context_text=working_context_text)
    previous = inst.load_manifest(target)
    report = inst.install_files(
        target,
        files,
        previous,
        normalized["adapter"],
        normalized["packs"],
        kit=kit,
        dry_run=True,
        overwrite_conflicts=overwrite_conflicts,
    )
    wc_changed = working_context_text is not None and working_context_text != read_working_context(target)
    report["working_context_changed"] = wc_changed
    return report


def apply_loadout(target, loadout, kit=KIT, working_context_text=None, overwrite_conflicts=False):
    """Validate and apply loadout to target, writing kit.json, loadout.json, and optional context."""
    target = Path(target)
    kit = Path(kit)
    inst = _install_module()
    normalized = normalize_loadout(loadout, kit=kit, default_adapter=loadout.get("adapter", "antigravity"))
    files = plan_files(target, normalized, kit=kit, working_context_text=working_context_text)
    previous = inst.load_manifest(target)
    report = inst.install_files(
        target,
        files,
        previous,
        normalized["adapter"],
        normalized["packs"],
        kit=kit,
        dry_run=False,
        overwrite_conflicts=overwrite_conflicts,
    )
    write_loadout(target, normalized)
    wc_changed = False
    if working_context_text is not None and working_context_text != read_working_context(target):
        write_working_context(target, working_context_text)
        wc_changed = True
    report["working_context_changed"] = wc_changed
    return report


def export_bridge_state(target, adapter=None, kit=KIT):
    """Export full catalog, active loadout, working context and token budget as JSON-ready dict."""
    target = Path(target).expanduser().resolve()
    catalog = load_catalog(kit=kit)
    loadout = load_project_loadout(target, kit=kit, default_adapter=adapter)
    if adapter:
        loadout = normalize_loadout({**loadout, "adapter": adapter}, kit=kit, default_adapter=adapter)
    wc = read_working_context(target)
    budget = compute_budget(loadout, catalog, wc, kit=kit)
    preset_rows = []
    for preset in PRESETS:
        cand = apply_preset(loadout, preset["id"], catalog, kit=kit)
        cand_budget = compute_budget(cand, catalog, wc, kit=kit)
        preset_rows.append({
            "id": preset["id"],
            "name": preset["name"],
            "tagline": preset["tagline"],
            "packs": cand["packs"],
            "startup_tokens": cand_budget["total_startup_tokens"],
        })
    inst = _install_module()
    return {
        "target": str(target),
        "adapters": sorted(inst.ADAPTERS.keys()),
        "loadout": loadout,
        "working_context": wc,
        "budget": budget,
        "core_groups": core_groups_for_catalog(catalog),
        "packs": catalog["packs"],
        "rule_defs": list(RULE_DEFS),
        "context_defs": [
            {**d, "choices": list(d["choices"])} for d in CONTEXT_DEFS
        ],
        "presets": preset_rows,
    }


def main(argv=None):
    """JSON CLI bridge used by the native Rust m-agi runtime."""
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_state = sub.add_parser("state")
    p_state.add_argument("--target", type=Path, default=Path.cwd())
    p_state.add_argument("--adapter", default=None)
    p_state.add_argument("--preset", default=None)

    p_apply = sub.add_parser("apply")
    p_apply.add_argument("--target", type=Path, default=Path.cwd())
    p_apply.add_argument("--overwrite-conflicts", action="store_true")

    p_preview = sub.add_parser("preview")
    p_preview.add_argument("--target", type=Path, default=Path.cwd())
    p_preview.add_argument("--overwrite-conflicts", action="store_true")

    args = parser.parse_args(argv)
    target = args.target.expanduser().resolve()
    if args.cmd == "state":
        data = export_bridge_state(target, adapter=args.adapter, kit=KIT)
        if args.preset:
            catalog = load_catalog(kit=KIT)
            data["loadout"] = apply_preset(data["loadout"], args.preset, catalog, kit=KIT)
            data["budget"] = compute_budget(data["loadout"], catalog, data["working_context"], kit=KIT)
        print(json.dumps(data, ensure_ascii=False))
        return 0

    payload = json.loads(sys.stdin.read() or "{}")
    loadout = payload.get("loadout") or load_project_loadout(target, kit=KIT)
    wc = payload.get("working_context")
    if args.cmd == "preview":
        report = preview_loadout(
            target,
            loadout,
            kit=KIT,
            working_context_text=wc,
            overwrite_conflicts=args.overwrite_conflicts,
        )
        print(json.dumps(report, ensure_ascii=False))
        return 0
    report = apply_loadout(
        target,
        loadout,
        kit=KIT,
        working_context_text=wc,
        overwrite_conflicts=args.overwrite_conflicts,
    )
    print(json.dumps(report, ensure_ascii=False))
    return 1 if report.get("conflicts") else 0


if __name__ == "__main__":
    sys.exit(main())
