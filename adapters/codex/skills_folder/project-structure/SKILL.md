---
name: project-structure
description: "Designs clean file/folder structure for new projects (Vertical Slice + Shared Core) and maps existing repositories to propose safe, incremental restructuring. Use when starting a project layout, adding new modules, or auditing/reorganizing messy folders; for symbol lookup alone use code-map."
---

# project-structure

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## New projects (greenfield)
Default to **Hybrid Vertical Slice / Feature-Based + thin Shared Core**:
- Group code by business feature/capability (avoid scattered horizontal layers like `controllers/`, `services/`, `models/`).
- Keep `shared/` or `core/` strictly for cross-cutting primitives (DB pool, auth middleware, logging, shared domain types).
- Colocate unit tests and feature schemas/types next to the feature; keep repository root clean (manifests, README, CI, entrypoints only).
- Follow stack idioms (`src/features/` + `src/shared/` for TS/Python, `crates/` or `src/<module>/` for Rust, `cmd/` + `internal/<feature>/` for Go).
- Never create dumping grounds (`utils/`, `helpers/`, `misc/`, `common/`).

## Existing projects (brownfield)
Map first, propose before moving:
1. Build or refresh the live file/symbol map (`code-map` / `F3 3:SETTINGS -> 5:MAP` Merkle index).
2. Detect layout smells with exact `file:line` evidence: god-files (>500 lines), root clutter, `utils/`/`misc/` dumping grounds, horizontal layer scatter, circular cross-feature imports, misplaced tests.
3. Present a concrete, incremental `Before -> After` restructuring plan in small reversible stages (never silently move/rename files without approval).
4. Preserve public imports/re-exports during migration and verify builds/tests after each stage.

## Procedure
1. **Classify scope** as greenfield (new layout/module) or brownfield (existing repository audit/reorganization).
2. **Map before editing**: on existing repos, build or refresh `.project-context/code-map.md` (or Merkle index) to trace module boundaries and callers.
3. **Design or audit**: apply Vertical Slice + thin Shared Core for new layouts, or cite exact `file:line` layout smells for existing repos.
4. **Propose reversible stages**: present a `Before -> After` directory tree and small incremental move stages; wait for approval before moving/renaming files.
5. **Migrate and verify**: update imports or preserve compatibility re-exports, then run build and test checks after each stage.

## Not this skill
Do not rewrite business logic while reorganizing files; for pure symbol navigation or caller lookup alone use `code-map`.
