//! Explicit, archive-wide Markdown maintenance. Never invoked by an agent tool or on startup.
use crate::{
    markdown,
    policy::{self, Access, Mode, Scope},
    store::{self, INDEX},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// The public report contains counts only, never project names or note contents.
#[derive(Default, Serialize)]
pub struct Report {
    /// Number of individual notes, not files or derived indexes.
    pub notes: usize,
    /// Number of nonempty project notebooks checked.
    pub projects: usize,
    /// Notes that did not already have a durable UUID.
    pub new_ids: usize,
    /// Files to replace or create, including derived indexes.
    pub files: usize,
    /// Private backup directory, omitted when nothing was written.
    pub backup: Option<PathBuf>,
}

/// A missing original is allowed only for a newly generated project index.
struct Change {
    /// Validated notebook path inside the archive.
    path: PathBuf,
    /// Original bytes, retained for verification and rollback.
    before: Option<String>,
    /// Complete replacement, including unchanged body bytes.
    after: String,
}

/// Read an existing regular file without following redirects, even for indexes.
fn original(path: &Path) -> Result<Option<String>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        result => {
            result?;
            Ok(Some(policy::text(path, 512 * 1024)?))
        }
    }
}

/// Validate every eligible notebook before publishing the first file.
#[derive(Default)]
struct Plan {
    /// Logical archive digest, including all counters, dates, identities and bodies.
    digest: Sha256,
    /// Unique identities across global sections and all selected projects.
    ids: BTreeSet<Uuid>,
    /// Ordered replacements, with a project's derived index last.
    changes: Vec<Change>,
    /// Aggregate results for the user.
    report: Report,
}

impl Plan {
    /// Never traverse a disabled or read-only scope, including during preview.
    fn scan(root: &Path, access: &Access) -> Result<Self> {
        let mut plan = Self::default();
        if access.modes.get(&Scope::Global) == Some(&Mode::ReadWrite) {
            plan.notebook(root, "global", Scope::Global)?;
        }
        if access.modes.get(&Scope::Project) == Some(&Mode::ReadWrite) {
            for space in store::project_counts(root)?.keys() {
                plan.notebook(root, space, Scope::Project)?;
                plan.report.projects += 1;
            }
        }
        plan.report.files = plan.changes.len();
        plan.report.notes = plan.ids.len();
        Ok(plan)
    }

    /// Keep existing IDs and statistics, including edits made with the pre-UUID format.
    fn notebook(&mut self, root: &Path, space: &str, scope: Scope) -> Result<()> {
        let dir = store::directory(root, space, false)?;
        let mut notes = store::list(&dir, scope == Scope::Global)?;
        if notes.is_empty() {
            return Ok(());
        }
        let mut needs_ids = false;
        for note in &mut notes {
            if note.metadata.id.is_none() {
                needs_ids = true;
                self.report.new_ids += 1;
                if scope == Scope::Project {
                    let path = dir.join(format!("{}.md", note.slug));
                    let raw = original(&path)?.context("topic disappeared during migration")?;
                    let (_, body) = markdown::parse_topic(&path, &raw)?;
                    note.metadata.identify();
                    let after = markdown::topic(note, scope, body)?;
                    self.changes.push(Change {
                        path,
                        before: Some(raw),
                        after,
                    });
                }
            }
            ensure!(
                self.ids.insert(note.metadata.identify()),
                "duplicate note UUID in archive"
            );
            // Hash the logical note, not the generated YAML or index timestamp.
            self.digest.update(serde_json::to_vec(&(space, &note))?);
        }
        let path = dir.join(INDEX);
        let before = original(&path)?;
        let mut after = markdown::index(&notes, scope)?;
        match scope {
            Scope::Global => {
                if !needs_ids {
                    return Ok(());
                }
                let raw = before.as_deref().context("missing global notebook")?;
                let (_, sections) = markdown::parse_global(raw)?;
                after.push_str(sections);
            }
            Scope::Project => {
                if let Some(raw) = &before
                    && markdown::current_index(raw, &after)?
                {
                    return Ok(());
                }
            }
        }
        self.changes.push(Change {
            path,
            before,
            after,
        });
        Ok(())
    }

    /// Back up each original outside the Git archive and verify it before any replacement.
    fn backup(&self, home: &Path, root: &Path) -> Result<PathBuf> {
        let backup = home
            .join(".local/share/nolan-memories/backups")
            .join(format!("before-frontmatter-{}", Uuid::now_v7()));
        policy::private_dir(&backup)?;
        for change in &self.changes {
            if let Some(text) = &change.before {
                let copy = backup.join(change.path.strip_prefix(root)?);
                policy::private_dir(copy.parent().context("missing backup directory")?)?;
                store::publish(&copy, text, false)?;
                ensure!(
                    original(&copy)? == change.before,
                    "backup verification failed"
                );
            }
        }
        Ok(backup)
    }

    /// Check for concurrent external edits and verify the resulting archive under the lock.
    fn apply(&self, root: &Path, access: &Access, written: &mut usize) -> Result<()> {
        for change in &self.changes {
            ensure!(
                original(&change.path)? == change.before,
                "notebook changed during migration"
            );
            store::publish(&change.path, &change.after, change.before.is_some())?;
            *written += 1;
        }
        let verified = Self::scan(root, access)?;
        ensure!(
            verified.changes.is_empty()
                && verified.digest.finalize() == self.digest.clone().finalize(),
            "migration verification failed"
        );
        Ok(())
    }
}

/// Restore only files still matching this operation's output, never a later manual edit.
fn rollback(changes: &[Change]) -> Result<()> {
    for change in changes.iter().rev() {
        ensure!(
            original(&change.path)?.as_ref() == Some(&change.after),
            "external change during rollback"
        );
        if let Some(text) = &change.before {
            store::publish(&change.path, text, true)?;
        } else {
            fs::remove_file(&change.path)?;
        }
    }
    Ok(())
}

/// Run only on explicit CLI request. A preview or an already current archive writes nothing.
pub fn run(home: &Path, config: &Path, root: &Path, dry_run: bool) -> Result<Report> {
    let access = policy::access(config)?;
    ensure!(
        access.modes.values().any(|mode| *mode == Mode::ReadWrite),
        "no writable memory scope"
    );
    let _guard = (!dry_run)
        .then(|| store::lock(config, &access))
        .transpose()?;
    let mut plan = Plan::scan(root, &access)?;
    if !dry_run && !plan.changes.is_empty() {
        let backup = plan.backup(home, root)?;
        ensure!(policy::access(config)? == access, "access changed; retry");
        let mut written = 0;
        if let Err(error) = plan.apply(root, &access, &mut written) {
            rollback(&plan.changes[..written])
                .with_context(|| format!("rollback incomplete; backup: {}", backup.display()))?;
            return Err(error.context("migration rolled back"));
        }
        plan.report.backup = Some(backup);
        crate::history::checkpoint(root, &access);
    }
    Ok(plan.report)
}
