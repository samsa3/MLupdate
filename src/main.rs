use clap::{Parser, Subcommand};

mod briefing;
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
mod tui;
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
    /// Source registry status and key management
    Sources {
        #[arg(long)]
        list: bool,
        /// Add a provider key (requires --key); validated live before storing
        #[arg(long)]
        add: Option<String>,
        /// The key for --add
        #[arg(long)]
        key: Option<String>,
        /// Remove a stored provider key
        #[arg(long)]
        remove: Option<String>,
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
        Sources(bool, Option<String>, Option<String>, Option<String>),
    }
    let action = match cli.command {
        None => Action::Read(None),
        Some(Command::Read { date }) => Action::Read(date),
        Some(Command::Build { date, force }) => Action::Build(date, force),
        Some(Command::Collect) => Action::Collect,
        Some(Command::Sources {
            list,
            add,
            key,
            remove,
        }) => Action::Sources(list, add, key, remove),
    };

    match action {
        Action::Read(date) => {
            let date = build::resolve_date(date.as_deref())?;
            if tui::is_tty() {
                // interactive reader; `s` opens the sources menu, then
                // returns here for the same day
                let current = date;
                loop {
                    match tui::reader::run(&cfg, &current).await? {
                        tui::reader::ReaderExit::Quit => break,
                        tui::reader::ReaderExit::OpenSources => {
                            tui::menu::run(&cfg).await?;
                        }
                    }
                }
            } else {
                // non-TTY: plain markdown, exactly as before (piping works)
                let path = compile::briefing_path(&cfg.pipeline.data_dir, &date);
                match std::fs::read_to_string(&path) {
                    Ok(md) => print!("{md}"),
                    Err(_) => anyhow::bail!(
                        "no briefing for {date} at {} — run `ai-briefing build` first",
                        path.display()
                    ),
                }
            }
        }
        Action::Build(date, force) => {
            let report = build::build(&cfg, date.as_deref(), force).await?;
            print!("{}", build::render_build_report(&report));
        }
        Action::Collect => {
            let keys = sources::load_keys(&sources::keys_path(&cfg.pipeline.data_dir));
            let report = collect::collect(&cfg, &keys).await?;
            print!("{}", collect::render_report(&report));
        }
        Action::Sources(list, add, key, remove) => {
            if add.is_some() && remove.is_some() {
                anyhow::bail!("--add and --remove are mutually exclusive");
            }
            let keys_path = sources::keys_path(&cfg.pipeline.data_dir);
            if let Some(provider) = remove {
                let removed = sources::remove_key(&keys_path, &provider)?;
                println!(
                    "{}",
                    if removed {
                        format!("{provider} key removed")
                    } else {
                        format!("no key stored for {provider}")
                    }
                );
                return Ok(());
            }
            if let Some(provider) = add {
                let key = key.ok_or_else(|| anyhow::anyhow!("--add requires --key"))?;
                let provider_name = provider.clone();
                sources::add_key(&keys_path, &provider, &key, move |k: String| async move {
                    sources::validate_key(&provider_name, &k).await
                })
                .await
                .map_err(anyhow::Error::msg)?;
                println!("{provider} key stored — next build includes {provider}");
                return Ok(());
            }
            if key.is_some() {
                anyhow::bail!("--key requires --add");
            }
            if list {
                let keys = sources::load_keys(&keys_path);
                print!("{}", sources::render_sources(&cfg, &keys));
            } else if tui::is_tty() {
                tui::menu::run(&cfg).await?;
            } else {
                anyhow::bail!(
                    "the interactive sources menu needs a terminal — use --list, --add, or --remove"
                );
            }
        }
    }
    Ok(())
}
