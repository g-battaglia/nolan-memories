//! Local-first memory for coding agents. The CLI has no network client or daemon.
mod history;
mod markdown;
mod mcp;
mod migrate;
mod policy;
mod snapshot;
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
    /// Show the two memory switches.
    Status,
    /// Enable both scopes or just one. Preserve existing read-only settings.
    On {
        /// Omit to enable both global and project memory.
        scope: Option<Scope>,
    },
    /// Disable both scopes or just one, keeping all notes.
    Off {
        /// Omit to disable both global and project memory.
        scope: Option<Scope>,
    },
    /// Remove an explicit checkout exclusion.
    #[command(hide = true)]
    Trust,
    /// Exclude this checkout across clients.
    #[command(hide = true)]
    Untrust,
    /// Override automatic discovery with a manual notebook, or reset it without an ID.
    #[command(hide = true)]
    Link {
        /// Use a manual slug instead of a Git origin.
        id: Option<String>,
    },
    /// Set a notebook permission once for all clients.
    #[command(hide = true)]
    Access {
        /// Notebook type.
        scope: Scope,
        /// Maximum access to grant.
        mode: Mode,
    },
    /// Pause memory without changing the configured permissions.
    #[command(hide = true)]
    Suspend,
    /// Restore previously configured permissions.
    #[command(hide = true)]
    Resume,
    /// Show a bounded initial snapshot of enabled notebooks.
    Context,
    /// Show the archive overview, or list notes in one scope.
    #[command(alias = "overview")]
    List {
        /// Select global preferences or this project's notebook.
        #[arg(long)]
        scope: Option<Scope>,
    },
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
    /// Upgrade every writable notebook in the archive, backing up changed files first.
    Migrate {
        /// Validate and count changes without writing notes or backups.
        #[arg(long)]
        dry_run: bool,
    },
    /// Serve scoped memory tools to a local MCP client over stdio.
    Mcp {
        /// Never expose or execute writes, regardless of notebook permissions.
        #[arg(long)]
        read_only: bool,
    },
    /// Run one native plugin tool with JSON arguments on stdin.
    #[command(hide = true)]
    Tool {
        /// Only `memory_read` and `memory_write` are accepted.
        name: String,
        /// Notebook fingerprint from context --json, not a path.
        #[arg(long)]
        binding: String,
        /// Suppress writes, including recall counters, for restricted host sessions.
        #[arg(long)]
        read_only: bool,
    },
    /// Handle a local client startup or permission event on stdin.
    #[command(hide = true)]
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
        Migrate { dry_run } => {
            let report = migrate::run(home, dir, &root, dry_run)?;
            if cli.json {
                println!("{}", json!(report));
            } else {
                let label = if dry_run { "Preview" } else { "Verified" };
                println!(
                    "{label}: {} notes, {} projects, {} new IDs, {} file changes.",
                    report.notes, report.projects, report.new_ids, report.files
                );
                if let Some(path) = report.backup {
                    println!("Backup: {}", path.display());
                }
            }
        }
        Mcp { read_only } => return mcp::serve(dir, &root, read_only),
        Tool {
            name,
            binding,
            read_only,
        } => {
            let args = tools::input()?;
            let result = tools::call(dir, &root, &binding, &name, args, read_only)?;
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
            let text = snapshot::context(&root, &mut access)?;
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
            let access = policy::access(dir)?;
            if cli.json {
                println!(
                    "{}",
                    json!({"suspended":cfg.suspended,"configured":cfg.modes,"effective":access})
                );
            } else if cfg.suspended {
                println!("Memory paused. Run `nolan resume` to resume.");
            } else {
                for scope in [Scope::Project, Scope::Global] {
                    let label = if access.modes.contains_key(&scope) {
                        "ON"
                    } else {
                        "OFF"
                    };
                    println!("{scope:?}: {label}");
                }
            }
        }
        Trust
        | Untrust
        | Link { .. }
        | Access { .. }
        | On { .. }
        | Off { .. }
        | Suspend
        | Resume => {
            policy::configure(dir, |cfg| {
                match cli.command {
                    Trust => {
                        cfg.blocked.remove(&policy::identity()?.0);
                    }
                    Untrust => {
                        cfg.blocked.insert(policy::identity()?.0);
                    }
                    Link { id } => {
                        let key = policy::identity()?.0;
                        cfg.trusted.remove(&key);
                        if let Some(id) = id {
                            policy::slug(&id)?;
                            cfg.projects.insert(key, format!("manual/{id}"));
                        } else {
                            cfg.projects.remove(&key);
                        }
                    }
                    Access {
                        scope,
                        mode: Mode::Off,
                    } => cfg.switch(scope, false),
                    Access { scope, mode } => {
                        cfg.disabled.remove(&scope);
                        cfg.modes.insert(scope, mode);
                    }
                    On { scope } | Off { scope } => {
                        let on = matches!(cli.command, On { .. });
                        for target in [Scope::Global, Scope::Project] {
                            if scope.is_none_or(|selected| selected == target) {
                                cfg.switch(target, on);
                            }
                        }
                    }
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

/// Show project names and counts, never note text.
fn overview(root: &Path, access: &policy::Access, as_json: bool) -> Result<()> {
    if access.modes.is_empty() {
        show(
            as_json,
            "Memory is off or blocked here.",
            json!({"global":null,"projects":null,"total":null,"project_notes":null}),
        );
        return Ok(());
    }
    let global = access
        .modes
        .contains_key(&Scope::Global)
        .then(|| {
            store::list(&store::directory(root, "global", false)?, true).map(|notes| notes.len())
        })
        .transpose()?;
    let projects = access
        .modes
        .contains_key(&Scope::Project)
        .then(|| store::project_counts(root))
        .transpose()?;
    let project_notes = projects
        .as_ref()
        .map(|counts| counts.values().sum::<usize>());
    let total = global.unwrap_or_default() + project_notes.unwrap_or_default();
    if as_json {
        println!(
            "{}",
            json!({"total":total,"global":global,"project_notes":project_notes,"projects":projects})
        );
        return Ok(());
    }
    let count = |n: Option<usize>| n.map_or_else(|| "off".to_owned(), |n| n.to_string());
    println!(
        "Notes: {total}  ·  Global: {}  ·  Project notes: {}  ·  Projects: {}",
        count(global),
        count(project_notes),
        count(projects.as_ref().map(|p| p.len()))
    );
    if let Some(projects) = projects {
        for (name, notes) in projects {
            println!("  {notes:>3}  {name}");
        }
    }
    Ok(())
}

/// Expose usage for inspection without counting a summary as a recall.
fn show_index(as_json: bool, notes: &[store::Note]) {
    if as_json {
        let entries: Vec<_> = notes
            .iter()
            .map(|n| json!({"slug":n.slug,"summary":n.summary(),"metadata":n.metadata}))
            .collect();
        println!("{}", json!(entries));
    } else {
        print!("{}", store::preview(notes));
    }
}

/// Data commands share the same authorization and storage boundary.
fn notebook(cmd: Action, dir: &Path, root: &Path, as_json: bool) -> Result<()> {
    use Action::*;
    let print = |s: &str, v| show(as_json, s, v);
    let access = policy::access(dir)?;
    let load = |scope| store::load(root, &access, scope);
    match cmd {
        List { scope: None } => overview(root, &access, as_json)?,
        List { scope: Some(scope) } => {
            if !access.modes.contains_key(&scope) {
                print(&format!("{scope:?} memory is off."), json!([]));
                return Ok(());
            }
            let notes = load(scope)?;
            if !as_json && notes.is_empty() {
                println!("No notes yet.");
            } else {
                show_index(as_json, &notes);
            }
        }
        Search { query, target } => {
            let mut notes = load(target.scope)?;
            store::search(&mut notes, &query)?;
            show_index(as_json, &notes);
        }
        Read(key) => {
            let note = store::recall(dir, root, &access, key.target.scope, &key.slug, false)?;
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
            store::edit(
                dir,
                root,
                &access,
                key.target.scope,
                &key.slug,
                if_version.as_deref(),
                Some(body),
            )?;
            print("Saved.", json!({"ok":true}));
        }
        Delete {
            key,
            if_version,
            yes,
        } => {
            ensure!(yes, "use --yes to confirm deletion");
            store::edit(
                dir,
                root,
                &access,
                key.target.scope,
                &key.slug,
                Some(&if_version),
                None,
            )?;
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
            if !dry_run && count > 0 {
                history::checkpoint(root, &access);
            }
            print(
                &format!("New notes: {count} (dry run: {dry_run})"),
                json!({"new":count,"dry_run":dry_run}),
            );
        }
        _ => bail!("invalid command"),
    }
    Ok(())
}
