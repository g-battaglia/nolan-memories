//! End-to-end tests use separate processes and synthetic homes, never personal notes.
use serde_json::Value;
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

/// Private disposable installation shared by independent CLI processes.
struct Sandbox(TempDir);

impl Sandbox {
    /// A trusted project without any dependency on network services.
    fn ready() -> Self {
        let env = Self(tempfile::tempdir().unwrap());
        for args in [
            "trust",
            "link sample",
            "access project read-write",
            "access global read-write",
        ] {
            env.ok(args, "");
        }
        env
    }

    /// Run only the locally compiled binary; keep the caller's HOME out of the child.
    fn command(&self, args: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_nolan"));
        cmd.env_clear()
            .env("HOME", self.0.path())
            .env("PATH", "/usr/bin:/bin")
            .current_dir(self.0.path())
            .args(args.split_whitespace())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// Deliver literal bytes over stdin, never through a shell.
    fn run(&self, args: &str, body: &str) -> Output {
        let mut child = self.command(args).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// Assert success and return the public CLI result.
    fn ok(&self, args: &str, body: &str) -> String {
        let out = self.run(args, body);
        assert!(
            out.status.success(),
            "{args}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// Fetch the optimistic concurrency token for an existing note.
    fn version(&self, id: &str) -> String {
        let note: Value = serde_json::from_str(&self.ok(&format!("read {id} --json"), "")).unwrap();
        note["version"].as_str().unwrap().to_owned()
    }
}

/// Dotfiles links can point inside HOME, but never redirect the private notebook.
#[test]
fn private_config_in_linked_dotfiles() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    let home = env.0.path();
    let dotfiles = home.join("dotfiles");
    fs::create_dir_all(dotfiles.join(".config")).unwrap();
    git(&dotfiles, "init -q");
    symlink("dotfiles/.config", home.join(".config")).unwrap();
    env.ok("trust", "");
    env.ok("access global read", "");
    assert!(home.join(".config/nolan-memories/config.toml").is_file());
    git(
        &dotfiles,
        "check-ignore -q .config/nolan-memories/config.toml",
    );
    let config = home.join(".config/nolan-memories");
    fs::rename(&config, home.join("redirect")).unwrap();
    symlink(home.join("redirect"), &config).unwrap();
    assert!(!env.run("status", "").status.success());
    fs::remove_file(home.join(".config")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), home.join(".config")).unwrap();
    assert!(!env.run("trust", "").status.success());
    assert!(!outside.path().join("nolan-memories").exists());
}

/// No implicit trust, activation, directory creation, or global fallback.
#[test]
fn private_by_default() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    let home = env.0.path();
    assert!(env.ok("context", "").is_empty());
    assert!(!home.join(".nolan-memories").exists());
    env.ok("access global read-write", "");
    assert!(
        !env.run("save style --scope global", "private")
            .status
            .success()
    );
    env.ok("trust", "");
    env.ok("save style --scope global", "private");
    assert!(!env.run("read style", "").status.success());
    assert!(env.ok("context", "").contains("private"));
    env.ok("suspend", "");
    assert!(env.ok("context", "").is_empty());
    env.ok("resume", "");
    assert!(env.ok("context", "").contains("private"));
    env.ok("off", "");
    env.ok("resume", "");
    assert!(env.ok("context", "").is_empty());
    let config = home.join(".config/nolan-memories/config.toml");
    assert_eq!(
        fs::metadata(&config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::write(&config, "malformed = [").unwrap();
    assert!(!env.run("trust", "").status.success());
    assert_eq!(fs::read_to_string(config).unwrap(), "malformed = [");
}

/// The same key may belong to two independent notebooks; search reflects all edits.
#[test]
fn scoped_search_and_conflicts() {
    let env = Sandbox::ready();
    env.ok("save style", "Résumé\nDo not put this detail into context.");
    env.ok("save style --scope global", "Independent preference");
    let context = env.ok("context", "");
    assert!(context.contains("Résumé") && !context.contains("detail"));
    assert!(env.ok("search detail", "").contains("style"));
    assert!(env.ok("search Independent", "").is_empty());
    let v = env.version("style");
    assert!(!env.run("save style", "overwrite").status.success());
    let update = format!("save style --if-version {v}");
    env.ok(&update, "Second");
    assert!(!env.run(&update, "stale").status.success());
    assert!(env.ok("search detail", "").is_empty());
    let token = env.version("style");
    let delete = format!("delete style --if-version {token}");
    assert!(!env.run(&delete, "").status.success());
    env.ok(&format!("{delete} --yes"), "");
    assert!(env.ok("search Second", "").is_empty());
    env.ok("save style", "New identity");
    assert!(!env.run(&format!("{delete} --yes"), "").status.success());
    env.ok("link unrelated", "");
    assert!(env.ok("list", "").is_empty());
    assert!(
        env.ok("read style --scope global", "")
            .contains("Independent")
    );
}

/// Only one writer can replace a given revision, even across processes.
#[test]
fn racing_writers_and_revocation() {
    let env = Sandbox::ready();
    env.ok("save shared", "original");
    let save = format!("save shared --if-version {}", env.version("shared"));
    let results = std::thread::scope(|s| {
        let a = s.spawn(|| env.run(&save, "first"));
        let b = s.spawn(|| env.run(&save, "second"));
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|o| o.status.success()).count(), 1);
    let lock = fs::File::open(env.0.path().join(".config/nolan-memories/notes.lock")).unwrap();
    lock.lock().unwrap();
    let mut child = env.command("save blocked").spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"blocked").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    env.ok("access project read", "");
    drop(lock);
    assert!(!child.wait().unwrap().success());
    assert!(env.ok("search blocked", "").is_empty());
}

/// Configure a temporary repository without consulting user or system Git settings.
fn git(dir: &Path, args: &str) {
    let out = Command::new("git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(dir)
        .args(args.split_whitespace())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A remote identifies a space but cannot grant another clone access to it.
#[test]
fn git_identity_and_opt_outs() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    let root = env.0.path();
    git(root, "init -q");
    git(
        root,
        "remote add origin https://placeholder@example.org/org/sub/demo.git",
    );
    git(
        root,
        "-c user.name=Example -c user.email=test@example.org commit --allow-empty -qm fixture",
    );
    env.ok("trust", "");
    env.ok("link", "");
    env.ok("access project read-write", "");
    env.ok("save decision", "shared across worktrees");
    let config = fs::read_to_string(root.join(".config/nolan-memories/config.toml")).unwrap();
    assert!(config.contains("example.org/org/sub/demo") && !config.contains("placeholder"));
    git(
        root,
        "remote set-url origin git@example.org:org/sub/demo.git",
    );
    git(root, "worktree add --detach branch");
    let read = |cwd: &str| {
        env.command("context")
            .current_dir(root.join(cwd))
            .output()
            .unwrap()
            .stdout
    };
    assert!(!read("branch").is_empty());
    fs::create_dir(root.join("nested")).unwrap();
    assert!(!read("nested").is_empty());
    fs::write(
        root.join(".nolan-memories.toml"),
        "[memory]\nproject = false\n",
    )
    .unwrap();
    assert!(read("nested").is_empty());
    fs::remove_file(root.join(".nolan-memories.toml")).unwrap();
    git(root, "init -q clone");
    git(
        &root.join("clone"),
        "remote add origin git@example.org:org/sub/demo.git",
    );
    assert!(read("clone").is_empty());
    git(
        root,
        "remote set-url origin git@example.org:other/project.git",
    );
    assert!(env.ok("context", "").is_empty());
}

/// Pi input is opt-in. Derived indexes and editor sidecars never become notes.
#[test]
fn portable_import_and_export() {
    let env = Sandbox::ready();
    let root = env.0.path();
    let path = root.join("pi/projects/manual/sample");
    fs::create_dir_all(&path).unwrap();
    fs::set_permissions(root.join("pi"), fs::Permissions::from_mode(0o700)).unwrap();
    for (name, body) in [
        ("MEMORY.md", "index"),
        ("._ignored.md", "ignored"),
        ("topic.md", "café"),
    ] {
        fs::write(path.join(name), body).unwrap();
    }
    fs::create_dir_all(root.join("pi/global")).unwrap();
    fs::write(
        root.join("pi/global/MEMORY.md"),
        "## style\r\nClear answers.\r\n",
    )
    .unwrap();
    env.ok("import pi --from pi --dry-run", "");
    assert!(env.ok("list", "").is_empty());
    env.ok("import pi --from pi", "");
    env.ok("import pi --from pi --scope global", "");
    assert_eq!(env.ok("list", ""), "topic: café\n");
    assert!(env.ok("context", "").contains("Clear answers."));
    assert!(env.ok("import pi --from pi", "").contains("New notes: 0"));
    env.ok("export archive.json", "");
    env.ok("export notes --markdown", "");
    env.ok("import archive.json", "");
    env.ok("import notes --from markdown", "");
    fs::write(path.join("topic.md"), "conflict").unwrap();
    fs::write(path.join("new.md"), "other").unwrap();
    assert!(!env.run("import pi --from pi", "").status.success());
    assert_eq!(env.ok("list", ""), "topic: café\n");
    let repo = root.join(".nolan-memories");
    assert_eq!(
        fs::read_to_string(repo.join("global/MEMORY.md")).unwrap(),
        "## style\nClear answers.\n"
    );
    let project = repo.join("projects/manual/sample");
    assert_eq!(
        fs::read_to_string(project.join("MEMORY.md")).unwrap(),
        "topic: café\n"
    );
    assert_eq!(
        fs::read_to_string(project.join("topic.md")).unwrap(),
        "café\n"
    );
    assert!(!root.join(".local/share/nolan-memories").exists());
}

/// Invalid input cannot escape the notebook, leak into errors or corrupt the index.
#[test]
fn reject_unsafe_files_and_oversized_notes() {
    let env = Sandbox::ready();
    assert!(!env.run("save ../escape", "secret").status.success());
    assert!(!env.run("save invalid", "secret\x1b[31m").status.success());
    assert!(
        !env.run("save large --scope global", &"a".repeat(4096))
            .status
            .success()
    );
    assert!(env.ok("list --scope global", "").is_empty());
    let root = env.0.path();
    fs::create_dir(root.join("input")).unwrap();
    symlink(
        "../.config/nolan-memories/config.toml",
        root.join("input/leak.md"),
    )
    .unwrap();
    assert!(!env.run("import input --from markdown", "").status.success());
    env.ok("save example", "one");
    let path = root.join(".nolan-memories/projects/manual/sample/example.md");
    fs::hard_link(&path, root.join("duplicate")).unwrap();
    assert!(!env.run("list", "").status.success());
}

/// Every adapter must agree on the package, version and executable shipped by Cargo.
#[test]
fn plugin_contract() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let json = |p: &Path| serde_json::from_slice::<Value>(&fs::read(p).unwrap()).unwrap();
    let marketplace = json(&root.join(".agents/plugins/marketplace.json"));
    let plugin = &marketplace["plugins"][0];
    assert_eq!(plugin["name"], env!("CARGO_PKG_NAME"));
    assert_eq!(plugin["source"]["path"], "./plugin/chatgpt");
    for (host, file) in [
        ("chatgpt", "plugin.json"),
        ("claude", ".claude-plugin/plugin.json"),
        ("pi", "package.json"),
    ] {
        let folder = root.join("plugin").join(host);
        let manifest = json(&folder.join(file));
        assert_eq!(manifest["name"], plugin["name"]);
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        let skill = fs::read_to_string(folder.join("skills/nolan-memories/SKILL.md")).unwrap();
        assert!(skill.contains("name: nolan-memories") && skill.contains("nolan context"));
        if host == "pi" {
            assert!(
                folder
                    .join(manifest["pi"]["prompts"][0].as_str().unwrap())
                    .is_file()
            );
        } else {
            let hooks = json(&folder.join("hooks/hooks.json"));
            assert_eq!(
                hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"],
                "nolan context"
            );
        }
    }
    assert!(root.join("plugin/opencode/nolan.js").is_file());
    let env = Sandbox::ready();
    let preview: Value = serde_json::from_str(&env.ok("setup --dry-run --json", "")).unwrap();
    assert!(
        preview["path"]
            .as_str()
            .unwrap()
            .ends_with(".agents/skills/nolan-memories/SKILL.md")
    );
    assert!(env.ok("--version", "").starts_with("nolan "));
}

/// A setup preview never installs anything. Unrelated skills are not overwritten.
#[test]
fn skill_preview_and_conflicts() {
    let env = Sandbox::ready();
    let target = env.0.path().join(".agents/skills/nolan-memories");
    env.ok("setup --dry-run", "");
    assert!(!target.exists());
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("SKILL.md"), "user content").unwrap();
    assert!(!env.run("setup --dry-run", "").status.success());
    assert_eq!(
        fs::read_to_string(target.join("SKILL.md")).unwrap(),
        "user content"
    );
}

/// Never create a remote or a commit. Manual changes outrank a stale index.
#[test]
fn local_git_and_manual_edits() {
    let env = Sandbox::ready();
    env.ok("init", "");
    env.ok("init", "");
    env.ok("save example", "First line\nmore");
    let repo = env.0.path().join(".nolan-memories");
    assert_eq!(
        fs::metadata(&repo).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(repo.join(".git").is_dir());
    assert!(!repo.join(".git/index").exists());
    assert!(!repo.join(".git/refs/heads/main").exists());
    assert!(
        !fs::read_to_string(repo.join(".git/config"))
            .unwrap()
            .contains("remote")
    );
    let folder = repo.join("projects/manual/sample");
    git(&repo, "check-ignore -q projects/manual/sample/._ignored.md");
    git(&repo, "check-ignore -q config.toml");
    let files = Command::new("git")
        .args(["ls-files", "--others", "--exclude-standard"])
        .current_dir(&repo)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    let paths = String::from_utf8(files.stdout).unwrap();
    assert!(paths.contains("projects/manual/sample/example.md"));
    assert!(paths.contains("projects/manual/sample/MEMORY.md"));
    let previous = env.version("example");
    fs::write(folder.join("example.md"), "Edited by hand\n").unwrap();
    assert_eq!(env.ok("list", ""), "example: Edited by hand\n");
    assert!(
        !env.run(&format!("save example --if-version {previous}"), "stale")
            .status
            .success()
    );
    env.ok("save second", "another");
    assert_eq!(
        env.ok("list", ""),
        fs::read_to_string(folder.join("MEMORY.md")).unwrap()
    );
    assert!(!env.run("explore", "").status.success());
}

/// Global sections share a revision; malformed edits cannot suppress project notes.
#[test]
fn global_sections_preserve_siblings_and_detect_edits() {
    let env = Sandbox::ready();
    env.ok("save one --scope global", "first");
    let stale: Value = serde_json::from_str(&env.ok("read one --scope global --json", "")).unwrap();
    env.ok("save two --scope global", "second");
    assert!(
        !env.run(
            &format!(
                "save one --scope global --if-version {}",
                stale["version"].as_str().unwrap()
            ),
            "outdated"
        )
        .status
        .success()
    );
    let global = env.0.path().join(".nolan-memories/global/MEMORY.md");
    assert_eq!(
        fs::read_to_string(&global).unwrap(),
        "## one\nfirst\n\n## two\nsecond\n"
    );
    fs::write(global, "## one\nfirst\n## one\nambiguous\n").unwrap();
    assert!(!env.run("list --scope global", "").status.success());
    env.ok("save local", "project unaffected");
    assert!(env.ok("context", "").contains("project unaffected"));
}

/// Refuse symlinked storage, including a project replaced after trust was granted.
#[test]
fn reject_notebook_redirection() {
    let env = Sandbox::ready();
    env.ok("init", "");
    let root = env.0.path().join(".nolan-memories");
    symlink(env.0.path(), root.join("projects")).unwrap();
    assert!(!env.run("save leak", "blocked").status.success());
    assert!(!env.0.path().join("manual").exists());
    env.ok("save style --scope global", "permitted");
    assert!(env.ok("context", "").contains("permitted"));
    assert!(
        !env.run("save bad --scope global", "initial\n## other\ntwo")
            .status
            .success()
    );
}
