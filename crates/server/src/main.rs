use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use shelfphonic_media::launcher;
use shelfphonic_server::config::{Config, LogFormat};
use shelfphonic_server::{
    App,
    auth::{Auth, SignInMethod},
    db,
    nodes::{self, node::NodeArgs},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing_subscriber::EnvFilter;

/// Shelfphonic: your stories, your server.
#[derive(Parser)]
#[command(name = "shelfphonic", version)]
struct Cli {
    #[command(flatten)]
    config: Config,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server (the default).
    Serve,
    /// Copy the database to a new file. Safe while the server runs.
    Backup { file: PathBuf },
    /// Replace the database with a backup. Stop the server first.
    Restore { file: PathBuf },
    /// Check a database for damage. Checks the live one if no file is given.
    Check { file: Option<PathBuf> },
    /// Set a new password, read from standard input.
    ResetPassword { username: String },
    /// Turn off two-step sign-in for an account and sign it out. The last resort when the
    /// authenticator and recovery codes are both lost.
    ResetTwoFactor { username: String },
    /// Remove an account's passkeys and its link to the sign-in provider, and sign it out.
    ResetSignInMethods { username: String },
    /// Print the OpenAPI document.
    Openapi,
    /// Exit with an error unless the local server is ready. For container health checks.
    Healthcheck,
    /// Run as a streaming node, which sends audio for another server. It keeps no database.
    Node(NodeArgs),
}

fn main() -> anyhow::Result<std::process::ExitCode> {
    // Started by the server itself to limit a media tool. Dealt with before anything else,
    // so that the tool is given nothing of the server's.
    #[cfg(unix)]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().is_some_and(|a| a.as_os_str() == launcher::RUNNER_ARG) {
            return Ok(launcher::run(args));
        }
    }
    shelfphonic()?;
    Ok(std::process::ExitCode::SUCCESS)
}

#[tokio::main]
async fn shelfphonic() -> anyhow::Result<()> {
    let Cli { mut config, command } = Cli::parse();
    config.tool_runner = launcher::Runner::this_program();
    let filter = EnvFilter::try_new(&config.log).context("SHELFPHONIC_LOG is not a valid filter")?;
    let log = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr);
    match config.log_format {
        LogFormat::Text => log.init(),
        LogFormat::Json => log.json().init(),
    }

    match command.unwrap_or(Command::Serve) {
        Command::Serve => serve(config).await,
        Command::Backup { file } => {
            open(config).await?.backup(&file).await?;
            println!("Backed up to {} and verified.", file.display());
            Ok(())
        }
        Command::Restore { file } => {
            config.validate()?;
            match config.database_url.as_deref() {
                Some(url) => {
                    db::restore_postgres(&file, url, &config.data_dir).await?;
                    println!(
                        "Restored from {}. What the database held was kept in the data folder.",
                        file.display()
                    );
                }
                None => {
                    db::restore(&file, &config.database_path()).await?;
                    println!("Restored from {}. The previous database was kept beside it.", file.display());
                }
            }
            Ok(())
        }
        Command::Check { file } => {
            match file {
                Some(file) => db::check(&file).await?,
                None => {
                    config.validate()?;
                    if config.database_url.is_some() {
                        open(config).await?.check_live().await?;
                    } else {
                        db::check(&config.database_path()).await?;
                    }
                }
            }
            println!("No problems found.");
            Ok(())
        }
        Command::ResetPassword { username } => reset_password(config, &username).await,
        Command::ResetTwoFactor { username } => reset_two_factor(config, &username).await,
        Command::ResetSignInMethods { username } => reset_sign_in_methods(config, &username).await,
        Command::Openapi => {
            println!("{}", shelfphonic_server::openapi_json());
            Ok(())
        }
        Command::Healthcheck => healthcheck(config.listen).await,
        Command::Node(args) => nodes::node::run(config, args, shutdown_signal()).await,
    }
}

