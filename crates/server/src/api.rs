//! REST API under /api/v1. Errors are RFC 9457 `application/problem+json`.

use crate::auth::{Auth, Principal, Role, SESSION_COOKIE, audit};
use crate::inventory::{Direction, Inventory, SearchParams};
use axum::{
    Json, Router,
    extract::{FromRef, FromRequestParts, Path, Query, State},
    http::{HeaderMap, Method, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use governor::{DefaultKeyedRateLimiter, Quota};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{num::NonZeroU32, sync::Arc};
use tokio::sync::Mutex;
use uuid::Uuid;

pub const CSRF_HEADER: &str = "x-homeops-csrf";

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub inventory: Inventory,
    pub auth: Auth,
    /// One-time setup secret, present only while no user exists.
    pub setup_token: Arc<Mutex<Option<String>>>,
    pub login_limiter: Arc<DefaultKeyedRateLimiter<String>>,
    pub cookie_secure: bool,
    /// Inventory-changed notices from ingest, streamed to browsers at /api/v1/events.
    pub events: tokio::sync::broadcast::Sender<Value>,
}

impl AppState {
    pub fn new(pool: PgPool, auth: Auth, setup_token: Option<String>, cookie_secure: bool) -> Self {
        let per_minute = Quota::per_minute(NonZeroU32::new(10).expect("non-zero"));
        Self {
            inventory: Inventory::new(pool.clone()),
            pool,
            auth,
            setup_token: Arc::new(Mutex::new(setup_token)),
            login_limiter: Arc::new(DefaultKeyedRateLimiter::keyed(per_minute)),
            cookie_secure,
            events: tokio::sync::broadcast::channel(64).0,
        }
    }
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    detail: String,
}

impl ApiError {
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
        }
    }
    fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "resource not found")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({
            "type": "about:blank",
            "title": self.status.canonical_reason().unwrap_or("error"),
            "status": self.status.as_u16(),
            "detail": self.detail,
        });
        let mut r = (self.status, Json(body)).into_response();
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            "application/problem+json".parse().expect("static"),
        );
        if self.status == StatusCode::UNAUTHORIZED {
            r.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                "Bearer realm=\"homeops\"".parse().expect("static"),
            );
        }
        r
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!(error = %e, "database error");
        let status = if crate::db::is_transient(&e) {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        Self::new(status, "internal error")
    }
}

type ApiResult<T = Json<Value>> = Result<T, ApiError>;

/// Authenticated caller: `Authorization: Bearer hop_…` token, or session cookie.
/// Cookie-authenticated mutations must carry the CSRF header (SameSite=Strict is the
/// primary defence; the header blocks form-based cross-site posts on older browsers).
pub struct Authed(pub Principal);

impl<S> FromRequestParts<S> for Authed
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let st = AppState::from_ref(state);
        let unauthorized = || ApiError::new(StatusCode::UNAUTHORIZED, "authentication required");
        if let Some(bearer) = bearer(&parts.headers) {
            return st
                .auth
                .token_principal(bearer)
                .await?
                .map(Authed)
                .ok_or_else(unauthorized);
        }
        let jar = CookieJar::from_headers(&parts.headers);
        let Some(secret) = jar.get(SESSION_COOKIE).map(|c| c.value().to_string()) else {
            return Err(unauthorized());
        };
        let principal = st
            .auth
            .session_principal(&secret)
            .await?
            .ok_or_else(unauthorized)?;
        if !matches!(parts.method, Method::GET | Method::HEAD)
            && !parts.headers.contains_key(CSRF_HEADER)
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                format!("missing {CSRF_HEADER} header"),
            ));
        }
        Ok(Authed(principal))
    }
}

pub fn bearer(h: &HeaderMap) -> Option<&str> {
    h.get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

fn require(p: &Principal, scope: &str) -> ApiResult<()> {
    if p.has_scope(scope) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            format!("requires scope {scope}"),
        ))
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/auth/state", get(auth_state))
        .route("/api/v1/auth/setup", post(setup))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/overview", get(overview))
        .route("/api/v1/entities", get(search))
        .route("/api/v1/entities/{id}", get(entity))
        .route("/api/v1/entities/{id}/relations", get(relations))
        .route("/api/v1/entities/{id}/changes", get(entity_changes))
        .route("/api/v1/entities/{id}/impact", get(impact))
        .route("/api/v1/graph", get(graph))
        .route("/api/v1/events", get(events))
        .route("/api/v1/changes", get(changes))
        .route("/api/v1/discovery", get(discovery))
        .route("/api/v1/tokens", get(list_tokens).post(create_token))
        .route("/api/v1/tokens/{id}", delete(revoke_token))
        .route("/api/v1/audit", get(list_audit))
        .route("/api/v1/mcp/status", get(mcp_status))
        .with_state(state)
}

async fn health(State(st): State<AppState>) -> Response {
    let db = sqlx::query("SELECT 1").execute(&st.pool).await.is_ok();
    let status = if db {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(json!({ "status": if db { "ok" } else { "degraded" }, "database": db, "version": env!("CARGO_PKG_VERSION") })))
        .into_response()
}

