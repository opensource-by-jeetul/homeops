# UI Reference Board

Captured 2026-12-31 from official product documentation pages (headless Chrome, 1440×900).
Screenshots live in `docs/design/references/screens/`, which is **git-ignored**. They are
third-party imagery kept for local study and are not redistributed. To recreate them, open
the source URLs.

Rule: learn interaction patterns, never copy logos, branding, exact layouts or visual
identity.

## Board

| # | Product | Source | Local file | Pattern to adapt for HomeOps | Avoid |
|---|---|---|---|---|---|
| 1 | Grafana | https://grafana.com/docs/grafana/latest/panels-visualizations/visualizations/node-graph/ | `grafana-1.png` | Health as a **ring around a node** with 2 key stats inside, readable without clicking | Solid-filled red circles; fill and size competing as the graph grows |
| 2 | Grafana | https://grafana.com/docs/grafana/latest/alerting/monitor-status/view-alert-rules/ | `grafana-2.png` | Grouped tree list (folder → group → rule) with a "Grouped / List" toggle and state icons | Raw template text leaking into rows |
| 3 | Datadog | https://docs.datadoghq.com/tracing/services/services_map/ | `datadog-1.png` | **Focus/inspection mode**: selected node centered, callers left, dependencies right. This is the model for HomeOps' *impact analysis* view | Tiny labels, hairline edges |
| 4 | Datadog | https://docs.datadoghq.com/database_monitoring/query_metrics/ | `datadog-2.png` | Facets + group-by + linked chart/table; **bar-in-cell** for ratios. Model for the Queries tab of the DB workspace | Three stacked control bars; small type everywhere |
| 5 | Lens | https://docs.lenshq.io/k8slens/getting-started/cluster-view/ | `lens-1.png` | Capacity ring layering **usage vs requests vs limits**; warnings placed directly under capacity | Large empty dark regions, low-contrast legends |
| 6 | Lens | https://docs.lenshq.io/k8slens/using-lens/navigator/ | `lens-2.png` | Per-cluster/environment switcher rail; tabbed main area with key-value side column | Stacked chrome layers (rail + tabs + top bar) eating vertical space |
| 7 | Lens | https://lenshq.io/ (marketing) | `lens-3.png` | Navigator tree provider → env → cluster with a status dot per node | Marketing-style faded stacked windows (not a density reference) |
| 8 | Portainer | https://docs.portainer.io/user/docker/dashboard | `portainer-1.png` | Count tiles with **status breakdown inside** (running/stopped/unhealthy), each linking to its filtered list | Zero-count tiles at full visual weight; dim or collapse them |
| 9 | Portainer | https://docs.portainer.io/user/docker/containers | `portainer-2.png` | State pills + row quick actions; bulk toolbar | Always-visible disabled toolbar; show actions only on selection |
| 10 | Kubernetes Dashboard | https://kubernetes.io/docs/tasks/access-application-cluster/web-ui-dashboard/ | `k8s-dashboard-1.png` | Inline CPU/memory micro-bars per row | Dated Material app bar; note the project is **archived** (recommends Headlamp) |
| 11 | Kubernetes Dashboard | https://github.com/kubernetes-retired/dashboard | `k8s-dashboard-2.png` | Detail page order: **gauges → conditions table → child resources**. This maps well to Node/Host detail | A gauge for every number; full-saturation environment banners |
| 12 | Linear | https://linear.app/docs/triage | `linear-1.png` | **Inbox** of incoming items, two-line rows (title / source · age). Model for new findings and discovery events | Stylized mock framing |
| 13 | Linear | https://linear.app/docs/display-options | `linear-2.png` | One "Display" popover for layout, grouping, ordering and column chips. Model for Inventory tables | Brand gradient backdrops |
| 14 | Vercel | https://vercel.com/docs/observability | `vercel-1.png` | Chart on top, **ranked table with bar-filled cells** below; calm low-chrome styling | Monochrome so minimal that severity disappears |
| 15 | Vercel | https://vercel.com/docs/logs/runtime | `vercel-2.png` | Facet sidebar with counts + histogram strip + monospace log table + **Live** toggle. Model for Events/Logs | Low-contrast tiny monospace rows |
| 16 | Proxmox VE | https://pve.proxmox.com/pve-docs/images/screenshot/gui-datacenter-summary.png (from https://pve.proxmox.com/pve-docs/chapter-pve-gui.html) | `proxmox-1.png` | Resource tree + content area + **docked task log** at the bottom. Model for HomeOps operations/diagnostic run status | Three-column nav width cost; tiny icons |
| 17 | Proxmox VE | https://pve.proxmox.com/pve-docs/images/screenshot/gui-qemu-summary.png | `proxmox-2.png` | Detail recipe: action bar + key-value status + notes + time series with range/aggregation toggle | Heavy-fill area charts, dense axes |

These URLs loaded but weren't usable for capture: Datadog `/database_monitoring/` (logos
only), Grafana `/dashboards/` (no screenshots), Portainer `/user/kubernetes/dashboard` (did
not render headless). `linear.app/docs/peek` returned 404.

## What this means for HomeOps

1. **Graph = overview + focus.** The default view is the aggregated topology (§13 of the
   blueprint). Selecting "Impact" or "Dependencies" switches to a Datadog-style
   *focus layout*: target centered, dependents left, dependencies right, with edges styled
   by evidence basis. Readability doesn't depend on graph size.
2. **Node glyph:** kind icon + name, plus a thin health ring (Grafana #1). It never uses a
   solid fill. Stale nodes get the hatch pattern.
3. **Overview page:** status-breakdown count tiles (Portainer #8), with empty types
   collapsed, and an inbox of new findings and discovery events (Linear #12) beside them.
   No vanity charts.
4. **Detail pages share one recipe:** action bar → key-value facts → capacity rings showing
   usage/requests/limits (Lens #5) → conditions/findings → relations → changes, plus time
   series with range control (Proxmox #17).
5. **Tables:** one Display popover (Linear #13), inline micro-bars (K8s Dashboard #10,
   Vercel #14), and selection-only bulk actions (Portainer #9 inverse).
6. **DB workspace Queries tab:** facets + group-by + chart/table linkage (Datadog #4),
   at a 13 px base size rather than 11 px.
7. **Operations:** a docked, collapsible activity drawer for diagnostic runs and operation
   progress (Proxmox #16).
8. **Status colour stays strong** even in a restrained palette (avoid the Vercel #14 failure
   mode). Colour only carries health, and is always paired with an icon/shape.
