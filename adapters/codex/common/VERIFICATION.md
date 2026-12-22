# Verification details

Part of the development agreement in `WORKFLOW.md`. Read it before planning
checks for a code or config change; the core rules there still apply.

- Map observable acceptance criteria to existing/new tests or concrete checks
  before changing behavior (main path, errors, boundaries, compatibility,
  permissions); record intentional gaps.
- Use the existing test framework (or direct-run/script evidence if none, noting
  the gap; add a framework only with user approval).
- Bug fixes need a regression test detecting the original failure (demonstrate
  fail-before/pass-after when feasible; no destructive resets).
- Assert observable behavior on the shipped function — never weaken tests,
  suppress errors, mirror implementation, or re-implement the predicate/filter.
- When porting logic, compare the port against its source programmatically (side-by-side
  reading misses dropped combined conditions) and state any deliberate drops.
- Express invariants as executable assertions on the relying path, not comments.
- Test the failure boundary of every guard (especially anchors, encodings, units).
- Use integration tests for changed component/API/DB contracts and E2E for
  critical user paths; coverage is diagnostic, never proof of correctness.
- Visual/UI changes require running the application (screenshot or E2E); unit tests
  alone leave visual criteria `Not run` and the task unverified.
- Docs-only changes need content/link checks, not builds unless executable examples
  or generation are affected. Non-code tasks cite sources, mark unverified claims,
  and check links, numbers and commands where cheap.
- Choose commands from real manifests and CI. Run affected tests first, then
  lint/type checks; broaden for shared interfaces, dependencies, migrations,
  cross-module behavior, or integration risk.
- Build when compilation, bundling, packaging, generated output, or deployment is
  affected. Reuse valid dev servers/artifacts; do not reinstall deps, clean caches,
  restart services, or rebuild merely because a stage or session changed.
- Avoid duplicating checks already run by an umbrella command or covered by valid
  integration/E2E runs without a concrete reason.
- Reuse a passing check only when all inputs remain valid: source/test contents
  (including uncommitted/untracked files), command/options, config, deps,
  toolchain, and env/services (commit SHA alone is insufficient; rerun if unsure).
- Inspect failing-only or summarized test output in the head rather than pasting
  raw verbose logs.
- A worker's passing check covers its slice only; verify the integrated state in
  the head (`.agent-workflow/SWARM.md`). Rerun affected checks after fixes; rerun
  unchanged failures only to test flakiness/hypotheses (record why). External
  service or vulnerability DB changes invalidate prior evidence.
- Record command, cwd, input revision/state, result (`Passed` / `Failed` /
  `Not run` / `Skipped (reason)`), and env assumptions in task memory; label reused
  runs with original provenance and why still valid.
- Exercise changed runtime behavior via automated test or direct run; if
  unavailable, list unverified criteria and manual steps.
- Plan-vs-diff self-validation gate: review the final diff (new files and callers)
  against every approved plan item (no dropped slices, no unrelated edits) and
  inspect security-sensitive changes (auth, trust boundaries, input, SQL, shell,
  paths, secrets, deserialization, crypto, network). On code/test changes before
  claiming `done`, run `secret_scan.py` and `verify_diff.py` from the active
  tool's scripts directory (`.claude/scripts/`, `.codex/scripts/`,
  `.cursor/scripts/`, `.zcode/scripts/`, or `.agents/scripts/`) plus
  `.agent-workflow/scripts/` with `python3 -B`, and run dependency audits when
  manifests/locks change or due. Pass `--allow-suppressions`, `--allow-harness`,
  or `--allow-test-deletions` to `verify_diff.py` ONLY when the user explicitly
  authorized that change.
- Stop on green (*Termination Lag* guard): once planned scope is delivered and
  required checks plus `verify_diff.py` pass, stop editing immediately — no
  speculative polishing or extra refactors after green checks.
- Unresolved critical/high security issues, failing required checks, and unverified
  mandatory criteria block `done` (`DEFINITION_OF_DONE.md`). Documented failure is
  still failure; review may proceed to diagnose incomplete work.
- CI required checks are independent enforcement for the candidate revision; never
  skip them for local evidence. Configure real project checks — this kit's tests
  do not test the application.
