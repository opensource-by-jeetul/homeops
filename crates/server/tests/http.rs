//! End-to-end tests of the real HTTP application (REST + MCP) on a random port against a
//! fresh Postgres database per test. Requires DATABASE_URL.

use homeops_domain::{Health, IngestEvent, ObservedEntity};
use homeops_server::{api::AppState, auth::Auth, ingest};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use sqlx::PgPool;

const SETUP: &str = "setup-secret";

struct App {
    base: String,
    pool: PgPool,
    auth: Auth,
    events: tokio::sync::broadcast::Sender<Value>,
}

async fn start(pool: PgPool) -> App {
    let auth = Auth::new(pool.clone()).await.unwrap();
    let state = AppState::new(pool.clone(), auth.clone(), Some(SETUP.into()), false);
    let events = state.events.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(
        axum::serve(
            listener,
            homeops_server::app(state, vec!["127.0.0.1".into()]),
        )
        .into_future(),
    );

    let p = ingest::ensure_provider(&pool, "kubernetes", "test")
        .await
        .unwrap();
    let pod = ObservedEntity {
        kind: "Pod".into(),
        natural_key: "Pod/shop/api-1".into(),
        name: "api-1".into(),
        namespace: Some("shop".into()),
        incarnation: Some("u1".into()),
        labels: Default::default(),
        attributes: json!({ "phase": "Running" }),
        tracked: json!({}),
        health: Health::Ok,
        evidence: vec![],
    };
    ingest::apply_batch(
        &pool,
        p,
        &[IngestEvent::Connected(true, None), IngestEvent::Upsert(pod)],
    )
    .await
    .unwrap();
    App {
        base: format!("http://{addr}"),
        pool,
        auth,
        events,
    }
}

async fn token(app: &App, scopes: &[&str]) -> String {
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    app.auth
        .create_token("test", &scopes, None, None)
        .await
        .unwrap()
        .1
}

async fn mcp_client(
    app: &App,
    token: &str,
) -> rmcp::service::RunningService<rmcp::RoleClient, ClientConfig> {
    let cfg = StreamableHttpClientTransportConfig::with_uri(format!("{}/mcp", app.base))
        .auth_header(token.to_string());
    ClientConfig::default()
        .serve(StreamableHttpClientTransport::from_config(cfg))
        .await
        .expect("mcp connect")
}

