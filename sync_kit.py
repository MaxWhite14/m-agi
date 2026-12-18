#!/usr/bin/env python3
"""Generate portable kit copies from shared sources; --check never writes."""
import argparse
import fnmatch
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent
# Single source of adapter folders. validate_kit.py and the tests read this instead
# of keeping their own copy of the list; adding an adapter is a one-line change here.
SETS = {
    "claude": "claude_code_workflow",
    "cursor": "cursor_workflow",
    "codex": "codex_workflow",
    "zcode": "glm_workflow",
    "antigravity": "antigravity_workflow",
}
ADAPTERS = SETS
SCRATCH = ("*.swp", "*~", ".#*", "*.orig", "*.rej", ".DS_Store", "*.pyc")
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
    if next_heading == -1:
        body = text[body_start:]
        suffix = ""
    else:
        body = text[body_start:next_heading]
        suffix = text[next_heading:]

    core = body.rstrip("\n")
    trailing = body[len(core):]
    preamble = []
    blocks = []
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
    new_body = "".join(preamble) + "\n".join(kept) + trailing
    return text[:body_start] + new_body + suffix


def is_scratch(path):
    """Return True for editor/scratch artefacts that are never copied or reported."""
    return "__pycache__" in path.parts or any(fnmatch.fnmatch(path.name, p) for p in SCRATCH)


def sources(folder):
    """Yield real source files under folder, skipping scratch artefacts."""
    return sorted(p for p in folder.rglob("*") if p.is_file() and not is_scratch(p))


def generated_dirs(root=ROOT):
    """Return subtrees fully owned by the generator (claude scripts_folder is a source)."""
    dirs = []
    for tool, folder in SETS.items():
        dirs += [root / folder / "common", root / folder / "skills_folder"]
        if tool != "claude":
            dirs.append(root / folder / "scripts_folder")
    return dirs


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


