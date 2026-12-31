//! Pure mapping from Kubernetes objects (as JSON) to HomeOps entities + evidence.
//! Kept I/O-free so every rule is unit-testable from fixtures.

use homeops_domain::{Basis, Evidence, Health, ObservedEntity, natural_key};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// "Pod" for the core group, "apps/Deployment" otherwise.
pub fn kind_name(group: &str, kind: &str) -> String {
    if group.is_empty() {
        kind.to_string()
    } else {
        format!("{group}/{kind}")
    }
}

/// Group from an apiVersion ("apps/v1" -> "apps", "v1" -> "").
fn group_of(api_version: &str) -> &str {
    api_version.rsplit_once('/').map_or("", |(g, _)| g)
}

/// Kinds with a typed mapper; everything else is watched metadata-only.
pub const MAPPED: &[(&str, &str)] = &[
    ("", "Node"),
    ("", "Namespace"),
    ("", "Pod"),
    ("", "Service"),
    ("", "PersistentVolumeClaim"),
    ("", "PersistentVolume"),
    ("", "ServiceAccount"),
    ("apps", "Deployment"),
    ("apps", "ReplicaSet"),
    ("apps", "StatefulSet"),
    ("apps", "DaemonSet"),
    ("batch", "Job"),
    ("batch", "CronJob"),
    ("discovery.k8s.io", "EndpointSlice"),
    ("networking.k8s.io", "Ingress"),
    ("storage.k8s.io", "StorageClass"),
    ("autoscaling", "HorizontalPodAutoscaler"),
];

/// Never watched. Secrets: listing grants read access to values (see blueprint §6.1).
/// Events/Leases: high churn, no inventory value. Endpoints: superseded by EndpointSlice.
pub fn is_excluded(group: &str, kind: &str) -> bool {
    matches!(
        (group, kind),
        ("", "Secret")
            | ("", "Event")
            | ("events.k8s.io", "Event")
            | ("coordination.k8s.io", "Lease")
            | ("", "Endpoints")
            | ("", "ComponentStatus")
            | ("", "Binding")
    ) || group == "metrics.k8s.io"
}

pub fn is_mapped(group: &str, kind: &str) -> bool {
    MAPPED.contains(&(group, kind))
}

fn s<'a>(v: &'a Value, ptr: &str) -> Option<&'a str> {
    v.pointer(ptr).and_then(Value::as_str)
}
fn i(v: &Value, ptr: &str) -> Option<i64> {
    v.pointer(ptr).and_then(Value::as_i64)
}
fn arr<'a>(v: &'a Value, ptr: &str) -> &'a [Value] {
    v.pointer(ptr)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

struct Ctx<'a> {
    obj: &'a Value,
    kind: String,
    ns: Option<&'a str>,
    key: String,
    evidence: Vec<Evidence>,
}

impl Ctx<'_> {
    #[allow(clippy::too_many_arguments)] // one call shape for every evidence rule; a struct would only rename the args
    fn to(
        &mut self,
        kind: &str,
        ns: Option<&str>,
        name: &str,
        rel: &'static str,
        basis: Basis,
        rule: &'static str,
        detail: Value,
    ) {
        self.evidence.push(Evidence {
            from_key: self.key.clone(),
            to_key: natural_key(kind, ns, name),
            rel_type: rel,
            basis,
            rule_id: rule,
            detail,
        });
    }
}

/// Map any object. `obj` is the full object (apiVersion/kind/metadata/spec/status) or, for
/// metadata-only watches, just `{metadata}`; `group`/`kind` come from API discovery.
pub fn map_object(group: &str, kind: &str, obj: &Value) -> ObservedEntity {
    let kind_full = kind_name(group, kind);
    let name = s(obj, "/metadata/name").unwrap_or_default().to_string();
    let ns = s(obj, "/metadata/namespace");
    let key = natural_key(&kind_full, ns, &name);
    let mut cx = Ctx {
        obj,
        kind: kind_full,
        ns,
        key,
        evidence: Vec::new(),
    };

    owner_refs(&mut cx);
    let (attributes, tracked, health) = if is_mapped(group, kind) {
        typed(&mut cx, kind)
    } else {
        // Generic: metadata only. `generation` changes iff spec changed.
        let generation = i(obj, "/metadata/generation");
        (
            json!({}),
            json!({ "generation": generation }),
            Health::Unknown,
        )
    };

    let mut attributes = attributes;
    if let (Some(created), Some(map)) = (
        s(obj, "/metadata/creationTimestamp"),
        attributes.as_object_mut(),
    ) {
        map.insert("created_at".into(), json!(created));
    }

    ObservedEntity {
        kind: cx.kind,
        natural_key: cx.key,
        name,
        namespace: ns.map(str::to_string),
        incarnation: s(obj, "/metadata/uid").map(str::to_string),
        labels: labels(obj),
        attributes,
        tracked,
        health,
        evidence: cx.evidence,
    }
}

