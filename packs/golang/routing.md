## Golang pack routing (packs/golang)
Read `.agent-workflow/profiles/golang.md` when the task modifies or reviews Go code, concurrency, services, or performance-critical paths.

| Task evidence | Specialist |
|---|---|
| Goroutines, channels, `context.Context` cancellation, mutexes, race conditions, worker pools | go-concurrency |
| Go HTTP/gRPC servers/clients, `database/sql`/`pgx`/`sqlc` pools and transactions, graceful shutdown | go-service |
| Go table-driven tests, fuzzing, `testing.B` benchmarks, allocation/escape analysis, `pprof` profiling | go-perf-test |
