//! Local-first memory for coding agents. The CLI has no network client or daemon.
mod mcp;
mod policy;
mod store;
mod tools;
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
#[command(name = "nolan", version)]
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
    /// Initialize ~/.nolan-memories as a local Git repository, with no remote.
    Init,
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
    /// Show a compact index.
    List(Target),
    /// Find a case-insensitive substring in note names and text.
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
    /// Serve scoped memory tools to a local MCP client over stdio.
    Mcp {
        /// Never expose or execute writes, regardless of notebook permissions.
        #[arg(long)]
        read_only: bool,
    },
    /// Run one native plugin tool with JSON arguments on stdin.
    Tool {
        /// Only `memory_read` and `memory_write` are accepted.
        name: String,
        /// Notebook fingerprint from context --json, not a path.
        #[arg(long)]
        binding: String,
    },
    /// Handle a local client startup or permission event on stdin.
    Hook,
    /// Check the executable and effective notebook access.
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
    // Resolve aliases such as macOS /var before checking private directories.
    let home = home.canonicalize()?;
    let dir = policy::config_dir(&home)?;
    if dir.symlink_metadata().is_ok() {
        policy::private_dir(&dir)?;
    }
    run(cli, &home, &dir)
}

/// Keep session transports and user administration separate from notebook commands.
fn run(cli: Cli, home: &Path, dir: &Path) -> Result<()> {
    use Action::*;
    let print = |s: &str, v| show(cli.json, s, v);
    let root = home.join(".nolan-memories");
    match cli.command {
        Init => {
            store::init(&root)?;
            print(
                "Local repository ready: ~/.nolan-memories",
                json!({"ok":true}),
            );
        }
        Mcp { read_only } => return mcp::serve(dir, &root, read_only),
        Tool { name, binding } => {
            let args = tools::input()?;
            let result = tools::call(dir, &root, &binding, &name, args, false)?;
            print(&result, json!({"text":result}));
        }
        Hook => return tools::hook(dir, &root),
        Doctor => {
            let data = json!({
                "binary": std::env::current_exe()?,
                "version": env!("CARGO_PKG_VERSION"),
                "effective": policy::access(dir)?
            });
            print(&serde_json::to_string_pretty(&data)?, data);
        }
        Context => {
            let mut access = policy::access(dir)?;
            let text = store::context(&root, &mut access)?;
            if cli.json {
                let config = policy::config(dir)?;
                println!(
                    "{}",
                    json!({
                        "context": text, "modes": access.modes, "binding": access.binding,
                        "configured": config.modes, "suspended": config.suspended
                    })
                );
            } else if !text.is_empty() {
                println!("{}", text.trim_end());
            }
        }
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
                        let entry = cfg.trusted.get_mut(&key).context("run nolan trust first")?;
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
        cmd => return notebook(cmd, dir, &root, cli.json),
    }
    Ok(())
}

/// Data commands share the same authorization and storage boundary.
fn notebook(cmd: Action, dir: &Path, root: &Path, as_json: bool) -> Result<()> {
    use Action::*;
    let print = |s: &str, v| show(as_json, s, v);
    let access = policy::access(dir)?;
    ensure!(
        !access.modes.is_empty(),
        "no active notebook; check nolan status"
    );
    let load = |scope| {
        let space = access.space(scope, Mode::Read)?;
        store::list(
            &store::directory(root, space, false)?,
            scope == Scope::Global,
        )
    };
    match cmd {
        List(target) | Search { target, .. } => {
            let mut notes = load(target.scope)?;
            if let Search { query, .. } = cmd {
                store::search(&mut notes, &query)?;
            }
            let entries: Vec<_> = notes
                .iter()
                .map(|n| json!({"slug":n.slug,"summary":n.summary()}))
                .collect();
            print(&store::preview(&notes), json!(entries));
        }
        Read(key) => {
            let note = load(key.target.scope)?
                .into_iter()
                .find(|n| n.slug == key.slug)
                .context("note not found")?;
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
            let body = store::normalize(&body, space == "global")?;
            policy::slug(&key.slug)?;
            let _guard = store::lock(dir, &access)?;
            store::edit(root, space, &key.slug, if_version.as_deref(), Some(body))?;
            print("Saved.", json!({"ok":true}));
        }
        Delete {
            key,
            if_version,
            yes,
        } => {
            ensure!(yes, "use --yes to confirm deletion");
            let space = access.space(key.target.scope, Mode::ReadWrite)?;
            let _guard = store::lock(dir, &access)?;
            store::edit(root, space, &key.slug, Some(&if_version), None)?;
            print("Deleted.", json!({"ok":true}));
        }
        Export {
            path,
            markdown,
            target,
        } => {
            let space = access.space(target.scope, Mode::Read)?;
            transfer::export(&path, markdown, space, load(target.scope)?)?;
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
            let _guard = (!dry_run).then(|| store::lock(dir, &access)).transpose()?;
            let count = store::import(root, space, notes, dry_run)?;
            print(
                &format!("New notes: {count} (dry run: {dry_run})"),
                json!({"new":count,"dry_run":dry_run}),
            );
        }
        _ => bail!("invalid command"),
    }
    Ok(())
}
