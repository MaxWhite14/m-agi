# Go production engineering

Apply only the parts relevant to the Go package or service under change.

- Package and interface design: accept interfaces, return concrete structs; define
  small, cohesive interfaces on the consumer side rather than large producer
  interfaces. Avoid `util`/`common` dump packages and circular imports.
- Error discipline: wrap errors with operational context (`fmt.Errorf("...: %w", err)`),
  inspect with `errors.Is`/`errors.As` (never string-match `err.Error()`), never
  log-and-return the same error twice, and never discard fallible I/O errors
  (`rows.Err()`, `resp.Body.Close()`, `Close()` on writable files).
- Language traps: avoid the typed-nil interface trap (`var p *MyErr = nil` returned
  as a non-nil `error`). Guard slice backing-array aliasing with `slices.Clone` or
  a full-slice expression (`s[:n:n]`). Pass `context.Context` as the first parameter
  (never store it in structs) and design structs for zero-value usability.
- Verification baseline: run `go test -race ./...` across touched packages and callers,
  `go vet ./...`, and configured `golangci-lint run`. Run `govulncheck ./...`
  (via `dependency_audit.py`) on dependency or security changes.
- Clean diffs: never commit compiled `*.test` binaries, `*.pprof`/`*.prof` dumps, or
  suppression directives such as `//nolint`, `//#nosec`, or `//lint:ignore`
  (`verify_diff.py` rejects them).
