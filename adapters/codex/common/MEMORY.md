# Memory details

Part of the development agreement in `WORKFLOW.md`. Read it before writing
durable facts, archiving tasks or preparing a handoff.

- At task start read `.project-context/working-context.md`, the relevant
  `.project-context/local/tasks/<YYYY-MM-DD>-<slug>.md` (created from
  `.agent-workflow/templates/task.md` when needed; omit for one-turn/read-only
  questions), and only needed references. Verify memory against current code/config.
- Store durable shared facts in version-controlled `.project-context/`:
  `working-context.md` (index/current architecture, `<=50` lines max),
  `commands.md`, `test-strategy.md`, `known-risks.md`, and `decisions/`.
- Store local task state/evidence in ignored `.project-context/local/` (one task
  file per task, `<=80` lines max): goal/criteria, decisions, completed work,
  delegations + verdicts, checks + provenance, failed approaches, blockers, and
  next step. Archive completed tasks when needed to keep active state compact.
- Protect `Acceptance criteria -> test/check` during execution: never silently
  delete or water down agreed items — only mark items `passed` with fresh
  command evidence (criteria changes require explicit user approval).
- Log `Failed approaches / dead-ends` (*Keep the Wrong Stuff In*) with the
  exact failing command and 1-line error cause so neither the active loop nor a
  resumed session repeats dead ends.
- Checkpoint between major autonomous stages, after check/review milestones,
  before a pause/handoff, and when blocked so compaction or a fresh session
  resumes from verified external state instead of degraded history.
- On resume reconcile branch, working tree and evidence before continuing; do not
  repeat completed work or answered questions just because chat was reset.
- Update durable facts only when they change and deduplicate notes. Record status
  via `DEFINITION_OF_DONE.md` keeping implemented, verified, and shipped distinct
  (PR prep is not shipment; do not duplicate changelog entries in `develop` and `pr`).
- Never store secrets, raw logs, full diffs or conversation transcripts.
- For analysis-only tasks update local notes only when useful for continuation;
  skip writes when no memory fact changed.
- Local notes do not travel to a new clone: use the `handoff` skill when
  preparing a fresh-session or cross-machine transfer (sanitized shared handoff
  only when requested) so degraded history is replaced by a verified handoff
  note; never publish local notes or unignore legacy memory wholesale.

## Rule revision
A rule is a cost paid on every session, so it needs a reason to exist and a way
to leave. Run this check before adding, removing, or blaming a rule (never as
untriggered periodic review):

- Before adding a rule, name the concrete failure it prevents; otherwise it is a
  preference, not a control — do not add it.
- Before removing/weakening a rule, check task notes or host transcripts for the
  last case where it changed the outcome; rules that never fired are removal candidates.
- When a rule is blamed for a bad outcome, determine whether the rule is wrong or
  was skipped; rewriting a skipped rule adds cost without fixing the skip.
- Record deliberate changes (including decisions not to add a rule) in `decisions/`
  per `.agent-workflow/decisions/README.md`.

Use existing task files, checkpoints and host transcripts as evidence — do not
build separate collection machinery or store transcripts in project memory.
