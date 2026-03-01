mod api;
mod config;
mod db;
mod fetcher;
mod pinboard;
mod server;

use anyhow::Result;
use clap::{Parser, Subcommand};
use md5::{Digest, Md5};
use std::path::PathBuf;
use toml_edit::{DocumentMut, Item, Table};

#[derive(Parser)]
#[command(name = "slurp", about = "Headless RSS aggregator")]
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
    /// Generate API key hash from email and password
    Auth { email: String, password: String },
    /// Add a feed to the config file
    Add {
        url: String,
        group: String,
        #[arg(short, long, default_value = "slurp.toml")]
        config: PathBuf,
    },
    /// Import feeds from an OPML file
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
            db::sync_config(&pool, &config).await?;

            let state = server::AppState {
                pool: pool.clone(),
                api_key: config.server.api_key.clone(),
                pinboard_token: config.pinboard.as_ref().map(|p| p.api_token.clone()),
                http_client: reqwest::Client::new(),
            };

            let app = server::router(state);
            let listener = tokio::net::TcpListener::bind(&config.server.bind).await?;
            tracing::info!("listening on {}", config.server.bind);

            tokio::spawn(fetcher::run(pool, config.fetcher.interval_minutes));

            axum::serve(listener, app).await?;
        }
        Command::Auth { email, password } => {
            let input = format!("{email}:{password}");
            let hash = format!("{:x}", Md5::digest(input.as_bytes()));
            println!("{hash}");
        }
        Command::Add { url, group, config } => {
            let content = if config.exists() {
                std::fs::read_to_string(&config)?
            } else {
                // create minimal config skeleton
                r#"[server]
bind = "127.0.0.1:8080"
api_key = "CHANGE_ME"

[database]
path = "slurp.db"

[fetcher]
interval_minutes = 30
"#
                .to_string()
            };
            let mut doc: DocumentMut = content.parse()?;

            // ensure [[groups]] array exists and contains the group
            if !doc.contains_key("groups") {
                doc["groups"] = Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
            }
            let groups = doc["groups"].as_array_of_tables_mut().unwrap();
            let group_exists = groups
                .iter()
                .any(|t| t.get("name").and_then(|v| v.as_str()) == Some(&group));
            if !group_exists {
                let mut new_group = Table::new();
                new_group["name"] = toml_edit::value(&group);
                groups.push(new_group);
            }

            // ensure [[feeds]] array exists and add the feed
            if !doc.contains_key("feeds") {
                doc["feeds"] = Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
            }
            let feeds = doc["feeds"].as_array_of_tables_mut().unwrap();
            let mut new_feed = Table::new();
            new_feed["url"] = toml_edit::value(&url);
            new_feed["group"] = toml_edit::value(&group);
            feeds.push(new_feed);

            std::fs::write(&config, doc.to_string())?;
            println!("Added feed {} to group {}", url, group);
        }
        Command::Import { opml_path, config } => {
            let opml_content = std::fs::read_to_string(&opml_path)?;
            let opml_doc = opml::OPML::from_str(&opml_content)?;

            let content = if config.exists() {
                std::fs::read_to_string(&config)?
            } else {
                r#"[server]
bind = "127.0.0.1:8080"
api_key = "CHANGE_ME"

[database]
path = "slurp.db"

[fetcher]
interval_minutes = 30
"#
                .to_string()
            };
            let mut doc: DocumentMut = content.parse()?;

            if !doc.contains_key("groups") {
                doc["groups"] = Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
            }
            if !doc.contains_key("feeds") {
                doc["feeds"] = Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
            }

            let mut feed_count = 0;
            let mut groups_added = std::collections::HashSet::new();

            fn process_outlines(
                outlines: &[opml::Outline],
                group_name: &str,
                doc: &mut DocumentMut,
                feed_count: &mut usize,
                groups_added: &mut std::collections::HashSet<String>,
            ) {
                for outline in outlines {
                    if let Some(ref url) = outline.xml_url {
                        // this is a feed
                        let groups = doc["groups"].as_array_of_tables_mut().unwrap();
                        let group_exists = groups
                            .iter()
                            .any(|t| t.get("name").and_then(|v| v.as_str()) == Some(group_name));
                        if !group_exists {
                            let mut new_group = Table::new();
                            new_group["name"] = toml_edit::value(group_name);
                            groups.push(new_group);
                            groups_added.insert(group_name.to_string());
                        }

                        let feeds = doc["feeds"].as_array_of_tables_mut().unwrap();
                        let mut new_feed = Table::new();
                        new_feed["url"] = toml_edit::value(url);
                        new_feed["group"] = toml_edit::value(group_name);
                        feeds.push(new_feed);
                        *feed_count += 1;
                    } else if !outline.outlines.is_empty() {
                        // this is a group containing feeds
                        let child_group = outline.text.as_str();
                        process_outlines(
                            &outline.outlines,
                            child_group,
                            doc,
                            feed_count,
                            groups_added,
                        );
                    }
                }
            }

            process_outlines(
                &opml_doc.body.outlines,
                "Uncategorized",
                &mut doc,
                &mut feed_count,
                &mut groups_added,
            );

            std::fs::write(&config, doc.to_string())?;
            println!(
                "Imported {} feeds into {} groups",
                feed_count,
                groups_added.len()
            );
        }
    }

    Ok(())
}
