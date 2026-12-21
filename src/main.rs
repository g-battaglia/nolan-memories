//! Local-first memory for coding agents. The CLI has no network client or daemon.
mod explore;
mod policy;
mod skill;
mod store;
mod transfer;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use policy::{Mode, Scope};
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

/// Shared, private notes for coding agents.
#[derive(Parser)]
#[command(name = "memory", version)]
struct Cli {
    /// Return machine-readable results on stdout.
    #[arg(long, global = true)]
    json: bool,
    /// Action to perform in the current directory.
    #[command(subcommand)]
    command: Action,
}

/// Operations that select one notebook default to the project, never global.
#[derive(Clone, Copy, clap::Args)]
struct Target {
    /// Select global preferences or this project's notebook.
    #[arg(long, value_enum, default_value = "project")]
    scope: Scope,
}

/// A note key is not a filesystem path.
#[derive(clap::Args)]
struct Key {
    /// Lowercase slug, up to 64 characters.
    slug: String,
    /// Notebook holding this key.
    #[command(flatten)]
    target: Target,
}

/// Human administration is separate from the operations taught to agents.
#[derive(Subcommand)]
enum Action {
    /// Show configured and effective permissions, without reading notes.
    Status,
    /// Trust this clone (including linked worktrees) or non-Git directory.
    Trust,
    /// Remove trust and unlink this clone without deleting data.
    Untrust,
    /// Link to the current origin or a manual notebook.
    Link {
        /// Use a manual slug instead of a Git origin.
        id: Option<String>,
    },
    /// Set a personal permission across trusted directories.
    Access {
        /// Notebook type.
        scope: Scope,
        /// Maximum access to grant.
        mode: Mode,
    },
    /// Pause memory without changing the configured permissions.
    Suspend,
    /// Restore previously configured permissions.
    Resume,
    /// Turn both scopes off without deleting notes.
    Off,
    /// Show a bounded initial snapshot of enabled notebooks.
    Context,
    /// Browse a private, read-only snapshot in the browser.
    Explore {
        /// Print a one-use URL instead of opening the default browser.
        #[arg(long)]
        no_open: bool,
    },
    /// Show a compact index.
    List(Target),
    /// Find a literal phrase with SQLite full-text search.
    Search {
        /// Search phrase, not query syntax.
        query: String,
        /// Target notebook.
        #[command(flatten)]
        target: Target,
    },
    /// Read one note and its current version.
    Read(Key),
    /// Create a note from stdin; pass --if-version to replace one.
    Save {
        /// Target note.
        #[command(flatten)]
        key: Key,
        /// Version returned by read.
        #[arg(long)]
        if_version: Option<String>,
    },
    /// Delete one revision, only with explicit confirmation.
    Delete {
        /// Target note.
        #[command(flatten)]
        key: Key,
        /// Version returned by read.
        #[arg(long)]
        if_version: String,
        /// Confirm permanent deletion.
        #[arg(long)]
        yes: bool,
    },
    /// Export one authorized notebook into a new private file or directory.
    Export {
        /// New destination, never overwritten.
        path: PathBuf,
        /// Write one Markdown file per note instead of JSON.
        #[arg(long)]
        markdown: bool,
        /// Source notebook.
        #[command(flatten)]
        target: Target,
    },
    /// Import into one authorized notebook, never overwriting existing notes.
    Import {
        /// JSON file, Markdown directory or Pi memory root.
        path: PathBuf,
        /// Format of the input.
        #[arg(long, default_value = "json")]
        from: transfer::Format,
        /// Check for conflicts without importing anything.
        #[arg(long)]
        dry_run: bool,
        /// Destination notebook.
        #[command(flatten)]
        target: Target,
    },
    /// Back up the entire database inside the private data directory.
    Backup {
        /// Confirm inclusion of all notebooks, not just this project.
        #[arg(long, required = true)]
        all: bool,
    },
    /// Install or remove the optional shared skill, never the notes.
    Setup(skill::Setup),
    /// Check the executable and optional skill locations.
    Doctor,
}

/// Display a human-readable response or its stable structured counterpart.
fn show(as_json: bool, plain: &str, data: Value) {
    if as_json {
        println!("{data}");
    } else if !plain.is_empty() {
        println!("{}", plain.trim_end());
    }
}

/// Resolve HOME once, without accepting project-supplied data directories.
fn main() -> Result<()> {
    let cli = Cli::parse();
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    ensure!(home.is_absolute(), "expected an absolute HOME");
    // Resolve macOS /var → /private/var before SQLite's NOFOLLOW checks.
    let home = home.canonicalize()?;
    let dir = home.join(".config/memory-mcp");
    if dir.symlink_metadata().is_ok() {
        policy::private_dir(&dir)?;
    }
    run(cli, &home, &dir)
}

