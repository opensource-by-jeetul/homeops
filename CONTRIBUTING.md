# Contributing

Thanks for helping. A few rules keep HomeOps trustworthy:

1. **Never fake data.** No mock metrics, no placeholder screens, and no relationship without
   evidence. If HomeOps does not know, it says so (`unknown`, `forbidden`, `stale`).
2. **Read-only by default.** Providers observe. Anything that changes infrastructure belongs
   to the future operations workflow, which requires approval and audit.
3. **Every feature ships with tests and docs.**

## Layout

| Path | What |
|---|---|
| `crates/domain` | Core types (`ObservedEntity`, `Evidence`, `IngestEvent`). No I/O. |
| `crates/provider-k8s` | Kubernetes discovery and mapping rules (`map.rs`). |
| `crates/server` | Ingest, store (SQL in `migrations/`), REST, MCP, auth, embedded UI. |
| `web/` | React + TypeScript + Vite UI. |
| `deploy/` | Compose and Kubernetes manifests. |

## Checks (CI runs the same)

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
DATABASE_URL=postgres://… cargo test --workspace   # needs a disposable Postgres
cd web && npm ci && npm run typecheck && npm test && npm run build
```

## Conventions

- **Postgres access:** every query goes through `crate::retry!`, so the service survives
  Postgres restarts. Build the whole query inside the macro.
- **New relationship rules:** add them in `provider-k8s/src/map.rs` with a fixture test in
  `map/tests.rs`. Use a stable `rule_id` and the honest basis: `declared` for API references,
  `observed` for runtime state.
- **Commits:** Conventional Commits (`feat:`, `fix:`, `docs:`, …).
- **New dependencies:** justify them in the PR. Prefer what is already in the tree.

By contributing you agree your work is licensed under Apache-2.0 and that you follow the
[Code of Conduct](CODE_OF_CONDUCT.md).
