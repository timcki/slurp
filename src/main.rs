mod api;
mod config;
mod db;
mod extract;
mod fetcher;
mod server;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "slurp", about = "Headless RSS aggregator with Miniflux API")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the server and fetcher
    Serve {
        #[arg(short, long, default_value = "slurp.toml")]
        config: PathBuf,
    },
    /// Generate a random API token
    Token,
    /// Import feeds from an OPML file into the database
    Import {
        opml_path: PathBuf,
        #[arg(short, long, default_value = "slurp.toml")]
        config: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let cli = Cli::parse();

    match cli.command {
        Command::Serve { config: path } => {
            let config = config::Config::load(&path)?;
            let pool = db::init_pool(&config.database.path).await?;

            // One-time legacy bootstrap (only if DB is empty and config has groups/feeds)
            db::bootstrap_from_legacy_config_if_empty(&pool, &config).await?;

            // Set up refresh trigger channel
            let (refresh_tx, refresh_rx) = tokio::sync::broadcast::channel::<Option<i64>>(16);

            let crawler = extract::Crawler::new(config.fetcher.flaresolverr_url.as_deref())?;
            let state = server::AppState {
                pool: pool.clone(),
                api_key: config.server.api_key.clone(),
                refresh_trigger: Some(refresh_tx),
                crawler: crawler.clone(),
            };

            let app = server::router(state);
            let listener = tokio::net::TcpListener::bind(&config.server.bind).await?;
            tracing::info!("listening on {}", config.server.bind);

            tokio::spawn(fetcher::run(pool, crawler, config.fetcher.interval_minutes, refresh_rx));

            axum::serve(listener, app).await?;
        }
        Command::Token => {
            // Generate a random 32-byte hex token
            use std::fmt::Write;
            let mut buf = [0u8; 32];
            getrandom::fill(&mut buf).expect("failed to generate random bytes");
            let mut hex = String::with_capacity(64);
            for byte in &buf {
                write!(hex, "{byte:02x}").unwrap();
            }
            println!("{hex}");
        }
        Command::Import { opml_path, config } => {
            let cfg = config::Config::load(&config)?;
            let pool = db::init_pool(&cfg.database.path).await?;

            let opml_content = std::fs::read_to_string(&opml_path)?;
            let opml_doc = opml::OPML::from_str(&opml_content)?;

            let mut feed_count = 0u64;

            fn process_outlines<'a>(
                outlines: &'a [opml::Outline],
                group_name: &'a str,
                pool: &'a sqlx::SqlitePool,
                feed_count: &'a mut u64,
            ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>>
            {
                Box::pin(async move {
                    // Ensure category exists
                    sqlx::query("INSERT OR IGNORE INTO groups (name) VALUES (?)")
                        .bind(group_name)
                        .execute(pool)
                        .await?;

                    for outline in outlines {
                        if let Some(ref url) = outline.xml_url {
                            let group_id: (i64,) =
                                sqlx::query_as("SELECT id FROM groups WHERE name = ?")
                                    .bind(group_name)
                                    .fetch_one(pool)
                                    .await?;
                            sqlx::query(
                                "INSERT OR IGNORE INTO feeds (url, group_id) VALUES (?, ?)",
                            )
                            .bind(url)
                            .bind(group_id.0)
                            .execute(pool)
                            .await?;
                            *feed_count += 1;
                        } else if !outline.outlines.is_empty() {
                            let child_group = outline.text.as_str();
                            process_outlines(&outline.outlines, child_group, pool, feed_count)
                                .await?;
                        }
                    }
                    Ok(())
                })
            }

            process_outlines(
                &opml_doc.body.outlines,
                "Uncategorized",
                &pool,
                &mut feed_count,
            )
            .await?;

            println!("Imported {feed_count} feeds into the database");
        }
    }

    Ok(())
}
