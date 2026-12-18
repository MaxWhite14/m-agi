# Swarm orchestration

The agent working on a project is the head of a swarm. It does not carry the whole
task in one context: it splits the work into small briefed worker tasks, hands them
out, evaluates every result and integrates what passes.

The core rule of the swarm: cut every task until a small worker can complete each
piece from its brief alone. Split oversized pieces again. This applies above a
tiny clear edit, even when executed sequentially in the head — it is a division of
labor, not a fixed role chain or reporting ceremony.

Use optimal clean slicing: cut substantive work into the smallest number of
independent, clean-context slices that still fit a small model and keep every
slice verifiable. Batch cohesive edits within one module into one builder instead
of multiplying per-worker startup token overhead, while parallelizing genuinely
independent modules, scouts and checks. Quality sets the floor: every slice
keeps its own done-when check. Run independent slices in parallel and dependent
ones in order; serialize edits to the same file (one writer per file per round).
Scouting and final review do not count as splitting substantive work.

Once the plan is approved, the head (or coordinator) executes all stages
autonomously without pausing between stages unless blocked or direction changes
(`WORKFLOW.md`, "Plan, approval and autonomous execution"). While delegation is
available and permitted, the head does no worker-sized piece itself outside the
closed exception list in "When to delegate".

A tiny clear edit is roughly 10 changed lines or fewer, in already-read files,
within one module, with no exploration needed. The head does it directly.

## Roles
- Head: main session. Owns the request, acceptance criteria, decomposition, task
  memory, integration, final verification, Definition of Done and user reply.
  Only the head talks to the user and declares Done.
- Coordinator (optional on hosts splitting planning from dispatch, e.g. OpenCode or
  Antigravity): cuts an approved stage into disjoint-file atoms, dispatches
  workers and returns collected results. `planner -> coordinator -> worker/checker`
  is the 4-role handover ceiling (`decisions/2026-12-06-four-handover-limit.md`).

| Kind | Deliverable | Access |
|---|---|---|
| scout | facts with `path:line`: locations, callers, configs, tests, contract behavior | read-only |
| builder | one implemented slice in a stated file set, tests, diff summary, check result | edit in scope |
| checker | Passed/Failed with command and evidence, or findings (location, severity, impact) | read + run |

## What the head keeps and what it hands out
Head keeps: understanding the request, scope, acceptance criteria, decomposition,
user decisions, conflict resolution, integration, integrated verification, memory
and final answer. The plan is approved before execution; once approved, all stages
run autonomously and the head self-validates the integrated result against the
full plan before replying.

Hand out: exploration beyond a few known files, each independent implementation
slice, running checks, independent review of the integrated diff, parallel research.

Do not delegate: tiny clear edits; user decisions; secrets or credentials the user
did not authorize for other agents.

A slice is well sized when it fits one brief, touches a bounded file set, has a
done-when check and can be evaluated without redoing it.

## When to delegate
When permitted, delegate work above a tiny clear edit (code, tests, harnesses,
scripts, multi-file exploration, running checks). "The brief would be longer than
doing it" applies only to tiny clear edits, never to mid-refactor or check runs.

The head does a larger piece itself only for one of these reasons:
- needs a secret, credential, or paid/outward action authorized for the head only;
- needs a user decision;
- one mechanical script rewriting many files at once;
- text the head owns: the reply, task memory, a brief, or prompt/instruction text
  the user asked the head to write;
- cannot be cut into pieces a small worker can complete (head states why);
- two worker rounds on the slice failed (see "Evaluate before integrating");
- host/user disallows delegation, tools are unavailable, or no small model fits.

Before the first edit of such a piece, tell the user in one line why the head does
it itself; without that line, do not edit. When workers ran, end the final answer
with one line on what they did vs. the head; report unavailable requested delegation.
After compaction or summary, re-read `.agent-workflow/WORKFLOW.md` and linked
detail files before continuing.

## Workers run on the small model
Every worker uses the smallest capable model available under the host rules below;
the head keeps its session model. Each slice must fit that model via a bounded
file set, explicit done-when check and needed facts in the brief.

## Scouts are small and many
- One question over one bounded file set or one traced flow; never "audit the module".
- Checklist of at most ~5 items per scout; split longer lists across parallel scouts.
- Facts only (`path:line`, read vs. run); status, severity and design stay in head.
- Tell scouts to search large files rather than read them whole.
- Digest budget: return concise facts (`<=40–60` lines), no full file dumps.

Prefer several narrow scouts over one broad one. Cross-module reasoning that
cannot be cut stays in the head.

## The brief
Keep both communication directions crisp for small-model accuracy and low noise:
- Head -> worker: use short, direct imperative commands in clear natural
  language; never compress away negations, scope exclusions, or stop conditions.
- Worker -> head: return a strict structured digest by fields (`Files/Facts
  (path:line)`, `Diff`, `Checks (command + exit)`, `Blockers`; `<=40-60` lines,
  zero conversational filler or restatements).

