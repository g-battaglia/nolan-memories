//! Shared memory switches. Clones with the same normalized Git origin share a notebook.
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wait_timeout::ChildExt;

/// Agent-visible notebooks. A caller cannot supply an arbitrary project path.
#[derive(Clone, Copy, Debug, ValueEnum, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Personal preferences.
    Global,
    /// The notebook linked to this clone or directory.
    Project,
}

/// Ordering lets restrictions take the minimum, never grant privileges.
#[derive(
    Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, ValueEnum, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// No access.
    #[default]
    Off,
    /// Recall only.
    Read,
    /// Recall and change notes.
    ReadWrite,
}

/// Private settings, deliberately separate from portable note data.
#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Optional local history. Older installations have no Git settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git: Option<crate::history::Settings>,
    /// Pause without losing personal preferences.
    pub suspended: bool,
    /// Unspecified scopes are off.
    pub modes: BTreeMap<Scope, Mode>,
    /// Remember a disabled scope's previous mode so ON never upgrades read-only access.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub disabled: BTreeMap<Scope, Mode>,
    /// Previously saved notebook routes, not an authorization list.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub trusted: BTreeMap<String, String>,
    /// Optional manual project names override automatic discovery.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, String>,
    /// Honour existing explicit checkout exclusions.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub blocked: BTreeSet<String>,
}

impl Config {
    /// Switch one scope on or off without losing a read-only preference.
    pub fn switch(&mut self, scope: Scope, on: bool) {
        if on {
            let previous = self.disabled.remove(&scope).unwrap_or(Mode::ReadWrite);
            let current = self.modes.entry(scope).or_default();
            if *current == Mode::Off {
                *current = previous;
            }
        } else if let Some(mode) = self.modes.remove(&scope).filter(|m| *m != Mode::Off) {
            self.disabled.insert(scope, mode);
        }
    }
}

/// Effective access to the current directory only.
#[derive(Default, PartialEq, Eq, Serialize)]
pub struct Access {
    /// Effective permissions, not merely configured preferences.
    pub modes: BTreeMap<Scope, Mode>,
    /// Pin native tool calls to the clone and notebook seen at session start.
    #[serde(skip)]
    pub binding: String,
    /// Recheck the private commit policy alongside permissions under the writer lock.
    #[serde(skip)]
    pub history: Option<crate::history::Settings>,
    /// Private routing information, never included in status.
    #[serde(skip)]
    project: Option<String>,
}

impl Access {
    /// Resolve a scoped request or reject it without falling back to another space.
    pub fn space(&self, scope: Scope, required: Mode) -> Result<&str> {
        ensure!(
            self.modes.get(&scope).copied().unwrap_or_default() >= required,
            "scope unavailable or permission denied"
        );
        match scope {
            Scope::Global => Ok("global"),
            Scope::Project => self.project.as_deref().context("project not linked"),
        }
    }
}

/// Allow a user-managed `~/.config` link into private dotfiles, not a linked notebook.
pub fn config_dir(home: &Path) -> Result<PathBuf> {
    let mut root = home.join(".config");
    if root.is_symlink() {
        root = root.canonicalize()?;
        let owner = home.metadata()?.uid();
        ensure!(root.starts_with(home), "settings link outside home");
        for path in root.ancestors().take_while(|p| *p != home) {
            let meta = path.metadata()?;
            ensure!(
                meta.is_dir() && meta.uid() == owner && meta.mode() & 0o022 == 0,
                "unsafe settings link target"
            );
        }
    }
    Ok(root.join("nolan-memories"))
}

/// Create the notebook directory without ever following a symlink at its leaf.
pub fn private_dir(dir: &Path) -> Result<()> {
    let parent = dir.parent().context("missing parent")?;
    ensure!(
        !parent.ancestors().any(Path::is_symlink),
        "unsafe settings or data path"
    );
    fs::create_dir_all(parent)?;
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(dir) {
        ensure!(
            e.kind() == ErrorKind::AlreadyExists,
            "cannot create private directory"
        );
    }
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0,
        "expected a private directory (0700)"
    );
    Ok(())
}

/// Reject shared or redirected private files before reading them.
pub fn private_file(path: &Path) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0,
        "expected a private regular file (0600)"
    );
    Ok(true)
}

/// Read bounded, unlinked UTF-8 input without blocking on a FIFO.
pub fn text(path: &Path, max: u64) -> Result<String> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1, "unsafe input file");
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "input too large");
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("invalid UTF-8"))
}