fn labels(obj: &Value) -> BTreeMap<String, String> {
    obj.pointer("/metadata/labels")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn owner_refs(cx: &mut Ctx) {
    for o in arr(cx.obj, "/metadata/ownerReferences") {
        let (Some(av), Some(k), Some(n)) = (s(o, "/apiVersion"), s(o, "/kind"), s(o, "/name"))
        else {
            continue;
        };
        // Owners are same-namespace or cluster-scoped; cluster-scoped owners of namespaced
        // objects are rare (e.g. Node owns mirror Pods) and resolved by kind below.
        let owner_kind = kind_name(group_of(av), k);
        let owner_ns = if k == "Node" { None } else { cx.ns };
        let from = natural_key(&owner_kind, owner_ns, n);
        cx.evidence.push(Evidence {
            from_key: from,
            to_key: cx.key.clone(),
            rel_type: "owns",
            basis: Basis::Declared,
            rule_id: "k8s.owner_reference",
            detail: json!({ "controller": o.get("controller").and_then(Value::as_bool).unwrap_or(false) }),
        });
    }
}

fn condition<'a>(obj: &'a Value, ty: &str) -> Option<&'a str> {
    arr(obj, "/status/conditions")
        .iter()
        .find(|c| s(c, "/type") == Some(ty))
        .and_then(|c| s(c, "/status"))
}

fn images(spec: &Value) -> Vec<String> {
    arr(spec, "/containers")
        .iter()
        .filter_map(|c| s(c, "/image").map(str::to_string))
        .collect()
}

fn replica_health(desired: i64, ready: i64) -> Health {
    match (desired, ready) {
        (d, r) if r >= d => Health::Ok,
        (_, 0) => Health::Critical,
        _ => Health::Warning,
    }
}

type Typed = (Value, Value, Health);