async fn serve(config: Config) -> anyhow::Result<()> {
    let listen = config.listen;
    // First, so that a taken port stops the server before any work starts.
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| {
        format!("cannot listen on {listen}. Set SHELFPHONIC_LISTEN to use another address or port")
    })?;
    let app = App::start(config).await?;
    tracing::info!("Shelfphonic {} is ready at http://{listen}", env!("CARGO_PKG_VERSION"));

    let service = app.router().into_make_service_with_connect_info::<SocketAddr>();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(
        axum::serve(listener, service)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .into_future(),
    );
    shutdown_signal().await;
    tracing::info!("shutting down");
    app.jobs.shutdown().await;
    let _ = stop.send(());
    // An open audio stream could hold the server for hours; don't wait for it.
    let (served, ()) =
        tokio::join!(tokio::time::timeout(Duration::from_secs(8), server), app.finish_sending());
    if let Ok(result) = served {
        result??;
    }
    app.save_counts().await;
    if let Err(error) = app.db.optimize().await {
        tracing::warn!(%error, "could not refresh database statistics");
    }
    app.db.close().await;
    Ok(())
}

async fn shutdown_signal() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! { _ = interrupt => {}, _ = terminate.recv() => {} }
            return;
        }
    }
    let _ = interrupt.await;
}

/// The database the server would use, which for SQLite must already be there.
async fn open(mut config: Config) -> anyhow::Result<db::Db> {
    config.validate()?;
    if config.database_url.is_none() {
        let database = config.database_path();
        anyhow::ensure!(database.exists(), "no database at {}", database.display());
    }
    db::Db::connect(&config).await
}

async fn reset_password(config: Config, username: &str) -> anyhow::Result<()> {
    eprintln!("Type the new password and press Enter:");
    let mut password = String::new();
    std::io::stdin().read_line(&mut password)?;
    let password = password.trim_end_matches(['\r', '\n']);

    let (db, auth, id) = account(&config, username).await?;
    auth.set_password(&id, password, None, false).await?;
    db.close().await;
    println!(
        "Password changed. {username} is signed out everywhere, and no longer has an address for recovery."
    );
    Ok(())
}

async fn reset_two_factor(config: Config, username: &str) -> anyhow::Result<()> {
    let (db, auth, id) = account(&config, username).await?;
    let removed = auth.reset_two_factor(&id, None, None).await?;
    db.close().await;
    if removed {
        println!("Two-step sign-in is off for {username}, who is signed out everywhere.");
    } else {
        println!("Two-step sign-in was not on for {username}. Nothing changed.");
    }
    Ok(())
}

async fn reset_sign_in_methods(config: Config, username: &str) -> anyhow::Result<()> {
    let (db, auth, id) = account(&config, username).await?;
    let passkeys = auth.reset_sign_in_method(&id, SignInMethod::Passkeys, None, None).await?;
    let provider = auth.reset_sign_in_method(&id, SignInMethod::Provider, None, None).await?;
    db.close().await;
    if passkeys || provider {
        println!("{username} has no passkeys or linked provider account now, and is signed out everywhere.");
    } else {
        println!("{username} had no passkeys or linked provider account. Nothing changed.");
    }
    Ok(())
}

/// For commands that act on one account.
async fn account(config: &Config, username: &str) -> anyhow::Result<(db::Db, Auth, String)> {
    let db = open(config.clone()).await?;
    let id: String = db::query_scalar("SELECT id FROM users WHERE username = ?")
        .bind(username)
        .fetch_optional(&db.read)
        .await?
        .with_context(|| format!("there is no account named {username}"))?;
    let auth = Auth::new(db.clone(), &config.key_path(), &config.secrets_key_path())?;
    Ok((db, auth, id))
}

async fn healthcheck(listen: SocketAddr) -> anyhow::Result<()> {
    let ip = if listen.ip().is_unspecified() { "127.0.0.1".parse()? } else { listen.ip() };
    let check = async {
        let mut stream = tokio::net::TcpStream::connect((ip, listen.port())).await?;
        stream
            .write_all(b"GET /health/ready HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let mut reply = String::new();
        stream.take(4096).read_to_string(&mut reply).await?;
        anyhow::ensure!(reply.starts_with("HTTP/1.1 200"), "not ready");
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(4), check).await.context("no answer")?
}
