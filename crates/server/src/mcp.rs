//! MCP server on `/mcp` (Streamable HTTP, stateless) plus a stdio⇄HTTP proxy.
//! Tools call the same `Inventory` service as REST, so there is one source of truth.
//! Every call is authenticated (bearer API token), scope-checked, rate-limited and audited.

use crate::api::{AppState, bearer};
use crate::auth::{Principal, audit};
use crate::inventory::{Direction, Inventory, SearchParams};
use axum::{
    Router,
    extract::{Request, State},
    http::{StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use governor::{DefaultKeyedRateLimiter, Quota};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    handler::server::{tool::Extension, wrapper::Parameters},
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_handler, tool_router,
    transport::{
        StreamableHttpClientTransport,
        streamable_http_client::StreamableHttpClientTransportConfig,
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
        },
    },
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{num::NonZeroU32, sync::Arc, time::Instant};
use uuid::Uuid;

const READ_SCOPE: &str = "inventory:read";
const CALLS_PER_MINUTE: u32 = 120;

const INSTRUCTIONS: &str = "HomeOps exposes a continuously reconciled inventory of discovered infrastructure. \
Every relationship has a `basis`: confirmed (declared and observed agree) > declared (an API field names the target) > \
observed (seen at runtime) > inferred (configuration suggests it). Present inferred relationships as possibilities, \
never as facts, and cite evidence. Entities with `stale: true` show last-known state while their provider is \
disconnected. A relationship whose `to.resolved` is false points at something HomeOps cannot see (e.g. Secrets, \
which HomeOps deliberately never reads).";

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourceId {
    /// Entity id from search_resources or get_infrastructure_overview.
    pub id: Uuid,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ChangesParams {
    /// Comma list of change types: created, updated, recreated, deleted, restored. Default all.
    pub change: Option<String>,
    /// Cursor from a previous call's `next_cursor`.
    pub before: Option<i64>,
    /// 1–200, default 50.
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MinBasis {
    Inferred,
    Observed,
    Declared,
    Confirmed,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RelationshipParams {
    pub entity_id: Uuid,
    /// out = what this entity points to, in = what points to it. Default both.
    pub direction: Option<Direction>,
    /// Hops to traverse, 1–3 (default 1). Capped at 500 edges.
    pub depth: Option<u8>,
    /// Drop edges weaker than this basis (traversal also stops there).
    pub min_basis: Option<MinBasis>,
}

#[derive(Clone)]
pub struct HomeOpsMcp {
    inventory: Inventory,
    pool: PgPool,
}

fn not_found() -> CallToolResult {
    CallToolResult::structured_error(json!({ "error": "not_found" }))
}

impl HomeOpsMcp {
    /// Scope check + audit + error mapping around one tool invocation.
    async fn guarded(
        &self,
        parts: &Parts,
        tool: &str,
        args: Value,
        fut: impl Future<Output = Result<Option<Value>, sqlx::Error>>,
    ) -> Result<CallToolResult, ErrorData> {
        let Some(p) = parts.extensions.get::<Principal>() else {
            return Err(ErrorData::invalid_request("unauthenticated", None));
        };
        let (actor_type, actor) = p.actor();
        let action = format!("mcp.{tool}");
        if !p.has_scope(READ_SCOPE) {
            audit(
                &self.pool,
                (actor_type, Some(actor)),
                &action,
                None,
                json!({ "args": args }),
                "denied",
                None,
            )
            .await;
            return Ok(CallToolResult::structured_error(
                json!({ "error": "forbidden", "required_scope": READ_SCOPE }),
            ));
        }
        let started = Instant::now();
        let res = fut.await;
        let ms = i32::try_from(started.elapsed().as_millis()).ok();
        let (outcome, result) = match res {
            Ok(Some(mut v)) => {
                if let Some(o) = v.as_object_mut() {
                    o.insert("as_of".into(), json!(chrono::Utc::now()));
                }
                ("ok", Ok(CallToolResult::structured(v)))
            }
            Ok(None) => ("ok", Ok(not_found())),
            Err(e) => {
                tracing::error!(error = %e, tool, "mcp tool failed");
                (
                    "error",
                    Err(ErrorData::internal_error("internal error", None)),
                )
            }
        };
        audit(
            &self.pool,
            (actor_type, Some(actor)),
            &action,
            None,
            json!({ "args": args }),
            outcome,
            ms,
        )
        .await;
        result
    }
}

#[tool_router]
impl HomeOpsMcp {
    pub fn new(inventory: Inventory, pool: PgPool) -> Self {
        Self { inventory, pool }
    }

    #[tool(
        description = "Summary of discovered infrastructure: providers and their connectivity, entity counts by kind and health, recent change count, and entities needing attention (critical/warning)."
    )]
    async fn get_infrastructure_overview(
        &self,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        self.guarded(&parts, "get_infrastructure_overview", json!({}), async {
            self.inventory.overview().await.map(Some)
        })
        .await
    }

    #[tool(
        description = "Search discovered resources by kind (e.g. Pod, apps/Deployment, networking.k8s.io/Ingress), namespace, name substring, health or label (key=value). Cursor-paginated."
    )]
    async fn search_resources(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(p): Parameters<SearchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let args = json!({ "kind": p.kind, "namespace": p.namespace, "q": p.q, "health": p.health, "label": p.label, "limit": p.limit });
        self.guarded(&parts, "search_resources", args, async {
            self.inventory.search(&p).await.map(Some)
        })
        .await
    }

    #[tool(
        description = "Full details of one resource (attributes, labels, health, staleness) plus its 10 most recent recorded changes."
    )]
    async fn get_resource_details(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(p): Parameters<ResourceId>,
    ) -> Result<CallToolResult, ErrorData> {
        self.guarded(
            &parts,
            "get_resource_details",
            json!({ "id": p.id }),
            async {
                let Some(entity) = self.inventory.get(p.id).await? else {
                    return Ok(None);
                };
                let changes = self
                    .inventory
                    .changes(Some(p.id), None, None, Some(10))
                    .await?;
                Ok(Some(
                    json!({ "entity": entity, "recent_changes": changes["items"] }),
                ))
            },
        )
        .await
    }

    #[tool(
        description = "Relationships of a resource with their basis (confirmed/declared/observed/inferred) and the evidence behind each. Use depth 2–3 to follow chains like Ingress → Service → Pod → Node."
    )]
    async fn get_resource_relationships(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(p): Parameters<RelationshipParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let min = p.min_basis.map(|b| match b {
            MinBasis::Inferred => "inferred",
            MinBasis::Observed => "observed",
            MinBasis::Declared => "declared",
            MinBasis::Confirmed => "confirmed",
        });
        let args = json!({ "entity_id": p.entity_id, "direction": p.direction, "depth": p.depth, "min_basis": min });
        self.guarded(&parts, "get_resource_relationships", args, async {
            self.inventory
                .relations(
                    p.entity_id,
                    p.direction.unwrap_or_default(),
                    p.depth.unwrap_or(1),
                    min,
                )
                .await
        })
        .await
    }

    #[tool(
        description = "Impact analysis: which resources may be affected if this one fails, following dependencies transitively (e.g. Node → Pods → ReplicaSet → Deployment, Pods → Service → Ingress). Each affected resource lists the relationship it depends through, its basis, its depth, and `alternatives`: how many other targets of the same relationship remain unaffected (alternatives > 0 means likely degraded rather than down). Inferred relationships are ignored."
    )]
    async fn analyze_impact(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(p): Parameters<ResourceId>,
    ) -> Result<CallToolResult, ErrorData> {
        self.guarded(&parts, "analyze_impact", json!({ "id": p.id }), async {
            self.inventory.impact(p.id).await
        })
        .await
    }

    #[tool(
        description = "Recent infrastructure changes across all resources, newest first: creations, deletions, recreations (new UID for the same logical resource), restores and tracked-field updates (image, replicas, ports, …) with a before/after diff. Cursor-paginated."
    )]
    async fn get_recent_infrastructure_changes(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(p): Parameters<ChangesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let args = json!({ "change": p.change, "before": p.before, "limit": p.limit });
        self.guarded(&parts, "get_recent_infrastructure_changes", args, async {
            self.inventory
                .changes(None, p.change.as_deref(), p.before, p.limit)
                .await
                .map(Some)
        })
        .await
    }

    #[tool(
        description = "Discovery health: provider connectivity and last error, per-kind sync state (synced/forbidden/error) and inventory counts. Use it to judge whether inventory is complete and fresh."
    )]
    async fn get_discovery_status(
        &self,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        self.guarded(&parts, "get_discovery_status", json!({}), async {
            self.inventory.discovery_status().await.map(Some)
        })
        .await
    }
}