async fn auth_state(State(st): State<AppState>, jar: CookieJar) -> ApiResult {
    let setup_required = st.setup_token.lock().await.is_some();
    let user = match jar.get(SESSION_COOKIE) {
        Some(c) => st.auth.session_principal(c.value()).await?,
        None => None,
    };
    Ok(Json(
        json!({ "setup_required": setup_required, "user": user }),
    ))
}

#[derive(Deserialize)]
struct SetupBody {
    token: String,
    username: String,
    password: String,
}

async fn setup(
    State(st): State<AppState>,
    jar: CookieJar,
    Json(b): Json<SetupBody>,
) -> Result<(CookieJar, Json<Value>), ApiError> {
    let mut guard = st.setup_token.lock().await;
    let Some(expected) = guard.as_deref() else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "setup already completed",
        ));
    };
    if !constant_time_eq(expected.as_bytes(), b.token.trim().as_bytes()) {
        audit(
            &st.pool,
            ("anonymous", None),
            "auth.setup",
            None,
            json!({}),
            "denied",
            None,
        )
        .await;
        return Err(ApiError::new(StatusCode::FORBIDDEN, "invalid setup token"));
    }
    st.auth
        .create_user(&b.username, &b.password, Role::Admin)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    *guard = None;
    audit(
        &st.pool,
        ("user", Some(b.username.clone())),
        "auth.setup",
        Some(&b.username),
        json!({ "role": "admin" }),
        "ok",
        None,
    )
    .await;
    drop(guard);
    do_login(&st, jar, &b.username, &b.password).await
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Deserialize)]
struct LoginBody {
    username: String,
    password: String,
}

async fn login(
    State(st): State<AppState>,
    jar: CookieJar,
    Json(b): Json<LoginBody>,
) -> Result<(CookieJar, Json<Value>), ApiError> {
    if st.login_limiter.check_key(&b.username).is_err() {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too many login attempts, retry in a minute",
        ));
    }
    do_login(&st, jar, &b.username, &b.password).await
}

async fn do_login(
    st: &AppState,
    jar: CookieJar,
    username: &str,
    password: &str,
) -> Result<(CookieJar, Json<Value>), ApiError> {
    let res = st.auth.login(username, password).await.map_err(|e| {
        tracing::error!(error = %e, "login failed");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    })?;
    let Some((secret, principal)) = res else {
        audit(
            &st.pool,
            ("anonymous", None),
            "auth.login",
            Some(username),
            json!({}),
            "denied",
            None,
        )
        .await;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid username or password",
        ));
    };
    audit(
        &st.pool,
        ("user", Some(username.to_string())),
        "auth.login",
        None,
        json!({}),
        "ok",
        None,
    )
    .await;
    let cookie = Cookie::build((SESSION_COOKIE, secret))
        .http_only(true)
        .secure(st.cookie_secure)
        .same_site(SameSite::Strict)
        .path("/")
        .build(); // browser-session cookie; the server enforces SESSION_TTL_HOURS
    Ok((jar.add(cookie), Json(json!({ "user": principal }))))
}

async fn logout(
    State(st): State<AppState>,
    jar: CookieJar,
    Authed(p): Authed,
) -> Result<(CookieJar, StatusCode), ApiError> {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        st.auth.logout(c.value()).await?;
    }
    let (t, id) = p.actor();
    audit(
        &st.pool,
        (t, Some(id)),
        "auth.logout",
        None,
        json!({}),
        "ok",
        None,
    )
    .await;
    Ok((
        jar.remove(Cookie::build(SESSION_COOKIE).path("/")),
        StatusCode::NO_CONTENT,
    ))
}

async fn overview(State(st): State<AppState>, Authed(p): Authed) -> ApiResult {
    require(&p, "inventory:read")?;
    Ok(Json(st.inventory.overview().await?))
}

async fn search(
    State(st): State<AppState>,
    Authed(p): Authed,
    Query(q): Query<SearchParams>,
) -> ApiResult {
    require(&p, "inventory:read")?;
    Ok(Json(st.inventory.search(&q).await?))
}

async fn entity(State(st): State<AppState>, Authed(p): Authed, Path(id): Path<Uuid>) -> ApiResult {
    require(&p, "inventory:read")?;
    st.inventory
        .get(id)
        .await?
        .map(Json)
        .ok_or_else(ApiError::not_found)
}

#[derive(Deserialize)]
struct RelationsQuery {
    #[serde(default)]
    direction: Direction,
    depth: Option<u8>,
    min_basis: Option<String>,
}

async fn relations(
    State(st): State<AppState>,
    Authed(p): Authed,
    Path(id): Path<Uuid>,
    Query(q): Query<RelationsQuery>,
) -> ApiResult {
    require(&p, "inventory:read")?;
    st.inventory
        .relations(
            id,
            q.direction,
            q.depth.unwrap_or(1),
            q.min_basis.as_deref(),
        )
        .await?
        .map(Json)
        .ok_or_else(ApiError::not_found)
}

#[derive(Deserialize)]
struct ChangesQuery {
    change: Option<String>,
    before: Option<i64>,
    limit: Option<i64>,
}

