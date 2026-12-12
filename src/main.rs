use clap::{Parser, Subcommand};

mod collect;
mod config;
mod fetch;
mod sources;
mod store;
mod types;

#[derive(Parser)]
#[command(
    name = "ai-briefing",
    version,
    about = "Daily AI briefing, explained from scratch"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Fetch sources, dedupe, and store items
    Collect,
    /// Source registry status
    Sources {
        #[arg(long)]
        list: bool,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Collect => {
            let cfg = config::Config::load(Some(std::path::Path::new("config.toml")))?;
            let report = collect::collect(&cfg).await?;
            print!("{}", collect::render_report(&report));
        }
        Command::Sources { list } => {
            if list {
                let cfg = config::Config::load(Some(std::path::Path::new("config.toml")))?;
                let keys_path = std::path::Path::new(&cfg.pipeline.data_dir).join("keys.toml");
                let keys = sources::load_keys(&keys_path);
                print!("{}", sources::render_sources(&cfg, &keys));
            } else {
                println!("sources: interactive menu arrives in M3");
            }
        }
    }
    Ok(())
}
