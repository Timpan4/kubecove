use kubecove_server::{
    AppState,
    config::{Config, HELP},
    files::write_startup_token,
    mcp::McpServer,
    metrics,
    observe::{self, AuthMode},
    router,
    security::{NetworkPolicy, random_token},
    sessions::Sessions,
};
use std::{io, net::SocketAddr, process::ExitCode, sync::Arc};
use tokio_util::sync::CancellationToken;

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            observe::server_failed(&error);
            ExitCode::FAILURE
        }
    }
}

fn start() -> io::Result<()> {
    // The runtime below starts the worker threads.
    kubecove_lib::commands::map_large_allocations();
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    if let Some(value) = std::env::var_os("KUBECOVE_SERVER_WORKER_THREADS") {
        let threads = value
            .to_str()
            .and_then(|value| value.parse::<std::num::NonZeroUsize>().ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "KUBECOVE_SERVER_WORKER_THREADS must be a positive integer",
                )
            })?;
        runtime.worker_threads(threads.get());
    }
    runtime.enable_all().build()?.block_on(run())
}

async fn run() -> io::Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let mut config = Config::parse(args).map_err(io::Error::other)?;
    tracing::subscriber::set_global_default(observe::subscriber(
        config.log_format,
        observe::filter_from_env().map_err(io::Error::other)?,
        io::stderr,
    ))
    .map_err(io::Error::other)?;
    let oidc = match config.oidc.take() {
        Some(oidc) => Some(Arc::new(
            kubecove_server::oidc::Oidc::discover(
                oidc,
                config
                    .public_origin
                    .as_deref()
                    .expect("validated OIDC origin"),
            )
            .await
            .map_err(io::Error::other)?,
        )),
        None => None,
    };
    if let Some(oidc) = oidc.as_ref().filter(|oidc| oidc.forwards_credentials()) {
        kubecove_lib::commands::enable_forwarded_bearer();
        let oidc = Arc::clone(oidc);
        tokio::spawn(async move { oidc.refresh_forever().await });
    }
    let login_mode = if oidc.is_some() {
        "OIDC"
    } else {
        "Cloudflare Access"
    };
    let auth_mode = if oidc.is_some() {
        AuthMode::Oidc
    } else if config.access.is_some() {
        AuthMode::CloudflareAccess
    } else {
        AuthMode::Token
    };
    let token = if config.access.is_some() || oidc.is_some() {
        String::new()
    } else {
        let token = random_token()?;
        write_startup_token(&config.data_dir, &token)?;
        token
    };
    let access = config.access.take().map(Arc::new);
    kubecove_lib::commands::init_kubeconfig_settings_path(config.data_dir.clone());
    let credential_store =
        kubecove_lib::commands::initialize_server_credential_store(config.data_dir.clone())
            .map_err(io::Error::other)?
            .kind;
    kubecove_server::security::install_tls_provider();
    let sessions = Arc::new(Sessions::new(config.grace, auth_mode));
    let mcp_shutdown = CancellationToken::new();
    if let Some(address) = config.metrics_listen {
        let listener = tokio::net::TcpListener::bind(address).await?;
        observe::metrics_listening(listener.local_addr()?);
        let router = metrics::router(Arc::clone(&sessions));
        tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, router).await {
                observe::metrics_listener_failed(&error);
            }
        });
    }
    if let Some(path) = &config.socket {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let listener = tokio::net::UnixListener::bind(path)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
            let address = SocketAddr::from(([127, 0, 0, 1], 0));
            let policy = config.policy(address);
            let origin = config.public_origin.as_deref().ok_or_else(|| {
                io::Error::other(
                    "--socket requires --public-origin for the browser's forwarded TCP origin",
                )
            })?;
            let mcp = mcp_server(&config, &policy, origin, mcp_shutdown.clone())?;
            if !config.quiet {
                print_login(origin, &token, config.print_token, login_mode);
            }
            let state = Arc::new(AppState {
                token,
                policy,
                sessions: Arc::clone(&sessions),
                credential_store,
                access,
                oidc,
                mcp,
            });
            observe::server_started(auth_mode, "unix");
            axum::serve(listener, router(state))
                .with_graceful_shutdown(shutdown(Arc::clone(&sessions), mcp_shutdown))
                .await?;
            sessions.shutdown().await;
            std::fs::remove_file(path)?;
        }
        #[cfg(not(unix))]
        return Err(io::Error::other("Unix socket unsupported"));
    } else {
        let listener = std::net::TcpListener::bind(config.listen)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let policy = config.policy(address);
        let origin = config
            .public_origin
            .clone()
            .unwrap_or_else(|| policy.origins[0].clone());
        let mcp = mcp_server(&config, &policy, &origin, mcp_shutdown.clone())?;
        if !config.quiet {
            print_login(&origin, &token, config.print_token, login_mode);
        }
        let state = Arc::new(AppState {
            token,
            policy,
            sessions: Arc::clone(&sessions),
            credential_store,
            access,
            oidc,
            mcp,
        });
        if let (Some(cert), Some(key)) = (&config.tls_cert, &config.tls_key) {
            let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key).await?;
            let server = axum_server::from_tcp_rustls(listener, tls)?;
            let handle = axum_server::Handle::new();
            let stopping = handle.clone();
            let stopping_sessions = Arc::clone(&sessions);
            tokio::spawn(async move {
                shutdown(stopping_sessions, mcp_shutdown).await;
                stopping.shutdown();
            });
            observe::server_started(auth_mode, "tls");
            server
                .handle(handle)
                .serve(router(state).into_make_service())
                .await?;
        } else {
            let listener = tokio::net::TcpListener::from_std(listener)?;
            observe::server_started(auth_mode, "tcp");
            axum::serve(listener, router(state))
                .with_graceful_shutdown(shutdown(Arc::clone(&sessions), mcp_shutdown))
                .await?;
        }
        sessions.shutdown().await;
    }
    Ok(())
}

/// Builds `/mcp` when `--mcp` is set and prints where agents connect. The token stays in
/// its file; only the path is printed (ADR 0028).
fn mcp_server(
    config: &Config,
    policy: &NetworkPolicy,
    origin: &str,
    shutdown: CancellationToken,
) -> io::Result<Option<McpServer>> {
    if !config.mcp {
        return Ok(None);
    }
    let server = McpServer::new(&config.data_dir, policy.origins.clone(), shutdown)?;
    if !config.quiet {
        println!(
            "KubeCove MCP: {origin}/mcp (bearer token in {})",
            config
                .data_dir
                .join(kubecove_mcp::TOKEN_FILE_NAME)
                .display()
        );
    }
    Ok(Some(server))
}

fn print_login(origin: &str, token: &str, print_token: bool, login_mode: &str) {
    if token.is_empty() {
        println!("KubeCove login: {origin}/ ({login_mode})");
        return;
    }
    println!("KubeCove login: {origin}/#token={token}");
    if print_token {
        println!("{token}");
    }
}

async fn shutdown(sessions: Arc<Sessions>, mcp: CancellationToken) {
    #[cfg(unix)]
    {
        let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
        match terminate {
            Ok(mut terminate) => tokio::select! {
                _ = tokio::signal::ctrl_c() => {},
                _ = terminate.recv() => {},
            },
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    mcp.cancel();
    sessions.shutdown().await;
}
