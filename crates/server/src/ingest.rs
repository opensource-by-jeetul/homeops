//! Turns provider events into persisted inventory, evidence and change history.
//! Events are applied in order, in batches (≤500 events or ≤1s), one transaction per batch.

use chrono::Utc;
use homeops_domain::{IngestEvent, ObservedEntity, Timestamp, diff_tracked};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;

const MAX_BATCH: usize = 500;
const BATCH_WINDOW: Duration = Duration::from_secs(1);

pub async fn ensure_provider(pool: &PgPool, kind: &str, name: &str) -> Result<Uuid, sqlx::Error> {
    crate::retry!(
        sqlx::query_scalar(
            "INSERT INTO provider (id, kind, name) VALUES ($1, $2, $3)
             ON CONFLICT (name) DO UPDATE SET kind = EXCLUDED.kind RETURNING id",
        )
        .bind(Uuid::now_v7())
        .bind(kind)
        .bind(name)
        .fetch_one(pool)
    )
}

/// Applies provider events in batches. After each committed batch a notice goes to `events`
/// (fan-out to SSE clients); nobody listening is fine.
pub async fn run(
    pool: PgPool,
    provider_id: Uuid,
    mut rx: mpsc::Receiver<IngestEvent>,
    events: tokio::sync::broadcast::Sender<serde_json::Value>,
) {
    let mut batch = Vec::with_capacity(MAX_BATCH);
    loop {
        if rx.recv_many(&mut batch, MAX_BATCH).await == 0 {
            return; // all senders gone
        }
        let deadline = tokio::time::Instant::now() + BATCH_WINDOW;
        while batch.len() < MAX_BATCH {
            let room = MAX_BATCH - batch.len();
            match tokio::time::timeout_at(deadline, rx.recv_many(&mut batch, room)).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        // Retry the whole batch while Postgres is unavailable; the transaction makes it atomic.
        loop {
            match apply_batch(&pool, provider_id, &batch).await {
                Ok(()) => {
                    let _ = events.send(
                        serde_json::json!({ "events": batch.len(), "at": chrono::Utc::now() }),
                    );
                    break;
                }
                Err(e) if crate::db::is_transient(&e) => {
                    tracing::warn!(error = %e, "ingest batch failed, retrying");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                Err(e) => {
                    tracing::error!(error = %e, events = batch.len(), "ingest batch dropped");
                    break;
                }
            }
        }
        batch.clear();
    }
}

pub async fn apply_batch(
    pool: &PgPool,
    provider: Uuid,
    events: &[IngestEvent],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let now = Utc::now();
    for ev in events {
        match ev {
            IngestEvent::Upsert(e) => upsert(&mut tx, provider, e, now).await?,
            IngestEvent::Delete { natural_key } => {
                sqlx::query(
                    "WITH gone AS (UPDATE entity SET deleted_at = $3
                                   WHERE provider_id = $1 AND natural_key = $2 AND deleted_at IS NULL
                                   RETURNING id),
                          ev AS (DELETE FROM evidence WHERE source_entity_id IN (SELECT id FROM gone))
                     INSERT INTO entity_change (entity_id, at, change) SELECT id, $3, 'deleted' FROM gone",
                )
                .bind(provider)
                .bind(natural_key)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
            IngestEvent::SyncComplete { kind, started_at } => {
                // Anything of this kind not seen during the full list no longer exists.
                sqlx::query(
                    "WITH gone AS (UPDATE entity SET deleted_at = $4
                                   WHERE provider_id = $1 AND kind = $2 AND deleted_at IS NULL
                                     AND last_seen_at < $3
                                   RETURNING id),
                          ev AS (DELETE FROM evidence WHERE source_entity_id IN (SELECT id FROM gone))
                     INSERT INTO entity_change (entity_id, at, change) SELECT id, $4, 'deleted' FROM gone",
                )
                .bind(provider)
                .bind(kind)
                .bind(started_at)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
            IngestEvent::KindStatus { kind, status } => {
                let mut v = serde_json::to_value(status).unwrap_or_default();
                v["at"] = json!(now);
                sqlx::query("UPDATE provider SET kind_status = kind_status || jsonb_build_object($2::text, $3::jsonb) WHERE id = $1")
                    .bind(provider)
                    .bind(kind)
                    .bind(v)
                    .execute(&mut *tx)
                    .await?;
            }
            IngestEvent::Connected(connected, error) => {
                sqlx::query(
                    "UPDATE provider SET connected = $2, last_error = $3,
                            last_connected_at = CASE WHEN $2 THEN $4 ELSE last_connected_at END
                     WHERE id = $1",
                )
                .bind(provider)
                .bind(connected)
                .bind(error)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    tx.commit().await
}

type OldRow = (Uuid, Option<String>, Value, Option<Timestamp>);

async fn upsert(
    tx: &mut Transaction<'_, Postgres>,
    provider: Uuid,
    e: &ObservedEntity,
    now: Timestamp,
) -> Result<(), sqlx::Error> {
    let old: Option<OldRow> = sqlx::query_as(
        "SELECT id, incarnation, tracked, deleted_at FROM entity
         WHERE provider_id = $1 AND natural_key = $2 FOR UPDATE",
    )
    .bind(provider)
    .bind(&e.natural_key)
    .fetch_optional(&mut **tx)
    .await?;

    let labels = serde_json::to_value(&e.labels).unwrap_or_default();
    let (id, change) = match old {
        None => {
            let id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO entity (id, provider_id, kind, natural_key, name, namespace, incarnation,
                                     labels, attributes, tracked, health, first_seen_at, last_seen_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12)",
            )
            .bind(id)
            .bind(provider)
            .bind(&e.kind)
            .bind(&e.natural_key)
            .bind(&e.name)
            .bind(&e.namespace)
            .bind(&e.incarnation)
            .bind(&labels)
            .bind(&e.attributes)
            .bind(&e.tracked)
            .bind(e.health.as_str())
            .bind(now)
            .execute(&mut **tx)
            .await?;
            (id, Some(("created", json!({}))))
        }
        Some((id, incarnation, tracked, deleted_at)) => {
            sqlx::query(
                "UPDATE entity SET kind = $2, name = $3, namespace = $4, incarnation = $5, labels = $6,
                                   attributes = $7, tracked = $8, health = $9, last_seen_at = $10,
                                   deleted_at = NULL
                 WHERE id = $1",
            )
            .bind(id)
            .bind(&e.kind)
            .bind(&e.name)
            .bind(&e.namespace)
            .bind(&e.incarnation)
            .bind(&labels)
            .bind(&e.attributes)
            .bind(&e.tracked)
            .bind(e.health.as_str())
            .bind(now)
            .execute(&mut **tx)
            .await?;
            let diff = Value::Object(diff_tracked(&tracked, &e.tracked));
            let recreated =
                incarnation.is_some() && e.incarnation.is_some() && incarnation != e.incarnation;
            let change = if recreated {
                Some((
                    "recreated",
                    json!({ "incarnation": { "from": incarnation, "to": e.incarnation }, "fields": diff }),
                ))
            } else if deleted_at.is_some() {
                Some(("restored", diff))
            } else if diff.as_object().is_some_and(|d| !d.is_empty()) {
                Some(("updated", diff))
            } else {
                None
            };
            (id, change)
        }
    };

    if let Some((change, diff)) = change {
        sqlx::query(
            "INSERT INTO entity_change (entity_id, at, change, diff) VALUES ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(now)
        .bind(change)
        .bind(diff)
        .execute(&mut **tx)
        .await?;
    }

    sqlx::query("DELETE FROM evidence WHERE source_entity_id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    if !e.evidence.is_empty() {
        sqlx::query(
            "INSERT INTO evidence (provider_id, source_entity_id, from_key, to_key, rel_type, basis, rule_id, detail, observed_at)
             SELECT $1, $2, x.from_key, x.to_key, x.rel_type, x.basis, x.rule_id, coalesce(x.detail, '{}'), $4
             FROM jsonb_to_recordset($3) AS x(from_key text, to_key text, rel_type text, basis text, rule_id text, detail jsonb)",
        )
        .bind(provider)
        .bind(id)
        .bind(serde_json::to_value(&e.evidence).unwrap_or_default())
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}