def expected_files(root=ROOT):
    """Map every generated path to its expected bytes."""
    files = {}
    shared = root / "shared"
    files[root / "INSTALL.md"] = (shared / "INSTALL.md").read_bytes()
    for tool, folder in SETS.items():
        base = root / folder
        for source in sources(shared):
            relative = source.relative_to(shared)
            if relative.parts[0] == "skills_folder":
                target = base / relative
            elif str(relative) == "DEFINITION_OF_DONE.md":
                target = base / relative
            else:
                target = base / "common" / relative
            if str(relative) == "SWARM.md":
                files[target] = filter_swarm_for_host(
                    source.read_text(encoding="utf-8"), tool
                ).encode("utf-8")
            else:
                files[target] = source.read_bytes()
            if tool == "codex" and source.name == "SKILL.md" and relative.parts[0] == "skills_folder":
                files[target.parent / "agents/openai.yaml"] = codex_openai_yaml(
                    source.read_text(encoding="utf-8")
                )
        # Existing security tools remain canonical in Claude's source directory.
        if tool != "claude":
            for source in sources(root / SETS["claude"] / "scripts_folder"):
                files[base / "scripts_folder" / source.relative_to(root / SETS["claude"] / "scripts_folder")] = source.read_bytes()
        adapter = (
            "# Project workflow\n\n"
            "Read `.agent-workflow/WORKFLOW.md` before task work. It defines shared\n"
            "verification, memory, completion and concise-response requirements.\n"
            "Apply it to ordinary requests as well as explicit skills.\n"
            "Select relevant enabled skills yourself using `.agent-workflow/SKILL_ROUTING.md`;\n"
            "include compatible personal/project skills, without asking the user to route.\n"
            "Work as the head of a swarm per `.agent-workflow/SWARM.md`. The core rule: split\n"
            "work above a tiny edit into bounded tasks a small worker can\n"
            "complete. Evaluate each result and integrate what passes; keep scope, integration,\n"
            "final verification and the reply in the head.\n"
            "Use the model rules and exceptions in `.agent-workflow/SWARM.md` when delegating.\n"
            "When delegation is unavailable or disallowed, work sequentially.\n"
            "Use `DEFINITION_OF_DONE.md` for completion; do not print its checklist.\n"
            "\n## Plan first\n\n"
            "Before a task above one step, show a short, readable plan (for each stage:\n"
            "plain-text bullets, `---`, then target `file:line` paths, `---` before the\n"
            "next stage) and any upfront questions, then wait for approval. Once approved,\n"
            "execute all stages end-to-end without pausing between stages; stop and ask\n"
            "only on insurmountable questions or a change of direction. Before replying,\n"
            "self-validate the final diff and checks against every plan item, stop editing\n"
            "once checks pass, and use the same per-topic interleaved format\n"
            "(`plain-text bullets -> --- -> changed file:line paths -> ---`) plus Checks in\n"
            "the final reply. Details:\n"
            "`.agent-workflow/WORKFLOW.md`, \"Plan, approval and autonomous execution\".\n"
        )
        if tool == "claude":
            files[base / "CLAUDE.md"] = (adapter + "\n@.agent-workflow/WORKFLOW.md\n").encode()
        elif tool == "codex":
            files[base / "AGENTS.md"] = (adapter + (
                "\n## Делегирование в GLM\n\n"
                "Делегирование включено всегда, пауз нет. В OpenCode планировщик передаёт\n"
                "согласованный этап `glm-coordinator`, координатор вызывает `flash-scout`,\n"
                "`flash-developer` или `flash-checker`; роли и права задаёт `opencode_workflow`.\n"
                "В ZCode воркеры — роли из `.zcode/agents/`. Прямой вызов `zcode_glm.ask_glm`\n"
                "и ZCode CLI из Codex — запасной путь, когда штатных сабагентов Codex в хосте нет.\n"
                "\n"
                "## Delegation by default\n\n"
                "Use native Codex subagents for bounded, independently verifiable parts of\n"
                "substantive tasks. Prefer Luna for small tasks when available, following\n"
                "`.agent-workflow/SWARM.md`. Before approval, delegate read-only analysis or\n"
                "review. After approval, delegate within the agreed scope. The main Codex\n"
                "session reviews the results, integrates changes and verifies the outcome.\n"
            )).encode()
        elif tool == "zcode":
            files[base / "AGENTS.md"] = (adapter + (
                "\n## Delegation in ZCode\n\n"
                "This section is for ZCode sessions; other tools follow their own adapter.\n"
                "Delegate substantive work to subagents by default. Split work into small\n"
                "slices with clear completion checks and run independent slices in parallel.\n"
                "The main session sets scope, briefs workers, reviews their results, integrates\n"
                "changes, and verifies the outcome.\n"
                "The head is the brain and the workers are the hands: the head makes every\n"
                "decision (what to change, in which files, with which commands, and what a\n"
                "correct result looks like) and each worker executes one piece. Cut and write\n"
                "every worker task for the small model: exact paths, the exact change, the exact\n"
                "commands to run, the expected shape of the result and a done-when check.\n"
                "The worker roles (`scout`, `developer`, `checker` and the specialists) live in\n"
                "`.zcode/agents/`; their contract is `.agent-workflow/SWARM.md`. Follow the\n"
                "model rules, exceptions and host limits there.\n"
            )).encode()
        elif tool == "antigravity":
            files[base / "AGENTS.md"] = (adapter + (
                "\n## Delegation in Antigravity CLI\n\n"
                "This section is for Antigravity CLI sessions; other tools follow their own adapter.\n"
                "Subagents are `.agents/agents/<name>/agent.md`, called with `invoke_subagent`; calls made in\n"
                "one turn run in parallel. Delegate substantive work by default: the head cuts\n"
                "the approved stage into atoms with disjoint files and hands one to each worker.\n"
                "The head keeps scope, integration, final verification and the reply.\n"
                "The coordinator uses `inherit` to follow the parent session model.\n"
                "The scout, developer and checker use `flash`.\n"
                "Their contract is `.agent-workflow/SWARM.md`.\n"
            )).encode()
        else:
            files[base / "rules_folder/00-global.mdc"] = (
                '---\ndescription: "Shared project workflow"\nalwaysApply: true\n---\n\n' + adapter
            ).encode()
        skill_dir = {
            "claude": ".claude/skills", "cursor": ".cursor/skills",
            "codex": ".agents/skills", "zcode": ".zcode/skills",
            "antigravity": ".agents/skills",
        }[tool]
        script_dir = {
            "claude": ".claude/scripts", "cursor": ".cursor/scripts",
            "codex": ".codex/scripts", "zcode": ".zcode/scripts",
            "antigravity": ".agents/scripts",
        }[tool]
        entry = {
            "claude": "CLAUDE.md", "cursor": ".cursor/rules/00-global.mdc",
            "codex": "AGENTS.md", "zcode": "AGENTS.md",
            "antigravity": "AGENTS.md",
        }[tool]
        source_entry = "rules_folder/00-global.mdc" if tool == "cursor" else entry
        install = f'''# Installation: {tool}

Agent: follow [the installation guide](common/INSTALL.md), then use these mappings.

Install from `{folder}/` into the target project, preserving local customizations:
- `{source_entry}` -> `{entry}` (merge existing instructions).
- `common/` -> `.agent-workflow/` (includes WORKFLOW.md, QUALITY.md and runner).
- `DEFINITION_OF_DONE.md` -> project root (merge project-specific criteria).
- `skills_folder/` -> `{skill_dir}/`.
- `scripts_folder/` -> `{script_dir}/`.

Automatic selection is enabled for the kit skills. Read
`.agent-workflow/SKILL_ROUTING.md` for discovery and composition of personal,
project and host-exposed plugin skills. The local catalog is read-only; it does
not install/register foreign skills or override host-disabled/explicit-only ones.
Known additional libraries can be queried with --extra-root. Do not copy all
personal skills or plugin caches into the project. Keep private absolute paths
in local task notes only. Restart/reload the host if new skills are not discovered.

Keep `.agent-workflow/`, tool instructions/skills/scripts and sanitized durable
`.project-context/` facts version controlled. Ignore `.project-context/local/`
and tool-local caches/settings. Do not add a blanket `.project-context/` ignore.

Upgrade: preserve existing manual memory. If `.project-context/` was previously
ignored, keep legacy files private until inspected and sanitized; move private
notes under `local/` or keep explicit ignore entries. Never unignore it wholesale.
Remove/replace only obsolete workflow-kit rules after comparing local edits;
old stage gates and verbose output templates must not stay active alongside v2.
Historical `plan.md` is not an installation source. The swarm policy in
`.agent-workflow/SWARM.md` uses the host's native subagents when available and
permitted, and falls back to sequential slices otherwise. Built-in roles suffice.

Configure actual required project checks from manifests/existing CI using
`.agent-workflow/QUALITY.md`. Adapt the quality CI template for project runtime,
locked dependencies and services if equivalent required checks do not exist.
Missing commands/setup remain an explicit installation gap; do not claim CI is
enforced or branch protection enabled without checking the target repository.
Do not overwrite existing hooks, settings, CI or branch protection blindly.

Do not install dependencies, modify product code, commit, push or change remote
settings merely to install instructions. Show a concise diff summary and gaps.
Security templates and hooks are separate options; their scanner coverage is
limited and they do not enforce application tests or prove semantic correctness.
'''
        if tool == "claude":
            install += (
                "\nOptionally merge settings_folder/settings.json into .claude/settings.json and\n"
                "copy precommit_guard.py into .claude/hooks/. Preserve existing permissions/hooks.\n"
                "Copy `agents_folder/swarm-*.md` into `.claude/agents/` to give the head the\n"
                "scout/builder/checker workers from SWARM.md with restricted tools; the rest of\n"
                "agents_folder/ is an optional role library. Built-in subagents also work.\n"
            )
        if tool == "codex":
            install += (
                "\nThe Codex adapter delegates by default to native Codex subagents under the\n"
                "host rules in SWARM.md, on the smallest capable model such as `gpt-6-luna`.\n"
                "`zcode_glm.ask_glm` is the fallback when the host has no native subagents.\n"
                "The main session checks the answer and owns the result.\n"
            )
        if tool == "zcode":
            install += (
                "\nCopy the role files `agents_folder/*.md` (not its `README.md`) into\n"
                "`.zcode/agents/` to give the head the scout/developer/checker workers and the\n"
                "specialist roles from SWARM.md with restricted tools. A role file is Markdown:\n"
                "its frontmatter names the role, its description, its tools and\n"
                "`injectAgentsMd: false`; its body is the role's whole instruction. Workers get\n"
                "no project AGENTS.md, so every brief carries the conventions the worker needs.\n"
                "ZCode loads `.zcode/agents/` and `.zcode/skills/` when a session starts or\n"
                "is resumed. A running session may keep what it loaded, so a role or skill\n"
                "added or changed later can stay invisible to its next turn: start a new\n"
                "session (or reload the host) and confirm it with one worker start.\n"
                "Every role is pinned to `model:\n"
                "account:zai-individual-coding-plan/GLM-5.3-Flash` with `thoughtLevel: high`. If\n"
                "the user's account differs, change `model:` in each installed role to the\n"
                "value the ZCode model picker shows, with a `thoughtLevel:` the picker offers\n"
                "for that model; a pinned model without a thought level does not start. If\n"
                "the project also uses Codex, keep both tool sections in AGENTS.md; each\n"
                "applies to its own tool.\n"
                "\nOptional permission hook, local rules only: when the user asks for fewer\n"
                "permission prompts, copy `hooks_folder/review_command.py` and\n"
                "`hooks_folder/policy.json` into `.zcode/hooks/` and merge\n"
                "`hooks_folder/config.example.json` into the user config `~/.zcode/cli/config.json`\n"
                "(a home config: only on the user's request). The registration is per machine and\n"
                "reaches each project's script through `${ZCODE_PROJECT_DIR}`, so a project without\n"
                "`.zcode/hooks/review_command.py` is unaffected. It uses the `PreToolUse` event:\n"
                "allowed and blocked commands then create no permission request at all, while on\n"
                "`PermissionRequest` ZCode shows its approval card for every high-risk command\n"
                "before asking the hook. A registration in the project's `.zcode/config.json`\n"
                "is blocked by ZCode 4.0.0 (\"Project hooks are pending workspace trust\").\n"
                "Read-only commands, git reads, the listed test and build tools and the kit's own\n"
                "scripts run without a prompt; clearly dangerous commands are blocked with a\n"
                "message; secrets, formatters, other scripts and everything else go to the user.\n"
                "Nothing leaves the machine and no model is called. Extend the lists in\n"
                "`policy.json`. Hook configuration is read when a session starts: reload the host,\n"
                "then confirm that `git status` runs without a prompt and that the ZCode log\n"
                "`~/.zcode/cli/log/zcode-<date>.jsonl` has a `hook.run.allowed` entry with source\n"
                "`config.PreToolUse.0.0`. Remove the `hooks` key to turn the hook off.\n"
            )
        if tool == "antigravity":
            install += (
                "\nCopy the role files `agents_folder/*.md` into `.agents/agents/<name>/agent.md`\n"
                "(for example `agents_folder/scout.md` -> `.agents/agents/scout/agent.md`) to\n"
                "give the head the `coordinator` (`inherit`, follows parent session model) and\n"
                "`scout`/`developer`/`checker` (`flash`) subagents from SWARM.md, called via\n"
                "`invoke_subagent`. Each role file pins its `model:` in frontmatter.\n"
                "\nOptional Antigravity `PreToolUse` commit/secret hook: copy `hooks_folder/precommit_guard.py`\n"
                "into `.agents/hooks/precommit_guard.py` and merge `hooks_folder/hooks.example.json`\n"
                "into `.agents/hooks.json` so `run_command` runs `secret_scan.py --staged` and\n"
                "blocks `--no-verify` before `git commit`.\n"
            )
        files[base / "readme.md"] = install.encode()
        files[base / "PROMPT_TO_INSTALL.md"] = (
            f"# Install {tool}\n\n"
            "With the full kit, one command does it:\n\n"
            "```sh\n"
            f"python3 -B kit/install.py --target <project> --adapter {tool}\n"
            "```\n\n"
            "It writes only the files listed in its report, records what it wrote in\n"
            "`.agent-workflow/kit.json`, and never overwrites a file the project\n"
            "already had: those are reported as conflicts and left alone. A second\n"
            "run changes nothing. Add `--dry-run` to see the plan without writing.\n\n"
            "With a standalone kit (no `kit/` folder), tell the agent:\n\n"
            "```text\n"
            f"Find the supplied {folder} folder (its location may vary). Read its\n"
            "common/INSTALL.md and readme.md, then install into the target project,\n"
            "following its mappings, migration and preservation rules. Configure project\n"
            "checks from actual manifests/CI. Report unresolved setup concisely.\n```\n"
        ).encode()
    return files


