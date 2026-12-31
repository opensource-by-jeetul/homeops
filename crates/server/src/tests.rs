//! Store-level tests against a real Postgres (sqlx::test creates a fresh database per test).
//! Requires DATABASE_URL, e.g. postgres://homeops:homeops@127.0.0.1:55432/homeops

use crate::ingest::{apply_batch, ensure_provider};
use crate::inventory::{Direction, Inventory, SearchParams};
use homeops_domain::{Basis, Evidence, Health, IngestEvent, KindStatus, ObservedEntity};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

fn entity(kind: &str, ns: Option<&str>, name: &str) -> ObservedEntity {
    ObservedEntity {
        kind: kind.into(),
        natural_key: homeops_domain::natural_key(kind, ns, name),
        name: name.into(),
        namespace: ns.map(Into::into),
        incarnation: Some(format!("uid-{name}")),
        labels: Default::default(),
        attributes: json!({}),
        tracked: json!({}),
        health: Health::Ok,
        evidence: vec![],
    }
}

fn pod(name: &str, app: &str) -> ObservedEntity {
    let mut p = entity("Pod", Some("shop"), name);
    p.labels.insert("app".into(), app.into());
    p
}

fn service(name: &str, app: &str) -> ObservedEntity {
    let mut s = entity("Service", Some("shop"), name);
    s.attributes = json!({ "selector": { "app": app } });
    s
}

fn slice(svc: &str, ready_pods: &[&str]) -> ObservedEntity {
    let mut s = entity(
        "discovery.k8s.io/EndpointSlice",
        Some("shop"),
        &format!("{svc}-abc"),
    );
    s.evidence = ready_pods
        .iter()
        .map(|p| Evidence {
            from_key: format!("Service/shop/{svc}"),
            to_key: format!("Pod/shop/{p}"),
            rel_type: "routes_to",
            basis: Basis::Observed,
            rule_id: "k8s.endpointslice.ready_endpoint",
            detail: json!({}),
        })
        .collect();
    s
}

async fn setup(pool: &PgPool) -> (Uuid, Inventory) {
    let provider = ensure_provider(pool, "kubernetes", "test").await.unwrap();
    apply_batch(pool, provider, &[IngestEvent::Connected(true, None)])
        .await
        .unwrap();
    (provider, Inventory::new(pool.clone()))
}

async fn id_of(pool: &PgPool, key: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM entity WHERE natural_key = $1")
        .bind(key)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn changes_of(pool: &PgPool, key: &str) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT c.change, c.diff FROM entity_change c JOIN entity e ON e.id = c.entity_id WHERE e.natural_key = $1 ORDER BY c.id")
        .bind(key)
        .fetch_all(pool)
        .await
        .unwrap()
}