async fn entity_changes(
    State(st): State<AppState>,
    Authed(p): Authed,
    Path(id): Path<Uuid>,
    Query(q): Query<ChangesQuery>,
) -> ApiResult {
    require(&p, "inventory:read")?;
    Ok(Json(
        st.inventory
            .changes(Some(id), q.change.as_deref(), q.before, q.limit)
            .await?,
    ))
}

async fn changes(
    State(st): State<AppState>,
    Authed(p): Authed,
    Query(q): Query<ChangesQuery>,
) -> ApiResult {
    require(&p, "inventory:read")?;
    Ok(Json(
        st.inventory
            .changes(None, q.change.as_deref(), q.before, q.limit)
            .await?,
    ))
}

async fn discovery(State(st): State<AppState>, Authed(p): Authed) -> ApiResult {
    require(&p, "inventory:read")?;
    Ok(Json(st.inventory.discovery_status().await?))
}

async fn list_tokens(State(st): State<AppState>, Authed(p): Authed) -> ApiResult {
    require(&p, "tokens:manage")?;
    Ok(Json(
        json!({ "items": st.auth.list_tokens().await?, "scopes": crate::auth::SCOPES }),
    ))
}

#[derive(Deserialize)]
struct CreateToken {
    name: String,
    scopes: Vec<String>,
    expires_in_days: Option<i64>,
}

async fn create_token(
    State(st): State<AppState>,
    Authed(p): Authed,
    Json(b): Json<CreateToken>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require(&p, "tokens:manage")?;
    let created_by = match &p {
        Principal::User { id, .. } => Some(*id),
        Principal::Token { .. } => None,
    };
    let (id, secret) = st
        .auth
        .create_token(&b.name, &b.scopes, created_by, b.expires_in_days)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    let (t, actor) = p.actor();
    audit(
        &st.pool,
        (t, Some(actor)),
        "tokens.create",
        Some(&id.to_string()),
        json!({ "name": b.name, "scopes": b.scopes }),
        "ok",
        None,
    )
    .await;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({ "id": id, "token": secret, "note": "store this token now; it is not shown again" }),
        ),
    ))
}

async fn revoke_token(
    State(st): State<AppState>,
    Authed(p): Authed,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    require(&p, "tokens:manage")?;
    if !st.auth.revoke_token(id).await? {
        return Err(ApiError::not_found());
    }
    let (t, actor) = p.actor();
    audit(
        &st.pool,
        (t, Some(actor)),
        "tokens.revoke",
        Some(&id.to_string()),
        json!({}),
        "ok",
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct AuditQuery {
    before: Option<i64>,
    limit: Option<i64>,
}

async fn list_audit(
    State(st): State<AppState>,
    Authed(p): Authed,
    Query(q): Query<AuditQuery>,
) -> ApiResult {
    require(&p, "audit:read")?;
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let items: Vec<Value> = crate::retry!(sqlx::query_scalar(
            "SELECT jsonb_build_object('id', id, 'at', at, 'actor_type', actor_type, 'actor_id', actor_id,
                    'action', action, 'target', target, 'detail', detail, 'outcome', outcome, 'duration_ms', duration_ms)
             FROM audit_event WHERE ($1::bigint IS NULL OR id < $1) ORDER BY id DESC LIMIT $2",
        )
        .bind(q.before)
        .bind(limit)
        .fetch_all(&st.pool))?;
    Ok(Json(json!({ "items": items })))
}

async fn mcp_status(Authed(p): Authed) -> ApiResult {
    require(&p, "inventory:read")?;
    Ok(Json(crate::mcp::status()))
}

async fn impact(State(st): State<AppState>, Authed(p): Authed, Path(id): Path<Uuid>) -> ApiResult {
    require(&p, "inventory:read")?;
    st.inventory
        .impact(id)
        .await?
        .map(Json)
        .ok_or_else(ApiError::not_found)
}

#[derive(Deserialize)]
struct GraphQuery {
    namespace: String,
}

async fn graph(
    State(st): State<AppState>,
    Authed(p): Authed,
    Query(q): Query<GraphQuery>,
) -> ApiResult {
    require(&p, "inventory:read")?;
    Ok(Json(st.inventory.graph(&q.namespace).await?))
}

/// Server-Sent Events: one `inventory` event per committed ingest batch. Browsers refetch what
/// they show; the payload carries no inventory data, so no per-event authorization is needed.
async fn events(
    State(st): State<AppState>,
    Authed(p): Authed,
) -> Result<
    axum::response::sse::Sse<
        impl futures::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
    >,
    ApiError,
> {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use tokio::sync::broadcast::error::RecvError;
    require(&p, "inventory:read")?;
    let stream = futures::stream::unfold(st.events.subscribe(), |mut rx| async move {
        let data = match rx.recv().await {
            Ok(v) => v.to_string(),
            // A slow client missed notices; one refetch covers all of them.
            Err(RecvError::Lagged(_)) => "{}".to_string(),
            Err(RecvError::Closed) => return None,
        };
        Some((Ok(Event::default().event("inventory").data(data)), rx))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
