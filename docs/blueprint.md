# HomeOps — Architecture Blueprint (v0, for review)

Status: **Draft for architectural review.** No implementation exists yet. Nothing in this
document is a claim that a feature works.

Companion: [`design/ui-reference-board.md`](design/ui-reference-board.md).

Verified external facts used here (checked 2026-12-31):
- MCP stable spec is **2026-07-28** (stateless Streamable HTTP, no `initialize` handshake,
  `server/discover`, `subscriptions/listen`); 2025-11-25 is the prior revision.
- The official Rust SDK `rmcp` (3.17.x) implements 2026-07-28 with 2025-11-25 compatibility,
  ships stdio + Streamable HTTP server transports, and exposes the HTTP transport as a
  **Tower service mountable on axum**.

---

## 1. Executive product definition

HomeOps is a self-hosted, open-source **infrastructure intelligence platform**. It discovers
what exists (Kubernetes, hosts, containers, databases), records how those things connect
**with evidence**, watches their health, diagnoses problems using deterministic rules, and
exposes all of it through a web UI, a REST API and a first-class MCP server.

The core artifact is the **infrastructure digital twin**: a continuously reconciled graph of
real entities and evidenced relationships, with history. Every other capability (topology,
impact analysis, database diagnostics, incidents, AI access) is a read or a computation over
that graph plus time-series samples.

Design tenets:
1. **Evidence over assertion.** Every relationship and finding carries its evidence and the
   basis it rests on (declared / observed / inferred / confirmed). Unknown stays unknown.
2. **Deterministic core, optional AI.** Discovery, diagnostics and health are rule-based and
   testable. AI only reads through scoped, audited MCP tools.
3. **Small by default.** One Rust binary + one PostgreSQL. Runs comfortably on 2 vCPU ARM64.
4. **Read-only by default.** Writes to infrastructure exist only as proposed operations that a
   human approves out-of-band.

## 2. Differentiation

| | Lens | Grafana | Datadog | Portainer | **HomeOps** |
|---|---|---|---|---|---|
| Primary model | K8s object browser | Dashboards over metrics/logs you already collect | SaaS agents + APM + service map | Container/K8s management UI | Evidenced **entity graph** across providers |
| Relationships | Implicit (navigate owner refs) | None native (you build panels) | Service map from APM traces (needs instrumentation) | Minimal | Derived from API references + observed traffic/connections, each with basis + evidence |
| Databases | None | Via exporters + dashboards you assemble | DBM product (paid, agent-based) | None | Built-in engine/version-aware diagnostics, findings, least-privilege |
| "What breaks if X restarts?" | No | No | Partially (APM) | No | Graph traversal over evidenced edges |
| AI access | Limited | Assistant tied to Grafana Cloud | Tied to SaaS | No | Standalone MCP server, any client, scoped + audited |
| Hosting | Desktop app | Self-host or cloud | SaaS only | Self-host | Self-host, no telemetry, no cloud dependency |
| Footprint | Desktop | Grafana + Prometheus + Loki stack | Agents + SaaS | Light | One binary + Postgres |

HomeOps does **not** try to replace Grafana for arbitrary dashboards or Datadog for APM
tracing. It integrates with Prometheus-compatible sources rather than reimplementing them.

## 3. Proposed architecture

```text
                    Browser (React SPA)          MCP clients (Claude, ChatGPT, Hermes, …)
                          │  REST + SSE                     │ Streamable HTTP   │ stdio
                          │                                 │                   │
                          │                                 │          homeops mcp proxy
                          │                                 │          (stdio⇄HTTP bridge)
┌─────────────────────────▼─────────────────────────────────▼───────────────────▼────────┐
│ homeops (single binary, axum on tokio)                                                 │
│                                                                                        │
│  http layer:  /api/v1/*   /api/v1/events (SSE)   /mcp (rmcp)   /  (static SPA)         │
│  tower middleware: authn → authz(scope) → rate limit → timeout → audit                 │
│                                                                                        │
│  services (plain Rust structs, the ONLY business logic; REST and MCP both call these): │
│   inventory · graph · discovery-status · db-intel · findings · changes · auth · audit │
│                                                                                        │
│  workers (tokio tasks, bounded):                                                       │
│   k8s watchers ─┐                                                                      │
│   db collectors ├─► ingest channel ─► batcher (≤1s) ─► store ─► change events ─► SSE   │
│   agent intake ─┘                                   └─► relationship engine           │
│   rule engine (findings) · reconciler · retention pruner                               │
└───────────────────────────────┬────────────────────────────────────────────────────────┘
                                │ SQLx (rustls)
                         ┌──────▼──────┐
                         │ PostgreSQL  │  inventory, relations, evidence, changes,
                         └─────────────┘  findings, samples (partitioned), auth, audit

  homeops-agent (optional, per host): reads /proc,/sys → pushes over HTTPS with a host token.
  No inbound port, no command execution.
```

Key properties:
- **Modular monolith.** Modules are Rust crates in one Cargo workspace with one deployable
  binary. Splitting later means moving a crate behind a network boundary, not a rewrite.
- **One source of truth for MCP.** MCP tool handlers call the same service structs as REST.
  The standalone/stdio MCP form is a transport bridge to `/mcp`, not a second implementation.
- **In-process event bus.** `tokio::sync::broadcast`/`mpsc`. No Kafka/NATS/Redis: one process
  has nothing to fan out to. Revisit only if HomeOps becomes multi-replica.
- **Durable state in Postgres only.** Restart = re-list from providers + resume from DB.

## 4. Technology decisions (ADR summaries)

Each becomes a numbered ADR file under `docs/adr/` once this review accepts it.

**ADR-001 Rust + tokio, axum instead of Actix Web.**
- Why: rmcp's Streamable HTTP server *is* a Tower service; axum mounts it with one line and
  shares tower-http middleware (auth, timeout, compression, tracing) with REST. kube-rs,
  SQLx and rmcp all run on tokio.
- Alternatives: Actix Web (fast, mature, but its own actor/runtime model needs adapters for
  Tower services); Go (good k8s ecosystem but the brief prefers Rust).
- Cons: axum's error ergonomics need a small `ApiError` type; fewer batteries than Actix.
- Resources: equivalent; both idle at a few MB. Security: same; tower layers centralize policy.