fn typed(cx: &mut Ctx, kind: &str) -> Typed {
    match kind {
        "Pod" => pod(cx),
        "Node" => node(cx.obj),
        "Namespace" => {
            let phase = s(cx.obj, "/status/phase").unwrap_or("Unknown");
            let h = if phase == "Active" {
                Health::Ok
            } else {
                Health::Warning
            };
            (json!({ "phase": phase }), json!({}), h)
        }
        "Deployment" | "ReplicaSet" | "StatefulSet" => {
            let o = cx.obj;
            let desired = i(o, "/spec/replicas").unwrap_or(1);
            let ready = i(o, "/status/readyReplicas").unwrap_or(0);
            let imgs = images(o.pointer("/spec/template/spec").unwrap_or(&Value::Null));
            (
                json!({ "replicas": desired, "ready_replicas": ready, "images": imgs,
                        "selector": o.pointer("/spec/selector/matchLabels") }),
                json!({ "replicas": desired, "images": imgs }),
                replica_health(desired, ready),
            )
        }
        "DaemonSet" => {
            let o = cx.obj;
            let desired = i(o, "/status/desiredNumberScheduled").unwrap_or(0);
            let ready = i(o, "/status/numberReady").unwrap_or(0);
            let imgs = images(o.pointer("/spec/template/spec").unwrap_or(&Value::Null));
            (
                json!({ "desired": desired, "ready": ready, "images": imgs }),
                json!({ "images": imgs }),
                replica_health(desired, ready),
            )
        }
        "Job" => {
            let o = cx.obj;
            let h = if condition(o, "Failed") == Some("True") {
                Health::Critical
            } else {
                Health::Ok
            };
            (
                json!({ "active": i(o, "/status/active").unwrap_or(0),
                        "succeeded": i(o, "/status/succeeded").unwrap_or(0),
                        "failed": i(o, "/status/failed").unwrap_or(0) }),
                json!({}),
                h,
            )
        }
        "CronJob" => {
            let o = cx.obj;
            let imgs = images(
                o.pointer("/spec/jobTemplate/spec/template/spec")
                    .unwrap_or(&Value::Null),
            );
            let schedule = s(o, "/spec/schedule");
            let suspend = o
                .pointer("/spec/suspend")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            (
                json!({ "schedule": schedule, "suspend": suspend, "images": imgs,
                        "last_schedule_time": s(o, "/status/lastScheduleTime") }),
                json!({ "schedule": schedule, "suspend": suspend, "images": imgs }),
                Health::Ok,
            )
        }
        "Service" => {
            let o = cx.obj;
            let ports: Vec<Value> = arr(o, "/spec/ports")
                .iter()
                .map(|p| json!({ "name": p.get("name"), "port": p.get("port"), "protocol": p.get("protocol"),
                                 "target_port": p.get("targetPort"), "node_port": p.get("nodePort") }))
                .collect();
            let selector = o.pointer("/spec/selector").cloned().unwrap_or(json!({}));
            let ty = s(o, "/spec/type").unwrap_or("ClusterIP");
            (
                json!({ "type": ty, "cluster_ip": s(o, "/spec/clusterIP"), "ports": ports, "selector": selector }),
                json!({ "type": ty, "ports": ports, "selector": selector }),
                Health::Ok,
            )
        }
        "EndpointSlice" => endpoint_slice(cx),
        "Ingress" => ingress(cx),
        "PersistentVolumeClaim" => {
            let o = cx.obj;
            if let Some(pv) = s(o, "/spec/volumeName") {
                cx.to(
                    "PersistentVolume",
                    None,
                    pv,
                    "bound_to",
                    Basis::Declared,
                    "k8s.pvc.volume_name",
                    json!({}),
                );
            }
            let phase = s(o, "/status/phase").unwrap_or("Unknown");
            let requested = s(o, "/spec/resources/requests/storage");
            let class = s(o, "/spec/storageClassName");
            let h = match phase {
                "Bound" => Health::Ok,
                "Pending" => Health::Warning,
                "Lost" => Health::Critical,
                _ => Health::Unknown,
            };
            (
                json!({ "phase": phase, "requested": requested, "capacity": s(o, "/status/capacity/storage"),
                        "storage_class": class, "access_modes": o.pointer("/spec/accessModes") }),
                json!({ "requested": requested, "storage_class": class }),
                h,
            )
        }
        "PersistentVolume" => {
            let o = cx.obj;
            if let Some(sc) = s(o, "/spec/storageClassName").filter(|s| !s.is_empty()) {
                cx.to(
                    "storage.k8s.io/StorageClass",
                    None,
                    sc,
                    "provisioned_by",
                    Basis::Declared,
                    "k8s.pv.storage_class",
                    json!({}),
                );
            }
            let phase = s(o, "/status/phase").unwrap_or("Unknown");
            let h = match phase {
                "Bound" | "Available" => Health::Ok,
                "Released" => Health::Warning,
                "Failed" => Health::Critical,
                _ => Health::Unknown,
            };
            (
                json!({ "phase": phase, "capacity": s(o, "/spec/capacity/storage"),
                        "reclaim_policy": s(o, "/spec/persistentVolumeReclaimPolicy"),
                        "storage_class": s(o, "/spec/storageClassName") }),
                json!({ "capacity": s(o, "/spec/capacity/storage") }),
                h,
            )
        }
        "StorageClass" => {
            let o = cx.obj;
            let default = s(
                o,
                "/metadata/annotations/storageclass.kubernetes.io~1is-default-class",
            ) == Some("true");
            (
                json!({ "provisioner": s(o, "/provisioner"), "reclaim_policy": s(o, "/reclaimPolicy"), "default": default }),
                json!({ "provisioner": s(o, "/provisioner") }),
                Health::Ok,
            )
        }
        "ServiceAccount" => (json!({}), json!({}), Health::Ok),
        "HorizontalPodAutoscaler" => {
            let o = cx.obj;
            if let (Some(av), Some(k), Some(n)) = (
                s(o, "/spec/scaleTargetRef/apiVersion"),
                s(o, "/spec/scaleTargetRef/kind"),
                s(o, "/spec/scaleTargetRef/name"),
            ) {
                let target = kind_name(group_of(av), k);
                let ns = cx.ns;
                cx.to(
                    &target,
                    ns,
                    n,
                    "scales",
                    Basis::Declared,
                    "k8s.hpa.scale_target",
                    json!({}),
                );
            }
            let (min, max) = (
                i(o, "/spec/minReplicas").unwrap_or(1),
                i(o, "/spec/maxReplicas"),
            );
            (
                json!({ "min_replicas": min, "max_replicas": max,
                        "current_replicas": i(o, "/status/currentReplicas"),
                        "desired_replicas": i(o, "/status/desiredReplicas") }),
                json!({ "min_replicas": min, "max_replicas": max }),
                Health::Ok,
            )
        }
        _ => (json!({}), json!({}), Health::Unknown),
    }
}

