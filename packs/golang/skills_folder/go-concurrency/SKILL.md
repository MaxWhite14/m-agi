---
name: go-concurrency
description: "Designs, debugs, and verifies Go concurrency with goroutines, channels, context.Context cancellation, mutexes, errgroup, race conditions, and goroutine leaks. Use for concurrent Go primitives and worker pools; NOT for HTTP/DB service wiring (go-service) or CPU/memory profiling (go-perf-test)."
---

# Go concurrency
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/golang.md`.

## Procedure
1. Enforce goroutine lifecycle ownership: give every goroutine an explicit owner, cancellation signal (`ctx.Done()`), and wait barrier (`errgroup.WithContext`, `sync.WaitGroup`). Never spawn fire-and-forget goroutines that outlive requests or leak across tests.
2. Keep channels and `select` safe: close channels only from the sender; guard blocking sends and receives with `case <-ctx.Done():`. Prefer bounded worker pools (`errgroup.SetLimit(n)` or a semaphore) over spawning unbounded goroutines per input element.
3. Maintain synchronization hygiene: never copy `sync.Mutex`, `sync.WaitGroup`, or atomics by value; call `wg.Add(1)` before `go func()`; release locks before blocking I/O or channel operations. Check `go.mod` Go version for pre-1.22 loop-variable capture, and avoid `time.After` inside hot `for/select` loops (use `time.NewTimer`/`time.NewTicker` with `Stop()`).
4. Verify concurrency invariants: run `go test -race -count=1` exercising contention, cancellation, and timeout paths, plus goroutine-leak checks such as `goleak` when present.