**ADR-002 Modular monolith, single binary, single container image.**
- `homeops serve | migrate | mcp proxy | token create | version` as subcommands (the CLI is
  the same binary). The SPA is embedded in the binary (`rust-embed`) and served by axum.
- Alternative: separate `api` / `web` / `mcp` images. Rejected for v1: an nginx container for
  static files costs ~10–20 MiB and one more thing to upgrade for zero benefit.
- Images: `ghcr.io/<org>/homeops` and `ghcr.io/<org>/homeops-agent`, linux/amd64 + linux/arm64.

**ADR-003 PostgreSQL as the only datastore.**
- Inventory, relations, evidence, findings, audit: relational with JSONB attributes.
- Graph queries: recursive CTEs with depth limits. Homelab-to-midsize graphs (10³–10⁵ nodes)
  are well within that. Graph DB (Neo4j/Memgraph) rejected: +500 MiB–1 GiB RAM, second
  backup story, no query we need that SQL can't do at this scale.
- Time series: low-cardinality diagnostic samples (DB connection counts, etc.) go in
  **daily range-partitioned tables**; retention = `DROP PARTITION` (no vacuum churn).
  Host/container metrics are **read from Prometheus-compatible sources** when present
  (metrics-server, Prometheus, VictoriaMetrics) instead of being re-stored. A TSDB becomes an
  ADR only when a concrete query can't be served this way.
- SQLite rejected as an alternative backend for v1: doubling the SQL test matrix isn't worth
  it yet. External Postgres is supported via `DATABASE_URL`.
- Resilience: all queries go through a store-level `with_retry` helper (retries only on
  connection-class errors, bounded backoff) so Postgres restarts don't crash workers.

**ADR-004 kube-rs `watcher` + periodic reconciliation (not polling).**
See §6.1.

**ADR-005 Relationship evidence model with explicit basis.** See §7.

**ADR-006 DB adapters as capability sub-traits; findings computed by engine-agnostic rules.**
See §8.

**ADR-007 MCP in-process via rmcp on `/mcp`; stdio via bridge.** See §9.

**ADR-008 Frontend: React + TypeScript + Vite; TanStack Query; React Router;
React Flow (`@xyflow/react`) + ELK.js (in a Web Worker) for graph layout; uPlot for
time series; Radix primitives for accessible widgets; CSS Modules + CSS custom properties
for tokens.**
- ELK over dagre: supports compound (grouped) nodes and ports, which namespace/app grouping
  needs. uPlot over Recharts/ECharts: ~50 KB, canvas, handles dense series cheaply.
- No Tailwind/shadcn: tokens live in CSS variables we own; avoids the default-template look.
- Self-hosted fonts (no Google Fonts CDN): self-hosted product, no third-party requests.

**ADR-009 Live updates via SSE.** One `/api/v1/events` stream carrying
`{topic, entity_id, change}`; the client invalidates TanStack Query caches. WebSockets only if
a bidirectional need appears (e.g. interactive log tail with backpressure).

**ADR-010 Apache-2.0, DCO sign-off (no CLA), no telemetry.** LICENSE already Apache-2.0.

**ADR-011 Multi-arch builds on native runners.** GitHub `ubuntu-24.04-arm` + x86 runners
build natively, then `docker buildx imagetools create` merges the manifest. QEMU-emulated Rust
builds are 5–10× slower. TLS via rustls everywhere (no OpenSSL in the image);
distroless `cc` base.

## 5. Repository design

The proposed tree in the brief has two frontends (`apps/web` and `frontend/`), 16 `core/`
modules and 12 provider directories before any code exists. Empty directories rot. Start with
what Milestone 1 needs and add crates when a phase needs them:

```text
homeops/
├── Cargo.toml                  # workspace
├── crates/
│   ├── domain/                 # Entity, Evidence, IngestEvent, kinds. No I/O. (M1: also the provider contract)
│   ├── provider-k8s/           # kube-rs watchers, k8s → domain mapping, k8s relation rules
│   ├── db-intel/               # adapter traits, query registry, rules   (Phase 3)
│   │   ├── src/mysql/ …        # adapters as modules, crates later if deps diverge
│   │   └── src/postgres/ …
│   ├── server/                 # axum app: store (retry!, migrations/), REST, MCP, auth, audit, ingest
│   └── agent/                  # host agent binary                        (Phase 5)
├── web/                        # React SPA (Vite); built into server via rust-embed
│   └── src/{app,features/*,graph,design-system,lib}
├── deploy/
│   ├── compose/                # docker-compose.yml (+ .env.example)
│   ├── kubernetes/             # kustomize base: observer RBAC; overlays: operator
│   └── helm/homeops/           # (Phase 11; OCI-published)
├── docs/                       # blueprint, adr/, design/, mcp/, providers/, install/
├── tests/e2e/                  # Playwright against compose + kind
├── .github/                    # CI workflows, issue/PR templates
└── LICENSE, README.md, CONTRIBUTING.md, SECURITY.md, CODE_OF_CONDUCT.md, GOVERNANCE.md,
    ROADMAP.md, CHANGELOG.md   # governance files land in Milestone 1
```

Crate dependency rule: `domain` ← `provider-sdk` ← providers/`db-intel`; `store` ← `server`.
Providers never touch the store; they emit `IngestEvent`s. That is the contract that keeps a
new provider from requiring core redesign.

## 6. Infrastructure discovery strategy

### 6.0 Provider contract

```rust
#[async_trait]
pub trait Provider: Send + Sync {
    fn kind(&self) -> ProviderKind;
    /// Runs until cancelled. Emits upserts/deletes/relation evidence/status.
    /// Must survive upstream outages (report status, back off, resume).
    async fn run(&self, ctx: ProviderCtx, tx: mpsc::Sender<IngestEvent>) -> Result<()>;
}

pub enum IngestEvent {
    Upsert(ObservedEntity),            // natural_key, kind, attrs, spec_hash, uid
    Delete { natural_key: NaturalKey, observed_at: Timestamp },
    SyncComplete { scope: SyncScope }, // "full list of kind K done" → enables stale marking
    Evidence(RelationEvidence),        // provider-local relationships (owner refs, …)
    Status(ProviderStatus),            // healthy / degraded{reason} / forbidden{kinds}
}
```

