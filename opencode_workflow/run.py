#!/usr/bin/env python3
"""Run the Astra and GLM workflow in OpenCode."""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path


KIT = Path(__file__).resolve().parent
PLANNER = "astra-planner"
SOL = "sol-planner"
GLM = "glm-planner"
GEMINI = "gemini-planner"
COORDINATOR = "glm-coordinator"
WORKERS = ("flash-scout", "flash-developer", "flash-checker")
PLANNERS = (PLANNER, SOL, GLM, GEMINI)
GLM_MODEL_ID = "glm-5.4"
# Context ceiling for this kit: auto-compaction should start at a working-set size,
# not at the catalog maximum. Applied only to models whose catalog context is at
# least this large — a model with a smaller window cannot take the cap.
CONTEXT_LIMIT = 200_000
MIN_CONTEXT_LIMIT = 32_768
MAX_OUTPUT_LIMIT = 131_072


def model_limit(context_limit):
    """Build OpenCode context and output token limits for a context ceiling."""
    return {"context": context_limit, "output": min(MAX_OUTPUT_LIMIT, context_limit // 2)}


GLM_LIMIT = model_limit(CONTEXT_LIMIT)
MODEL_ID = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+")
PROTECTED = ("*.env", "*.env.*", "**/.env", "**/.env.*", "**/.git/**", ".git", ".git/**")
DANGEROUS = (
    "rm *", "*/rm *", "rmdir *", "find *-delete*", "find *-exec*rm*", "xargs *rm*",
    "truncate *", "shred *", "wipefs *", "blkdiscard *", "dd *", "mkfs*", "fdisk *",
    "parted *", "rsync *--delete*", "chmod *-R *", "chown *-R *", "chgrp *-R *", "sudo *",
    "git clean *", "git reset *--hard*", "git checkout *--*", "git checkout .", "git restore *",
    "git stash drop *", "git stash clear*", "git branch *-D *", "git branch *--delete*",
    "git worktree remove *", "git push *", "git filter-branch *", "git filter-repo *",
    "git commit *--no-verify*", "git commit *-n *", "git commit *-n", "git *-c *core.hooksPath*",
    "shutdown *", "reboot *", "poweroff *", "halt *", "killall *", "pkill *", "crontab -r*",
    "npm publish *", "cargo publish *", "poetry publish *", "twine upload *",
    "sh", "bash", "zsh",
)
# Direct git stays with the head: workers are denied it, so commits and pushes go through the planner.
GIT = ("git", "git *", "*/git", "*/git *")
# The planner runs dangerous commands after the user confirms; workers are denied them.
PLANNER_SHELL = {"*": "allow", **dict.fromkeys(DANGEROUS, "ask")}
WORKER_SHELL = {"*": "allow", **dict.fromkeys(DANGEROUS, "deny"), **dict.fromkeys(GIT, "deny")}


def agent(name, mode, model, *, children=(), read_only=False, shell=PLANNER_SHELL):
    """Assign a model, instructions and permissions to one OpenCode role."""
    protected = dict.fromkeys(PROTECTED, "deny")
    return {
        "description": {
            PLANNER: "Plan the work, delegate execution, and accept or reject the result.",
            SOL: "Plan the work, delegate execution, and accept or reject the result.",
            GLM: "Plan the work, delegate execution, and accept or reject the result.",
            GEMINI: "Plan the work, delegate execution, and accept or reject the result.",
            COORDINATOR: "Execute an approved plan through the Flash workers.",
            "flash-scout": "Return facts with file and line references without editing.",
            "flash-developer": "Implement one brief in its assigned file set.",
            "flash-checker": "Run a named check or review an integrated change.",
        }[name],
        "mode": mode,
        "model": model,
        "prompt": (KIT / "prompts" / f"{PLANNER if name in PLANNERS else name}.md").read_text(encoding="utf-8"),
        "permission": {
            "task": {"*": "deny", **dict.fromkeys(children, "allow")},
            "edit": {"*": "deny"} if read_only else {"*": "allow", **protected},
            "read": {"*": "allow", **protected},
            "external_directory": "allow",
            "bash": shell,
        },
    }


def configuration(astra, sol, glm, gemini, flash, entry):
    """Configure the planners, the coordinator and the worker hierarchy."""
    return {
        "default_agent": entry,
        "subagent_depth": 2,
        "share": "disabled",
        "agent": {
            PLANNER: agent(PLANNER, "primary", astra, children=(COORDINATOR,)),
            SOL: agent(SOL, "primary", sol, children=(COORDINATOR,)),
            GLM: agent(GLM, "primary", glm, children=(COORDINATOR,)),
            GEMINI: agent(GEMINI, "primary", gemini, children=(COORDINATOR,)),
            COORDINATOR: agent(COORDINATOR, "all", glm, children=WORKERS, shell=WORKER_SHELL),
            "flash-scout": agent("flash-scout", "subagent", flash, read_only=True, shell=WORKER_SHELL),
            "flash-developer": agent("flash-developer", "subagent", flash, shell=WORKER_SHELL),
            "flash-checker": agent("flash-checker", "subagent", flash, read_only=True, shell=WORKER_SHELL),
        },
    }


def v2_configuration(config, model, context_limit=CONTEXT_LIMIT):
    """Translate workflow permissions and depth to the OpenCode 2 schema and cap large contexts."""
    agents = {}
    for name, source in config["agent"].items():
        role = {key: source[key] for key in ("description", "mode", "model")}
        role["system"] = source["prompt"]
        rules = []
        for action, policy in source["permission"].items():
            action = {"task": "subagent", "bash": "shell"}.get(action, action)
            resources = policy if isinstance(policy, dict) else {"*": policy}
            rules.extend({"action": action, "resource": resource, "effect": effect}
                         for resource, effect in resources.items())
        role["permissions"] = rules
        agents[name] = role
    v2 = {
        "default_agent": config["default_agent"],
        "model": model,
        "experimental": {"subagent_depth": config["subagent_depth"]},
        "share": config["share"],
        "agents": agents,
    }
    limit = model_limit(context_limit)
    providers = {}
    for source in config["agent"].values():
        provider, _, model_id = source["model"].partition("/")
        if provider and context_allows_limit(model_id):
            providers.setdefault(provider, {"models": {}})["models"][model_id] = {"limit": dict(limit)}
    if providers:
        v2["providers"] = providers
    return v2


def context_allows_limit(model_id):
    """Return True when the model's catalog context is at least CONTEXT_LIMIT.

    A cap above the model's real window makes OpenCode reject the config, so the
    limit is skipped rather than lowered: below the ceiling anything goes, above
    it the model is capped.
    """
    return model_id in {
        GLM_MODEL_ID,
        "gemini-4-hydrogen", "gemini-4-neon", "gemini-4-carbon",
    }


# Role presets. A preset sets models only: permissions, depth and prompts are the
# same for every provider, because the contract (who may edit, who may run git)
# does not depend on which model is speaking.
#
# Each planner keeps its own provider: glm-planner stays on GLM, sol-planner on
# GPT, gemini-planner on Gemini. A preset changes which model a role uses inside
# its own provider family, never moves a role to another provider.
PRESETS = {
    "gemini": {
        "astra": "google/gemini-4-neon",
        "sol": "google/gemini-4-carbon",
        "glm": "zai-coding-plan/glm-5.4",
        "flash": "google/gemini-4-hydrogen",
    },
}


def apply_preset(preset, astra, sol, glm, gemini, flash):
    """Return the five model identifiers, with the preset's values where given."""
    if preset is None:
        return astra, sol, glm, gemini, flash
    values = PRESETS[preset]
    return (values["astra"], values["sol"], values["glm"],
            values.get("gemini", gemini), values["flash"])


def opencode_major(executable):
    """Read the major version of the actual OpenCode binary on PATH."""
    result = subprocess.run([executable, "--version"], capture_output=True, text=True, timeout=10, check=True)
    version = re.search(r"\b(?:v)?(\d+)\.\d+\.\d+\b", result.stdout)
    if not version or version[1] not in {"1", "2"}:
        raise ValueError(f"Unsupported OpenCode version: {result.stdout.strip()}")
    return int(version[1])


def main():
    """Open OpenCode in the selected workspace or print its injected config."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dir", type=Path, default=Path.cwd(), help="Target project or worktree")
    parser.add_argument("--entry", choices=("astra", "sol", "glm", "gemini"), default="astra")
    parser.add_argument("--astra-model", default=os.environ.get("ASTRA_MODEL", "openai/gpt-6.2-astra"))
    parser.add_argument("--sol-model", default=os.environ.get("SOL_MODEL", "openai/gpt-6.2-sol"))
    parser.add_argument("--glm-model", default=os.environ.get("GLM_MODEL", "zai-coding-plan/glm-5.4"))
    parser.add_argument("--gemini-model", default=os.environ.get("GEMINI_MODEL", "google/gemini-4-neon"))
    parser.add_argument("--flash-model", default=os.environ.get("FLASH_MODEL", "zai-coding-plan/glm-5.3-flash"))
    parser.add_argument("--provider", choices=tuple(PRESETS),
                        help="Model preset for all roles: coordinator on the strong fast model, "
                             "workers on the small one. Overrides the --*-model flags.")
    parser.add_argument("--context-limit", type=int, default=CONTEXT_LIMIT,
                        help="Auto-compaction context ceiling in tokens for models with large "
                             f"context windows (default: {CONTEXT_LIMIT})")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--brief", type=Path, help="Submit a brief in JSON event mode instead of opening the TUI")
    action.add_argument("--print-config", action="store_true",
                        help="Print the generated configuration and exit (v2 schema is assumed without OpenCode on PATH)")
    action.add_argument("--debug-agent", choices=(PLANNER, SOL, GLM, GEMINI, COORDINATOR, *WORKERS))
    args = parser.parse_args()
    if args.context_limit < MIN_CONTEXT_LIMIT:
        parser.error(f"--context-limit must be at least {MIN_CONTEXT_LIMIT}.")
    models = apply_preset(args.provider, args.astra_model, args.sol_model,
                          args.glm_model, args.gemini_model, args.flash_model)
    if not all(MODEL_ID.fullmatch(model) for model in models):
        parser.error("Model identifiers must use provider/model syntax.")
    entry = {"astra": PLANNER, "sol": SOL, "glm": GLM, "gemini": GEMINI}[args.entry]
    if os.environ.get("OPENCODE_CONFIG_CONTENT"):
        parser.error("Unset the existing OPENCODE_CONFIG_CONTENT before running this workflow.")
    try:
        config = configuration(*models, entry)
        model = config["agent"][entry]["model"]
        executable = shutil.which("opencode")
        if not executable and not args.print_config:
            parser.error("OpenCode is missing from PATH.")
        # print-config is a pure print and must work without the app installed: the real
        # major cannot be probed then, so the current OpenCode 2 schema is assumed.
        major = opencode_major(executable) if executable else 2
        if major == 2:
            config = v2_configuration(config, model, context_limit=args.context_limit)
        config = json.dumps(config, ensure_ascii=False)
        if args.print_config:
            if not executable:
                print("OpenCode is missing from PATH: printed the OpenCode 2 schema. "
                      "Install OpenCode and rerun --print-config for its actual schema.",
                      file=sys.stderr)
            print(config)
            return
        workspace = args.dir.expanduser().resolve(strict=True)
        if not workspace.is_dir():
            parser.error("The target workspace must be a directory.")
        if args.brief:
            brief = args.brief.expanduser().read_text(encoding="utf-8").strip()
            if not brief:
                parser.error("The brief is empty.")
            mode_flag = "--standalone" if major == 2 else "--pure"
            command = [executable, "run", mode_flag, "--agent", entry, "--model", model, "--format", "json", "--", brief]
        elif args.debug_agent:
            command = ([executable, "debug", "agents", "--standalone"] if major == 2 else
                       [executable, "debug", "agent", args.debug_agent, "--pure"])
        elif major == 2:
            command = [executable, "--standalone"]
        else:
            command = [executable, "--pure", "--agent", entry]
        os.chdir(workspace)
        os.execve(executable, command, {**os.environ, "OPENCODE_CONFIG_CONTENT": config})
    except (OSError, UnicodeError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(2, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    sys.exit(main())
