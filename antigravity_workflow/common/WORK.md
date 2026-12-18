# Work and communication details

Part of the development agreement in `WORKFLOW.md`. Read it before long or
multi-step work, delegation, a task split into slices, or writing code comments
and docstrings; the core rules there still apply.

- Skill routing: consult host metadata first; discover personal/project candidates
  only as needed without seeking approval for routine routing.
- Comments and docstrings: neat, concise, plain human language on new or changed
  public definitions (do not backfill untouched code; follow existing conventions
  where they differ). Python docstrings follow PEP 257: imperative one-line summary
  ending with a period, triple double quotes, blank line before any detail, on each
  new or changed public module, class and function. Comments explain why or a
  non-obvious constraint, never what the code visibly does; no narration, no
  commented-out code, no TODO without owner/ticket. Keep the project's comment language.
- Details block format (paired with the separated summary in `WORKFLOW.md`): report
  each delivered item as `path/to/file.py:123 — what was done`, matching the places
  named in the plan (or naming the produced command/config/new file).
- Record the initial dirty state; "no unrelated changes" means no unrelated edits
  by you, not that the entire worktree is clean.
- Complete the approved scope without silently dropping later slices; fix incidental
  plan blockers and name them in the summary, keeping detailed evidence in task memory.
- Make the smallest change that delivers the requested behavior: no renaming
  unrelated names, no reformatting untouched lines, no "while I am here" refactors,
  and no rewriting many functions for one feature. When the smallest change is
  genuinely ugly, stop and say so instead of quietly doing a wider refactor.
- Reuse before writing: before writing new code, check in order (1) does it
  already exist in the codebase? (2) is it handled by the standard library or an
  existing framework? (3) what is the minimal clean code without speculative
  wrappers? Never cut corners on error handling, boundary checks, callers, or tests.
- Context hygiene: use minimal relevant context, load specialized skills/roles only
  when needed, search large files or read only needed line ranges, keep verbose
  logs/full diffs out of head context, and put the same rule into worker briefs.
- Swarm execution per `.agent-workflow/SWARM.md`: split substantive work into clean
  verifiable slices, parallelize independent work, evaluate reports on evidence,
  and integrate in the head (or execute slices sequentially when delegation is
  unavailable or disallowed).
