# REST API (`/api/v1`)

Authenticate with the session cookie (UI) or `Authorization: Bearer hop_…`.

- Cookie-authenticated `POST`/`DELETE` requests need the header `x-homeops-csrf: 1`.
- Errors are `application/problem+json` (RFC 9457).
- List endpoints return `{ "items": [...], "next_cursor": … }`. Pass `cursor` (entities) or
  `before` (changes) to get the next page.

| Method & path | Scope | Notes |
|---|---|---|
| `GET /health` | none | Liveness/readiness. |
| `GET /auth/state` | none | `{ setup_required, user }` |
| `POST /auth/setup` | setup token | `{ token, username, password }`. Only works while no user exists. |
| `POST /auth/login` / `POST /auth/logout` | none / session | Sets or clears the session cookie. |
| `GET /overview` | `inventory:read` | Counts, health, attention list. |
| `GET /entities` | `inventory:read` | Query params: `kind`, `namespace`, `q`, `health`, `label=k=v`, `limit` (≤200), `cursor`. |
| `GET /entities/{id}` | `inventory:read` | Full entity with attributes. |
| `GET /entities/{id}/relations` | `inventory:read` | Query params: `direction=out\|in\|both`, `depth` 1–3, `min_basis`. Capped at 500 edges (`truncated`). |
| `GET /entities/{id}/impact` | `inventory:read` | What may break if this resource fails: dependents reached over non-inferred edges (≤6 hops, ≤300 resources), each with `depth`, `via` (relation, basis, dependency) and `alternatives` (other serving targets of the same kind). `404` if unknown. |
| `GET /graph?namespace=` | `inventory:read` | Every relation touching resources in the namespace, including cluster-scoped neighbours (Nodes, PVs, StorageClasses). Capped at 1000 edges (`truncated`). |
| `GET /events` | `inventory:read` | Server-Sent Events. Emits `event: inventory` with `{"events":n,"at":...}` after each committed ingest batch, so clients know to refetch. Carries no resource data. |
| `GET /entities/{id}/changes`, `GET /changes` | `inventory:read` | Query params: `change` (comma list: `created,updated,recreated,deleted,restored`), `before`, `limit`. |
| `GET /discovery` | `inventory:read` | Per-provider, per-kind sync state. |
| `GET /mcp/status` | `inventory:read` | MCP endpoint and tool list. |
| `GET /tokens`, `POST /tokens`, `DELETE /tokens/{id}` | `tokens:manage` | `POST` body: `{ name, scopes, expires_in_days? }`. The secret is returned once. |
| `GET /audit` | `audit:read` | Query params: `before`, `limit` (≤500). |

An OpenAPI document is planned. Until then, this table and `crates/server/src/api.rs` are the
reference.