/// Dispatch configuration before opening SQLite, so an off switch is a real bypass.
fn run(cli: Cli, home: &Path, dir: &Path) -> Result<()> {
    use Action::*;
    let print = |s: &str, v| show(cli.json, s, v);
    match cli.command {
        Setup(args) => return skill::setup(home, args, cli.json),
        Doctor => return skill::doctor(home, cli.json),
        Status => {
            let cfg = policy::config(dir)?;
            let data = json!({"suspended":cfg.suspended,"configured":cfg.modes,"effective":policy::access(dir)?});
            print(&serde_json::to_string_pretty(&data)?, data);
        }
        Trust | Untrust | Link { .. } | Access { .. } | Off | Suspend | Resume => {
            policy::configure(dir, |cfg| {
                match cli.command {
                    Trust => {
                        cfg.trusted.entry(policy::identity()?.0).or_default();
                    }
                    Untrust => {
                        cfg.trusted.remove(&policy::identity()?.0);
                    }
                    Link { id } => {
                        let (key, origin) = policy::identity()?;
                        let entry = cfg
                            .trusted
                            .get_mut(&key)
                            .context("run memory trust first")?;
                        *entry = if let Some(id) = id {
                            policy::slug(&id)?;
                            format!("manual/{id}")
                        } else {
                            origin.context("no unambiguous Git origin; specify a manual ID")?
                        };
                    }
                    Access { scope, mode } => {
                        cfg.modes.insert(scope, mode);
                    }
                    Off => cfg.modes.clear(),
                    Suspend => cfg.suspended = true,
                    Resume => cfg.suspended = false,
                    _ => unreachable!(),
                }
                Ok(())
            })?;
            print("Settings updated.", json!({"ok":true}));
        }
        cmd => return notebook(cmd, home, dir, cli.json),
    }
    Ok(())
}

/// Data commands share the same authorization and storage boundary.
fn notebook(cmd: Action, home: &Path, dir: &Path, as_json: bool) -> Result<()> {
    use Action::*;
    let print = |s: &str, v| show(as_json, s, v);
    let access = policy::access(dir)?;
    if access.modes.is_empty() && matches!(cmd, Context) {
        print("", json!({"context":""}));
        return Ok(());
    }
    ensure!(
        !access.modes.is_empty(),
        "no active notebook; check memory status"
    );
    let data = home.join(".local/share/memory-mcp");
    // An empty preview should not create a database or any backup files.
    let preview = matches!(cmd, Import { dry_run: true, .. });
    let mut db = if preview && !data.join("memory.db").try_exists()? {
        store::initialize(rusqlite::Connection::open_in_memory()?)?
    } else {
        policy::private_dir(&data)?;
        store::open(&data)?
    };
    match cmd {
        Explore { no_open } => explore::launch(&db, dir, &access, no_open, as_json)?,
        Context => {
            let text = store::context(&db, &access)?;
            print(&text, json!({"context":text}));
        }
        List(target) | Search { target, .. } => {
            let space = access.space(target.scope, Mode::Read)?;
            let query = if let Search { ref query, .. } = cmd {
                Some(query.as_str())
            } else {
                None
            };
            let notes = store::list(&db, space, query)?;
            let entries: Vec<_> = notes
                .iter()
                .map(|n| json!({"slug":n.slug,"summary":n.summary()}))
                .collect();
            print(&store::preview(&notes), json!(entries));
        }
        Read(key) => {
            let space = access.space(key.target.scope, Mode::Read)?;
            let note = store::read(&db, space, &key.slug)?.context("note not found")?;
            print(
                &format!("{} [{}]\n{}", note.slug, note.version, note.body),
                json!(note),
            );
        }
        Save { key, if_version } => {
            let space = access.space(key.target.scope, Mode::ReadWrite)?;
            let mut body = String::new();
            io::stdin()
                .take(store::MAX_NOTE + 1)
                .read_to_string(&mut body)?;
            ensure!(body.len() as u64 <= store::MAX_NOTE, "note too large");
            store::write(&mut db, dir, &access, |tx| {
                store::save(tx, space, &key.slug, &body, if_version.as_deref(), "cli")
            })?;
            print("Saved.", json!({"ok":true}));
        }
        Delete {
            key,
            if_version,
            yes,
        } => {
            ensure!(yes, "use --yes to confirm deletion");
            let space = access.space(key.target.scope, Mode::ReadWrite)?;
            policy::slug(&key.slug)?;
            store::write(&mut db, dir, &access, |tx| {
                let count = tx.execute(
                    "DELETE FROM notes WHERE space=?1 AND slug=?2 AND version=?3",
                    (space, key.slug, if_version),
                )?;
                ensure!(count == 1, "conflict: note changed or missing");
                Ok(())
            })?;
            print("Deleted.", json!({"ok":true}));
        }
        Export {
            path,
            markdown,
            target,
        } => {
            let space = access.space(target.scope, Mode::Read)?;
            transfer::export(&path, markdown, space, store::list(&db, space, None)?)?;
            print("Exported.", json!({"ok":true}));
        }
        Import {
            path,
            from,
            dry_run,
            target,
        } => {
            let space = access.space(target.scope, Mode::ReadWrite)?;
            let notes = transfer::load(&path, from, space)?;
            let fresh = transfer::check(&db, space, notes)?;
            if !dry_run && !fresh.is_empty() {
                store::backup(&db, &data)?;
                store::write(&mut db, dir, &access, |tx| {
                    for (id, body) in &fresh {
                        store::save(tx, space, id, body, None, from.name())?;
                    }
                    Ok(())
                })?;
            }
            print(
                &format!("New notes: {} (dry run: {dry_run})", fresh.len()),
                json!({"new":fresh.len(),"dry_run":dry_run}),
            );
        }
        Backup { all: true } => {
            ensure!(
                access.modes.len() == 2,
                "backup requires both scopes enabled"
            );
            let name = store::backup(&db, &data)?;
            print(&name, json!({"backup":name}));
        }
        _ => bail!("invalid command"),
    }
    Ok(())
}
