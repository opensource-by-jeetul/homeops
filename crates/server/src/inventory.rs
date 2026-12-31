//! Read-side inventory service. The ONLY query layer: REST handlers and MCP tools both call it.
//! Results are JSON assembled in SQL (jsonb_build_object), so there is one shape per concept.

use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub const MAX_LIMIT: i64 = 200;
const MAX_RELATION_EDGES: usize = 500;
const MAX_GRAPH_EDGES: usize = 1000;
const MAX_IMPACT_DEPTH: u8 = 6;
const MAX_IMPACT_NODES: usize = 300;

#[derive(Clone)]
pub struct Inventory {
    pool: PgPool,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct SearchParams {
    /// Exact kind, e.g. "Pod", "apps/Deployment", "networking.k8s.io/Ingress".
    pub kind: Option<String>,
    pub namespace: Option<String>,
    /// Case-insensitive substring of the name or natural key.
    pub q: Option<String>,
    /// One of ok, warning, critical, unknown.
    pub health: Option<String>,
    /// Label selector "key=value".
    pub label: Option<String>,
    #[serde(default)]
    pub include_deleted: bool,
    /// Opaque cursor from a previous page's `next_cursor`.
    pub cursor: Option<Uuid>,
    /// Page size, 1–200 (default 50).
    pub limit: Option<i64>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize, schemars::JsonSchema, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Out,
    In,
    #[default]
    Both,
}

/// Ordered weakest → strongest.
const BASIS_ORDER: [&str; 4] = ["inferred", "observed", "declared", "confirmed"];

pub fn basis_rank(b: &str) -> usize {
    BASIS_ORDER.iter().position(|x| *x == b).unwrap_or(0)
}

/// Entity list shape. A macro (not a const) so it can be `concat!`-ed into static SQL.
macro_rules! entity_summary {
    () => {
        "jsonb_build_object(
            'id', e.id, 'provider', p.name, 'kind', e.kind, 'name', e.name, 'namespace', e.namespace,
            'natural_key', e.natural_key, 'health', e.health, 'labels', e.labels,
            'last_seen_at', e.last_seen_at, 'deleted_at', e.deleted_at,
            'stale', (NOT p.connected AND e.deleted_at IS NULL))"
    };
}

