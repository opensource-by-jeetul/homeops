//! Users (argon2id), cookie sessions and scoped API tokens. Secrets are stored only as
//! SHA-256 hashes; plaintext tokens are shown once at creation.

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use chrono::{Duration, Utc};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

pub const SESSION_COOKIE: &str = "homeops_session";
pub const SESSION_TTL_HOURS: i64 = 12;
pub const TOKEN_PREFIX: &str = "hop_";

/// Scopes a token may hold. Phase-gated: only scopes backed by implemented features exist.
pub const SCOPES: &[&str] = &["inventory:read", "audit:read", "tokens:manage"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Viewer,
    Operator,
    Admin,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "viewer" => Some(Role::Viewer),
            "operator" => Some(Role::Operator),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }
    fn grants(self, scope: &str) -> bool {
        match self {
            Role::Admin => true,
            Role::Viewer | Role::Operator => scope == "inventory:read",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Principal {
    User {
        id: Uuid,
        username: String,
        role: Role,
    },
    Token {
        id: Uuid,
        name: String,
        scopes: Vec<String>,
    },
}

impl Principal {
    pub fn has_scope(&self, scope: &str) -> bool {
        match self {
            Principal::User { role, .. } => role.grants(scope),
            Principal::Token { scopes, .. } => scopes.iter().any(|s| s == scope),
        }
    }
    pub fn actor(&self) -> (&'static str, String) {
        match self {
            Principal::User { username, .. } => ("user", username.clone()),
            Principal::Token { id, name, .. } => ("token", format!("{name} ({id})")),
        }
    }
}

pub fn hash_secret(raw: &str) -> Vec<u8> {
    Sha256::digest(raw.as_bytes()).to_vec()
}

/// 256 bits from the OS-seeded CSPRNG, hex encoded.
pub fn new_secret(prefix: &str) -> String {
    format!("{prefix}{}", hex::encode(rand::random::<[u8; 32]>()))
}

pub fn validate_username(u: &str) -> Result<(), &'static str> {
    let ok = (1..=64).contains(&u.len())
        && u.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if ok {
        Ok(())
    } else {
        Err("username must be 1-64 characters of a-z, A-Z, 0-9, '.', '_', '-'")
    }
}

pub fn validate_password(p: &str) -> Result<(), &'static str> {
    if (12..=1024).contains(&p.chars().count()) {
        Ok(())
    } else {
        Err("password must be at least 12 characters")
    }
}

async fn hash_password(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| anyhow::anyhow!("{e}"))
    })
    .await?
}

async fn verify_password(password: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash).is_ok_and(|h| {
            Argon2::default()
                .verify_password(password.as_bytes(), &h)
                .is_ok()
        })
    })
    .await
    .unwrap_or(false)
}

#[derive(Clone)]
pub struct Auth {
    pool: PgPool,
    /// Verified against when the user does not exist, so timing doesn't reveal usernames.
    dummy_hash: String,
}

impl Auth {
    pub async fn new(pool: PgPool) -> anyhow::Result<Self> {
        let dummy_hash = hash_password(new_secret("")).await?;
        Ok(Self { pool, dummy_hash })
    }

    pub async fn user_count(&self) -> Result<i64, sqlx::Error> {
        crate::retry!(sqlx::query_scalar("SELECT count(*) FROM app_user").fetch_one(&self.pool))
    }

    pub async fn create_user(
        &self,
        username: &str,
        password: &str,
        role: Role,
    ) -> anyhow::Result<Uuid> {
        validate_username(username).map_err(anyhow::Error::msg)?;
        validate_password(password).map_err(anyhow::Error::msg)?;
        let hash = hash_password(password.to_string()).await?;
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO app_user (id, username, password_hash, role) VALUES ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(username)
        .bind(hash)
        .bind(role.as_str())
        .execute(&self.pool)
        .await?;
        Ok(id)
    }

    /// Returns a new session secret on success.
    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> anyhow::Result<Option<(String, Principal)>> {
        let row: Option<(Uuid, String, String)> = crate::retry!(
            sqlx::query_as("SELECT id, password_hash, role FROM app_user WHERE username = $1")
                .bind(username)
                .fetch_optional(&self.pool)
        )?;
        let hash = row
            .as_ref()
            .map_or(self.dummy_hash.clone(), |r| r.1.clone());
        let valid = verify_password(password.to_string(), hash).await;
        let Some((id, _, role)) = row.filter(|_| valid) else {
            return Ok(None);
        };
        let secret = new_secret("");
        sqlx::query(
            "INSERT INTO user_session (token_hash, user_id, expires_at) VALUES ($1, $2, $3)",
        )
        .bind(hash_secret(&secret))
        .bind(id)
        .bind(Utc::now() + Duration::hours(SESSION_TTL_HOURS))
        .execute(&self.pool)
        .await?;
        // Opportunistic cleanup of expired sessions.
        sqlx::query("DELETE FROM user_session WHERE expires_at < now()")
            .execute(&self.pool)
            .await?;
        let role = Role::parse(&role).unwrap_or(Role::Viewer);
        Ok(Some((
            secret,
            Principal::User {
                id,
                username: username.to_string(),
                role,
            },
        )))
    }