def installed_files(root=ROOT, expected=None):
    """Map the kit's own installed copy (.agent-workflow/, .agents/, ...) to its bytes.

    This repository uses its own Codex installation, so the installed copy has to
    follow the sources like the generated kits do. Without this it drifts silently:
    a change lands in codex_workflow/common/ but not in .agent-workflow/.

    Returns nothing when this kit is not self-installed (a copy of the kit, or a
    project that only consumes it): then there is no installed copy to follow.
    """
    if not (root / ".agent-workflow").is_dir() or not (root / ".agents").is_dir():
        return {}
    codex = root / SETS["codex"]
    files = {}
    if expected is None:
        for source in sources(codex / "common"):
            files[root / ".agent-workflow" / source.relative_to(codex / "common")] = source.read_bytes()
        for source in sources(codex / "skills_folder"):
            files[root / ".agents/skills" / source.relative_to(codex / "skills_folder")] = source.read_bytes()
        for source in sources(codex / "scripts_folder"):
            files[root / ".codex/scripts" / source.relative_to(codex / "scripts_folder")] = source.read_bytes()
        files[root / "DEFINITION_OF_DONE.md"] = (codex / "DEFINITION_OF_DONE.md").read_bytes()
        return files
    mappings = (
        (codex / "common", root / ".agent-workflow"),
        (codex / "skills_folder", root / ".agents/skills"),
        (codex / "scripts_folder", root / ".codex/scripts"),
    )
    for path, content in expected.items():
        for src_dir, dest_dir in mappings:
            if path.is_relative_to(src_dir):
                files[dest_dir / path.relative_to(src_dir)] = content
                break
        else:
            if path == codex / "DEFINITION_OF_DONE.md":
                files[root / "DEFINITION_OF_DONE.md"] = content
    return files


