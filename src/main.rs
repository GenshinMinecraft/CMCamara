use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use cmcamara::config::{
    AuthConfig, Config, ConfigStore, UpstreamConfig, create_config_file, generate_secret,
    replace_config_file,
};
use cmcamara::secret::SecretString;
use cmcamara::state::AppState;
use cmcamara::web;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

#[derive(Debug, Parser)]
#[command(
    name = "cmcamara",
    version,
    about = "Local Rust proxy and management server for CM/YDKJ cameras"
)]
struct Cli {
    #[arg(long, default_value = "config.toml")]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start the authenticated web console and streaming proxy.
    Serve,
    /// Validate the configuration file without contacting upstream services.
    CheckConfig,
    /// Create a fresh config file with random local passwords/tokens.
    InitConfig {
        #[arg(long)]
        force: bool,
    },
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("错误：{error:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let filter = match std::env::var("RUST_LOG") {
        Ok(value) if !value.trim().is_empty() => {
            format!("{value},rtflow=off,rtflow_rtmp=off,rtflow_rtsp=off,rtflow_rtsp_server=off")
        }
        _ => "cmcamara=info,rtflow=off,rtflow_rtmp=off,rtflow_rtsp=off,rtflow_rtsp_server=off"
            .to_owned(),
    };
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_target(false)
        .init();

    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::CheckConfig => {
            let store = ConfigStore::load(&cli.config)
                .await
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            let config = store.snapshot().await;
            println!(
                "配置有效：{} 个账号，{} 个摄像头覆盖项，监听 {}",
                config.accounts.len(),
                config.cameras.len(),
                config.server.bind
            );
        }
        Command::InitConfig { force } => {
            initialize_config(&cli.config, force).await?;
        }
        Command::Serve => {
            serve(cli.config).await?;
        }
    }
    Ok(())
}

async fn initialize_config(path: &Path, force: bool) -> Result<()> {
    if path.exists() && !force {
        anyhow::bail!("配置文件已存在；如需覆盖请传入 --force");
    }
    let password = generate_secret(16).expose().to_owned();
    let admin_token = generate_secret(24).expose().to_owned();
    let media_token = generate_secret(24).expose().to_owned();
    let config = Config {
        version: 1,
        server: Default::default(),
        auth: AuthConfig {
            password: SecretString::new(password.clone()),
            admin_token: SecretString::new(admin_token.clone()),
            media_token: SecretString::new(media_token.clone()),
        },
        upstream: UpstreamConfig::default(),
        gateway: Default::default(),
        accounts: Vec::new(),
        cameras: Vec::new(),
    };
    config
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let serialized = toml::to_string_pretty(&config)?;
    if force {
        replace_config_file(path, &serialized)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    } else {
        create_config_file(path, &serialized)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    }
    println!("已创建 {}", path.display());
    println!("网页登录密码：{password}");
    println!("管理 API Token：{admin_token}");
    println!("媒体只读 Token：{media_token}");
    println!("请妥善保存；这些值只保存在配置文件中，不再写入任何运行时文件。");
    Ok(())
}

async fn serve(path: PathBuf) -> Result<()> {
    let store = ConfigStore::load(&path)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let state = AppState::new(store)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let config = state.config().await;
    let bind: SocketAddr = config
        .server
        .bind
        .parse()
        .context("server.bind 不是有效的 IP:端口")?;
    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("无法监听 {bind}"))?;
    let local_addr = listener.local_addr()?;
    let app = web::router(state.clone());
    let shutdown = CancellationToken::new();
    let server_shutdown = shutdown.clone();
    let mut server_task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(server_shutdown.cancelled_owned())
            .await
    });

    if config.server.allow_remote && !bind.ip().is_loopback() {
        tracing::warn!(
            bind = %local_addr,
            "CMCamara is listening beyond loopback; protect it with a strong password, tokens, and a trusted network or TLS proxy"
        );
    }
    println!("CMCamara 控制台：http://{local_addr}");
    if local_addr.ip().is_unspecified() {
        println!("本机访问请使用 http://127.0.0.1:{}/", local_addr.port());
    }

    let refresh_state = state.clone();
    tokio::spawn(async move {
        refresh_state.spawn_initial_refreshes().await;
    });

    let mut server_finished = false;
    let mut exit_error = None;
    tokio::select! {
        result = &mut server_task => {
            server_finished = true;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    error!(error = %error, "HTTP server stopped unexpectedly");
                    exit_error = Some(error.into());
                }
                Err(error) => {
                    error!(error = %error, "HTTP server task failed");
                    exit_error = Some(error.into());
                }
            }
        }
        _ = shutdown_signal() => {
            info!("Shutdown requested");
        }
    }

    state.begin_shutdown();
    shutdown.cancel();
    state.shutdown().await;
    if !server_finished {
        match tokio::time::timeout(Duration::from_secs(5), &mut server_task).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => error!(error = %error, "Server shutdown error"),
            Ok(Err(error)) => error!(error = %error, "Server task join error"),
            Err(_) => {
                server_task.abort();
                let _ = server_task.await;
            }
        }
    }
    if let Some(error) = exit_error {
        return Err(error);
    }
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