    pub async fn session_principal(&self, secret: &str) -> Result<Option<Principal>, sqlx::Error> {
        let row: Option<(Uuid, String, String)> = crate::retry!(sqlx::query_as(
                "SELECT u.id, u.username, u.role FROM user_session s JOIN app_user u ON u.id = s.user_id
                 WHERE s.token_hash = $1 AND s.expires_at > now()",
            )
            .bind(hash_secret(secret))
            .fetch_optional(&self.pool))?;
        Ok(row.map(|(id, username, role)| Principal::User {
            id,
            username,
            role: Role::parse(&role).unwrap_or(Role::Viewer),
        }))
    }

    pub async fn logout(&self, secret: &str) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM user_session WHERE token_hash = $1")
            .bind(hash_secret(secret))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn create_token(
        &self,
        name: &str,
        scopes: &[String],
        created_by: Option<Uuid>,
        expires_in_days: Option<i64>,
    ) -> anyhow::Result<(Uuid, String)> {
        if name.trim().is_empty() || name.len() > 100 {
            anyhow::bail!("token name must be 1-100 characters");
        }
        if scopes.is_empty() {
            anyhow::bail!("at least one scope is required");
        }
        if let Some(bad) = scopes.iter().find(|s| !SCOPES.contains(&s.as_str())) {
            anyhow::bail!("unknown scope '{bad}' (known: {})", SCOPES.join(", "));
        }
        let secret = new_secret(TOKEN_PREFIX);
        let id = Uuid::now_v7();
        let expires = expires_in_days.map(|d| Utc::now() + Duration::days(d.clamp(1, 3650)));
        sqlx::query("INSERT INTO api_token (id, name, token_hash, scopes, created_by, expires_at) VALUES ($1, $2, $3, $4, $5, $6)")
            .bind(id)
            .bind(name.trim())
            .bind(hash_secret(&secret))
            .bind(scopes)
            .bind(created_by)
            .bind(expires)
            .execute(&self.pool)
            .await?;
        Ok((id, secret))
    }

    pub async fn token_principal(&self, secret: &str) -> Result<Option<Principal>, sqlx::Error> {
        if !secret.starts_with(TOKEN_PREFIX) {
            return Ok(None);
        }
        let row: Option<(Uuid, String, Vec<String>)> = crate::retry!(sqlx::query_as(
                "UPDATE api_token SET last_used_at = now()
                 WHERE token_hash = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > now())
                 RETURNING id, name, scopes",
            )
            .bind(hash_secret(secret))
            .fetch_optional(&self.pool))?;
        Ok(row.map(|(id, name, scopes)| Principal::Token { id, name, scopes }))
    }

    pub async fn list_tokens(&self) -> Result<Vec<Value>, sqlx::Error> {
        crate::retry!(sqlx::query_scalar(
                "SELECT jsonb_build_object('id', t.id, 'name', t.name, 'scopes', t.scopes, 'created_by', u.username,
                        'created_at', t.created_at, 'expires_at', t.expires_at, 'last_used_at', t.last_used_at,
                        'revoked_at', t.revoked_at)
                 FROM api_token t LEFT JOIN app_user u ON u.id = t.created_by ORDER BY t.created_at DESC",
            )
            .fetch_all(&self.pool))
    }

    pub async fn revoke_token(&self, id: Uuid) -> Result<bool, sqlx::Error> {
        let r = sqlx::query(
            "UPDATE api_token SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }
}

/// Append-only audit trail. Failures are logged loudly but never turn a completed
/// request into an error.
pub async fn audit(
    pool: &PgPool,
    actor: (&str, Option<String>),
    action: &str,
    target: Option<&str>,
    detail: Value,
    outcome: &str,
    duration_ms: Option<i32>,
) {
    let r = sqlx::query(
        "INSERT INTO audit_event (actor_type, actor_id, action, target, detail, outcome, duration_ms)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(actor.0)
    .bind(actor.1)
    .bind(action)
    .bind(target)
    .bind(detail)
    .bind(outcome)
    .bind(duration_ms)
    .execute(pool)
    .await;
    if let Err(e) = r {
        tracing::error!(error = %e, action, "AUDIT WRITE FAILED");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_only_reads_inventory_and_tokens_need_explicit_scopes() {
        let viewer = Principal::User {
            id: Uuid::nil(),
            username: "v".into(),
            role: Role::Viewer,
        };
        assert!(viewer.has_scope("inventory:read"));
        assert!(!viewer.has_scope("tokens:manage"));
        let token = Principal::Token {
            id: Uuid::nil(),
            name: "t".into(),
            scopes: vec!["inventory:read".into()],
        };
        assert!(token.has_scope("inventory:read"));
        assert!(!token.has_scope("audit:read"));
    }

    #[test]
    fn secrets_are_256_bit_and_prefixed() {
        let s = new_secret(TOKEN_PREFIX);
        assert!(s.starts_with("hop_"));
        assert_eq!(s.len(), 4 + 64);
        assert_ne!(s, new_secret(TOKEN_PREFIX));
    }

    #[test]
    fn rejects_weak_passwords_and_odd_usernames() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("correct horse battery").is_ok());
        assert!(validate_username("admin").is_ok());
        assert!(validate_username("a b").is_err());
        assert!(validate_username("").is_err());
    }
}
