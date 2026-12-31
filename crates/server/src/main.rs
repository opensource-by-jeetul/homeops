use anyhow::Context;
use clap::{Parser, Subcommand};
use homeops_server::{api, auth, db, ingest, mcp};
use std::{net::SocketAddr, time::Duration};

#[derive(Parser)]
#[command(
    name = "homeops",
    version,
    about = "HomeOps infrastructure intelligence platform"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server (API, web UI, MCP endpoint, discovery).
    Serve(ServeArgs),
    /// Apply database migrations and exit.
    Migrate {
        #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
        database_url: String,
    },
    /// Manage API tokens (for MCP clients and automation).
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// MCP utilities.
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
    },
}

#[derive(clap::Args)]
struct ServeArgs {
    #[arg(long, env = "HOMEOPS_LISTEN", default_value = "0.0.0.0:8080")]
    listen: SocketAddr,
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: String,
    /// Name of the Kubernetes provider (one cluster per HomeOps instance for now).
    #[arg(long, env = "HOMEOPS_CLUSTER_NAME", default_value = "default")]
    cluster_name: String,
    /// Disable Kubernetes discovery even if a cluster is reachable.
    #[arg(long, env = "HOMEOPS_DISABLE_KUBERNETES")]
    disable_kubernetes: bool,
    /// Full re-list (reconciliation) interval in minutes.
    #[arg(long, env = "HOMEOPS_RESYNC_MINUTES", default_value_t = 30)]
    resync_minutes: u64,
    /// Set the Secure flag on session cookies. Enable when served over HTTPS.
    #[arg(long, env = "HOMEOPS_COOKIE_SECURE")]
    cookie_secure: bool,
    /// Host headers accepted on /mcp (DNS-rebinding protection), comma-separated.
    /// "*" accepts any host — only do that behind an authenticating proxy or with tokens.
    #[arg(
        long,
        env = "HOMEOPS_MCP_ALLOWED_HOSTS",
        value_delimiter = ',',
        default_value = "localhost,127.0.0.1,::1"
    )]
    mcp_allowed_hosts: Vec<String>,
}

#[derive(Subcommand)]
enum TokenCommand {
    /// Create a token and print it once.
    Create {
        #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
        database_url: String,
        #[arg(long)]
        name: String,
        /// Repeatable. Known: inventory:read, audit:read, tokens:manage.
        #[arg(long = "scope", default_value = "inventory:read")]
        scopes: Vec<String>,
        #[arg(long)]
        expires_in_days: Option<i64>,
    },
}

#[derive(Subcommand)]
enum McpCommand {
    /// Bridge a local stdio MCP client to a HomeOps server's /mcp endpoint.
    Proxy {
        /// e.g. https://homeops.example.com/mcp
        #[arg(long, env = "HOMEOPS_MCP_URL")]
        url: String,
        #[arg(long, env = "HOMEOPS_TOKEN", hide_env_values = true)]
        token: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // Pin the TLS backend: feature unification (e.g. dev-deps) can enable both ring and aws-lc-rs,
    // and rustls then refuses to pick one at runtime.
    // ponytail: ring (kube's default, no C toolchain for arm64 cross-builds); switch to aws-lc-rs
    // for post-quantum key exchange once the release images build it natively.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    // stdout is the MCP channel for `mcp proxy`, so logs always go to stderr.
    let filter = tracing_subscriber::EnvFilter::try_from_env("HOMEOPS_LOG")
        .unwrap_or_else(|_| "info".into());
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    if std::env::var("HOMEOPS_LOG_FORMAT").as_deref() == Ok("json") {
        builder.json().init();
    } else {
        builder.init();
    }

    match cli.command {
        Command::Serve(args) => serve(args).await,
        Command::Migrate { database_url } => {
            let pool = db::connect(&database_url).await?;
            db::MIGRATOR.run(&pool).await?;
            tracing::info!("migrations applied");
            Ok(())
        }
        Command::Token {
            command:
                TokenCommand::Create {
                    database_url,
                    name,
                    scopes,
                    expires_in_days,
                },
        } => {
            let pool = db::connect(&database_url).await?;
            db::MIGRATOR.run(&pool).await?;
            let auth = auth::Auth::new(pool.clone()).await?;
            let (id, secret) = auth
                .create_token(&name, &scopes, None, expires_in_days)
                .await?;
            auth::audit(
                &pool,
                ("system", Some("cli".into())),
                "tokens.create",
                Some(&id.to_string()),
                serde_json::json!({ "name": name, "scopes": scopes }),
                "ok",
                None,
            )
            .await;
            eprintln!(
                "Created token {id} ({}). It is shown only once:",
                scopes.join(", ")
            );
            println!("{secret}");
            Ok(())
        }
        Command::Mcp {
            command: McpCommand::Proxy { url, token },
        } => mcp::proxy(url, token).await,
    }
}

async fn serve(args: ServeArgs) -> anyhow::Result<()> {
    let pool = db::connect(&args.database_url)
        .await
        .context("connecting to PostgreSQL")?;
    db::MIGRATOR
        .run(&pool)
        .await
        .context("running migrations")?;
    let auth = auth::Auth::new(pool.clone()).await?;

    let setup_token = if auth.user_count().await? == 0 {
        let t = auth::new_secret("");
        tracing::warn!(
            "No users exist. Open the web UI and complete setup with this one-time token: {t}"
        );
        Some(t)
    } else {
        None
    };

    let state = api::AppState::new(pool.clone(), auth, setup_token, args.cookie_secure);

    if args.disable_kubernetes {
        tracing::info!("kubernetes discovery disabled");
    } else {
        match homeops_provider_k8s::kube::Client::try_default().await {
            Ok(client) => {
                let provider_id =
                    ingest::ensure_provider(&pool, "kubernetes", &args.cluster_name).await?;
                let (tx, rx) = tokio::sync::mpsc::channel(2048);
                tokio::spawn(ingest::run(
                    pool.clone(),
                    provider_id,
                    rx,
                    state.events.clone(),
                ));
                tokio::spawn(homeops_provider_k8s::run(
                    client,
                    tx,
                    Duration::from_secs(args.resync_minutes.max(1) * 60),
                ));
                tracing::info!(cluster = %args.cluster_name, "kubernetes discovery started");
            }
            Err(e) => {
                tracing::warn!(error = %e, "no Kubernetes configuration found; kubernetes discovery disabled")
            }
        }
    }

    let mcp_hosts: Vec<String> = if args.mcp_allowed_hosts.iter().any(|h| h == "*") {
        vec![]
    } else {
        args.mcp_allowed_hosts
    };
    let app = homeops_server::app(state, mcp_hosts);

    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    tracing::info!(addr = %args.listen, "homeops listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("shutting down");
}
