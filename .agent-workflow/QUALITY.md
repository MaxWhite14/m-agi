# Project checks and evidence

Install this file as `.agent-workflow/QUALITY.md` and run_checks.py beside it in
`.agent-workflow/scripts/`. Configure `.agent-workflow/checks.json` from the
project's actual manifests and existing CI, preserving existing required checks.

Example schema (replace commands; do not install this example as real checks):
```json
{"checks": [
  {"id": "unit", "command": ["npm", "test", "--", "--run"], "cwd": "."},
  {"id": "types", "command": ["npm", "run", "typecheck"], "cwd": "."}
]}
```

Commands are argument arrays, run without a shell. For compound operations use a
reviewed repository script as the command. Entries must have unique ids and
nonempty commands; cwd is relative to the repository and must stay inside it.

- Local: run `python3 -B .agent-workflow/scripts/run_checks.py --check unit`.
- CI: run without --check to execute every configured required check.
- Missing/empty/invalid configuration, missing tools and failed commands fail.
- The runner does not install tools, cache results, select tests automatically,
  or infer runtime setup. Configure CI setup/service steps for the actual stack.
- The runner prints check ids and exit codes; tools emit their normal output.
  Keep raw output out of memory. Store concise command/result/provenance yourself.
- Reuse of local evidence follows VERIFICATION.md. CI always executes its required set.
- Keep coverage thresholds in the test tool's config, when applicable. Include
  meaningful integration/critical-path checks, not just a line percentage.
- When editing skills in the workflow kit repository itself (or a project that
  ships `evals/run.py`), a change to a skill's text is unverified until its
  evals pass. Run `python3 -B evals/run.py --check` after editing a SKILL.md; a
  skill with no evals yet is not covered, and adding them is part of the change
  that touches it. The evals check triggers, required content and structure — not
  the quality of a model's output, which this kit does not measure.

The supplied quality CI workflow must be adapted for runtime setup, dependencies
and services before enabling it as a required check. Preserve existing CI if it
already supplies equivalent required checks. No checks means incomplete setup,
never successful verification.
