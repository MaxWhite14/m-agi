# Install antigravity

With the full kit, one command does it:

```sh
python3 -B kit/install.py --target <project> --adapter antigravity
```

It writes only the files listed in its report, records what it wrote in
`.agent-workflow/kit.json`, and never overwrites a file the project
already had: those are reported as conflicts and left alone. A second
run changes nothing. Add `--dry-run` to see the plan without writing.

With a standalone kit (no `kit/` folder), tell the agent:

```text
Find the supplied antigravity_workflow folder (its location may vary). Read its
common/INSTALL.md and readme.md, then install into the target project,
following its mappings, migration and preservation rules. Configure project
checks from actual manifests/CI. Report unresolved setup concisely.
```
