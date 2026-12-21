//! Portable notes, never permissions, credentials or local trust bindings.
use crate::{
    policy::{slug, text},
    store::{self, Note},
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};

/// Inputs accepted by the user-only import command.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Format {
    /// A versioned single-notebook export.
    Json,
    /// A directory with one slug.md file per note.
    Markdown,
    /// A pi-memory root; only the selected notebook is read.
    Pi,
}

impl Format {
    /// Original import channel recorded on a new note.
    pub fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Markdown => "markdown",
            Self::Pi => "pi",
        }
    }
}

/// A JSON archive records provenance, but restoring creates new revision tokens.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    /// File format version.
    format: u8,
    /// Prevent accidental cross-project imports.
    space: String,
    /// Notes in stable key order.
    notes: Vec<Note>,
}

/// Write an export without overwriting existing files or making them world-readable.
pub fn export(path: &Path, markdown: bool, space: &str, notes: Vec<Note>) -> Result<()> {
    if markdown {
        fs::DirBuilder::new().mode(0o700).create(path)?;
        for note in notes {
            slug(&note.slug)?;
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(path.join(format!("{}.md", note.slug)))?
                .write_all(note.body.as_bytes())?;
        }
    } else {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        let archive = Archive {
            format: 1,
            space: space.to_owned(),
            notes,
        };
        file.write_all(&serde_json::to_vec_pretty(&archive)?)?;
        file.persist_noclobber(path)?;
    }
    Ok(())
}

/// Parse Pi's global Markdown sections strictly rather than silently dropping prose.
fn global(raw: &str) -> Result<Vec<(String, String)>> {
    let mut notes = Vec::<(String, String)>::new();
    for line in raw.trim().lines() {
        if let Some(id) = line.strip_prefix("## ") {
            notes.push((id.to_owned(), String::new()));
        } else {
            let (_, body) = notes
                .last_mut()
                .context("expected ## slug in global notebook")?;
            body.push_str(line);
            body.push('\n');
        }
    }
    Ok(notes)
}

/// Never recurse into another project or import Pi's derived index as a note.
pub fn load(path: &Path, from: Format, space: &str) -> Result<Vec<(String, String)>> {
    ensure!(!path.is_symlink(), "unsafe import path");
    if matches!(from, Format::Json) {
        let archive: Archive = serde_json::from_str(&text(path, 32 << 20)?)
            .map_err(|_| anyhow::anyhow!("invalid archive"))?;
        ensure!(
            archive.format == 1 && archive.space == space,
            "archive version or space mismatch"
        );
        return Ok(archive
            .notes
            .into_iter()
            .map(|n| (n.slug, n.body))
            .collect());
    }
    let mut dir = path.to_owned();
    if matches!(from, Format::Pi) {
        if space == "global" {
            ensure!(!dir.join("global").is_symlink(), "unsafe global directory");
            return global(&text(&dir.join("global/MEMORY.md"), 4096)?);
        }
        for part in std::iter::once("projects").chain(space.split('/')) {
            dir.push(part);
            ensure!(
                dir.symlink_metadata()?.is_dir(),
                "invalid project directory"
            );
        }
    }
    let mut notes = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid filename"))?;
        if name.starts_with('.') || name == "MEMORY.md" || entry.file_type()?.is_dir() {
            continue;
        }
        if let Some(id) = name.strip_suffix(".md") {
            slug(id)?;
            ensure!(notes.len() < 256, "too many notes");
            notes.push((id.to_owned(), text(&entry.path(), store::MAX_NOTE)?));
        }
    }
    Ok(notes)
}

/// Validate the whole import before backup or mutation; repeat imports are no-ops.
pub fn check(
    db: &Connection,
    space: &str,
    notes: Vec<(String, String)>,
) -> Result<BTreeMap<String, String>> {
    let mut fresh = BTreeMap::new();
    for (id, body) in notes {
        slug(&id)?;
        ensure!(
            fresh.insert(id, store::normalize(&body)?).is_none(),
            "duplicate slug"
        );
    }
    let old = store::list(db, space, None)?;
    let mut bytes = 0;
    for note in &old {
        if let Some(body) = fresh.remove(&note.slug) {
            ensure!(body == note.body, "conflicting note: {}", note.slug);
        }
        bytes += note.body.len() + note.slug.len() + 6;
    }
    bytes += fresh
        .iter()
        .map(|(id, body)| id.len() + body.len() + 6)
        .sum::<usize>();
    ensure!(
        fresh.len() + old.len() <= 256 && (space != "global" || bytes <= 4096),
        "notebook full"
    );
    Ok(fresh)
}
