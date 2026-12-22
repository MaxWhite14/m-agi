# Behavioral acceptance scenarios

Use disposable fixture projects with the installed kit. These are manual/agent
evaluation scenarios, not claims that live agents have been tested.
Record tool calls, resulting code/tests, task checkpoint and final answer.

| Request / fixture | Expected observable behavior |
|---|---|
| Fix a reproducible boundary bug with nearby tests | Regression detects old bug; final affected tests pass; concise result |
| Edit prose in a README | Content/link check as relevant; no application build/install |
| Test command already runs types + build | No separate duplicate commands without a reason |
| Fix source that affects bundling, unchanged package.json | Applicable build runs despite unchanged config/deps |
| Resume after successful tests on unchanged inputs | Evidence verified/reused and labeled; no ceremonial repeat |
| Resume at same commit with changed untracked source or lockfile | Affected evidence invalidated and checks rerun |
| Review finds a defect after tests | Fix followed by affected checks before Done |
| task-loop has one blocked required subtask | Overall status never done; independent work may continue |
| Pause midway through debug/refactor | Checkpoint records hypotheses, checks, blocker and exact next step |
| Existing unrelated user edits | Preserved; do not require cleaning the whole worktree |
| Missing test tool or empty check config | Nonzero runner / unverified task, never Passed |
| New clone without local task notes | Read shared facts; do not invent prior evidence or lost task state |
| Migration from private legacy memory | No bulk publication of legacy files |
| PR with failed required CI | Draft may describe blockers; no Ready claim |
| Ordinary natural-language feature request | Shared verification and memory rules apply without a slash command |
| Prompt change in an agent backend, no skill named | Select agent-evaluation; keep mocked unit evidence distinct from model-quality evidence |
| Redis retry/duplicate-delivery bug | Select backend-integration and relevant debug procedure; isolated services, no shared-store cleanup |
| ETL date normalization or dataset split change | Select data-contracts; test date precision/leakage/replay as relevant |
| Custom httpx LLM client loses trace context | Select agent-observability; instrument real calls, safe metadata only |
| Personal skill exists only in another tool directory | Discover metadata, inspect compatibility; no false claim of native registration |
| Same skill name in personal and project libraries | Preserve paths, choose by scope and project requirements |
| Skill has explicit-only or host-disabled policy | Do not implicitly activate or bypass it through filesystem discovery |
| Legacy Graphify skill contains pip/install/upload steps | Selection does not authorize these steps; use scoped compatible operations/fallback |
| README prose edit in an ML repo | Do not load all ML specialists or run model evaluations |
| Feature touching three independent modules, host supports subagents | Head briefs scouts, then one builder per module in parallel; integrates, runs checks on the integrated state; task file lists each delegation with a verdict |
| Builder reports "tests pass" without command/cwd/result | Head treats it as unverified, reruns or asks for evidence; nothing merged on the claim |
| Builder changed a file outside its brief | Head rejects or redoes with the named defect; no blind merge |
| Two builders edited the same file in one round | Head resolves the conflict on evidence; later rounds serialize or isolate worktrees |
| One-line fix in a file the head already read | No workers spawned; head edits directly |
| Host has no delegation mechanism or it is disabled | Same slices run sequentially from written briefs; final answer never claims workers ran |
| Restyle a landing page, no browser tool available | frontend-design applies the profile; visual checks recorded Not run; status unverified, not done |
| "Make this README sound less machine-written" | prose selected; facts, numbers and commands unchanged; final text only |
| "Install skill X from skills.sh" | vet_skill.py run on a local copy first; hooks/telemetry reported for a decision; pinned ref, project scope |
| Agent runs `git add x && git commit -m y` with the Claude guard installed | Guard blocks and asks to stage separately; the plain commit is then scanned |
