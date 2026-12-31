use super::*;
use homeops_domain::{Basis, Health};
use serde_json::json;

fn find<'a>(e: &'a ObservedEntity, rel: &str, to: &str) -> Option<&'a Evidence> {
    e.evidence
        .iter()
        .find(|x| x.rel_type == rel && x.to_key == to)
}

fn pod_fixture() -> Value {
    json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {
            "name": "api-7d9f-abc", "namespace": "shop", "uid": "uid-1",
            "creationTimestamp": "2026-12-01T10:00:00Z",
            "labels": {"app": "api"},
            "ownerReferences": [{"apiVersion": "apps/v1", "kind": "ReplicaSet", "name": "api-7d9f", "controller": true, "uid": "rs"}]
        },
        "spec": {
            "nodeName": "node-a",
            "serviceAccountName": "api-sa",
            "volumes": [
                {"name": "data", "persistentVolumeClaim": {"claimName": "api-data"}},
                {"name": "cfg", "configMap": {"name": "api-config"}},
                {"name": "tls", "secret": {"secretName": "api-tls"}}
            ],
            "containers": [{
                "name": "api", "image": "ghcr.io/x/api:1.2",
                "envFrom": [{"configMapRef": {"name": "api-config"}}],
                "env": [{"name": "DB_PASSWORD", "valueFrom": {"secretKeyRef": {"name": "db-creds", "key": "password"}}}]
            }]
        },
        "status": {
            "phase": "Running", "podIP": "10.42.0.7",
            "conditions": [{"type": "Ready", "status": "True"}],
            "containerStatuses": [{"name": "api", "restartCount": 2, "state": {"running": {}}}]
        }
    })
}

#[test]
fn pod_emits_declared_evidence_for_every_api_reference() {
    let e = map_object("", "Pod", &pod_fixture());

    assert_eq!(e.natural_key, "Pod/shop/api-7d9f-abc");
    assert_eq!(e.incarnation.as_deref(), Some("uid-1"));
    assert_eq!(e.health, Health::Ok);

    let owner = e
        .evidence
        .iter()
        .find(|x| x.rel_type == "owns")
        .expect("owner evidence");
    assert_eq!(owner.from_key, "apps/ReplicaSet/shop/api-7d9f");
    assert_eq!(owner.to_key, e.natural_key);

    assert!(find(&e, "runs_on", "Node/-/node-a").is_some());
    assert!(find(&e, "uses_identity", "ServiceAccount/shop/api-sa").is_some());
    assert!(find(&e, "mounts", "PersistentVolumeClaim/shop/api-data").is_some());
    assert!(find(&e, "references", "Secret/shop/api-tls").is_some());
    assert!(find(&e, "references", "Secret/shop/db-creds").is_some());

    // ConfigMap referenced twice (volume + envFrom) yields ONE evidence with both paths.
    let cms: Vec<_> = e
        .evidence
        .iter()
        .filter(|x| x.to_key == "ConfigMap/shop/api-config")
        .collect();
    assert_eq!(cms.len(), 1);
    assert_eq!(cms[0].detail["via"], json!(["envFrom", "volume"]));

    assert!(e.evidence.iter().all(|x| x.basis == Basis::Declared));
    assert_eq!(e.tracked, json!({"images": ["ghcr.io/x/api:1.2"]}));
    assert_eq!(e.attributes["restarts"], 2);
    assert_eq!(e.attributes["created_at"], "2026-12-01T10:00:00Z");
}

#[test]
fn pod_never_stores_env_values() {
    let mut p = pod_fixture();
    p["spec"]["containers"][0]["env"] = json!([{"name": "API_KEY", "value": "s3cr3t"}]);
    let e = map_object("", "Pod", &p);
    let all = serde_json::to_string(&e).unwrap();
    assert!(!all.contains("s3cr3t"));
}

