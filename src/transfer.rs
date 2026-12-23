//! Portable notes. Permissions and local clone bindings never leave the machine.
use crate::{
    markdown, policy,
    policy::Scope,
    store::{self, Note},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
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

/// The original JSON export format remains readable after moving to Markdown.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    /// File format version.
    format: u8,
    /// Prevent accidental cross-project imports.
    space: String,
    /// Portable entries, with fresh versions on restore.
    notes: Vec<Note>,
}

/// Write an export without overwriting existing files or making them world-readable.
pub fn export(path: &Path, markdown: bool, space: &str, notes: Vec<Note>) -> Result<()> {
    if markdown {
        fs::DirBuilder::new().mode(0o700).create(path)?;
        let scope = if space == "global" {
            Scope::Global
        } else {
            Scope::Project
        };
        for note in notes {
            policy::slug(&note.slug)?;
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(path.join(format!("{}.md", note.slug)))?;
            let text = markdown::topic(&note, scope, &format!("{}\n", note.body))?;
            file.write_all(text.as_bytes())?;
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

/// Read Pi's own layout using the same parser as the live store.
pub fn load(path: &Path, from: Format, space: &str) -> Result<Vec<Note>> {
    ensure!(!path.is_symlink(), "unsafe import path");
    match from {
        Format::Json => {
            let archive: Archive = serde_json::from_str(&policy::text(path, 32 << 20)?)
                .map_err(|_| anyhow::anyhow!("invalid archive"))?;
            ensure!(
                archive.format == 1 && archive.space == space,
                "archive version or space mismatch"
            );
            Ok(archive.notes)
        }
        Format::Markdown => {
            ensure!(path.is_dir(), "missing Markdown directory");
            store::list(path, false)
        }
        Format::Pi => {
            let dir = store::directory(path, space, false)?;
            ensure!(dir.is_dir(), "missing Pi notebook");
            store::list(&dir, space == "global")
        }
    }
}