fn relation<'a>(rels: &'a Value, rel: &str, to: &str) -> Option<&'a Value> {
    rels["relations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rel_type"] == rel && r["to"]["key"] == to)
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn selector_plus_ready_endpoint_is_confirmed_and_downgrades_when_not_ready(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    apply_batch(
        &pool,
        p,
        &[
            IngestEvent::Upsert(pod("api-1", "api")),
            IngestEvent::Upsert(service("api", "api")),
            IngestEvent::Upsert(slice("api", &["api-1"])),
        ],
    )
    .await
    .unwrap();

    let svc = id_of(&pool, "Service/shop/api").await;
    let rels = inv
        .relations(svc, Direction::Out, 1, None)
        .await
        .unwrap()
        .unwrap();
    let r = relation(&rels, "routes_to", "Pod/shop/api-1").expect("service routes to pod");
    assert_eq!(r["basis"], "confirmed");
    assert_eq!(
        r["evidence"].as_array().unwrap().len(),
        2,
        "selector + endpoint slice"
    );
    assert_eq!(r["to"]["resolved"], true);

    // Pod becomes not-ready: slice no longer lists it -> only the declared selector remains.
    apply_batch(&pool, p, &[IngestEvent::Upsert(slice("api", &[]))])
        .await
        .unwrap();
    let rels = inv
        .relations(svc, Direction::Out, 1, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        relation(&rels, "routes_to", "Pod/shop/api-1").unwrap()["basis"],
        "declared"
    );

    // Pod labels change so the selector no longer matches -> no relation at all.
    apply_batch(&pool, p, &[IngestEvent::Upsert(pod("api-1", "other"))])
        .await
        .unwrap();
    let rels = inv
        .relations(svc, Direction::Out, 1, None)
        .await
        .unwrap()
        .unwrap();
    assert!(relation(&rels, "routes_to", "Pod/shop/api-1").is_none());
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn history_records_create_update_recreate_and_delete(pool: PgPool) {
    let (p, _) = setup(&pool).await;
    let key = "apps/Deployment/shop/api";
    let mut d = entity("apps/Deployment", Some("shop"), "api");
    d.tracked = json!({ "images": ["api:1"], "replicas": 2 });
    apply_batch(&pool, p, &[IngestEvent::Upsert(d.clone())])
        .await
        .unwrap();

    // Unchanged re-list: no history noise.
    apply_batch(&pool, p, &[IngestEvent::Upsert(d.clone())])
        .await
        .unwrap();

    d.tracked = json!({ "images": ["api:2"], "replicas": 2 });
    apply_batch(&pool, p, &[IngestEvent::Upsert(d.clone())])
        .await
        .unwrap();

    apply_batch(
        &pool,
        p,
        &[IngestEvent::Delete {
            natural_key: key.into(),
        }],
    )
    .await
    .unwrap();
    d.incarnation = Some("uid-new".into());
    apply_batch(&pool, p, &[IngestEvent::Upsert(d.clone())])
        .await
        .unwrap();

    let ch = changes_of(&pool, key).await;
    let kinds: Vec<&str> = ch.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(kinds, ["created", "updated", "deleted", "recreated"]);
    assert_eq!(
        ch[1].1["images"],
        json!({ "from": ["api:1"], "to": ["api:2"] })
    );
    assert_eq!(ch[3].1["incarnation"]["to"], "uid-new");

    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM entity WHERE natural_key = $1")
        .bind(key)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1, "recreation keeps one logical entity");
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn sync_complete_sweeps_entities_missed_by_the_watch(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    apply_batch(
        &pool,
        p,
        &[
            IngestEvent::Upsert(pod("a", "x")),
            IngestEvent::Upsert(pod("b", "x")),
        ],
    )
    .await
    .unwrap();

    let started_at = chrono::Utc::now();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    // Re-list only sees "a" (the delete of "b" was missed while disconnected).
    apply_batch(
        &pool,
        p,
        &[
            IngestEvent::Upsert(pod("a", "x")),
            IngestEvent::SyncComplete {
                kind: "Pod".into(),
                started_at,
            },
        ],
    )
    .await
    .unwrap();

    let page = inv
        .search(&SearchParams {
            kind: Some("Pod".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let names: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a"]);
    assert_eq!(
        changes_of(&pool, "Pod/shop/b").await.last().unwrap().0,
        "deleted"
    );
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn disconnected_provider_marks_entities_stale_without_deleting(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    apply_batch(&pool, p, &[IngestEvent::Upsert(pod("a", "x"))])
        .await
        .unwrap();
    apply_batch(
        &pool,
        p,
        &[IngestEvent::Connected(
            false,
            Some("connection refused".into()),
        )],
    )
    .await
    .unwrap();

    let page = inv.search(&SearchParams::default()).await.unwrap();
    assert_eq!(page["items"][0]["stale"], true);
    assert!(page["items"][0]["deleted_at"].is_null());
    let ov = inv.overview().await.unwrap();
    assert_eq!(ov["providers"][0]["last_error"], "connection refused");
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn unresolved_secret_reference_is_reported_not_hidden(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    let mut a = pod("a", "x");
    a.evidence.push(Evidence {
        from_key: a.natural_key.clone(),
        to_key: "Secret/shop/db-creds".into(),
        rel_type: "references",
        basis: Basis::Declared,
        rule_id: "k8s.pod.secret_ref",
        detail: json!({ "via": ["env"] }),
    });
    apply_batch(&pool, p, &[IngestEvent::Upsert(a)])
        .await
        .unwrap();

    let rels = inv
        .relations(id_of(&pool, "Pod/shop/a").await, Direction::Out, 1, None)
        .await
        .unwrap()
        .unwrap();
    let r = relation(&rels, "references", "Secret/shop/db-creds").unwrap();
    assert_eq!(r["to"]["resolved"], false);
    assert_eq!(r["basis"], "declared");
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn relations_traverse_depth_and_filter_by_basis(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    let mut ing = entity("networking.k8s.io/Ingress", Some("shop"), "web");
    ing.evidence.push(Evidence {
        from_key: ing.natural_key.clone(),
        to_key: "Service/shop/api".into(),
        rel_type: "routes_to",
        basis: Basis::Declared,
        rule_id: "k8s.ingress.backend",
        detail: json!({}),
    });
    apply_batch(
        &pool,
        p,
        &[
            IngestEvent::Upsert(ing),
            IngestEvent::Upsert(service("api", "api")),
            IngestEvent::Upsert(pod("api-1", "api")),
            IngestEvent::Upsert(slice("api", &["api-1"])),
        ],
    )
    .await
    .unwrap();
    let ing_id = id_of(&pool, "networking.k8s.io/Ingress/shop/web").await;

    let one = inv
        .relations(ing_id, Direction::Out, 1, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(one["relations"].as_array().unwrap().len(), 1);
    let two = inv
        .relations(ing_id, Direction::Out, 2, None)
        .await
        .unwrap()
        .unwrap();
    assert!(
        relation(&two, "routes_to", "Pod/shop/api-1").is_some(),
        "ingress -> service -> pod"
    );
    let confirmed_only = inv
        .relations(ing_id, Direction::Out, 2, Some("confirmed"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        confirmed_only["relations"].as_array().unwrap().len(),
        0,
        "ingress edge is only declared, so traversal stops"
    );
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn search_paginates_with_cursor_and_escapes_wildcards(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    let pods: Vec<IngestEvent> = (0..5)
        .map(|i| IngestEvent::Upsert(pod(&format!("p{i}"), "x")))
        .collect();
    apply_batch(&pool, p, &pods).await.unwrap();

    let first = inv
        .search(&SearchParams {
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 2);
    let cursor: Uuid = serde_json::from_value(first["next_cursor"].clone()).unwrap();
    let rest = inv
        .search(&SearchParams {
            limit: Some(10),
            cursor: Some(cursor),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(rest["items"].as_array().unwrap().len(), 3);
    assert!(rest["next_cursor"].is_null());

    let none = inv
        .search(&SearchParams {
            q: Some("%".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        none["items"].as_array().unwrap().len(),
        0,
        "% is literal, not a wildcard"
    );
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn discovery_status_reports_forbidden_kinds(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    apply_batch(
        &pool,
        p,
        &[
            IngestEvent::KindStatus {
                kind: "Pod".into(),
                status: KindStatus::Synced { count: 3 },
            },
            IngestEvent::KindStatus {
                kind: "rbac.authorization.k8s.io/Role".into(),
                status: KindStatus::Forbidden {
                    reason: "403".into(),
                },
            },
        ],
    )
    .await
    .unwrap();
    let s = inv.discovery_status().await.unwrap();
    assert_eq!(s["kinds_by_state"]["forbidden"], 1);
    assert_eq!(s["providers"][0]["kind_status"]["Pod"]["state"], "synced");
}

fn declared(from: &ObservedEntity, to: &str, rel: &'static str) -> Evidence {
    Evidence {
        from_key: from.natural_key.clone(),
        to_key: to.into(),
        rel_type: rel,
        basis: Basis::Declared,
        rule_id: "test",
        detail: json!({}),
    }
}

/// Two replicas on two nodes behind one Service and one Ingress.
async fn two_node_app(pool: &PgPool, p: Uuid) {
    let mut ing = entity("networking.k8s.io/Ingress", Some("shop"), "web");
    ing.evidence
        .push(declared(&ing, "Service/shop/api", "routes_to"));
    let mut rs = entity("apps/ReplicaSet", Some("shop"), "api-rs");
    let mut pods = vec![];
    for (name, node) in [("api-1", "n1"), ("api-2", "n2")] {
        let mut pd = pod(name, "api");
        pd.evidence
            .push(declared(&pd, &format!("Node/-/{node}"), "runs_on"));
        rs.evidence.push(declared(&rs, &pd.natural_key, "owns"));
        pods.push(IngestEvent::Upsert(pd));
    }
    let mut events = vec![
        IngestEvent::Upsert(entity("Node", None, "n1")),
        IngestEvent::Upsert(entity("Node", None, "n2")),
        IngestEvent::Upsert(ing),
        IngestEvent::Upsert(rs),
        IngestEvent::Upsert(service("api", "api")),
    ];
    events.extend(pods);
    apply_batch(pool, p, &events).await.unwrap();
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn impact_follows_dependents_and_counts_unaffected_alternatives(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    two_node_app(&pool, p).await;

    let n1 = id_of(&pool, "Node/-/n1").await;
    let out = inv.impact(n1).await.unwrap().unwrap();
    let by_key = |k: &str| {
        out["affected"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["entity"]["key"] == k)
            .cloned()
    };
    let pod = by_key("Pod/shop/api-1").expect("pod on the failed node");
    assert_eq!(
        (pod["depth"].as_u64(), pod["via"]["rel_type"].as_str()),
        (Some(1), Some("runs_on"))
    );
    assert_eq!(pod["alternatives"], 0);
    // The Service and ReplicaSet still have api-2 on n2: affected, but degraded, not down.
    let svc = by_key("Service/shop/api").expect("service");
    assert_eq!(
        (svc["depth"].as_u64(), svc["alternatives"].as_u64()),
        (Some(2), Some(1))
    );
    assert_eq!(
        by_key("apps/ReplicaSet/shop/api-rs").unwrap()["alternatives"],
        1
    );
    let ing =
        by_key("networking.k8s.io/Ingress/shop/web").expect("ingress reached through the service");
    assert_eq!(ing["depth"], 3);
    assert!(
        by_key("Pod/shop/api-2").is_none(),
        "the other replica is not affected"
    );
    assert!(by_key("Node/-/n2").is_none());

    // Losing both nodes leaves the Service no alternatives.
    let n2 = id_of(&pool, "Node/-/n2").await;
    let pod2 = id_of(&pool, "Pod/shop/api-2").await;
    assert_eq!(
        inv.impact(n2).await.unwrap().unwrap()["affected"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert!(inv.impact(pod2).await.unwrap().is_some());
    assert!(inv.impact(Uuid::nil()).await.unwrap().is_none());
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn namespace_graph_includes_cluster_scoped_neighbours(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    two_node_app(&pool, p).await;
    let g = inv.graph("shop").await.unwrap();
    let rels = g["relations"].as_array().unwrap();
    let has = |from: &str, rel: &str, to: &str| {
        rels.iter()
            .any(|r| r["from"]["key"] == from && r["rel_type"] == rel && r["to"]["key"] == to)
    };
    assert!(has("Pod/shop/api-1", "runs_on", "Node/-/n1"));
    assert!(has("Service/shop/api", "routes_to", "Pod/shop/api-2"));
    assert!(has(
        "networking.k8s.io/Ingress/shop/web",
        "routes_to",
        "Service/shop/api"
    ));
    assert_eq!(
        rels.len(),
        7,
        "no duplicates from edges with both ends in the namespace"
    );
    assert!(
        inv.graph("nope").await.unwrap()["relations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrator = "crate::db::MIGRATOR")]
async fn impact_alternatives_ignore_other_kinds_and_scaled_down_targets(pool: PgPool) {
    let (p, inv) = setup(&pool).await;
    let mut dep = entity("apps/Deployment", Some("shop"), "api");
    let mut live_rs = entity("apps/ReplicaSet", Some("shop"), "api-new");
    live_rs.attributes = json!({ "replicas": 1 });
    let mut old_rs = entity("apps/ReplicaSet", Some("shop"), "api-old");
    old_rs.attributes = json!({ "replicas": 0 });
    dep.evidence
        .push(declared(&dep, &live_rs.natural_key, "owns"));
    dep.evidence
        .push(declared(&dep, &old_rs.natural_key, "owns"));
    dep.evidence
        .push(declared(&dep, "apps/ControllerRevision/shop/api-1", "owns"));
    let pd = pod("api-1", "api");
    live_rs
        .evidence
        .push(declared(&live_rs, &pd.natural_key, "owns"));
    apply_batch(
        &pool,
        p,
        &[
            IngestEvent::Upsert(dep),
            IngestEvent::Upsert(live_rs),
            IngestEvent::Upsert(old_rs),
            IngestEvent::Upsert(entity("apps/ControllerRevision", Some("shop"), "api-1")),
            IngestEvent::Upsert(pd),
        ],
    )
    .await
    .unwrap();
    let pod_id = id_of(&pool, "Pod/shop/api-1").await;
    let out = inv.impact(pod_id).await.unwrap().unwrap();
    let dep = out["affected"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["entity"]["key"] == "apps/Deployment/shop/api")
        .cloned()
        .expect("deployment affected through its live ReplicaSet");
    assert_eq!(
        dep["alternatives"], 0,
        "old RS (0 replicas) and ControllerRevision are not alternatives"
    );
}

#[test]
fn kind_of_key_handles_groups_and_cluster_scope() {
    assert_eq!(
        crate::inventory::kind_of_key("apps/Deployment/shop/api"),
        "apps/Deployment"
    );
    assert_eq!(crate::inventory::kind_of_key("Node/-/n1"), "Node");
}