/// Missing settings mean off. Never overwrite malformed preferences.
pub fn config(dir: &Path) -> Result<Config> {
    let path = dir.join("config.toml");
    if !private_file(&path)? {
        return Ok(Config::default());
    }
    toml::from_str(&text(&path, 1 << 20)?).map_err(|_| anyhow::anyhow!("invalid config.toml"))
}

/// Serialize local policy edits and replace the old settings atomically.
pub fn configure(dir: &Path, change: impl FnOnce(&mut Config) -> Result<()>) -> Result<()> {
    private_dir(dir)?;
    // Dotfiles may be tracked. Exclude the entire private directory, including this rule.
    let ignore = dir.join(".gitignore");
    if !ignore.try_exists()? {
        File::create_new(&ignore)?.write_all(b"*\n")?;
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("settings.lock"))?;
    lock.try_lock().context("settings busy; retry")?;
    let mut cfg = config(dir)?;
    change(&mut cfg)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(toml::to_string_pretty(&cfg)?.as_bytes())?;
    ensure!(
        tmp.as_file().metadata()?.len() <= 1 << 20,
        "settings too large"
    );
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join("config.toml"))?;
    Ok(())
}

/// Validate a portable note slug or manual project identifier.
pub fn slug(id: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&id.len())
            && id != "memory"
            && id.as_bytes()[0].is_ascii_alphanumeric()
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-')),
        "invalid slug"
    );
    Ok(())
}

/// Keep the caller's repository overrides, credentials and global hooks out of Git.
pub fn local_git() -> Command {
    let mut command = Command::new("git");
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Run only fixed, local Git queries. Never forward a credential-bearing error.
fn git(args: &[&str]) -> Result<String> {
    let mut child = local_git().args(args).stdout(Stdio::piped()).spawn()?;
    let Some(status) = child.wait_timeout(Duration::from_secs(2))? else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Git timed out");
    };
    if status.code() == Some(1) && args[0] == "config" {
        return Ok(String::new());
    }
    ensure!(status.success(), "cannot verify Git checkout");
    let mut output = String::new();
    child
        .stdout
        .take()
        .context("missing Git output")?
        .take(8193)
        .read_to_string(&mut output)?;
    ensure!(output.len() <= 8192, "Git output too large");
    Ok(output)
}

/// Accept portable notebook path components without hidden names or terminal escapes.
pub fn valid_component(name: &str) -> bool {
    !name.is_empty()
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Normalize SSH, SCP and HTTP origins without preserving user information.
fn remote(raw: &str) -> Option<String> {
    let (authority, path, default_port) = if let Some((scheme, url)) = raw.split_once("://") {
        let port = match scheme {
            "https" => 443,
            "http" => 80,
            "ssh" => 22,
            _ => return None,
        };
        let (host, path) = url.split_once('/')?;
        (host, path, port)
    } else {
        let (host, path) = raw.split_once(':')?;
        (host, path, 22)
    };
    if authority.contains(['/', '\\', '?', '#']) || authority.matches('@').count() > 1 {
        return None;
    }
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, port.parse::<u16>().ok()?),
        None => (host.as_str(), default_port),
    };
    if name == "manual"
        || name.len() < 2
        || name.contains("..")
        || port == 0
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || !name.as_bytes()[0].is_ascii_alphanumeric()
    {
        return None;
    }
    let path = path.strip_suffix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    if !(2..=16).contains(&path.split('/').count())
        || !path
            .split('/')
            .all(|part| part.len() <= 100 && valid_component(part))
    {
        return None;
    }
    let suffix = if port == default_port {
        String::new()
    } else {
        format!("_port_{port}")
    };
    Some(format!("{name}{suffix}/{path}"))
}

