# Installing HomeOps

HomeOps is one binary (`homeops`) plus PostgreSQL. It needs no Kubernetes to run, but
Kubernetes is currently its only discovery provider.

Resource use at idle with a small cluster (about 300 objects) is about 50 MB RSS and well under 1% of a core.
Plan for 256 MB for HomeOps and 512 MB for PostgreSQL.

## Option A: inside the cluster it observes (recommended)

```sh
kubectl create namespace homeops
kubectl -n homeops create secret generic homeops-db \
  --from-literal=password="$(openssl rand -hex 24)"
kubectl apply -k deploy/kubernetes
kubectl -n homeops logs deploy/homeops | grep "one-time token"
kubectl -n homeops port-forward svc/homeops 8080:80
```

Open <http://localhost:8080>, paste the one-time setup token, and create the admin account.
The token is printed only while no user exists.

The manifests create the following:

| Object | Purpose |
|---|---|
| `ServiceAccount homeops` + `ClusterRole homeops-observer` | **get/list/watch only.** No Secrets, no `pods/exec`, no `pods/log`, no `nodes/proxy`, no write verbs. |
| `Deployment homeops` | 1 replica, non-root, read-only root filesystem, all capabilities dropped. |
| `StatefulSet homeops-postgres` + 5 Gi PVC | Database. A NetworkPolicy allows only HomeOps to reach it. |

The namespace enforces the `restricted` Pod Security Standard.

### Letting HomeOps see more kinds

Kinds the role cannot list appear as **forbidden** on the Discovery page. HomeOps reports them
instead of guessing. To grant read access to a CRD group, create an extra ClusterRole. It is
merged into `homeops-observer` automatically. HomeOps picks the new kinds up at the next
resync (`HOMEOPS_RESYNC_MINUTES`) or immediately after
`kubectl -n homeops rollout restart deploy/homeops`:

```yaml
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata:
  name: homeops-observer-cert-manager
  labels:
    homeops.io/aggregate-to-observer: "true"
rules:
  - apiGroups: [cert-manager.io]
    resources: ["*"]
    verbs: [get, list, watch]
```

### Exposing it

Put an Ingress with TLS in front of `svc/homeops`, then set these variables in
`deploy/kubernetes/homeops.yaml`:

- `HOMEOPS_COOKIE_SECURE=true`
- `HOMEOPS_MCP_ALLOWED_HOSTS=<your ingress host>`. MCP rejects other `Host` headers, which
  protects against DNS rebinding.

## Option B: Docker Compose, outside the cluster

```sh
cd deploy/compose
cp .env.example .env          # set POSTGRES_PASSWORD (openssl rand -hex 24)
cp /path/to/readonly-kubeconfig ./kubeconfig
docker compose up -d
docker compose logs homeops | grep "one-time token"
```

The kubeconfig must meet three conditions:

- It reaches the API server from inside the container. `127.0.0.1` does not work; use a
  routable address.
- It needs no exec or auth plugin. The image has no shell and no cloud CLIs. Use a
  ServiceAccount token.
- It belongs to a read-only identity. Apply `deploy/kubernetes/rbac.yaml` and create a token
  for that ServiceAccount:

```sh
kubectl create namespace homeops
kubectl apply -n homeops -f deploy/kubernetes/rbac.yaml
kubectl -n homeops create token homeops --duration=8760h
```

To run without any cluster, set `HOMEOPS_DISABLE_KUBERNETES=true`.

## Option C: from source

```sh
npm --prefix web ci && npm --prefix web run build     # UI, embedded at compile time
cargo build --release -p homeops-server
DATABASE_URL=postgres://… ./target/release/homeops serve
```

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `DATABASE_URL` | (required) | PostgreSQL 15+ connection string. |
| `HOMEOPS_LISTEN` | `0.0.0.0:8080` | Bind address. |
| `HOMEOPS_CLUSTER_NAME` | `default` | Name shown for the cluster. |
| `HOMEOPS_DISABLE_KUBERNETES` | `false` | Skip Kubernetes discovery. |
| `HOMEOPS_RESYNC_MINUTES` | `30` | Full re-list (reconciliation) interval. Watches keep data live in between. |
| `HOMEOPS_COOKIE_SECURE` | `false` | Set `true` behind HTTPS. |
| `HOMEOPS_MCP_ALLOWED_HOSTS` | `localhost,127.0.0.1,::1` | Accepted `Host` headers on `/mcp`. |
| `HOMEOPS_LOG` | `info` | Log filter, e.g. `homeops=debug`. |
| `HOMEOPS_LOG_FORMAT` | text | `json` for structured logs. |

Kubernetes credentials are resolved in this order:

1. The kubeconfig, using its **current context**: the file named by `KUBECONFIG`, or
   `~/.kube/config` if that is unset.
2. The in-cluster ServiceAccount, used only when no kubeconfig is found.

HomeOps reads with whatever rights that identity has. It never watches Secrets, but for
anything beyond a test, use the read-only `homeops` ServiceAccount rather than a personal
admin context.
