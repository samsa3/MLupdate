use clap::{Parser, Subcommand};

mod build;
mod collect;
mod compile;
mod config;
mod explain;
mod fetch;
mod filter;
mod ollama;
mod scorer;
mod sources;
mod store;
mod textutil;
mod types;

#[cfg(test)]
mod testutil;

#[derive(Parser)]
#[command(
    name = "ai-briefing",
    version,
    about = "Daily AI briefing, explained from scratch"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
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
    /// Build today's briefing (fetch + filter + score + explain + compile)
    Build {
        #[arg(long)]
        date: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Print a briefing (default: today)
    Read {
        #[arg(long)]
        date: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let cfg = config::Config::load(Some(std::path::Path::new("config.toml")))?;

    // A bare invocation reads today's briefing.
    enum Action {
        Read(Option<String>),
        Build(Option<String>, bool),
        Collect,
        Sources(bool),
    }
    let action = match cli.command {
        None => Action::Read(None),
        Some(Command::Read { date }) => Action::Read(date),
        Some(Command::Build { date, force }) => Action::Build(date, force),
        Some(Command::Collect) => Action::Collect,
        Some(Command::Sources { list }) => Action::Sources(list),
    };

    match action {
        Action::Read(date) => {
            let date = build::resolve_date(date.as_deref())?;
            let path = compile::briefing_path(&cfg.pipeline.data_dir, &date);
            match std::fs::read_to_string(&path) {
                Ok(md) => print!("{md}"),
                Err(_) => anyhow::bail!(
                    "no briefing for {date} at {} — run `ai-briefing build` first",
                    path.display()
                ),
            }
        }
        Action::Build(date, force) => {
            let report = build::build(&cfg, date.as_deref(), force).await?;
            print!("{}", build::render_build_report(&report));
        }
        Action::Collect => {
            let report = collect::collect(&cfg).await?;
            print!("{}", collect::render_report(&report));
        }
        Action::Sources(list) => {
            if list {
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
