---
name: code-map
description: "Builds and keeps current a fast map of the codebase so agents locate code without reading everything: module boundaries, entry points, callers of a symbol. Use before planning any non-trivial change and when a task touches more than one module."
---

# code-map

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

Every agent in this workflow reads code through a map, not by opening files at
random. The map is built once, kept in the project, and refreshed when it drifts.

## Procedure
1. **Detect what exists.** Look for an index already present: `.project-context/code-map.md`,
   a tags file, an installed code-graph tool. Reuse it before building anything.
2. **Build the map** if it is missing or stale, in this order:
   - module boundaries: top-level directories and what each owns;
   - entry points: where execution starts (main, routes, CLI, migrations);
   - public contracts: the functions and classes other modules import;
   - cross-module callers: who calls the contract, found with grep over the index,
     never by reading every file.
3. **Record it** in `.project-context/code-map.md`, one line per entry:
   `path/to/file.py:12 — what it is — who calls it`. Line numbers come from files
   you opened, not from memory.
4. **Refresh** when the map disagrees with the code: a symbol moved, a module was
   added, a caller appeared. A stale map is worse than none — say so and rebuild.

## Tool choice

Pick by repository size, not by preference. The map is the requirement; the indexer
is an implementation detail that changes with scale.

| Size | What to use |
|---|---|
| under ~2k files | the Markdown map alone. Indexing does not pay for itself here: the published savings are "small and noisy on a modest codebase, material only once a repo is large". |
| ~2k–10k files | one indexer with a watcher (CodeGraph-style: SQLite + one tool + freshness). Freshness is the property that decides whether anyone still trusts the index in month three. |
| 10k+ files | the same. Add a second tool only for a question the first one cannot answer (see below), not to have both. |

**One indexer, not two.** CodeGraph already answers callers and blast radius. GitNexus
adds only depth-grouped impact ("WILL BREAK" vs "LIKELY AFFECTED") and taint
source→sink. Two indexers means two graphs that drift apart and double the tool
menu the model has to pick from — on a 10k-file repo that is a source of false
confidence, not of coverage.

**Hard split by question.** CodeGraph is the base and answers everything structural:
where a symbol is defined, who calls it, what a change touches. GitNexus is off by
default and is turned on for one question only — "can a value travel from here to
there" (user input reaching a query, a file path, a shell, an auth check). That is
taint analysis, and CodeGraph does not do it.

The rule in one line: **CodeGraph unless the question contains "reach".** If you
cannot state the question as "can X reach Y", you do not need GitNexus.

When the taint question comes up, index with GitNexus, answer it, and switch it
back off. Do not leave both indexes running against the same repository: the two
graphs will disagree about which commit they describe.

**Licence note:** GitNexus is noncommercial. For personal or internal projects this
changes nothing; verify the LICENSE file before building a commercial process on it.

Use whatever index the host or project already has: a code-graph tool, `ctags`,
an IDE index, or plain `grep` over a known file list. The kit ships no indexer and
installs none. What matters is that every agent reads through the same map, not
which tool produced it.

## Freshness
A stale map is worse than no map: the agent trusts it and answers confidently about
 code that moved. Record the commit or hash the map was built against in the file's
first line, and rebuild when it no longer matches `git rev-parse HEAD`.

## Rules
- One map per project, in `.project-context/`, version controlled. Not per agent,
  not per session.
- The map records locations and callers, not behaviour. Behaviour is read from
  the code at the location.
- Never store the whole file contents in the map: it goes stale the moment the
  file changes.
- When a task touches one module and one file, the map is still the first read —
  it is what tells you the task really is that small.

## Not this skill
Do not refactor code while mapping, and do not build embeddings or a vector index
unless the project already uses one.