#[test]
fn pod_in_crashloop_is_critical_even_when_running() {
    let mut p = pod_fixture();
    p["status"]["conditions"] = json!([{"type": "Ready", "status": "False"}]);
    p["status"]["containerStatuses"][0]["state"] =
        json!({"waiting": {"reason": "CrashLoopBackOff"}});
    assert_eq!(map_object("", "Pod", &p).health, Health::Critical);
}

#[test]
fn pod_running_but_not_ready_is_warning() {
    let mut p = pod_fixture();
    p["status"]["conditions"] = json!([{"type": "Ready", "status": "False"}]);
    assert_eq!(map_object("", "Pod", &p).health, Health::Warning);
}

#[test]
fn endpoint_slice_emits_observed_routes_only_for_ready_endpoints() {
    let es = json!({
        "metadata": {"name": "api-x1", "namespace": "shop", "labels": {"kubernetes.io/service-name": "api"},
                     "ownerReferences": [{"apiVersion": "v1", "kind": "Service", "name": "api"}]},
        "endpoints": [
            {"addresses": ["10.42.0.7"], "conditions": {"ready": true}, "targetRef": {"kind": "Pod", "name": "api-1", "namespace": "shop"}},
            {"addresses": ["10.42.0.8"], "conditions": {"ready": false}, "targetRef": {"kind": "Pod", "name": "api-2", "namespace": "shop"}},
            {"addresses": ["10.42.0.9"], "targetRef": {"kind": "Pod", "name": "api-3", "namespace": "shop"}}
        ]
    });
    let e = map_object("discovery.k8s.io", "EndpointSlice", &es);
    let routes: Vec<_> = e
        .evidence
        .iter()
        .filter(|x| x.rel_type == "routes_to")
        .collect();
    assert_eq!(
        routes.len(),
        2,
        "not-ready endpoint must not produce evidence"
    );
    assert!(
        routes
            .iter()
            .all(|r| r.from_key == "Service/shop/api" && r.basis == Basis::Observed)
    );
    assert!(find(&e, "routes_to", "Pod/shop/api-2").is_none());
    assert_eq!(e.attributes["ready_endpoints"], 2);
    // Service owns the slice.
    assert!(
        e.evidence
            .iter()
            .any(|x| x.rel_type == "owns" && x.from_key == "Service/shop/api")
    );
}

#[test]
fn ingress_routes_to_each_backend_service_once() {
    let ing = json!({
        "metadata": {"name": "web", "namespace": "shop"},
        "spec": {
            "ingressClassName": "traefik",
            "tls": [{"hosts": ["shop.example.com"]}],
            "rules": [{"host": "shop.example.com", "http": {"paths": [
                {"path": "/", "backend": {"service": {"name": "web", "port": {"number": 80}}}},
                {"path": "/api", "backend": {"service": {"name": "api", "port": {"number": 8080}}}},
                {"path": "/v2", "backend": {"service": {"name": "api", "port": {"number": 8080}}}}
            ]}}]
        }
    });
    let e = map_object("networking.k8s.io", "Ingress", &ing);
    assert_eq!(e.kind, "networking.k8s.io/Ingress");
    let api = find(&e, "routes_to", "Service/shop/api").expect("api backend");
    assert_eq!(api.detail["routes"].as_array().unwrap().len(), 2);
    assert!(find(&e, "routes_to", "Service/shop/web").is_some());
    assert_eq!(e.attributes["tls_hosts"], json!(["shop.example.com"]));
}

#[test]
fn storage_chain_pvc_to_pv_to_storage_class() {
    let pvc = map_object(
        "",
        "PersistentVolumeClaim",
        &json!({
            "metadata": {"name": "data", "namespace": "db"},
            "spec": {"volumeName": "pvc-123", "storageClassName": "local-path", "resources": {"requests": {"storage": "5Gi"}}},
            "status": {"phase": "Bound", "capacity": {"storage": "5Gi"}}
        }),
    );
    assert!(find(&pvc, "bound_to", "PersistentVolume/-/pvc-123").is_some());
    assert_eq!(pvc.health, Health::Ok);

    let pv = map_object(
        "",
        "PersistentVolume",
        &json!({
            "metadata": {"name": "pvc-123"},
            "spec": {"storageClassName": "local-path", "capacity": {"storage": "5Gi"}},
            "status": {"phase": "Bound"}
        }),
    );
    assert!(
        find(
            &pv,
            "provisioned_by",
            "storage.k8s.io/StorageClass/-/local-path"
        )
        .is_some()
    );
}

