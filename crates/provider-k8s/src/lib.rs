//! Kubernetes discovery provider: API discovery, one list+watch stream per kind,
//! permission probing, and a periodic full re-list (reconciliation).

pub mod map;

use chrono::Utc;
use futures::{StreamExt, TryStreamExt, stream::BoxStream};
use homeops_domain::{IngestEvent, KindStatus};
use kube::{
    Api, Client,
    api::{DynamicObject, ListParams, PartialObjectMeta},
    core::discovery::verbs,
    discovery::{ApiResource, Discovery},
    runtime::{WatchStreamExt, watcher},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, task::JoinSet};

pub use kube;

type Tx = mpsc::Sender<IngestEvent>;

/// Runs until the receiver is dropped. Every `resync` all watches are restarted, which
/// re-lists every kind (repairing missed events) and picks up newly installed CRDs.
pub async fn run(client: Client, tx: Tx, resync: Duration) {
    let mut backoff = Duration::from_secs(2);
    loop {
        match discover(&client).await {
            Ok(resources) => {
                backoff = Duration::from_secs(2);
                tracing::info!(kinds = resources.len(), "kubernetes discovery complete");
                if tx.send(IngestEvent::Connected(true, None)).await.is_err() {
                    return;
                }
                let mut tasks = JoinSet::new();
                for ar in resources {
                    tasks.spawn(watch_kind(client.clone(), ar, tx.clone()));
                }
                tokio::select! {
                    _ = tokio::time::sleep(resync) => {}
                    _ = tx.closed() => return,
                }
                tasks.abort_all();
            }
            Err(e) => {
                tracing::warn!(error = %e, "kubernetes discovery failed");
                if tx
                    .send(IngestEvent::Connected(false, Some(e.to_string())))
                    .await
                    .is_err()
                {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
}

async fn discover(client: &Client) -> Result<Vec<ApiResource>, kube::Error> {
    let discovery = Discovery::new(client.clone()).run().await?;
    Ok(discovery
        .groups()
        .flat_map(|g| g.recommended_resources())
        .filter(|(ar, caps)| {
            caps.supports_operation(verbs::LIST)
                && caps.supports_operation(verbs::WATCH)
                && !map::is_excluded(&ar.group, &ar.kind)
        })
        .map(|(ar, _)| ar)
        .collect())
}

fn is_forbidden(e: &kube::Error) -> bool {
    matches!(e, kube::Error::Api(s) if s.code == 403)
}

fn watcher_forbidden(e: &watcher::Error) -> bool {
    match e {
        watcher::Error::InitialListFailed(e)
        | watcher::Error::WatchStartFailed(e)
        | watcher::Error::WatchFailed(e) => is_forbidden(e),
        watcher::Error::WatchError(s) => s.code == 403,
        _ => false,
    }
}

/// Full objects for mapped kinds; metadata only for everything else (ConfigMaps, CRDs, …),
/// so unmapped object bodies are never fetched.
fn stream(
    client: Client,
    ar: &ApiResource,
    mapped: bool,
) -> BoxStream<'static, Result<watcher::Event<Value>, watcher::Error>> {
    let cfg = watcher::Config::default();
    if mapped {
        watcher(Api::<DynamicObject>::all_with(client, ar), cfg)
            .default_backoff()
            .map_ok(|ev| map_event(ev, |o| serde_json::to_value(o).unwrap_or_default()))
            .boxed()
    } else {
        // Api<PartialObjectMeta<_>> issues metadata-only list/watch requests.
        watcher(
            Api::<PartialObjectMeta<DynamicObject>>::all_with(client, ar),
            cfg,
        )
        .default_backoff()
        .map_ok(|ev| map_event(ev, |m| json!({ "metadata": m.metadata })))
        .boxed()
    }
}

fn map_event<K>(ev: watcher::Event<K>, f: impl Fn(K) -> Value) -> watcher::Event<Value> {
    use watcher::Event::*;
    match ev {
        Apply(k) => Apply(f(k)),
        Delete(k) => Delete(f(k)),
        Init => Init,
        InitApply(k) => InitApply(f(k)),
        InitDone => InitDone,
    }
}

async fn watch_kind(client: Client, ar: ApiResource, tx: Tx) {
    let kind = map::kind_name(&ar.group, &ar.kind);
    let api: Api<DynamicObject> = Api::all_with(client.clone(), &ar);
    let send = |ev| tx.send(ev);

    // Probe permissions once: a forbidden kind is reported, not retried until next resync.
    if let Err(e) = api.list_metadata(&ListParams::default().limit(1)).await {
        let status = if is_forbidden(&e) {
            KindStatus::Forbidden {
                reason: e.to_string(),
            }
        } else {
            KindStatus::Error {
                reason: e.to_string(),
            }
        };
        let _ = send(IngestEvent::KindStatus { kind, status }).await;
        return;
    }

    let mapped = map::is_mapped(&ar.group, &ar.kind);
    let mut events = stream(client, &ar, mapped);
    let mut started_at = Utc::now();
    let mut count = 0usize;
    let mut errored = false;

    while let Some(item) = events.next().await {
        let out = match item {
            Ok(ev) => {
                if errored {
                    errored = false;
                    if send(IngestEvent::Connected(true, None)).await.is_err() {
                        return;
                    }
                }
                match ev {
                    watcher::Event::Init => {
                        started_at = Utc::now();
                        count = 0;
                        IngestEvent::KindStatus {
                            kind: kind.clone(),
                            status: KindStatus::Syncing,
                        }
                    }
                    watcher::Event::InitApply(o) => {
                        count += 1;
                        IngestEvent::Upsert(map::map_object(&ar.group, &ar.kind, &o))
                    }
                    watcher::Event::Apply(o) => {
                        IngestEvent::Upsert(map::map_object(&ar.group, &ar.kind, &o))
                    }
                    watcher::Event::Delete(o) => IngestEvent::Delete {
                        natural_key: map::map_object(&ar.group, &ar.kind, &o).natural_key,
                    },
                    watcher::Event::InitDone => {
                        let _ = send(IngestEvent::SyncComplete {
                            kind: kind.clone(),
                            started_at,
                        })
                        .await;
                        IngestEvent::KindStatus {
                            kind: kind.clone(),
                            status: KindStatus::Synced { count },
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!(%kind, error = %e, "watch error");
                if watcher_forbidden(&e) {
                    IngestEvent::KindStatus {
                        kind: kind.clone(),
                        status: KindStatus::Forbidden {
                            reason: e.to_string(),
                        },
                    }
                } else {
                    let first = !errored;
                    errored = true;
                    let _ = send(IngestEvent::KindStatus {
                        kind: kind.clone(),
                        status: KindStatus::Error {
                            reason: e.to_string(),
                        },
                    })
                    .await;
                    if !first {
                        continue;
                    }
                    IngestEvent::Connected(false, Some(e.to_string()))
                }
            }
        };
        if send(out).await.is_err() {
            return;
        }
    }
}