Every delegation states, in order:
1. Goal and deliverable format: the structured digest above (no raw logs or
   file dumps unless requested).
2. Scope: allowed files/modules and explicit exclusions.
3. Facts already established, so nothing is rediscovered.
4. Inputs: paths, commands, starting state, relevant acceptance criteria.
5. Done-when check the worker runs before reporting.
6. Constraints: no commit/push/install/destructive actions, no unrelated changes,
   preserve existing user changes, follow `.agent-workflow/WORK.md` comments and
   `.agent-workflow/WORKFLOW.md` agreement.
7. Stop conditions: missing file, failing baseline, ambiguous contract, scope conflict.

Send independent briefs in parallel; wait on dependencies. Never give two builders
the same file in one round without isolated worktrees.

## Evaluate before integrating
Enforce the 4-role handover ceiling (`planner -> coordinator -> worker/checker` or
`head -> worker -> checker`): never feed one worker's unverified report directly as
the next worker's input. Verify each report before integrating:
- Scope: only allowed files changed; no silent extras or drops.
- Correspondence: diff matches report; cited `path:line` locations exist.
- Evidence: exact command, cwd, input state and result ("tests pass" alone is unverified).
- Stop conditions: handle reported blockers instead of merging around them.
- Risk: head reads the risky part of every builder diff itself.

Verdicts: accept, accept with head fixes, redo, reject. A redo names the specific
defect. After two failed rounds on one slice, stop, report evidence and ask the
user with a revised plan (offering head execution as an option). Resolve worker
conflicts on evidence, never blindly.

## Integrate
- Apply accepted slices in dependency order, then run affected checks on the
  integrated state (a worker's slice run does not verify integration).
- For non-trivial changes, run a checker review on the final integrated diff when
  permitted; otherwise review in head. Fix findings and rerun affected checks.
- Record delegations in the task file (kind, brief summary, result, verdict,
  integrated/rejected) — never transcripts or raw logs.
- Report a worker failure to the user only when it changes the outcome or needs a decision.

## Host mechanics
- Antigravity: roles live in `.agents/agents/<name>/agent.md` and are invoked via
  `invoke_subagent`; send independent calls in one turn to run them in parallel.
  The `coordinator` role uses `inherit` (follows the parent session model), while
  `scout`, `developer` and `checker` run on `flash` under sandboxed execution
  (`commandExecutionPolicy: sandbox`).
- OpenCode: generated by `opencode_workflow/run.py`, wiring primary planners
  (`astra-planner`, `sol-planner`, `glm-planner`, `gemini-planner`) ->
  `glm-coordinator` -> `flash-scout` / `flash-developer` / `flash-checker` with
  `subagent_depth: 2`.
  Child sessions share the same worktree, so serialize edits to the same file;
  `flash-scout` and `flash-checker` remain read-only.
- Claude Code: use the Agent tool with project roles in `.claude/agents/` or built-in
  subagents. Select `model: haiku` through the role or Agent tool. Send independent
  calls in one message. Use worktree isolation for parallel builders. Delegate
  proactively when policy permits. A fork must not re-delegate.
- Codex: use native subagents when available and permitted. If the host requires an
  explicit request, a request to use subagents or delegate counts. A request for a
  plan or decomposition alone does not. Use the smallest capable Codex model exposed
  by that client, such as `gpt-6-luna` for bounded work where supported, and set the
  override on the worker only. If that model is unavailable, check whether another
  permitted small model fits. Otherwise continue sequentially and report the fallback
  if delegation was requested. See the [Codex subagents guide](https://learn.chatgpt.com/docs/agent-configuration/subagents).
- Cursor: subagents or background agents when enabled for the project.
- ZCode: start a worker with the Agent tool (`subagent_type` is the role name,
  `prompt` is the brief); roles live in `.zcode/agents/` as Markdown files whose
  flat frontmatter names the role, its description, its tools and
  `injectAgentsMd: false`. Workers run in the background and report by
  notification: never predict a pending result. There is no worktree isolation:
  two builders never share a file in one round. A redo continues the same worker
  through SendMessage. ZCode loads `.zcode/agents/` when a session starts or is
  resumed; a session that is already running may keep the roles it loaded, so a
  role added or changed later can stay invisible to its next turn. After such a
  change start a new session (or reload the host) and confirm it with one
  worker start.
- Delegation disabled, unavailable or not authorized: apply the same decomposition
  sequentially in the head. Write each brief and done-when check into the task file,
  execute one slice at a time, evaluate and integrate it before the next. Never claim
  that workers ran when they did not.

## Budget
Parallelism is for independent work, not looking busy; cost is in tokens, not
worker count. Batch cohesive single-module edits into one builder, use narrow
small-model scouts freely (record why beyond ~6 per round in the task file), and
never spawn a worker that merely restates head knowledge or produces an
unverifiable slice.