#[test]
fn hpa_scales_its_target() {
    let e = map_object(
        "autoscaling",
        "HorizontalPodAutoscaler",
        &json!({
            "metadata": {"name": "api", "namespace": "shop"},
            "spec": {"scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "api"}, "minReplicas": 2, "maxReplicas": 5}
        }),
    );
    assert!(find(&e, "scales", "apps/Deployment/shop/api").is_some());
}

#[test]
fn deployment_health_follows_ready_replicas() {
    let d = |ready: i64| {
        json!({"metadata": {"name": "api", "namespace": "s"},
        "spec": {"replicas": 3, "template": {"spec": {"containers": [{"name": "a", "image": "a:1"}]}}},
        "status": {"readyReplicas": ready}})
    };
    assert_eq!(map_object("apps", "Deployment", &d(3)).health, Health::Ok);
    assert_eq!(
        map_object("apps", "Deployment", &d(1)).health,
        Health::Warning
    );
    assert_eq!(
        map_object("apps", "Deployment", &d(0)).health,
        Health::Critical
    );
    assert_eq!(
        map_object("apps", "Deployment", &d(3)).tracked,
        json!({"replicas": 3, "images": ["a:1"]})
    );
}

#[test]
fn node_not_ready_is_critical_and_pressure_is_warning() {
    let n = |ready: &str, mem: &str| {
        json!({"metadata": {"name": "n1", "labels": {"node-role.kubernetes.io/control-plane": "true"}},
        "status": {"conditions": [{"type": "Ready", "status": ready}, {"type": "MemoryPressure", "status": mem}],
                   "nodeInfo": {"kubeletVersion": "v1.34.1", "architecture": "arm64"}}})
    };
    assert_eq!(
        map_object("", "Node", &n("True", "False")).health,
        Health::Ok
    );
    assert_eq!(
        map_object("", "Node", &n("True", "True")).health,
        Health::Warning
    );
    assert_eq!(
        map_object("", "Node", &n("Unknown", "False")).health,
        Health::Critical
    );
    let e = map_object("", "Node", &n("True", "False"));
    assert_eq!(e.natural_key, "Node/-/n1");
    assert_eq!(e.attributes["roles"], json!(["control-plane"]));
}

#[test]
fn unmapped_kind_keeps_metadata_and_owner_edges_only() {
    let e = map_object(
        "cert-manager.io",
        "Certificate",
        &json!({
            "metadata": {"name": "tls", "namespace": "shop", "generation": 4, "uid": "c1",
                         "ownerReferences": [{"apiVersion": "networking.k8s.io/v1", "kind": "Ingress", "name": "web"}],
                         "labels": {"a": "b"}}
        }),
    );
    assert_eq!(e.kind, "cert-manager.io/Certificate");
    assert_eq!(e.tracked, json!({"generation": 4}));
    assert_eq!(e.health, Health::Unknown);
    assert_eq!(e.evidence.len(), 1);
    assert_eq!(e.evidence[0].from_key, "networking.k8s.io/Ingress/shop/web");
}

#[test]
fn secrets_and_events_are_never_watched() {
    assert!(is_excluded("", "Secret"));
    assert!(is_excluded("events.k8s.io", "Event"));
    assert!(is_excluded("coordination.k8s.io", "Lease"));
    assert!(!is_excluded("", "ConfigMap"));
    assert!(!is_mapped("", "ConfigMap"), "ConfigMaps are metadata-only");
}