#[tool_handler]
impl ServerHandler for HomeOpsMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("homeops", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// Tool catalogue for `GET /api/v1/mcp/status`.
pub fn status() -> Value {
    let tools: Vec<Value> = HomeOpsMcp::tool_router()
        .list_all()
        .into_iter()
        .map(|t| json!({ "name": t.name, "description": t.description, "required_scope": READ_SCOPE }))
        .collect();
    json!({ "endpoint": "/mcp", "transport": "streamable-http", "auth": "bearer API token", "tools": tools })
}

#[derive(Clone)]
struct McpAuth {
    app: AppState,
    limiter: Arc<DefaultKeyedRateLimiter<Uuid>>,
}

/// Bearer API tokens only: browser sessions are deliberately not accepted on /mcp.
async fn authenticate(State(st): State<McpAuth>, mut req: Request, next: Next) -> Response {
    let unauthorized = || {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer realm=\"homeops\"")],
            "authentication required",
        )
            .into_response()
    };
    let Some(secret) = bearer(req.headers()) else {
        return unauthorized();
    };
    match st.app.auth.token_principal(secret).await {
        Ok(Some(p)) => {
            if let Principal::Token { id, .. } = &p
                && st.limiter.check_key(id).is_err()
            {
                return (StatusCode::TOO_MANY_REQUESTS, "rate limit exceeded").into_response();
            }
            req.extensions_mut().insert(p);
            next.run(req).await
        }
        Ok(None) => {
            tracing::warn!("mcp request with invalid, expired or revoked token");
            unauthorized()
        }
        Err(e) => {
            tracing::error!(error = %e, "mcp auth lookup failed");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

/// `allowed_hosts` guards against DNS rebinding; empty = allow any Host header.
pub fn router(app: AppState, allowed_hosts: Vec<String>) -> Router {
    let (inventory, pool) = (app.inventory.clone(), app.pool.clone());
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_allowed_hosts(allowed_hosts);
    let service = StreamableHttpService::new(
        move || Ok(HomeOpsMcp::new(inventory.clone(), pool.clone())),
        LocalSessionManager::default().into(),
        config,
    );
    let quota = Quota::per_minute(NonZeroU32::new(CALLS_PER_MINUTE).expect("non-zero"));
    let auth = McpAuth {
        app,
        limiter: Arc::new(DefaultKeyedRateLimiter::keyed(quota)),
    };
    Router::new()
        .route_service("/mcp", service)
        .layer(middleware::from_fn_with_state(auth, authenticate))
}

/// stdio ⇄ Streamable HTTP bridge for local MCP clients. Forwards tools only; tool logic
/// stays on the server.
#[derive(Clone)]
struct Proxy {
    upstream: rmcp::Peer<rmcp::RoleClient>,
    info: ServerConfig,
}

impl ServerHandler for Proxy {
    fn get_info(&self) -> ServerConfig {
        self.info.clone()
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.upstream
            .list_tools(request)
            .await
            .map_err(|e| ErrorData::internal_error(format!("upstream: {e}"), None))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.upstream
            .call_tool(request)
            .await
            .map(Into::into)
            .map_err(|e| ErrorData::internal_error(format!("upstream: {e}"), None))
    }
}

pub async fn proxy(url: String, token: String) -> anyhow::Result<()> {
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(url).auth_header(token),
    );
    let client = rmcp::model::ClientConfig::default()
        .serve(transport)
        .await?;
    let info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
        .with_server_info(Implementation::new(
            "homeops-proxy",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(INSTRUCTIONS);
    let proxy = Proxy {
        upstream: client.peer().clone(),
        info,
    };
    proxy
        .serve(rmcp::transport::stdio())
        .await?
        .waiting()
        .await?;
    Ok(())
}
