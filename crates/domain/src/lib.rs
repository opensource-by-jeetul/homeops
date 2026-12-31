//! Core HomeOps types shared by providers and the server. No I/O lives here.
//!
//! Providers emit [`IngestEvent`]s; the server owns persistence, diffing and history.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub type Timestamp = DateTime<Utc>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Ok,
    Warning,
    Critical,
    Unknown,
}

impl Health {
    pub fn as_str(self) -> &'static str {
        match self {
            Health::Ok => "ok",
            Health::Warning => "warning",
            Health::Critical => "critical",
            Health::Unknown => "unknown",
        }
    }
}

/// How a piece of relationship evidence was obtained. `Confirmed` is never emitted by a
/// provider: it is derived when declared/inferred and observed evidence agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// An API field explicitly names the target (ownerReference, claimName, backend service).
    Declared,
    /// Seen at runtime (ready EndpointSlice endpoint, live DB session).
    Observed,
    /// Configuration suggests it but use is unproven (env var resolving to a Service DNS name).
    Inferred,
}

impl Basis {
    pub fn as_str(self) -> &'static str {
        match self {
            Basis::Declared => "declared",
            Basis::Observed => "observed",
            Basis::Inferred => "inferred",
        }
    }
}

/// Relationship evidence emitted as part of an entity's state. The emitting entity owns
/// the evidence: on every upsert its previous evidence is replaced, on delete it is removed.
/// Keys are provider-scoped natural keys; the target need not exist (unresolved reference).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Evidence {
    pub from_key: String,
    pub to_key: String,
    pub rel_type: &'static str,
    pub basis: Basis,
    pub rule_id: &'static str,
    pub detail: Value,
}

/// One discovered entity, as observed right now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ObservedEntity {
    /// Open string, e.g. "Pod", "apps/Deployment", "networking.k8s.io/Ingress".
    pub kind: String,
    /// Stable logical identity within the provider (survives recreation).
    pub natural_key: String,
    pub name: String,
    pub namespace: Option<String>,
    /// Identity of this particular incarnation (Kubernetes UID).
    pub incarnation: Option<String>,
    pub labels: BTreeMap<String, String>,
    /// Curated, size-bounded descriptive attributes. Never secret values.
    pub attributes: Value,
    /// Fields whose changes are recorded in history (flat object: field -> value).
    pub tracked: Value,
    pub health: Health,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum KindStatus {
    Syncing,
    Synced { count: usize },
    Forbidden { reason: String },
    Error { reason: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum IngestEvent {
    Upsert(ObservedEntity),
    Delete {
        natural_key: String,
    },
    /// A full list of `kind` that started at `started_at` finished: entities of that kind
    /// not seen since `started_at` no longer exist.
    SyncComplete {
        kind: String,
        started_at: Timestamp,
    },
    KindStatus {
        kind: String,
        status: KindStatus,
    },
    /// Provider-wide connectivity. `false` marks all its entities as stale (not deleted).
    Connected(bool, Option<String>),
}

/// Natural key helper shared by providers: `<kind>/<namespace or "-">/<name>`.
pub fn natural_key(kind: &str, namespace: Option<&str>, name: &str) -> String {
    format!("{kind}/{}/{name}", namespace.unwrap_or("-"))
}

/// Shallow diff of two `tracked` objects: field -> {from, to}. Empty when unchanged.
pub fn diff_tracked(old: &Value, new: &Value) -> serde_json::Map<String, Value> {
    let empty = serde_json::Map::new();
    let (o, n) = (
        old.as_object().unwrap_or(&empty),
        new.as_object().unwrap_or(&empty),
    );
    o.keys()
        .chain(n.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|k| {
            let (a, b) = (
                o.get(k).unwrap_or(&Value::Null),
                n.get(k).unwrap_or(&Value::Null),
            );
            (a != b).then(|| (k.clone(), serde_json::json!({ "from": a, "to": b })))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn diff_reports_changed_added_and_removed_fields() {
        let d = diff_tracked(
            &json!({"images": ["a:1"], "replicas": 2}),
            &json!({"images": ["a:2"], "x": 1}),
        );
        assert_eq!(d["images"], json!({"from": ["a:1"], "to": ["a:2"]}));
        assert_eq!(d["replicas"], json!({"from": 2, "to": null}));
        assert_eq!(d["x"], json!({"from": null, "to": 1}));
        assert!(diff_tracked(&json!({"a": 1}), &json!({"a": 1})).is_empty());
    }

    #[test]
    fn natural_key_uses_dash_for_cluster_scoped() {
        assert_eq!(natural_key("Node", None, "n1"), "Node/-/n1");
        assert_eq!(
            natural_key("apps/Deployment", Some("web"), "api"),
            "apps/Deployment/web/api"
        );
    }
}