async fn audit_rows(pool: &PgPool, action: &str) -> Vec<(String, String)> {
    sqlx::query_as("SELECT actor_type, outcome FROM audit_event WHERE action = $1 ORDER BY id")
        .bind(action)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn mcp_rejects_missing_and_invalid_tokens(pool: PgPool) {
    let app = start(pool).await;
    let http = reqwest::Client::new();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });

    let r = http
        .post(format!("{}/mcp", app.base))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert!(r.headers().contains_key("www-authenticate"));

    let r = http
        .post(format!("{}/mcp", app.base))
        .bearer_auth("hop_not-a-real-token")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);

    let revoked = token(&app, &["inventory:read"]).await;
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM api_token")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    app.auth.revoke_token(id).await.unwrap();
    let r = http
        .post(format!("{}/mcp", app.base))
        .bearer_auth(revoked)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn mcp_tools_work_with_read_scope_and_every_call_is_audited(pool: PgPool) {
    let app = start(pool).await;
    let t = token(&app, &["inventory:read"]).await;
    let client = mcp_client(&app, &t).await;

    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "analyze_impact",
            "get_discovery_status",
            "get_infrastructure_overview",
            "get_recent_infrastructure_changes",
            "get_resource_details",
            "get_resource_relationships",
            "search_resources"
        ]
    );

    let args = json!({ "kind": "Pod", "namespace": "shop" })
        .as_object()
        .cloned();
    let res = client
        .call_tool(CallToolRequestParams::new("search_resources").with_arguments(args.unwrap()))
        .await
        .unwrap();
    assert_ne!(res.is_error, Some(true));
    let v: Value = res.structured_content.unwrap();
    assert_eq!(v["items"][0]["name"], "api-1");
    assert!(v["as_of"].is_string());

    let id = v["items"][0]["id"].clone();
    let res = client
        .call_tool(
            CallToolRequestParams::new("analyze_impact")
                .with_arguments(json!({ "id": id }).as_object().cloned().unwrap()),
        )
        .await
        .unwrap();
    let impact: Value = res.structured_content.unwrap();
    assert_eq!(
        impact["affected"],
        json!([]),
        "nothing depends on a lone pod"
    );
    assert_eq!(audit_rows(&app.pool, "mcp.analyze_impact").await.len(), 1);

    let res = client
        .call_tool(
            CallToolRequestParams::new("get_recent_infrastructure_changes").with_arguments(
                json!({ "change": "created", "limit": 5 })
                    .as_object()
                    .cloned()
                    .unwrap(),
            ),
        )
        .await
        .unwrap();
    let changes: Value = res.structured_content.unwrap();
    let items = changes["items"].as_array().unwrap();
    assert!(!items.is_empty());
    assert!(items.iter().all(|c| c["change"] == "created"));

    let res = client
        .call_tool(
            CallToolRequestParams::new("get_resource_details")
                .with_arguments(json!({ "id": id }).as_object().cloned().unwrap()),
        )
        .await
        .unwrap();
    assert_eq!(
        res.structured_content.unwrap()["entity"]["attributes"]["phase"],
        "Running"
    );

    let res = client
        .call_tool(CallToolRequestParams::new("get_infrastructure_overview"))
        .await
        .unwrap();
    assert_eq!(res.structured_content.unwrap()["entities"], 1);

    assert_eq!(
        audit_rows(&app.pool, "mcp.search_resources").await,
        [("token".into(), "ok".into())]
    );
    assert_eq!(
        audit_rows(&app.pool, "mcp.get_infrastructure_overview")
            .await
            .len(),
        1
    );
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn mcp_denies_tool_without_scope_and_audits_the_denial(pool: PgPool) {
    let app = start(pool).await;
    let t = token(&app, &["audit:read"]).await;
    let client = mcp_client(&app, &t).await;
    let res = client
        .call_tool(CallToolRequestParams::new("get_infrastructure_overview"))
        .await
        .unwrap();
    assert_eq!(res.is_error, Some(true));
    assert_eq!(
        res.structured_content.unwrap()["required_scope"],
        "inventory:read"
    );
    assert_eq!(
        audit_rows(&app.pool, "mcp.get_infrastructure_overview").await,
        [("token".into(), "denied".into())]
    );
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn mcp_rejects_unlisted_host_header(pool: PgPool) {
    let app = start(pool).await;
    let t = token(&app, &["inventory:read"]).await;
    let r = reqwest::Client::new()
        .post(format!("{}/mcp", app.base))
        .bearer_auth(t)
        .header("host", "evil.example.com")
        .header("accept", "application/json, text/event-stream")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_client_error(), "got {}", r.status());
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn setup_login_session_csrf_and_bearer_flow(pool: PgPool) {
    let app = start(pool).await;
    let http = reqwest::Client::builder()
        .cookie_store(true)
        .build()
        .unwrap();
    let url = |p: &str| format!("{}{p}", app.base);

    let state: Value = http
        .get(url("/api/v1/auth/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["setup_required"], true);

    // Unauthenticated read is refused.
    assert_eq!(
        http.get(url("/api/v1/overview"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );

    let bad = http
        .post(url("/api/v1/auth/setup"))
        .json(
            &json!({ "token": "wrong", "username": "admin", "password": "correct horse battery" }),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 403);
    assert_eq!(bad.headers()["content-type"], "application/problem+json");

    let ok = http
        .post(url("/api/v1/auth/setup"))
        .json(&json!({ "token": SETUP, "username": "admin", "password": "correct horse battery" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), 200);
    let cookie = ok.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );

    // Setup is one-shot.
    let again = http
        .post(url("/api/v1/auth/setup"))
        .json(&json!({ "token": SETUP, "username": "x", "password": "correct horse battery" }))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 409);

    // Session cookie can read.
    let ov: Value = http
        .get(url("/api/v1/overview"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov["entities"], 1);

    // Cookie-authenticated mutation without the CSRF header is refused…
    let body = json!({ "name": "claude", "scopes": ["inventory:read"] });
    assert_eq!(
        http.post(url("/api/v1/tokens"))
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    // …and accepted with it.
    let created: Value = http
        .post(url("/api/v1/tokens"))
        .header("x-homeops-csrf", "1")
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let secret = created["token"].as_str().unwrap().to_string();
    assert!(secret.starts_with("hop_"));

    // The token works as a bearer credential on its own (no cookie).
    let plain = reqwest::Client::new();
    let r = plain
        .get(url("/api/v1/entities?kind=Pod"))
        .bearer_auth(&secret)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // …but cannot manage tokens without that scope.
    assert_eq!(
        plain
            .get(url("/api/v1/tokens"))
            .bearer_auth(&secret)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    // Token listing never exposes secrets or hashes.
    let list = http
        .get(url("/api/v1/tokens"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!list.contains(&secret) && !list.contains("token_hash"));

    let audit: Value = http
        .get(url("/api/v1/audit"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let actions: Vec<&str> = audit["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap())
        .collect();
    assert!(
        actions.contains(&"tokens.create") && actions.contains(&"auth.setup"),
        "{actions:?}"
    );
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn responses_carry_security_headers(pool: PgPool) {
    let app = start(pool).await;
    let r = reqwest::get(format!("{}/api/v1/health", app.base))
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    assert_eq!(r.headers()["x-frame-options"], "DENY");
    assert!(
        r.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn unknown_api_and_asset_paths_404_instead_of_spa_fallback(pool: PgPool) {
    let app = start(pool).await;
    for path in ["/api/v1/nope", "/assets/index-stale.js"] {
        let r = reqwest::get(format!("{}{path}", app.base)).await.unwrap();
        assert_eq!(r.status(), 404, "{path}");
    }
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn events_stream_requires_auth_and_delivers_ingest_notices(pool: PgPool) {
    let app = start(pool).await;
    let url = format!("{}/api/v1/events", app.base);
    assert_eq!(reqwest::get(&url).await.unwrap().status(), 401);

    let t = token(&app, &["inventory:read"]).await;
    let mut r = reqwest::Client::new()
        .get(&url)
        .bearer_auth(&t)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/event-stream");

    app.events.send(json!({ "events": 3 })).unwrap();
    let mut seen = String::new();
    let read = async {
        while !seen.contains("event: inventory") {
            seen.push_str(&String::from_utf8_lossy(&r.chunk().await.unwrap().unwrap()));
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), read)
        .await
        .expect("event within 5s");
    assert!(seen.contains(r#"data: {"events":3}"#), "{seen}");
}

#[sqlx::test(migrator = "homeops_server::db::MIGRATOR")]
async fn graph_and_impact_endpoints_need_read_scope(pool: PgPool) {
    let app = start(pool).await;
    let http = reqwest::Client::new();
    let audit_only = token(&app, &["audit:read"]).await;
    let read = token(&app, &["inventory:read"]).await;
    let g = format!("{}/api/v1/graph?namespace=shop", app.base);
    assert_eq!(
        http.get(&g)
            .bearer_auth(&audit_only)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let body: Value = http
        .get(&g)
        .bearer_auth(&read)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["relations"], json!([]));
    let missing = format!("{}/api/v1/entities/{}/impact", app.base, uuid::Uuid::nil());
    assert_eq!(
        http.get(&missing)
            .bearer_auth(&read)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}
