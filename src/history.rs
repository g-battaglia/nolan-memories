//! Optional local snapshots of the Markdown archive. No timer, remote or sidecar state.
use crate::policy::{self, Access, Mode, Scope};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    num::NonZeroU32,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

/// Only the user's private configuration can enable automatic commits.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Leave Git entirely manual unless explicitly enabled.
    auto_commit: bool,
    /// Minimum whole hours since the current branch's last commit, including manual ones.
    interval_hours: NonZeroU32,
}

impl Default for Settings {
    /// Enabling the feature without specifying an interval means once per day.
    fn default() -> Self {
        Self {
            auto_commit: false,
            interval_hours: NonZeroU32::new(24).expect("24 is positive"),
        }
    }
}

/// Called under the archive writer lock, only after the actual operation succeeded.
pub fn checkpoint(root: &Path, access: &Access) {
    if let Some(settings) = &access.history
        && settings.auto_commit
        && commit_if_due(root, access, settings).is_err()
    {
        // Never leak Git diagnostics or turn a successful memory write into a failed tool call.
        eprintln!("Notes saved; local Git snapshot skipped. Check the memory repository.");
    }
}

/// Pin Git to this exact private checkout, even when HOME itself is a repository.
fn git(root: &Path) -> Command {
    let mut command = policy::local_git();
    command
        .current_dir(root)
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "--git-dir=.git",
            "--work-tree=.",
            "--literal-pathspecs",
            "--no-optional-locks",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "-c",
            "user.name=Nolan",
            "-c",
            "user.email=nolan@localhost",
        ]);
    command
}

/// Ask Git about the current branch only. An unborn branch is due on its first save.
fn last_commit(root: &Path, branch: &str) -> Result<Option<i64>> {
    let output = git(root)
        .args(["for-each-ref", "--format=%(committerdate:unix)", branch])
        .output()?;
    ensure!(output.status.success(), "cannot read archive history");
    let date = std::str::from_utf8(&output.stdout)?.trim();
    Ok((!date.is_empty()).then(|| date.parse()).transpose()?)
}

/// Include pending changes from every writable notebook, not unrelated files in the repo.
fn pending(root: &Path, access: &Access) -> Result<Vec<String>> {
    let mut command = git(root);
    command.args([
        "ls-files",
        "-z",
        "--modified",
        "--others",
        "--exclude-standard",
        "--",
    ]);
    for (scope, mode) in &access.modes {
        if *mode == Mode::ReadWrite {
            command.arg(match scope {
                Scope::Global => "global/MEMORY.md",
                Scope::Project => "projects/",
            });
        }
    }
    let output = command.output()?;
    ensure!(output.status.success(), "cannot list archive changes");
    Ok(String::from_utf8(output.stdout)?
        .split_terminator('\0')
        .filter(|name| managed(root, name))
        .map(str::to_owned)
        .collect())
}

/// Restrict new files to Nolan documents. Tracked deletions have no header left to check.
fn managed(root: &Path, name: &str) -> bool {
    if name != "global/MEMORY.md" {
        let Some((folder, file)) = name
            .strip_prefix("projects/")
            .and_then(|s| s.rsplit_once('/'))
        else {
            return false;
        };
        if !folder.contains('/')
            || !folder.split('/').all(policy::valid_component)
            || !(file == "MEMORY.md"
                || file
                    .strip_suffix(".md")
                    .is_some_and(|s| policy::slug(s).is_ok()))
        {
            return false;
        }
    }
    let path = root.join(name);
    if path
        .ancestors()
        .take_while(|p| *p != root)
        .any(Path::is_symlink)
    {
        return false;
    }
    match path.symlink_metadata() {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(_) => {
            policy::text(&path, 512 * 1024).is_ok_and(|text| text.starts_with("---\nnolan: 1\n"))
        }
    }
}

/// Keep maintenance bounded and keep Git output out of the MCP stream.
fn run(command: &mut Command, index: &Path) -> Result<()> {
    let mut child = command
        .env("GIT_INDEX_FILE", index)
        .stdout(Stdio::null())
        .spawn()?;
    let Some(status) = child.wait_timeout(Duration::from_secs(2))? else {
        let _ = child.kill();
        let _ = child.wait();
        anyhow::bail!("archive Git timed out");
    };
    ensure!(status.success(), "archive Git failed");
    Ok(())
}

/// Avoid inspecting notes at all while Git is busy or the interval is still running.
fn commit_if_due(root: &Path, access: &Access, settings: &Settings) -> Result<()> {
    let repo = root.join(".git");
    let meta = repo.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o022 == 0,
        "unsafe repository"
    );
    let head = policy::text(&repo.join("HEAD"), 4096)?;
    let Some(branch) = head
        .trim_end()
        .strip_prefix("ref: ")
        .filter(|s| s.starts_with("refs/heads/"))
    else {
        return Ok(()); // Never move a detached HEAD.
    };
    for marker in [
        "commondir",
        "info/sparse-checkout",
        "index.lock",
        "HEAD.lock",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
        "BISECT_LOG",
    ] {
        if repo.join(marker).try_exists()? {
            return Ok(());
        }
    }
    let last = last_commit(root, branch)?;
    let interval = i64::from(settings.interval_hours.get()) * 3600;
    if last.is_some_and(|time| jiff::Timestamp::now().as_second().saturating_sub(time) < interval) {
        return Ok(());
    }

    snapshot(root, access)
}

/// Reserve Git's index lock and stage in a copy. On failure the original stays intact.
fn snapshot(root: &Path, access: &Access) -> Result<()> {
    let repo = root.join(".git");
    let index = repo.join("index");
    ensure!(!index.is_symlink(), "unsafe index");
    let lock = repo.join("index.lock");
    File::create_new(&lock)?;
    let lock = tempfile::TempPath::try_from_path(lock)?;
    if !git(root)
        .args([
            "diff",
            "--cached",
            "--quiet",
            "--no-ext-diff",
            "--ita-visible-in-index",
        ])
        .status()?
        .success()
    {
        return Ok(()); // Staged work, conflicts or an unreadable index belong to the user.
    }
    let paths = pending(root, access)?;
    if paths.is_empty() {
        return Ok(());
    }
    if index.try_exists()? {
        fs::copy(&index, &lock)?;
    } else {
        run(git(root).args(["read-tree", "--empty"]), &lock)?;
    }
    run(git(root).args(["add", "-A", "--"]).args(paths), &lock)?;
    run(
        git(root).args([
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Update memories",
        ]),
        &lock,
    )?;
    lock.persist(index)?;
    Ok(())
}