fn node(o: &Value) -> Typed {
    let ready = condition(o, "Ready");
    let pressure = ["MemoryPressure", "DiskPressure", "PIDPressure"]
        .iter()
        .filter(|c| condition(o, c) == Some("True"))
        .collect::<Vec<_>>();
    let health = match (ready, pressure.is_empty()) {
        (Some("True"), true) => Health::Ok,
        (Some("True"), false) => Health::Warning,
        (Some(_), _) => Health::Critical,
        (None, _) => Health::Unknown,
    };
    let roles: Vec<&str> = o
        .pointer("/metadata/labels")
        .and_then(Value::as_object)
        .map(|m| {
            m.keys()
                .filter_map(|k| k.strip_prefix("node-role.kubernetes.io/"))
                .collect()
        })
        .unwrap_or_default();
    let info = |f: &str| s(o, &format!("/status/nodeInfo/{f}"));
    let alloc = o
        .pointer("/status/allocatable")
        .cloned()
        .unwrap_or(json!({}));
    (
        json!({ "roles": roles, "kubelet_version": info("kubeletVersion"), "os_image": info("osImage"),
                "kernel_version": info("kernelVersion"), "architecture": info("architecture"),
                "container_runtime": info("containerRuntimeVersion"),
                "allocatable": alloc, "capacity": o.pointer("/status/capacity"),
                "addresses": o.pointer("/status/addresses"), "pressure": pressure }),
        json!({ "kubelet_version": info("kubeletVersion"),
                "allocatable_cpu": alloc.get("cpu"), "allocatable_memory": alloc.get("memory") }),
        health,
    )
}

fn pod(cx: &mut Ctx) -> Typed {
    let o = cx.obj;
    let ns = cx.ns;
    let spec = o.pointer("/spec").unwrap_or(&Value::Null);

    if let Some(node) = s(spec, "/nodeName") {
        cx.to(
            "Node",
            None,
            node,
            "runs_on",
            Basis::Declared,
            "k8s.pod.node_name",
            json!({}),
        );
    }
    let sa = s(spec, "/serviceAccountName").unwrap_or("default");
    cx.to(
        "ServiceAccount",
        ns,
        sa,
        "uses_identity",
        Basis::Declared,
        "k8s.pod.service_account",
        json!({}),
    );

    // References: (kind, name) -> set of "via" descriptions. Deduped per target.
    let mut refs: BTreeMap<(&str, String), BTreeSet<&str>> = BTreeMap::new();
    let mut add = |k: &'static str, name: Option<&str>, via: &'static str| {
        if let Some(n) = name {
            refs.entry((k, n.to_string())).or_default().insert(via);
        }
    };
    let mut claims = BTreeSet::new();
    for v in arr(spec, "/volumes") {
        if let Some(c) = s(v, "/persistentVolumeClaim/claimName") {
            claims.insert(c.to_string());
        }
        add("ConfigMap", s(v, "/configMap/name"), "volume");
        add("Secret", s(v, "/secret/secretName"), "volume");
        for p in arr(v, "/projected/sources") {
            add("ConfigMap", s(p, "/configMap/name"), "projected volume");
            add("Secret", s(p, "/secret/name"), "projected volume");
        }
    }
    for c in arr(spec, "/containers")
        .iter()
        .chain(arr(spec, "/initContainers"))
    {
        for e in arr(c, "/envFrom") {
            add("ConfigMap", s(e, "/configMapRef/name"), "envFrom");
            add("Secret", s(e, "/secretRef/name"), "envFrom");
        }
        for e in arr(c, "/env") {
            add("ConfigMap", s(e, "/valueFrom/configMapKeyRef/name"), "env");
            add("Secret", s(e, "/valueFrom/secretKeyRef/name"), "env");
        }
    }
    for p in arr(spec, "/imagePullSecrets") {
        add("Secret", s(p, "/name"), "imagePullSecrets");
    }
    for c in claims {
        cx.to(
            "PersistentVolumeClaim",
            ns,
            &c,
            "mounts",
            Basis::Declared,
            "k8s.pod.volume_claim",
            json!({}),
        );
    }
    for ((k, n), via) in refs {
        let rule = if k == "Secret" {
            "k8s.pod.secret_ref"
        } else {
            "k8s.pod.configmap_ref"
        };
        // Secrets are never listed, so their existence is not verified by HomeOps.
        cx.to(
            k,
            ns,
            &n,
            "references",
            Basis::Declared,
            rule,
            json!({ "via": via }),
        );
    }

    let statuses = arr(o, "/status/containerStatuses");
    let restarts: i64 = statuses.iter().filter_map(|c| i(c, "/restartCount")).sum();
    let waiting: Vec<&str> = statuses
        .iter()
        .filter_map(|c| s(c, "/state/waiting/reason"))
        .collect();
    let phase = s(o, "/status/phase").unwrap_or("Unknown");
    let ready = condition(o, "Ready") == Some("True");
    let crashing = waiting
        .iter()
        .any(|r| matches!(*r, "CrashLoopBackOff" | "ImagePullBackOff" | "ErrImagePull"));
    let health = match phase {
        _ if crashing => Health::Critical,
        "Failed" => Health::Critical,
        "Running" if ready => Health::Ok,
        "Succeeded" => Health::Ok,
        "Running" | "Pending" => Health::Warning,
        _ => Health::Unknown,
    };
    let containers: Vec<Value> = arr(spec, "/containers")
        .iter()
        .map(|c| json!({ "name": c.get("name"), "image": c.get("image"),
                         "requests": c.pointer("/resources/requests"), "limits": c.pointer("/resources/limits") }))
        .collect();
    (
        json!({ "phase": phase, "ready": ready, "restarts": restarts, "waiting_reasons": waiting,
                "node": s(spec, "/nodeName"), "pod_ip": s(o, "/status/podIP"),
                "qos_class": s(o, "/status/qosClass"), "containers": containers }),
        json!({ "images": images(spec) }),
        health,
    )
}