def merge_agent_instructions(root, generated):
    """Keep the project's own AGENTS.md section under the generated instructions.

    AGENTS.md is generated first and then extended by this repository with a
    "This repository" section. Replacing the whole file would delete it; keeping
    the old file would freeze the generated part. So: new prefix, old tail.

    Returns None when the file was hand-edited and cannot be merged safely.
    """
    path = root / "AGENTS.md"
    if not path.exists():
        return generated
    current = path.read_bytes()
    if current == generated:
        return generated
    codex_agents = root / SETS["codex"] / "AGENTS.md"
    previous = codex_agents.read_bytes() if codex_agents.is_file() else b""
    if previous and current.startswith(previous):
        return generated + current[len(previous):]
    return current if current.startswith(generated) else None


def sync(root=ROOT, check=True):
    """Return drifted/orphaned paths; unless check, rewrite drift and prune orphans."""
    expected = expected_files(root)
    # The installed copy follows the same sources, with AGENTS.md merged rather
    # than overwritten so the repository section survives. Read the old prefix
    # before writing so one pass updates both adapter and self-installed copies.
    installed = installed_files(root, expected)
    if installed:
        agents = merge_agent_instructions(root, expected.get(root / SETS["codex"] / "AGENTS.md", b""))
        if agents is not None:
            installed[root / "AGENTS.md"] = agents
        expected.update(installed)
    different = []
    for path, content in expected.items():
        if not path.exists() or path.read_bytes() != content:
            different.append(str(path.relative_to(root)))
            if not check:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(content)
    for folder in generated_dirs(root):
        for path in (sources(folder) if folder.is_dir() else []):
            if path not in expected:
                different.append(f"{path.relative_to(root)} (orphan)")
                if not check:
                    path.unlink()
        if not check and folder.is_dir():
            for empty in sorted((d for d in folder.rglob("*") if d.is_dir()), reverse=True):
                if not any(empty.iterdir()):
                    empty.rmdir()
    for folder in SETS.values():
        adapter_dir = root / folder
        if not adapter_dir.is_dir():
            continue
        for path in sorted(adapter_dir.iterdir()):
            if not path.is_file() or is_scratch(path) or path.name == "plan.md":
                continue
            if path not in expected:
                different.append(f"{path.relative_to(root)} (orphan)")
                if not check:
                    path.unlink()
    return different


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    changed = sync(check=args.check)
    if args.check and changed:
        print("Generated kit drift:\n" + "\n".join(changed))
        return 1
    print(f"{'Checked' if args.check else 'Updated'} kit copies ({len(changed)} differences)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
