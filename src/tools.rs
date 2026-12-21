//! The agent boundary has two operations. Trust and configuration stay with the user.
use crate::policy::{self, Mode, Scope};
use crate::store;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, path::Path};

/// One bounded message per native invocation, never an interpolated shell command.
pub fn input() -> Result<Value> {
    let mut bytes = vec![];
    std::io::stdin().take(262_145).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 262_144, "input too large");
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid plugin input"))
}

/// No selector means list; a query searches, an ID returns the full revision.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    /// Never infer a different scope when a notebook is unavailable.
    scope: Scope,
    /// Topic slug, not a path.
    id: Option<String>,
    /// Literal substring, not a regular expression.
    query: Option<String>,
}

/// Explicit actions prevent a missing body from becoming a deletion.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    /// Selected notebook.
    scope: Scope,
    /// Save or remove a single revision.
    action: String,
    /// Topic slug.
    id: String,
    /// Full replacement body for a save.
    text: Option<String>,
    /// Absent only for a new note.
    version: Option<String>,
}

/// Reauthorize each request, including calls from long-lived MCP connections.
pub fn call(
    dir: &Path,
    root: &Path,
    binding: &str,
    name: &str,
    args: Value,
    read_only: bool,
) -> Result<String> {
    let access = policy::access(dir)?;
    ensure!(
        !binding.is_empty() && access.binding == binding,
        "memory access changed; refresh the session"
    );
    match name {
        "memory_read" => {
            let request: Lookup = serde_json::from_value(args)
                .map_err(|_| anyhow::anyhow!("invalid read arguments"))?;
            let space = access.space(request.scope, Mode::Read)?;
            let mut notes = store::list(
                &store::directory(root, space, false)?,
                request.scope == Scope::Global,
            )?;
            if let Some(id) = request.id {
                ensure!(request.query.is_none(), "use either id or query");
                policy::slug(&id)?;
                let note = notes
                    .iter()
                    .find(|n| n.slug == id)
                    .context("note not found")?;
                return Ok(serde_json::to_string(note)?);
            }
            if let Some(query) = request.query {
                ensure!(query.chars().count() <= 256, "query too long");
                store::search(&mut notes, &query)?;
            }
            Ok(if notes.is_empty() {
                "No matching notes.".into()
            } else {
                store::preview(&notes)
            })
        }
        "memory_write" => {
            ensure!(!read_only, "read-only session");
            let request: Change = serde_json::from_value(args)
                .map_err(|_| anyhow::anyhow!("invalid write arguments"))?;
            let space = access.space(request.scope, Mode::ReadWrite)?;
            policy::slug(&request.id)?;
            let body = match (request.action.as_str(), request.text) {
                ("save", Some(text)) => {
                    Some(store::normalize(&text, request.scope == Scope::Global)?)
                }
                ("remove", None) if request.version.is_some() => None,
                _ => bail!("save requires text; remove requires a version and no text"),
            };
            // Recheck the clone and both permissions after writer admission.
            let _guard = store::lock(dir, &access)?;
            store::edit(root, space, &request.id, request.version.as_deref(), body)?;
            Ok(if request.action == "save" {
                "Saved."
            } else {
                "Removed."
            }
            .into())
        }
        _ => bail!("unknown memory tool"),
    }
}

/// Only project main sessions get a snapshot. A hook denial never grants permission.
pub fn hook(dir: &Path, root: &Path) -> Result<()> {
    let event = input()?;
    let child = !event["agent_id"].is_null() || !event["agent_type"].is_null();
    match event["hook_event_name"].as_str() {
        Some("SessionStart") if !child => {
            // A client running hooks in its package cache must not recall a different
            // project's content. Never route a request by an input-supplied path.
            if let Some(cwd) = event["cwd"].as_str() {
                ensure!(
                    Path::new(cwd).is_absolute()
                        && Path::new(cwd).canonicalize()?
                            == std::env::current_dir()?.canonicalize()?,
                    "session directory mismatch"
                );
            }
            let mut access = policy::access(dir)?;
            let text = store::context(root, &mut access)?;
            if !access.modes.is_empty() {
                println!(
                    "Nolan Memories: {}. Use memory_read for recall. Save durable decisions and preferences with memory_write only when writable. Never bypass disabled scopes.\n{text}",
                    json!(access.modes)
                );
            }
        }
        Some("PreToolUse") => {
            let write = event["tool_name"]
                .as_str()
                .is_some_and(|s| s.ends_with("memory_write"));
            let restricted = matches!(
                event["permission_mode"].as_str(),
                Some("plan" | "review" | "read-only")
            );
            if child || (write && restricted) {
                println!(
                    "{}",
                    json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Nolan Memories is restricted in this mode."}})
                );
            }
        }
        _ => (),
    }
    Ok(())
}
