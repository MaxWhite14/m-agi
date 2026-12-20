---
name: go-perf-test
description: "Writes idiomatic Go table-driven tests and fuzz targets, and tunes performance using testing.B benchmarks, -benchmem, benchstat, pprof CPU/memory profiling, and escape analysis. Use for Go testing and profiling; NOT for general bug debugging (debug) or concurrency design (go-concurrency)."
---

# Go performance and testing
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/golang.md`.

## Procedure
1. Structure tests idiomatically: write table-driven subtests (`t.Run(tc.name, ...)`), mark test helpers with `t.Helper()`, clean up resources with `t.Cleanup()`, and add `go test -fuzz=Fuzz... -fuzztime=10s` for parsers, codecs, and untrusted input boundaries.
2. Measure before optimizing: capture a baseline with `go test -bench=. -benchmem -count=6` and compare candidate runs via `benchstat` (or reproducible `ns/op`, `B/op`, `allocs/op` deltas). Never optimize blind.
3. Profile real bottlenecks: collect `-cpuprofile` / `-memprofile` and inspect with `go tool pprof -top` (`-alloc_space`, `-alloc_objects`) plus escape analysis (`go build -gcflags="-m"`) to fix real heap escapes, slice growth (`make([]T, 0, n)`), `strings.Builder`, or `sync.Pool` misuse.
4. Preserve correctness and keep the tree clean: re-run `go test -race` to prove optimizations keep behavior intact, and remove temporary `*.pprof`, `*.prof`, or compiled `*.test` binaries before finishing.