/// `<kind>/<namespace or ->/<name>` → kind (which may itself contain one "/").
pub(crate) fn kind_of_key(key: &str) -> &str {
    let mut it = key.rsplitn(3, '/');
    it.nth(2).unwrap_or("")
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

impl Inventory {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn overview(&self) -> Result<Value, sqlx::Error> {
        crate::retry!(sqlx::query_scalar(concat!(
                "SELECT jsonb_build_object(
                  'providers', (SELECT coalesce(jsonb_agg(jsonb_build_object(
                        'id', id, 'name', name, 'kind', kind, 'connected', connected,
                        'last_error', last_error, 'last_connected_at', last_connected_at) ORDER BY name), '[]')
                      FROM provider),
                  'entities', (SELECT count(*) FROM entity WHERE deleted_at IS NULL),
                  'namespaces', (SELECT count(DISTINCT namespace) FROM entity WHERE deleted_at IS NULL AND namespace IS NOT NULL),
                  'health', (SELECT coalesce(jsonb_object_agg(health, n), '{}')
                      FROM (SELECT health, count(*) n FROM entity WHERE deleted_at IS NULL GROUP BY health) h),
                  'kinds', (SELECT coalesce(jsonb_agg(jsonb_build_object('kind', kind, 'count', n,
                        'critical', c, 'warning', w) ORDER BY n DESC, kind), '[]')
                      FROM (SELECT kind, count(*) n, count(*) FILTER (WHERE health = 'critical') c,
                                   count(*) FILTER (WHERE health = 'warning') w
                            FROM entity WHERE deleted_at IS NULL GROUP BY kind) k),
                  'changes_24h', (SELECT count(*) FROM entity_change
                      WHERE at > now() - interval '24 hours' AND change <> 'created'),
                  'attention', (SELECT coalesce(jsonb_agg(x), '[]') FROM (
                      SELECT ",
                entity_summary!(),
                " AS x FROM entity e JOIN provider p ON p.id = e.provider_id
                      WHERE e.deleted_at IS NULL AND e.health IN ('critical', 'warning')
                      ORDER BY e.health = 'critical' DESC, e.last_seen_at DESC LIMIT 20) a))"
            ))
            .fetch_one(&self.pool))
    }

    pub async fn search(&self, p: &SearchParams) -> Result<Value, sqlx::Error> {
        let limit = p.limit.unwrap_or(50).clamp(1, MAX_LIMIT);
        let q = p.q.as_deref().map(|q| format!("%{}%", like_escape(q)));
        let label = p
            .label
            .as_deref()
            .and_then(|l| l.split_once('='))
            .map(|(k, v)| json!({ k.trim(): v.trim() }));
        let sql = concat!(
            "SELECT ",
            entity_summary!(),
            ", e.id FROM entity e JOIN provider p ON p.id = e.provider_id
             WHERE ($1::text IS NULL OR e.kind = $1)
               AND ($2::text IS NULL OR e.namespace = $2)
               AND ($3::text IS NULL OR e.name ILIKE $3 OR e.natural_key ILIKE $3)
               AND ($4::text IS NULL OR e.health = $4)
               AND ($5::jsonb IS NULL OR e.labels @> $5)
               AND ($6 OR e.deleted_at IS NULL)
               AND ($7::uuid IS NULL OR (e.natural_key, e.id) > (SELECT natural_key, id FROM entity WHERE id = $7))
             ORDER BY e.natural_key, e.id
             LIMIT $8"
        );
        let rows: Vec<(Value, Uuid)> = crate::retry!(
            sqlx::query_as(sql)
                .bind(&p.kind)
                .bind(&p.namespace)
                .bind(&q)
                .bind(&p.health)
                .bind(&label)
                .bind(p.include_deleted)
                .bind(p.cursor)
                .bind(limit + 1)
                .fetch_all(&self.pool)
        )?;
        let has_more = rows.len() as i64 > limit;
        let items: Vec<Value> = rows
            .iter()
            .take(limit as usize)
            .map(|(v, _)| v.clone())
            .collect();
        let next = has_more.then(|| rows[limit as usize - 1].1);
        Ok(json!({ "items": items, "next_cursor": next }))
    }

    pub async fn get(&self, id: Uuid) -> Result<Option<Value>, sqlx::Error> {
        crate::retry!(sqlx::query_scalar(
                "SELECT jsonb_build_object(
                    'id', e.id, 'provider', p.name, 'provider_kind', p.kind, 'kind', e.kind, 'name', e.name,
                    'namespace', e.namespace, 'natural_key', e.natural_key, 'incarnation', e.incarnation,
                    'health', e.health, 'labels', e.labels, 'attributes', e.attributes,
                    'first_seen_at', e.first_seen_at, 'last_seen_at', e.last_seen_at, 'deleted_at', e.deleted_at,
                    'stale', (NOT p.connected AND e.deleted_at IS NULL))
                 FROM entity e JOIN provider p ON p.id = e.provider_id WHERE e.id = $1",
            )
            .bind(id)
            .fetch_optional(&self.pool))
    }

    /// Relationships around an entity, breadth-first up to `depth` (1–3) hops, capped at 500
    /// edges. Each edge carries its effective basis and every piece of evidence.
    pub async fn relations(
        &self,
        id: Uuid,
        direction: Direction,
        depth: u8,
        min_basis: Option<&str>,
    ) -> Result<Option<Value>, sqlx::Error> {
        let Some((provider, key)): Option<(Uuid, String)> = crate::retry!(
            sqlx::query_as("SELECT provider_id, natural_key FROM entity WHERE id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
        )?
        else {
            return Ok(None);
        };
        let min = min_basis.map_or(0, basis_rank);
        let mut seen_keys: HashSet<String> = HashSet::from([key.clone()]);
        let mut frontier = vec![key];
        let mut edges: Vec<Value> = Vec::new();
        let mut seen_edges: HashSet<(String, String, String)> = HashSet::new();
        let mut truncated = false;

        for _ in 0..depth.clamp(1, 3) {
            if frontier.is_empty() {
                break;
            }
            let level = self.edges(provider, &frontier, direction).await?;
            let mut next = Vec::new();
            for e in level {
                let (f, t, r) = (
                    e["from"]["key"].as_str().unwrap_or_default(),
                    e["to"]["key"].as_str().unwrap_or_default(),
                    e["rel_type"].as_str().unwrap_or_default(),
                );
                if basis_rank(e["basis"].as_str().unwrap_or_default()) < min
                    || !seen_edges.insert((f.into(), t.into(), r.into()))
                {
                    continue;
                }
                if edges.len() >= MAX_RELATION_EDGES {
                    truncated = true;
                    break;
                }
                for k in [f, t] {
                    if seen_keys.insert(k.to_string()) {
                        next.push(k.to_string());
                    }
                }
                edges.push(e);
            }
            frontier = next;
        }
        Ok(Some(json!({ "relations": edges, "truncated": truncated })))
    }

    /// Every relationship touching a namespace (both ends, so cluster-scoped neighbours such as
    /// Nodes and PVs appear), capped at 1000 edges.
    pub async fn graph(&self, namespace: &str) -> Result<Value, sqlx::Error> {
        let groups: Vec<(Uuid, Vec<String>)> = crate::retry!(
            sqlx::query_as(
                "SELECT provider_id, array_agg(natural_key) FROM entity
                 WHERE namespace = $1 AND deleted_at IS NULL GROUP BY provider_id",
            )
            .bind(namespace)
            .fetch_all(&self.pool)
        )?;
        let mut edges = Vec::new();
        for (provider, keys) in groups {
            edges.extend(self.edges(provider, &keys, Direction::Both).await?);
        }
        let truncated = edges.len() > MAX_GRAPH_EDGES;
        edges.truncate(MAX_GRAPH_EDGES);
        Ok(json!({ "relations": edges, "truncated": truncated }))
    }

    /// What may be affected if this entity fails: the transitive set of entities that depend on
    /// it. Every M1 relation points from dependent to dependency (owner → owned, Pod → Node,
    /// Service → Pod, Ingress → Service, …), so impact is the closure over *incoming* edges.
    /// Inferred edges are ignored. `alternatives` counts the dependent's other targets of the
    /// same relation type that are NOT affected (e.g. a Service with healthy replicas elsewhere),
    /// so callers can tell "degraded" from "down" instead of HomeOps guessing.
    pub async fn impact(&self, id: Uuid) -> Result<Option<Value>, sqlx::Error> {
        let Some((provider, root)): Option<(Uuid, String)> = crate::retry!(
            sqlx::query_as("SELECT provider_id, natural_key FROM entity WHERE id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
        )?
        else {
            return Ok(None);
        };
        let mut impacted: HashSet<String> = HashSet::from([root.clone()]);
        // dependent key → (endpoint json, depth, via relation type, via basis, dependency key)
        let mut affected: Vec<(String, Value, u8, String, String, String)> = Vec::new();
        let mut frontier = vec![root];
        let mut truncated = false;
        for depth in 1..=MAX_IMPACT_DEPTH {
            if frontier.is_empty() || truncated {
                break;
            }
            let mut next = Vec::new();
            for e in self.edges(provider, &frontier, Direction::In).await? {
                let basis = e["basis"].as_str().unwrap_or_default();
                let from = e["from"]["key"].as_str().unwrap_or_default().to_string();
                if basis == "inferred" || !impacted.insert(from.clone()) {
                    continue;
                }
                if affected.len() >= MAX_IMPACT_NODES {
                    truncated = true;
                    break;
                }
                let rel = e["rel_type"].as_str().unwrap_or_default().to_string();
                let to = e["to"]["key"].as_str().unwrap_or_default().to_string();
                affected.push((
                    from.clone(),
                    e["from"].clone(),
                    depth,
                    rel,
                    basis.into(),
                    to,
                ));
                next.push(from);
            }
            frontier = next;
        }

        // Alternatives: the dependent's other targets of the same relation type AND the same kind
        // as the dependency that failed (a Deployment's other ReplicaSets, a Service's other
        // Pods), outside the impacted set, and actually serving: present, not scaled to zero, not
        // critical. A ControllerRevision or an old scaled-down ReplicaSet is no alternative.
        let via: HashMap<&str, (&str, &str)> = affected
            .iter()
            .map(|a| (a.0.as_str(), (a.3.as_str(), kind_of_key(&a.5))))
            .collect();
        let keys: Vec<String> = affected.iter().map(|a| a.0.clone()).collect();
        let mut candidates: Vec<(String, String, String)> = Vec::new(); // (dependent, rel, target)
        if !keys.is_empty() {
            for e in self.edges(provider, &keys, Direction::Out).await? {
                let (from, rel, to) = (
                    e["from"]["key"].as_str().unwrap_or_default(),
                    e["rel_type"].as_str().unwrap_or_default(),
                    e["to"]["key"].as_str().unwrap_or_default(),
                );
                if e["basis"] == "inferred" || impacted.contains(to) {
                    continue;
                }
                if via.get(from) == Some(&(rel, kind_of_key(to))) {
                    candidates.push((from.into(), rel.into(), to.into()));
                }
            }
        }
        let targets: Vec<&str> = candidates.iter().map(|c| c.2.as_str()).collect();
        let serving: HashSet<String> = if targets.is_empty() {
            HashSet::new()
        } else {
            crate::retry!(
                sqlx::query_scalar(
                    "SELECT natural_key FROM entity
                     WHERE provider_id = $1 AND natural_key = ANY($2) AND deleted_at IS NULL
                       AND health <> 'critical'
                       AND coalesce((attributes->>'replicas')::bigint, 1) > 0",
                )
                .bind(provider)
                .bind(&targets)
                .fetch_all(&self.pool)
            )?
            .into_iter()
            .collect()
        };
        let mut alternatives: HashMap<(String, String), usize> = HashMap::new();
        for (from, rel, to) in candidates {
            if serving.contains(&to) {
                *alternatives.entry((from, rel)).or_default() += 1;
            }
        }
        let items: Vec<Value> = affected
            .into_iter()
            .map(|(key, entity, depth, rel, basis, to)| {
                let alt = alternatives.get(&(key, rel.clone())).copied().unwrap_or(0);
                json!({ "entity": entity, "depth": depth, "alternatives": alt,
                        "via": { "rel_type": rel, "basis": basis, "to_key": to } })
            })
            .collect();
        Ok(Some(json!({ "affected": items, "truncated": truncated })))
    }

    async fn edges(
        &self,
        provider: Uuid,
        keys: &[String],
        direction: Direction,
    ) -> Result<Vec<Value>, sqlx::Error> {
        let (out, inc) = match direction {
            Direction::Out => (true, false),
            Direction::In => (false, true),
            Direction::Both => (true, true),
        };
        // Two equality branches (instead of OR) let Postgres push the key filter into the view.
        crate::retry!(sqlx::query_scalar(
                "WITH r AS (
                    SELECT * FROM relation WHERE $3 AND provider_id = $1 AND from_key = ANY($2)
                    UNION ALL
                    SELECT * FROM relation WHERE $4 AND provider_id = $1 AND to_key = ANY($2) AND NOT (from_key = ANY($2) AND $3))
                 SELECT jsonb_build_object(
                    'rel_type', r.rel_type, 'basis', r.basis, 'evidence', r.evidence,
                    'last_observed_at', r.last_observed_at,
                    'from', jsonb_build_object('key', r.from_key, 'id', f.id, 'kind', f.kind, 'name', f.name,
                                               'namespace', f.namespace, 'health', f.health, 'resolved', f.id IS NOT NULL),
                    'to', jsonb_build_object('key', r.to_key, 'id', t.id, 'kind', t.kind, 'name', t.name,
                                             'namespace', t.namespace, 'health', t.health, 'resolved', t.id IS NOT NULL))
                 FROM r
                 LEFT JOIN entity f ON f.provider_id = r.provider_id AND f.natural_key = r.from_key AND f.deleted_at IS NULL
                 LEFT JOIN entity t ON t.provider_id = r.provider_id AND t.natural_key = r.to_key AND t.deleted_at IS NULL
                 ORDER BY r.rel_type, r.from_key, r.to_key",
            )
            .bind(provider)
            .bind(keys)
            .bind(out)
            .bind(inc)
            .fetch_all(&self.pool))
    }

    pub async fn changes(
        &self,
        entity: Option<Uuid>,
        change: Option<&str>,
        before: Option<i64>,
        limit: Option<i64>,
    ) -> Result<Value, sqlx::Error> {
        let limit = limit.unwrap_or(50).clamp(1, MAX_LIMIT);
        let rows: Vec<(Value, i64)> = crate::retry!(sqlx::query_as(
                "SELECT jsonb_build_object('id', c.id, 'at', c.at, 'change', c.change, 'diff', c.diff,
                        'entity', jsonb_build_object('id', e.id, 'kind', e.kind, 'name', e.name, 'namespace', e.namespace)),
                        c.id
                 FROM entity_change c JOIN entity e ON e.id = c.entity_id
                 WHERE ($1::uuid IS NULL OR c.entity_id = $1)
                   AND ($2::text IS NULL OR c.change = ANY(string_to_array($2, ',')))
                   AND ($3::bigint IS NULL OR c.id < $3)
                 ORDER BY c.id DESC LIMIT $4",
            )
            .bind(entity)
            .bind(change)
            .bind(before)
            .bind(limit + 1)
            .fetch_all(&self.pool))?;
        let has_more = rows.len() as i64 > limit;
        let next = has_more.then(|| rows[limit as usize - 1].1);
        let items: Vec<Value> = rows
            .into_iter()
            .take(limit as usize)
            .map(|(v, _)| v)
            .collect();
        Ok(json!({ "items": items, "next_cursor": next }))
    }

    pub async fn discovery_status(&self) -> Result<Value, sqlx::Error> {
        let providers: Vec<Value> = crate::retry!(sqlx::query_scalar(
                "SELECT jsonb_build_object('id', p.id, 'name', p.name, 'kind', p.kind, 'connected', p.connected,
                        'last_error', p.last_error, 'last_connected_at', p.last_connected_at,
                        'kind_status', p.kind_status,
                        'inventory_counts', (SELECT coalesce(jsonb_object_agg(kind, n), '{}') FROM
                            (SELECT kind, count(*) n FROM entity WHERE provider_id = p.id AND deleted_at IS NULL GROUP BY kind) k))
                 FROM provider p ORDER BY p.name",
            )
            .fetch_all(&self.pool))?;
        let summary: HashMap<&str, usize> = providers
            .iter()
            .flat_map(|p| {
                p["kind_status"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.values())
            })
            .fold(HashMap::new(), |mut acc, s| {
                *acc.entry(s["state"].as_str().unwrap_or("unknown"))
                    .or_default() += 1;
                acc
            });
        Ok(json!({ "providers": providers, "kinds_by_state": summary }))
    }
}