fn endpoint_slice(cx: &mut Ctx) -> Typed {
    let o = cx.obj;
    let ns = cx.ns;
    let service = s(o, "/metadata/labels/kubernetes.io~1service-name");
    let (mut total, mut ready_count) = (0, 0);
    for ep in arr(o, "/endpoints") {
        total += 1;
        // Per the API, a missing `ready` condition means "unknown" and should be treated as ready.
        let ready = ep
            .pointer("/conditions/ready")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if !ready {
            continue;
        }
        ready_count += 1;
        let (Some(svc), Some("Pod"), Some(pod)) =
            (service, s(ep, "/targetRef/kind"), s(ep, "/targetRef/name"))
        else {
            continue;
        };
        let pod_ns = s(ep, "/targetRef/namespace").or(ns);
        cx.evidence.push(Evidence {
            from_key: natural_key("Service", ns, svc),
            to_key: natural_key("Pod", pod_ns, pod),
            rel_type: "routes_to",
            basis: Basis::Observed,
            rule_id: "k8s.endpointslice.ready_endpoint",
            detail: json!({ "endpoint_slice": cx.key, "addresses": ep.get("addresses") }),
        });
    }
    (
        json!({ "service": service, "endpoints": total, "ready_endpoints": ready_count }),
        json!({}),
        Health::Ok,
    )
}

fn ingress(cx: &mut Ctx) -> Typed {
    let o = cx.obj;
    let ns = cx.ns;
    let mut routes: Vec<Value> = Vec::new();
    let mut backends: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut push =
        |svc: Option<&str>, port: Option<&Value>, host: Option<&str>, path: Option<&str>| {
            if let Some(svc) = svc {
                let r = json!({ "host": host, "path": path, "service": svc, "port": port });
                routes.push(r.clone());
                backends.entry(svc.to_string()).or_default().push(r);
            }
        };
    if let Some(d) = o.pointer("/spec/defaultBackend/service") {
        push(s(d, "/name"), d.get("port"), None, None);
    }
    for rule in arr(o, "/spec/rules") {
        let host = s(rule, "/host");
        for p in arr(rule, "/http/paths") {
            push(
                s(p, "/backend/service/name"),
                p.pointer("/backend/service/port"),
                host,
                s(p, "/path"),
            );
        }
    }
    for (svc, rs) in backends {
        cx.to(
            "Service",
            ns,
            &svc,
            "routes_to",
            Basis::Declared,
            "k8s.ingress.backend",
            json!({ "routes": rs }),
        );
    }
    let hosts: BTreeSet<&str> = arr(o, "/spec/rules")
        .iter()
        .filter_map(|r| s(r, "/host"))
        .collect();
    let tls: Vec<&Value> = arr(o, "/spec/tls")
        .iter()
        .flat_map(|t| arr(t, "/hosts"))
        .collect();
    (
        json!({ "class": s(o, "/spec/ingressClassName"), "hosts": hosts, "tls_hosts": tls, "routes": routes }),
        json!({ "routes": routes }),
        Health::Ok,
    )
}

#[cfg(test)]
mod tests;
