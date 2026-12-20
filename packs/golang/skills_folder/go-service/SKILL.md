---
name: go-service
description: "Builds and hardens Go HTTP and gRPC servers/clients, database/sql, pgx, and sqlc connection pools and transactions, and graceful shutdown. Use for Go service runtime wiring and persistence; NOT for low-level concurrency primitives (go-concurrency) or API schema design alone (api-contract)."
---

# Go service
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/golang.md`.

## Procedure
1. Harden HTTP and gRPC boundaries: never use bare `http.DefaultClient` or `http.ListenAndServe` without timeouts (`ReadHeaderTimeout`, `ReadTimeout`, `WriteTimeout`, `IdleTimeout`, and client/transport timeouts). Bound incoming request bodies with `http.MaxBytesReader`, drain and `Close()` client `resp.Body` to preserve keep-alive pooling, and map internal errors to explicit HTTP/gRPC status codes without leaking SQL or stack traces.
2. Enforce database and Redis discipline (`database/sql`, `pgx`, `sqlc`): pass `ctx` into every query/exec; `defer rows.Close()` after the error check and always inspect `if err := rows.Err(); err != nil`. Guard transactions with `defer tx.Rollback(ctx)` (or `tx.Rollback()`) before `tx.Commit`, configure pool limits (`MaxOpenConns`, `MaxConnLifetime`), and use parameterized queries only.
3. Wire graceful lifecycle and observability: use `signal.NotifyContext` (`SIGINT`, `SIGTERM`) for ordered shutdown (stop accepting traffic -> `srv.Shutdown(shutdownCtx)` -> drain workers -> close DB/cache pools). Emit structured `slog` logs with correlation/request IDs and zero secrets or tokens.
4. Verify service behavior: test handlers and services with `httptest` or real isolated DB/containers, covering timeouts, cancelled contexts, and shutdown cleanup under `go test -race`.
