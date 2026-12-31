# Connecting AI clients over MCP

HomeOps exposes a Model Context Protocol server at `/mcp` (Streamable HTTP, stateless). It
uses the same data and permissions as the UI. AI is optional: nothing in HomeOps needs an AI
provider.

## 1. Create a token

In the UI, go to **Integrations → MCP & tokens → New token** and keep the default
`inventory:read` scope. Alternatively, run this on the server:

```sh
homeops token create --name claude-laptop --scope inventory:read --expires-in-days 90
```

The token (`hop_…`) is shown once. HomeOps stores only its SHA-256 hash.

## 2. Connect

**Claude Code over Streamable HTTP:**

```sh
claude mcp add --transport http homeops https://homeops.example.com/mcp \
  --header "Authorization: Bearer $HOMEOPS_TOKEN"
```

**Any stdio-only client:** use the bundled proxy. It forwards `tools/list` and `tools/call`
to the remote server:

```sh
claude mcp add homeops -e HOMEOPS_TOKEN=hop_… -- \
  homeops mcp proxy --url https://homeops.example.com/mcp
```

**Generic clients:** POST JSON-RPC to `/mcp` with `Authorization: Bearer <token>`. Cookies are
never accepted on `/mcp`.

## Tools

| Tool | Scope | Returns |
|---|---|---|
| `get_infrastructure_overview` | `inventory:read` | Providers, counts by kind/health, recent changes, entities needing attention |
| `search_resources` | `inventory:read` | Filter by kind, namespace, name substring, health, `label=value`; cursor-paginated |
| `get_resource_details` | `inventory:read` | Attributes, labels, health, staleness, last 10 changes |
| `get_resource_relationships` | `inventory:read` | Edges with basis and evidence, depth 1–3, optional minimum basis |
| `analyze_impact` | `inventory:read` | Dependents that may break if a resource fails, with hop count, the edge they depend through, and how many unaffected alternatives remain |
| `get_recent_infrastructure_changes` | `inventory:read` | Newest-first changes across all resources (created, updated with diff, recreated, deleted, restored); filter by change type; cursor-paginated |
| `get_discovery_status` | `inventory:read` | Provider connectivity, per-kind synced/forbidden/error, counts |

Every result includes `as_of`. Every relationship carries a **basis**:

- `confirmed`: declared in the API **and** observed at runtime.
- `declared`: stated by the Kubernetes API, e.g. owner references, selectors, volume refs.
- `observed`: seen at runtime, e.g. EndpointSlice readiness.
- `inferred`: a heuristic guess. No M1 rule produces these. They will always be labelled.

Agents should treat `declared` as configuration and `confirmed` as configuration that is
working right now.

`analyze_impact` ignores `inferred` edges. It reports what *may* be affected, not an outage
forecast: `alternatives > 0` means the dependent still has another serving target of the same
kind (for example a second ready Pod behind a Service), so expect degradation rather than
failure.

## Limits and auditing

- Each token is limited to 120 tool calls per minute. Beyond that, calls are rejected.
- Every call is written to the audit log (**Integrations → Audit log**), whether allowed,
  denied or failed. The log records the tool, arguments, outcome and duration.
- A token without the required scope gets a structured error naming `required_scope`.
- There are no write tools in this release. Operations will go through an approval workflow
  that AI cannot bypass.
