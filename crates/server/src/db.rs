//! Postgres pool + retry for transient connection failures, so a Postgres restart or a
//! short outage degrades requests instead of failing them outright. See [`retry!`].

use sqlx::{PgPool, postgres::PgPoolOptions};
use std::time::Duration;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn connect(url: &str) -> anyhow::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url)
        .await?;
    Ok(pool)
}

/// Connection-level failures worth retrying. Query errors (constraint, syntax) are not.
pub fn is_transient(e: &sqlx::Error) -> bool {
    match e {
        sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::Tls(_) => true,
        sqlx::Error::Database(db) => db
            .code()
            .is_some_and(|c| c.starts_with("08") || c == "57P01" || c == "57P02" || c == "57P03"),
        _ => false,
    }
}

/// Backoff before retry `attempt` (1-based), or None when the error isn't worth retrying.
pub fn retry_delay(e: &sqlx::Error, attempt: u32) -> Option<std::time::Duration> {
    (attempt <= 3 && is_transient(e)).then(|| Duration::from_millis(100 * 3u64.pow(attempt - 1)))
}

/// Awaits a query future, re-building and retrying it up to 3 times (100ms, 300ms, 900ms)
/// on transient connection errors. The expression is re-evaluated on every attempt, so
/// the whole query must be written inside the macro call.
#[macro_export]
macro_rules! retry {
    ($fut:expr) => {{
        let mut attempt = 0u32;
        loop {
            match $fut.await {
                Err(e) => match $crate::db::retry_delay(&e, attempt + 1) {
                    Some(delay) => {
                        attempt += 1;
                        tracing::warn!(error = %e, attempt, "transient database error, retrying");
                        tokio::time::sleep(delay).await;
                    }
                    None => break Err(e),
                },
                ok => break ok,
            }
        }
    }};
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn retries_transient_errors_then_succeeds() {
        let mut calls = 0;
        let r: Result<i32, sqlx::Error> = crate::retry!(async {
            calls += 1;
            if calls < 3 {
                Err(sqlx::Error::PoolTimedOut)
            } else {
                Ok(calls)
            }
        });
        assert_eq!(r.unwrap(), 3);
    }

    #[tokio::test]
    async fn gives_up_after_three_retries() {
        let mut calls = 0;
        let r: Result<(), sqlx::Error> = crate::retry!(async {
            calls += 1;
            Err(sqlx::Error::PoolTimedOut)
        });
        assert!(r.is_err());
        assert_eq!(calls, 4);
    }

    #[tokio::test]
    async fn does_not_retry_non_transient_errors() {
        let mut calls = 0;
        let r: Result<(), sqlx::Error> = crate::retry!(async {
            calls += 1;
            Err(sqlx::Error::RowNotFound)
        });
        assert!(r.is_err());
        assert_eq!(calls, 1);
    }
}