The server owns persistence, diffing, change records, cross-provider correlation and SSE.

### 6.1 Kubernetes

- **Connection:** in-cluster ServiceAccount, or kubeconfig context for out-of-cluster.
  Multiple clusters = multiple provider instances.
- **What to watch:** start from API discovery (`kube::discovery`), intersect with an
  allow-list of first-class kinds (the brief's list), and add **any other listable kind**
  (CRDs, Gateway API if installed) as generic entities. Generic entities still get
  `ownerReferences` edges, so CRD-managed resources appear in the graph without bespoke code.
- **Mechanics:** `kube::runtime::watcher` per kind. It does list+watch, resumes from
  `resourceVersion`, and re-lists on `410 Gone`. Objects are mapped to compact `ObservedEntity`
  immediately (drop `managedFields`, last-applied annotations); we do **not** keep full-object
  reflector caches for every kind (memory).
- **Secrets & ConfigMaps:** Kubernetes RBAC cannot grant "metadata-only" access. `list secrets`
  lets the holder read secret values. So the default Observer role **does not list Secrets**.
  Secret relationships come from what Pods declare (`secretKeyRef`, volumes, `envFrom`), which
  appear as `references` edges to a `secret-ref` entity marked "existence not verified".
  An opt-in `secrets-metadata` profile uses `metadata_watcher` and is documented as granting
  read access. ConfigMaps use `metadata_watcher` by default. Their data is not stored.
- **Partial RBAC:** at startup and each reconcile, run `SelfSubjectRulesReview`. Kinds that
  are forbidden are reported as `forbidden` in discovery status, not treated as errors.
- **Recreation / UID changes:** the logical identity is `(cluster, group/kind, namespace, name)`.
  The UID is the *incarnation*. A new UID under the same key records a `recreated` change
  and keeps the entity's history continuous.
- **Deletes and staleness:** watch `Deleted` → soft-delete (`deleted_at`). After each
  successful full list (`SyncComplete`), entities of that kind not seen since the list start
  are soft-deleted (this catches events missed during disconnects). If the API server is
  unreachable, the provider status becomes `degraded` and entities keep their last state with
  `last_seen_at`. The UI and MCP show them as **stale** and never silently drop them.
- **Reconciliation:** watchers already re-list on reconnect. In addition, a periodic full
  re-list runs every 30 min by default, jittered, one kind at a time.
- **Metrics:** if `metrics.k8s.io` is available, poll it at 60 s for node/pod usage.
  We **avoid `nodes/proxy`** (kubelet API) because it is close to node-level admin.

### 6.2 Hosts (Phase 5)

- `homeops-agent`: a static Rust binary that reads `/proc` and `/sys` (CPU, memory, swap,
  filesystems, disk I/O, network, OS/kernel, uptime, load, process list, listening sockets,
  container runtime sockets *metadata only*).
- **Push model:** the agent makes outbound HTTPS to `/api/v1/agent/ingest` with a per-host
  token (scope `agent:ingest` only). It has no inbound port, no shell, no command execution,
  and a fixed collector set compiled in.
- In Kubernetes: a DaemonSet with read-only `hostPath` mounts of `/proc` and `/sys` and
  `hostPID: false` where possible. Process listing needs `/proc` from the host mount, not
  hostPID. Outside Kubernetes: a systemd unit running as an unprivileged user plus
  `CAP_DAC_READ_SEARCH` only if per-process details are wanted.
- Host↔K8s link: Node `.status.nodeInfo.systemUUID`/`machineID` matched to the agent's
  `/etc/machine-id` / DMI UUID. That match is **declared** evidence, not a name match.

### 6.3 Later providers

Docker/Podman (socket, read-only API), Linux-without-agent (SSH is explicitly **not**
planned, since it means shell access), cloud APIs (OCI, AWS, …), Cloudflare (tunnels → origin
services), reverse proxies (route config → upstream edges). Each is a `Provider` that emits
`IngestEvent`s. None requires schema changes because entity kinds are open strings with a
registered display schema.

## 7. Digital twin & relationship model

### 7.1 Entities

```text
entity
  id               uuid v7 (stable logical identity)
  environment_id   which environment (e.g. "home")
  provider_id      provider instance that owns it
  kind             "k8s.Pod", "k8s.Service", "host", "db.instance", "external.endpoint", …
  natural_key      provider-scoped stable key, unique with provider_id
  name, namespace
  incarnation      e.g. k8s UID
  labels jsonb, attributes jsonb (curated, size-capped)
  spec_hash        hash of the change-tracked fields
  health           ok | warning | critical | unknown   (derived from open findings + status)
  first_seen_at, last_seen_at, deleted_at
```

### 7.2 Relations and evidence

```text
relation   (from_id, to_id, type) unique
  type: runs_on | owns | routes_to | selects | endpoint_of | mounts | bound_to |
        provisioned_by | references | uses_identity | scales | connects_to | exposes | …
  effective_basis  computed (see below)
  first_seen_at, last_seen_at, status (active | stale | gone)

relation_evidence  many per relation
  basis       declared | observed | inferred
  rule_id     e.g. "k8s.service.selector", "k8s.pod.volume.pvc", "db.mysql.processlist.client_ip"
  provider_id
  detail      jsonb: field path / matched selector / sample counts — never secret values
  observed_at, expires_at (observed evidence decays)
```

Bases:
- **declared**: an API field explicitly names the target. Examples: `ownerReferences`,
  `spec.volumes[].persistentVolumeClaim.claimName`, Ingress backend service, PVC `volumeName`,
  HPA `scaleTargetRef`, `spec.serviceAccountName`, Pod `nodeName`.
- **observed**: seen at runtime. Examples: EndpointSlice endpoints that are ready and
  targetRef→Pod; a DB session whose client IP maps to a Pod IP at that time.
- **inferred**: derived from configuration that *suggests* a dependency but doesn't prove use.
  Example: a Pod env var whose value parses as `mysql.prod.svc.cluster.local:3306`. That is
  DNS-structure resolution to a known Service, **not a name-similarity guess**.
- **confirmed** (effective): at least one declared/inferred **and** one independent observed
  evidence agree, or a user explicitly confirmed it (recorded with actor).
- **unknown**: not stored as an edge. Unresolvable references become
  `external.endpoint` entities with `resolution: unresolved`, so the gap is visible.

Forbidden: creating edges from name similarity (e.g. "service is called mysql, so it's a
database"). The image name `mysql:8.4` is a *candidate hint* for probing, never an identity
(§8.1).

Confidence is not a made-up decimal. The UI shows the basis and the evidence list; the
derived label is `high` (confirmed/declared), `medium` (observed only), `low` (inferred only).

### 7.3 Changes

Every upsert whose `spec_hash` changed writes `entity_change(entity_id, at, type,
diff jsonb, source)` with a **field-level diff of curated paths** (images, replicas,
resources, env *names*, ports, selectors, storage size, DB config variables). Full snapshots
are not stored. This powers "what changed before the incident" from Milestone 1 onward at
almost no cost.

### 7.4 Graph views

The views are queries plus a layout, not separate models:
- Infrastructure overview: aggregated by environment → cluster/host → namespace, with counts
  and worst health.
- Kubernetes topology: Ingress → Service → Pod → Node, workloads grouping Pods.
- Storage: Pod → PVC → PV → StorageClass (+ capacity findings).
- Database dependencies: workloads —connects_to→ db.instance (inferred/observed/confirmed).
- Application: an `application` entity is a **grouping**, derived from
  `app.kubernetes.io/part-of` / `instance` labels or Helm release, or defined by the user.
  It is never guessed from names.

Impact analysis: reverse traversal over `connects_to | routes_to | endpoint_of | mounts |
runs_on` edges from the target. The output separates "affected via confirmed/declared
edges" from "possibly affected via inferred edges", and every hop carries its evidence.

## 8. Database Intelligence architecture

### 8.1 Discovery & identification (two stages)

1. **Candidates** come only from inventory: Service/Pod ports, container image hints,
   agent-reported listening sockets, plus endpoints the user configures. HomeOps never
   scans IP ranges.
2. **Unauthenticated fingerprint** (bounded, rate-limited, 1 connection, 2 s timeout):
   - MySQL/MariaDB: the server sends its handshake packet first, which includes the
     version string, so engine and version are available without credentials.
   - PostgreSQL wire: SSLRequest + StartupMessage, then an auth challenge. This identifies
     "PG-wire protocol" only. **PostgreSQL vs CockroachDB vs others is undecided until
     authenticated** (`version()`, `crdb_version`).
   - Redis: `PING` → `+PONG`/`-NOAUTH`. ClickHouse: HTTP `/ping`. Cassandra/Scylla: CQL
     `OPTIONS` → `SUPPORTED`.
   Result: `db.instance` entity with `identification: fingerprinted | authenticated | failed`.
3. **Authenticated identification** (needs a credential): exact version, distribution,
   privileges held, extensions/features (`pg_stat_statements`, `performance_schema`,
   replication role). These are stored as a `Capabilities` set.

Credentials cannot be discovered, because HomeOps does not read Secrets. The user connects a
candidate in one of two ways: (a) by pasting a credential, which is encrypted at rest; or
(b) **by referencing a specific Kubernetes Secret**, which HomeOps then reads through a
RoleBinding with `resourceNames: [that-secret]`, so access is limited to exactly that
object. The UI generates the least-privilege `CREATE USER … GRANT …` statements for each
engine (PG: `pg_monitor`; MySQL: `PROCESS`, `SELECT` on `performance_schema`/`sys`,
`REPLICATION CLIENT`).

### 8.2 Adapter contract (improved)

```rust
#[async_trait]
pub trait DatabaseAdapter: Send + Sync {
    fn engine(&self) -> Engine;
    async fn identify(&self, s: &mut Session) -> Result<DatabaseInfo>;          // required
    async fn capabilities(&self, s: &mut Session, i: &DatabaseInfo) -> Result<Capabilities>;
    // Optional capability facets. None = not supported by this engine/adapter.
    fn connections(&self) -> Option<&dyn ConnectionDiagnostics> { None }
    fn sessions(&self)    -> Option<&dyn SessionDiagnostics>    { None } // long-running, idle-in-tx
    fn locks(&self)       -> Option<&dyn LockDiagnostics>       { None }
    fn queries(&self)     -> Option<&dyn QueryDiagnostics>      { None }
    fn storage(&self)     -> Option<&dyn StorageDiagnostics>    { None }
    fn replication(&self) -> Option<&dyn ReplicationDiagnostics>{ None }
    fn config(&self)      -> Option<&dyn ConfigDiagnostics>     { None }
}
// Each facet returns *normalized* snapshots, e.g.
pub struct ConnectionStats { max: u32, total: u32, active: u32, idle: u32,
    idle_in_tx: Option<u32>, waiting: Option<u32>, by_client: Vec<ClientConnGroup>, at: Timestamp }
```

Changes from the brief's trait:
- **`run_diagnostics` is removed from adapters.** Findings come from a separate **rule
  engine** over normalized snapshots (`rule(ConnectionStats, history) -> Option<Finding>`).
  The rule "connection utilization > 85% for 5 min" is then written once for every engine,
  can be unit-tested with fixtures, and is the single place thresholds are configured.
  Engine-specific rules (e.g. PG XID wraparound age) still exist, keyed by engine.
- Unsupported capabilities are `None`, not stubbed errors.
- Adapters receive a `Session` they cannot widen: it is already read-only and time-boxed.

### 8.3 Version-aware query registry

Queries are compiled-in Rust data, reviewable in PRs and tested in CI:

```rust
DiagnosticQuery {
    id: "pg.connections.by_state.v1",
    engine: Engine::Postgres,
    versions: ">=13",                 // semver::VersionReq on normalized server version
    requires: &[Priv::PgMonitor],     // checked against identified privileges
    needs: &[Cap::Core],              // e.g. Cap::PgStatStatements, Cap::PerformanceSchema
    sql: "SELECT state, count(*) … FROM pg_stat_activity GROUP BY state",
    timeout: 2s, max_rows: 200, risk: Risk::ReadOnly, cost: Cost::Light,
    row: RowSchema::of::<ConnByStateRow>(),
}
```

Selection picks, for each facet, the newest query whose `versions`, `requires` and `needs`
all match. If none match, the facet reports `unsupported{reason}` (e.g. "needs
`pg_stat_statements`") instead of failing. Every query × every supported engine version runs
in CI against real containers (`testcontainers`), and the decoded row schema is asserted.

### 8.4 Execution safety

- 1 connection per instance (HomeOps must never contribute to connection exhaustion), global
  semaphore of 2 concurrent diagnostic sessions (configurable).
- Session setup: PG `default_transaction_read_only=on`, `statement_timeout`, `lock_timeout`,
  `idle_in_transaction_session_timeout`, `application_name=homeops`. MySQL
  `SET SESSION TRANSACTION READ ONLY`, `max_execution_time`, `lock_wait_timeout`.
- Cost tiers: `Light` (connections, locks, replication) every 60 s, `Heavy` (table sizes,
  index usage) every 30 min, and skipped when the instance is above 90% connection
  utilization or under lock pressure.
- Query text: prefer normalized digests (`pg_stat_statements`, MySQL
  `events_statements_summary_by_digest`). Raw text (`pg_stat_activity.query`, processlist
  `INFO`) passes through a literal stripper before storage or display. Parameters are never
  stored.
- Nothing in the registry has `risk != ReadOnly` in v1. Session termination, index and config
  changes exist only later as **operations** (§11), requiring approval.
- Network guard: DB connections may only target inventory-derived or explicitly configured
  endpoints. Link-local/metadata addresses (`169.254.0.0/16`, e.g. the OCI metadata service)
  are always denied.

### 8.5 Findings & health

The `finding` row follows the brief's schema, with these changes: `entity_id` replaces
`database_instance_id` so K8s/host/security findings share the table, and it adds
`rule_id`, `fingerprint` (dedup), `status` (open/acknowledged/resolved), `first_seen_at`,
`last_seen_at` and `resolved_at`. Findings auto-resolve when their rule stops firing for N
evaluations.

Health is **status first, score second**:
- `status` = worst open finding severity (or `unknown` if data is stale or unreachable).
- `score` = `100 − Σ weight(severity)` over open findings, with weights critical 40, high 20,
  medium 8, low 3, info 0 (configurable), floored at 0. The UI always shows the breakdown
  that produced the number.

Phase 3 (first DB slice) rules: connection utilization, idle-in-transaction count and age,
long-running transactions and queries, blocking chains, replication lag/broken replica,
unsupported/EOL version, TLS disabled, cache hit ratio, `max_connections` vs observed client
pools. MySQL and PostgreSQL get complete adapters. Other engines follow only after these
pass the full test matrix.

## 9. Standalone MCP server architecture

- **Transport:** `rmcp` `StreamableHttpService` mounted at `/mcp` in the main axum app,
  speaking spec **2026-07-28** (stateless) with rmcp's 2025-11-25 compatibility enabled for
  older clients. JSON responses for simple tools. `Origin` validated (DNS-rebinding defence);
  bind to localhost unless configured otherwise.
- **stdio:** `homeops mcp proxy --url https://homeops.example/mcp --token-file …` runs
  rmcp's stdio server on one side and the Streamable HTTP client on the other, and forwards
  messages. Local clients get stdio, while tool logic still exists exactly once.
- **Independent deployment:** the same proxy can run anywhere (sidecar, another host). The
  "separately usable interface" is `/mcp` itself plus the proxy. No second business-logic
  process.
- **Health/capabilities:** `server/discover` (spec) + REST `GET /api/v1/mcp/status`.

### 9.1 Tools

Only tools backed by implemented services are registered. A phase adds its tools when its
services land. Milestone 1 registers the first five below.

| Tool | Scope | Phase |
|---|---|---|
| `get_infrastructure_overview` | `inventory:read` | M1 |
| `search_resources` (kind, namespace, label, text; cursor-paginated) | `inventory:read` | M1 |
| `get_resource_details` | `inventory:read` | M1 |
| `get_resource_relationships` (depth ≤ 3, basis filter, evidence included) | `inventory:read` | M1 |
| `get_discovery_status` | `inventory:read` | M1 |
| `get_recent_infrastructure_changes` | `inventory:read` | 2 ✅ |
| `analyze_impact` (was `explain_dependency_impact`) | `inventory:read` | 2 ✅ |
| `list_databases`, `get_database_details`, `get_database_health`, `get_database_connections`, `get_database_findings` | `diagnostics:read` | 3 |
| `run_database_diagnostics` (registry queries only, rate-limited) | `diagnostics:run` | 3 |
| `get_database_locks`, `get_database_slow_queries`, `get_database_replication_status`, `get_database_storage_metrics` | `diagnostics:read` | 3–4 |
| metrics/events/logs/alerts tools | `observability:read` | 6 |
| incidents tools | `incidents:read` | 8 |
| `propose_operation`, `validate_operation`, `get_operation_status`, `get_operation_audit` | `operations:propose` | 10 |
| `execute_approved_operation` | `operations:execute` + **human approval id** | 10 |

Example schema:

```json
{
  "name": "get_resource_relationships",
  "description": "Relationships of an entity with basis (declared/observed/inferred/confirmed) and evidence.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "entity_id": {"type": "string", "format": "uuid"},
      "direction": {"enum": ["out", "in", "both"], "default": "both"},
      "depth": {"type": "integer", "minimum": 1, "maximum": 3, "default": 1},
      "min_basis": {"enum": ["inferred", "observed", "declared", "confirmed"], "default": "inferred"},
      "cursor": {"type": "string"}
    },
    "required": ["entity_id"], "additionalProperties": false
  }
}
```

Every result includes `stale: bool`, `as_of`, and for each relationship its `basis` and
`evidence[]`, so a model can't present inferred edges as facts without ignoring explicit
fields.

**Resources** (read-only, same scopes): `homeops://infrastructure/overview`,
`…/topology?view=k8s`, `…/servers`, `…/clusters`, `homeops://databases`,
`homeops://incidents/active`, `homeops://alerts/active`, plus
`homeops://entity/{id}`. **Prompts** (Phase 9): the eight listed in the brief, each a
template that calls the tools above. Prompts never embed data.

### 9.2 MCP authorization model

- **v1: per-client API tokens.** 256-bit random, shown once, stored as SHA-256 hash, prefix
  `hop_` (secret-scanner friendly). Each token has a name, client type, scopes, optional
  expiry, `last_used_at`, and can be revoked. Good for Claude Code, Hermes Agent, custom
  apps and the stdio proxy.
- **Phase 9: OAuth 2.1 resource-server mode** for clients whose remote connectors require
  OAuth (Claude.ai custom connectors and ChatGPT connectors; requirements to be re-verified
  per client at implementation time). HomeOps publishes RFC 9728 Protected Resource
  Metadata and validates JWT audience (RFC 8707) issued by an **external OIDC provider**
  (Authentik, Keycloak, Zitadel, Pocket ID, …). Writing our own authorization server is
  deferred and possibly never needed.
- **Enforcement:** a tower layer maps each tool to its required scope. The scope check
  happens before the handler runs, and the handler then applies environment/namespace
  restrictions attached to the token.
- **Approval is human-only.** No token scope can approve an operation. Approval happens in the
  web UI by a logged-in Operator, and `execute_approved_operation` verifies an approval
  record bound to the exact operation hash. An AI can propose, and only a human can approve.
- Every call is audited (client, tool, redacted args, outcome, duration). Token-bucket rate
  limits apply per token, with a separate stricter bucket for `diagnostics:run`. Outputs are
  size-capped and paginated. String fields that come from infrastructure (annotations, log
  lines, query text) are returned as data fields, never concatenated into instructions.

## 10. Security model

**Assets:** DB credentials, the K8s ServiceAccount token, the inventory itself (a map of the
network), and the audit log.

**Threats → mitigations**

| Threat | Mitigation |
|---|---|
| HomeOps compromise leaks DB creds | AES-256-GCM per-record encryption with a master key from file/env (K8s Secret mount), never stored in DB; prefer K8s Secret *references* with `resourceNames`-scoped RBAC; creds never returned by any API |
| K8s token abuse | Observer ClusterRole: `get/list/watch` on read kinds, **no secrets, no pods/exec, no pods/log (opt-in), no nodes/proxy**; no cluster-admin anywhere |
| SSRF via DB/endpoint config | Targets limited to inventory/explicit config; deny link-local + metadata ranges |
| Prompt injection through infra data → AI triggers damage | AI has no write path except proposals; approval is out-of-band and human |
| Credential stuffing / session theft | argon2id passwords; HttpOnly + Secure + SameSite=Strict cookies; CSRF: SameSite + required custom header on mutations; login rate limit |
| MCP token leak | Scoped, expiring, revocable, hashed at rest, per-client; audit shows last use |
| Audit tampering | App DB role has INSERT-only on `audit_events` (no UPDATE/DELETE); hash-chaining in Phase 11 |
| Secret leakage via logs/query text | Literal stripping, env var *names* only, redaction layer on all outbound payloads |
| Supply chain | `cargo deny`, `cargo audit`, `npm audit`/lockfile, pinned actions by SHA, SBOM + cosign-signed images (Phase 11) |

**Users & roles:** local users (bootstrap admin from a one-time token printed on first start)
plus optional OIDC login. Roles: `viewer` (Observer), `operator` (can approve/execute
operations), `admin` (users, credentials, providers). Default for new users: `viewer`.

**Kubernetes profiles:** `homeops-observer` (default) and `homeops-operator` (adds `patch`
on `deployments`, `statefulsets`, `deployments/scale`). The operator profile is installed
only when explicitly enabled. It never includes `delete`, `exec`, `secrets` or RBAC verbs.

## 11. Controlled operations (Phase 10, designed now)

`operation(id, kind, target_entity, params, params_hash, proposed_by{user|token},
expected_impact (from impact analysis), status: proposed→validated→approved→executing→
succeeded|failed|verified, approved_by, verification_result)`. Kinds are a closed,
compiled-in set (restart rollout, scale, rollback). Each kind has a validator, an executor
and a post-check (e.g. rollout ready within T, error findings did not increase).

## 12. UI reference research

See [`design/ui-reference-board.md`](design/ui-reference-board.md) (sources, captured
screenshots, patterns to adapt and to avoid). Third-party screenshots are kept **local and
git-ignored**. The public repo links to sources instead of redistributing other products'
imagery.

## 13. Initial UI design direction

**Direction: "instrument panel".** Swiss-style information design for a control room. It is
dense, aligned to a strict 4 px grid, uses type and rules (1 px dividers) rather than cards
for hierarchy, and puts numbers in monospace. Colour is reserved for meaning.

- **Typography:** IBM Plex Sans (UI) + IBM Plex Mono (identifiers, numbers, query text). Both
  are OFL-licensed and self-hosted, with true tabular figures and a technical character.
  Scale (px): 11 / 12 / 13 (base, dense tables) / 14 / 16 / 20 / 24 / 32. Two weights (400,
  600).
- **Colour:** neutral graphite ramp in OKLCH (12 steps, separate light/dark ramps rather than
  inverted values). One interactive accent (signal blue). Status colours are used **only for
  health**: ok, warning, critical, unknown (neutral). **Stale** is a diagonal hatch plus a
  "last seen" timestamp, never colour alone (colour-blind safe).
- **Evidence is visual:** edge styles encode basis everywhere (graph, lists, MCP docs):
  confirmed = solid 2 px, declared = solid 1 px, observed = solid with a pulse marker on
  recent observation, inferred = dotted with a "?" badge. A legend is always reachable.
- **Layout:** left rail navigation (collapsible to icons), a global command palette
  (`⌘K` / `Ctrl K`: jump to any entity), list ↔ detail split view with a resizable inspector
  panel, and breadcrumbs that follow the graph hierarchy (env › cluster › ns › workload).
- **Graph:** opens at an aggregated level (namespaces/applications as compound nodes, with
  counts and worst health). Groups expand progressively, the visible node count is capped at
  around 300 with an explicit "N hidden" indicator, ELK runs in a worker, and layout positions
  are cached per view. Hovering an edge shows evidence. Selecting a node opens the inspector,
  which has tabs: Overview, Relations, Changes, Findings.
- **States:** skeletons that match the final layout, empty states that tell the user what to
  connect next (e.g. "No database credentials yet — 3 candidates found"), and error states
  that show the provider status and last success. **No placeholder charts:** a chart with no
  data renders "no samples yet" and explains why.
- **Motion:** 120–200 ms opacity/transform only, and `prefers-reduced-motion` respected.
- **Accessibility:** WCAG 2.2 AA contrast in both themes, full keyboard navigation (graph
  nodes focusable, arrow keys move between neighbours), visible focus rings.

Navigation (refinement of the brief): Overview · **Explore** (Graph, Inventory, Changes) ·
Databases · Findings (incl. security) · Observability (Phase 6) · Operations (Phase 10) ·
Integrations (MCP, tokens) · Settings. This merges "Infrastructure" and "Applications" into
Explore, because they are filters over one graph rather than separate data. Sections appear
only when their phase ships, so there are no placeholder screens.

## 14. Resource budget (2 vCPU / 12 GB / ARM64)

These are **targets to verify** in Milestone 1 performance tests, not measurements.

| Component | Request | Limit | Idle target |
|---|---|---|---|
| homeops (API+web+MCP+workers) | 50m CPU / 96 Mi | 500m / 384 Mi | < 2% CPU, < 120 MiB RSS for ~1k entities |
| PostgreSQL 17 (`shared_buffers=128MB`, `max_connections=20`) | 50m / 256 Mi | 1 CPU / 768 Mi | < 2% CPU, ~150 MiB |
| homeops-agent (per host) | 10m / 24 Mi | 100m / 64 Mi | < 0.5% CPU |
| **Total** | **~0.11 CPU / ~380 Mi** | | **< 5% of one core, < 350 MiB** |

Storage defaults: 14-day sample retention, 90-day changes/findings, 365-day audit, for an
estimated < 2 GiB on a homelab.

Budget levers: watches instead of polling, batched writes (≤ 1 s or 500 events), 60 s
light/30 min heavy DB cadence, a semaphore of 2 for diagnostics, a 30 min jittered reconcile,
SQLx pool max 8, and no local LLM. For a larger deployment (≈ 10k+ entities, 50 DBs), raise
homeops to 1 CPU / 1 GiB and Postgres to 2 CPU / 2 GiB. The design doesn't change.

## 15. Phased roadmap

The order differs from the brief in two places. The MCP read-only tools move into the first
milestone, because they're thin over the same services and validate the service boundary
early. Change tracking also starts in Milestone 1, since it costs almost nothing once
`spec_hash` exists.

| Phase | Scope | Exit criteria |
|---|---|---|
| **0** | This blueprint → accepted ADRs, data model, UI board, threat model | Review sign-off |
| **1 = M1** | Foundation + K8s discovery + relationships + read-only API/UI + MCP (inventory) | §16 |
| **2** | Topology graph UI (React Flow/ELK), SSE live updates, change history UI, impact analysis | Graph of real cluster, evidence on hover, live pod churn visible |
| **3** | DB intelligence: MySQL + PostgreSQL identification, credentials, connections/sessions/locks/replication, rules, findings, DB workspace UI, MCP DB tools | Release **0.1** = brief's §22 acceptance criteria |
| **4** | DB queries/storage depth (digests, plans where safe, table/index stats), diagnostic history | |
| **5** | Host agent + host↔node linking + Docker/Podman provider | |
| **6** | Observability: Prometheus-compatible integration, events, logs (opt-in), alerting engine + notifiers | |
| **7** | Application inventory, observed traffic edges (where a source exists), richer impact | |
| **8** | Incident intelligence: correlation over findings + changes + graph, timeline | |
| **9** | MCP OAuth resource-server mode, resources/prompts, client docs + compatibility tests | |
| **10** | Controlled operations + approval workflow + operator RBAC overlay | |
| **11** | Security intelligence module, Helm (OCI), SBOM/signing, backup/restore, perf hardening | Release **1.0** |
| **12+** | CockroachDB, MariaDB specifics, ClickHouse, Redis, ScyllaDB/Cassandra, cloud providers | |

## 16. Milestone 1 — "Kubernetes inventory, evidenced, queryable by humans and AI"

**Tasks**

1. Cargo workspace (`domain`, `store`, `provider-sdk`, `provider-k8s`, `server`). CI
   (fmt, clippy `-D warnings`, test, `cargo deny`), Vite/React/TS skeleton with
   lint/typecheck/vitest.
2. Migrations: `environment`, `provider_instance`, `entity`, `relation`, `relation_evidence`,
   `entity_change`, `user`, `session`, `api_token`, `audit_event`. Store repositories +
   `with_retry`.
3. Auth: bootstrap admin, argon2id login, cookie sessions, API tokens with scopes; tower
   layers for authn/authz/audit.
4. K8s provider: discovery + rules review, watchers for Node, Namespace, Pod, Deployment,
   ReplicaSet, StatefulSet, DaemonSet, Job, CronJob, Service, EndpointSlice, Ingress, PVC, PV,
   StorageClass, ServiceAccount, HPA (+ ConfigMap metadata), generic listing for remaining
   kinds/CRDs, status reporting.
5. Ingest pipeline: batcher, upsert/diff/`spec_hash`, change records, soft deletes,
   `SyncComplete` stale sweep, periodic reconcile.
6. Relationship rules (declared/observed): ownerRefs, Pod→Node, Service→Pod (selector,
   declared) + EndpointSlice→Pod (observed) ⇒ confirmed, Ingress→Service, Pod→PVC→PV→
   StorageClass, Pod→ServiceAccount, Pod→ConfigMap/Secret refs, HPA→target.
7. REST `/api/v1`: overview, entities (search/filter/cursor), entity detail, relations with
   evidence, changes, discovery status. OpenAPI via `utoipa`. Errors as RFC 9457
   `application/problem+json`.
8. MCP `/mcp` with the five M1 tools + `homeops mcp proxy` (stdio). Token auth, audit, rate
   limit.
9. Web: shell (rail nav, theme tokens light/dark, command palette), Discovery status,
   Inventory list, Entity detail with Relations (basis + evidence) and Changes tabs,
   Integrations → tokens.
10. Packaging: multi-arch image, `deploy/compose` (homeops + postgres, kubeconfig mount),
    `deploy/kubernetes` (namespace, SA, observer ClusterRole/Binding, Deployment, Postgres
    StatefulSet + PVC, NetworkPolicy).
11. Tests: domain/rule unit tests from real k8s object fixtures; store tests on real Postgres
    (testcontainers); discovery integration tests on a k3s container covering watch
    reconnect, resource recreation (UID change), namespace deletion, RBAC-restricted SA,
    and API outage → stale; MCP tests via rmcp client (auth denied, scope denied, schema,
    pagination); Playwright smoke against compose + k3s.
12. Docs: install (compose, kubectl), MCP connect (Claude Code, generic Streamable HTTP,
    stdio proxy), security model, CONTRIBUTING/SECURITY/CODE_OF_CONDUCT/GOVERNANCE.

**Acceptance criteria (all verified by automated tests unless noted)**

- [ ] `kubectl apply -k deploy/kubernetes` on an ARM64 cluster starts HomeOps with the
      observer role only (manual verification on the target VM). *Verified on amd64 k3s
      v1.34 under the `restricted` Pod Security Standard; ARM64 VM still pending.*
- [x] Within 60 s of start, every listed kind present in the cluster is in inventory, and
      discovery status matches `kubectl get` counts per kind. *(manual, k3s)*
- [x] A Pod behind a Service shows a **confirmed** Service→Pod relation with two evidence
      items (selector + EndpointSlice). A Pod whose readiness fails loses the observed
      evidence within 60 s and downgrades to declared.
- [x] Deleting and recreating a Deployment keeps one logical entity with a `recreated` change.
      Changing an image records a diff with the previous and new value.
- [x] Killing API-server connectivity marks the provider `degraded` and entities `stale`
      without deleting them. When connectivity returns, inventory reconciles with no
      duplicates.
- [x] A ServiceAccount without `list` on some kinds yields `forbidden` for those kinds and
      full results for the rest. *(manual, in-cluster on k3s; aggregation unlocks them)*
- [x] No Secret object is ever read with the default role. *(RBAC `can-i` denied, and a
      `pg_dump` grep for a Secret value finds nothing; API-audit automation pending)*
- [x] An MCP client authenticated with an `inventory:read` token can call the five tools.
      A request without a token gets 401, and a token without the scope gets a
      denied-by-scope error. Every call appears in the audit log.
- [ ] `homeops mcp proxy` works from Claude Code (stdio) against a remote instance (manual). *Proxy verified over raw stdio JSON-RPC (initialize, tools/list, tools/call); a
      live Claude Code session is still pending.*
- [x] Runs with no AI provider configured (there is none to configure).
- [ ] Idle steady state is within the §14 targets on the ARM64 VM (measured, recorded in
      docs).

**Implementation notes: deviations from this blueprint (Milestone 1)**

- **3 crates, not 5.** `store` folded into `server`, and `provider-sdk` into `domain`. Split
  them out when a second provider or consumer needs them.
- **`crate::retry!` macro instead of an async `with_retry` closure.** Async closures borrowing
  request state broke `Send` inference in axum and rmcp handlers. The macro re-evaluates the
  whole query expression on each retry: up to 3 retries on connection-class errors, with
  100/300/900 ms delays.
- **Relation storage.** Evidence rows are owned by their source entity and replaced on each
  upsert. Service-selector evidence is derived at read time by the `evidence_all` view, and
  `relation` aggregates evidence into a basis. There is no separate `relation` table and no
  `spec_hash`. The diff is computed on tracked fields.
- **No OpenAPI or utoipa yet.** The REST surface is documented in `docs/api.md`.
- **Deferred:**
  - command palette
  - Playwright E2E in CI (a local headless smoke script was used instead)
  - automated k3s integration test
  - `cargo deny`
  - Helm (Phase 11)
- **TLS backend pinned to ring** to avoid ambiguous rustls providers. aws-lc-rs (post-quantum)
  is planned once the release images build it natively.

**Implementation notes: Phase 2 (topology, SSE, impact)**

- **dagre, not ELK.** The graph is per-namespace and capped at 1000 edges; dagre (MIT, ~30 kB)
  lays that out in milliseconds on the main thread. No compound nodes yet. Switch to ELK in a
  worker when namespace/app grouping lands.
- **SSE is a refetch signal, not a data feed.** `/api/v1/events` sends `{events, at}` after each
  committed ingest batch through a `tokio::sync::broadcast` (capacity 64; a lagging client gets
  `{}` and refetches). The UI invalidates its queries, throttled to one refetch per 2 s. Clients
  never receive resource data they could not already query, so auth stays in one place.
- **Impact semantics.** Every relation points dependent → dependency, so impact is the closure
  over incoming edges (≤6 hops, ≤300 resources), skipping `inferred` edges. A dependent's
  `alternatives` counts other targets of the same relation type **and same kind** that are not
  themselves impacted, not `critical`, and not scaled to 0. This stops ControllerRevisions and
  old ReplicaSets being counted as fallbacks. It is a structural estimate, not a traffic model.
- **Not done in Phase 2:** graph node grouping (namespace/app), hover evidence (evidence opens
  on click).

## 17. Deliverables tracker (brief §23)

Covered at blueprint depth here: 1–4, 5 (entities/relations), 7–9, 11–14 (partial), 17–20,
22–24 (summary), 27, 29 (direction), 31, 32 (outline), 33 (ADR-010). Next, after review:
full ADR files, the exact DDL (6, 15), the OpenAPI draft (21), the observability and incident
designs (16, 17; Phases 6/8), the Docker Compose/Helm detail (25, 26), and wireframes and
high-fidelity screens (30) — in Figma if the connector is authorized, otherwise as
repository specs.

## 18. Open questions for review

1. Which Kubernetes distribution is on the OCI VM (k3s, kubeadm, microk8s)? This affects
   metrics-server availability and the default StorageClass. It doesn't affect the design.
2. Should HomeOps run **inside** the cluster it observes (simplest), or outside with a
   kubeconfig?
3. Do you want MCP reachable from Claude.ai/ChatGPT in v0.1 (that pulls OAuth/OIDC
   forward from Phase 9), or is token auth for Claude Code/Hermes/local clients enough
   initially?
4. GitHub org for `ghcr.io/<org>/…`?
