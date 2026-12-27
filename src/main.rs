use std::{
    env,
    io::{IsTerminal, Read, Write, stdin},
    net::{Ipv4Addr, TcpStream},
    process::ExitCode,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use straightline::{auth, banner, config::Config, db, demo, key::Key, nightly, web};
use tokio::net::TcpListener;

const HELP: &str = "\
straightline                            Run the server
straightline reset-password <username>  Set a new password and sign that person out everywhere
straightline backup                     Copy the database to the backups folder, even while the server runs
straightline demo                       Add a made-up household to a database without accounts
straightline healthcheck                Exit with 0 if the server is answering
straightline --version                  Print the version

Settings are read from the environment:
STRAIGHTLINE_DATA_DIR   Folder for the database and backups (data)
STRAIGHTLINE_KEY_FILE   The encryption key (keys/straightline.key)
STRAIGHTLINE_BIND       Address to listen on (0.0.0.0)
STRAIGHTLINE_PORT       Port to listen on (8080)
STRAIGHTLINE_URL        Address for links in alerts, and in invites if your proxy changes the Host header
";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        [] => serve(Config::from_env()?).await,
        ["reset-password", username] => reset_password(Config::from_env()?, username).await,
        ["backup"] => back_up(Config::from_env()?).await,
        ["demo"] => add_demo(Config::from_env()?).await,
        ["healthcheck"] => healthcheck(&Config::from_env()?),
        ["--version"] => {
            println!("straightline {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["--help" | "-h" | "help"] => {
            print!("{HELP}");
            Ok(())
        }
        _ => bail!("unknown command\n\n{HELP}"),
    }
}

async fn serve(config: Config) -> Result<()> {
    let pool = db::open(&config).await?;
    let key = Key::load_or_create(&config.key_file)?;
    let app = web::App::new(config, pool, key).await?;
    let address = (app.config.bind.as_str(), app.config.port);
    let listener = TcpListener::bind(address)
        .await
        .with_context(|| format!("could not listen on {}:{}", address.0, address.1))?;
    print!("{}", banner::start(&app.config, app.setup_code.as_deref()));
    std::io::stdout().flush()?;
    let pool = app.db.clone();
    let syncer = app.syncer.clone();
    let sync = tokio::spawn(async move { syncer.run().await });
    let alerter = app.alerter.clone();
    let alert = tokio::spawn(async move { alerter.run().await });
    let nightly = tokio::spawn(nightly::run(pool.clone(), app.config.clone()));
    axum::serve(listener, web::router(app))
        .with_graceful_shutdown(stop_signal())
        .await?;
    sync.abort();
    alert.abort();
    nightly.abort();
    let _ = sync.await;
    let _ = alert.await;
    let _ = nightly.await;
    // Folds the write-ahead log into the database file.
    pool.close().await;
    Ok(())
}

async fn stop_signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            term.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { () = interrupt => {}, () = terminate => {} }
}

async fn reset_password(config: Config, username: &str) -> Result<()> {
    let pool = db::open_existing(&config).await?;
    let password = if stdin().is_terminal() {
        let first = rpassword::prompt_password(format!("New password for {username}: "))?;
        let second = rpassword::prompt_password("Same password again: ")?;
        ensure!(first == second, "the two passwords are different");
        first
    } else {
        let mut line = String::new();
        stdin().read_line(&mut line)?;
        line.trim_end_matches(['\r', '\n']).to_owned()
    };
    if let Some(problem) = auth::password_problem(&password) {
        bail!("{problem}");
    }
    ensure!(
        auth::reset_password(&pool, username, &password).await?,
        "nobody here has the username {username}"
    );
    println!("Password changed. {username} is signed out everywhere.");
    Ok(())
}

async fn back_up(config: Config) -> Result<()> {
    let pool = db::open_existing(&config).await?;
    let copy = db::back_up_now(&pool, &config).await?;
    println!("{}", copy.display());
    pool.close().await;
    Ok(())
}

async fn add_demo(config: Config) -> Result<()> {
    let pool = db::open(&config).await?;
    let added = demo::fill(&pool, jiff::ZonedDateTime::now().date()).await?;
    println!("Added a made-up household with {added} transactions.");
    pool.close().await;
    Ok(())
}

fn healthcheck(config: &Config) -> Result<()> {
    let wait = Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, config.port).into(), wait)?;
    stream.set_read_timeout(Some(wait))?;
    stream.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    ensure!(
        answer.split(' ').nth(1) == Some("200"),
        "the server is not healthy"
    );
    Ok(())
}
