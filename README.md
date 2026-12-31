# HomeOps

Self-hosted infrastructure intelligence. HomeOps discovers what is running, works out how the
pieces connect, **shows the evidence for every connection**, and makes all of it queryable by
people (web UI) and AI agents (MCP). It is Apache-2.0 licensed and AI-optional.

> **Status: 0.1.0-dev, Milestone 1.** Kubernetes inventory, evidenced relationships, change
> history, web UI, REST API and MCP server. Database intelligence, metrics, incidents and
> controlled operations are on the [roadmap](docs/blueprint.md#15-phased-roadmap) and are not
> built yet.

## What works today

- **Automatic Kubernetes discovery.** HomeOps finds every API kind, including CRDs, and keeps
  each one live with list+watch, reconciling every 30 minutes. Kinds it isn't allowed to read
  are reported as *forbidden*, never guessed.
- **Evidenced relationships.**
  - Pod → Node, ServiceAccount, PVC, ConfigMap/Secret refs
  - Service → Pod (selector + EndpointSlice ⇒ **confirmed**)
  - Ingress → Service
  - PVC → PV → StorageClass
  - HPA → target
  - owner references

  Each edge says whether it is *confirmed*, *declared*, *observed* or *inferred*, and why.
  Nothing is inferred from names.
- **Topology and impact.** A live namespace graph (dagre layout) with every edge coloured by
  basis and clickable for its evidence. Pick any resource to see what depends on it, hop by hop,
  and whether each dependent still has an unaffected alternative.
- **Live updates.** The UI listens on a Server-Sent Events stream and refreshes within ~2 s of a
  cluster change. No polling.
- **Change history.** Image, replica and port diffs. Deletions and recreations (a new UID) are
  tracked on one logical resource.
- **Stays honest when disconnected.** When the cluster API drops, data is marked *stale*, not
  deleted. It reconciles without duplicates when the API returns.
- **Read-only by design.** The observer ServiceAccount cannot read Secrets, exec into pods,
  read logs or write anything. Secret values and env values are never stored.
- **MCP server.** Seven read tools (including impact analysis and change history) over Streamable HTTP (plus a stdio proxy), with scoped
  tokens, per-token rate limits and every call audited.
- **Small footprint.** One Rust binary with the UI embedded, plus PostgreSQL. About 50 MB RSS at
  idle. Built for amd64 and arm64.

## Quick start (in-cluster)

```sh
kubectl create namespace homeops
kubectl -n homeops create secret generic homeops-db --from-literal=password="$(openssl rand -hex 24)"
kubectl apply -k deploy/kubernetes
kubectl -n homeops logs deploy/homeops | grep "one-time token"
kubectl -n homeops port-forward svc/homeops 8080:80     # then open http://localhost:8080
```

Docker Compose and source builds are covered in [docs/install.md](docs/install.md).

## Docs

- [Install & configuration](docs/install.md)
- [Connecting AI clients (MCP)](docs/mcp.md)
- [Security model](docs/security.md)
- [REST API](docs/api.md)
- [Architecture blueprint](docs/blueprint.md) · [UI reference board](docs/design/ui-reference-board.md)

## Development

```sh
docker run -d --name homeops-pg -p 127.0.0.1:55432:5432 \
  -e POSTGRES_USER=homeops -e POSTGRES_PASSWORD=homeops -e POSTGRES_DB=homeops postgres:17-alpine
export DATABASE_URL=postgres://homeops:homeops@127.0.0.1:55432/homeops
cargo test --workspace                          # unit, store and HTTP/MCP end-to-end tests
cargo run -p homeops-server -- serve            # API on :8080 (uses your kubeconfig)
npm --prefix web ci && npm --prefix web run dev # UI with hot reload, proxies /api to :8080
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[Apache-2.0](LICENSE). The bundled IBM Plex fonts are under the SIL Open Font License 1.1
([web/public/fonts-LICENSE.txt](web/public/fonts-LICENSE.txt)). All Rust and npm runtime
dependencies use permissive licenses, or offer a permissive option.