/// Find the checkout boundary without trusting Git environment overrides.
fn root(cwd: &Path) -> Result<Option<&Path>> {
    for dir in cwd.ancestors() {
        match dir.join(".git").symlink_metadata() {
            Ok(m) => {
                ensure!(m.is_dir() || m.is_file(), "unsafe .git");
                return Ok(Some(dir));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

/// Bind to the actual local clone; worktrees must have a valid reverse link.
pub fn identity() -> Result<(String, Option<String>)> {
    let cwd = std::env::current_dir()?.canonicalize()?;
    let (base, origin) = if let Some(top) = root(&cwd)? {
        let paths = git(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--absolute-git-dir",
            "--show-toplevel",
        ])?;
        let paths: Vec<_> = paths
            .lines()
            .map(fs::canonicalize)
            .collect::<std::io::Result<_>>()?;
        let [common, git_dir, checkout] = paths.as_slice() else {
            bail!("invalid checkout")
        };
        ensure!(checkout == top, "checkout mismatch");
        if common == git_dir {
            ensure!(*common == top.join(".git"), "unsupported Git layout");
        } else {
            ensure!(
                git_dir.parent() == Some(common.join("worktrees").as_path()),
                "invalid worktree"
            );
            let back = text(&git_dir.join("gitdir"), 4096)?;
            ensure!(
                git_dir.join(back.trim_end()).canonicalize()? == top.join(".git"),
                "worktree mismatch"
            );
        }
        let urls = git(&[
            "config",
            "--local",
            "--no-includes",
            "--null",
            "--get-all",
            "remote.origin.url",
        ])?;
        let origin = urls
            .strip_suffix('\0')
            .filter(|s| !s.contains('\0'))
            .and_then(remote);
        (common.clone(), origin)
    } else {
        (cwd, None)
    };
    let meta = base.metadata()?;
    let mut key = Sha256::new();
    key.update(base.as_os_str().as_encoded_bytes());
    key.update(format!(
        "\0{}:{}:{:?}:{origin:?}",
        meta.dev(),
        meta.ino(),
        meta.created().ok()
    ));
    Ok((hex(&key.finalize()), origin))
}

/// Encode a fingerprint or revision as a portable lowercase string.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(out, "{byte:02x}").expect("writing to String is infallible");
    }
    out
}

/// Only the memory subsection is meaningful in a project settings file.
#[derive(Deserialize, Default)]
struct Settings {
    /// Other Pi settings are unrelated and ignored.
    #[serde(default)]
    memory: BTreeMap<String, bool>,
}

/// Use the Git origin for portability. Without one, isolate the checkout by its local identity.
pub fn notebook_id(key: &str, origin: Option<String>) -> String {
    origin.unwrap_or_else(|| format!("manual/{key}"))
}

/// Intersect local opt-outs with private permissions; a checkout cannot enable memory.
pub fn access(dir: &Path) -> Result<Access> {
    let cfg = config(dir)?;
    if cfg.suspended || cfg.modes.values().all(|m| *m == Mode::Off) {
        return Ok(Access::default());
    }
    let (key, origin) = identity()?;
    if cfg.blocked.contains(&key) {
        return Ok(Access::default());
    }
    let mut modes = cfg.modes;
    let linked = cfg
        .trusted
        .get(&key)
        .filter(|id| !id.is_empty())
        .or_else(|| cfg.projects.get(&key));
    let project = linked.cloned().unwrap_or_else(|| notebook_id(&key, origin));
    if linked.is_some() {
        ensure!(
            project.contains('/') && project.split('/').all(valid_component),
            "invalid binding"
        );
    }
    let cwd = std::env::current_dir()?.canonicalize()?;
    for folder in std::iter::once(cwd.as_path()).chain(root(&cwd)?.filter(|r| *r != cwd)) {
        for path in [
            folder.join(".nolan-memories.toml"),
            folder.join(".pi/settings.json"),
        ] {
            if path.parent().is_some_and(|p| p.is_symlink()) {
                bail!("unsafe settings directory");
            }
            match path.symlink_metadata() {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                other => {
                    other?;
                }
            }
            let raw = text(&path, 1 << 20)?;
            let settings: Settings = if path.ends_with(".nolan-memories.toml") {
                toml::from_str(&raw).ok()
            } else {
                serde_json::from_str(&raw).ok()
            }
            .context("invalid project settings")?;
            for (name, enabled) in settings.memory {
                match name.as_str() {
                    "enabled" => {
                        if !enabled {
                            modes.clear();
                        }
                    }
                    "project" => {
                        if !enabled {
                            modes.remove(&Scope::Project);
                        }
                    }
                    "global" => {
                        if !enabled {
                            modes.remove(&Scope::Global);
                        }
                    }
                    _ => bail!("unknown memory setting"),
                }
            }
        }
    }
    modes.retain(|_, mode| *mode != Mode::Off);
    Ok(Access {
        binding: hex(&Sha256::digest(format!("{key}\0{project}"))),
        modes,
        history: cfg.git,
        project: Some(project),
    })
}
