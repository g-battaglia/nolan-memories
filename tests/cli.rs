//! End-to-end tests use separate processes and synthetic homes, never personal notes.
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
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
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_memory"));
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

/// No implicit trust, activation, directory creation, or global fallback.
#[test]
fn private_by_default() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    let home = env.0.path();
    assert!(env.ok("context", "").is_empty());
    assert!(!home.join(".local").exists());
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
    let config = home.join(".config/memory-mcp/config.toml");
    assert_eq!(
        fs::metadata(&config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::write(&config, "malformed = [").unwrap();
    assert!(!env.run("trust", "").status.success());
    assert_eq!(fs::read_to_string(config).unwrap(), "malformed = [");
}

/// The same key may belong to two independent notebooks; FTS follows every mutation.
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
    let db =
        rusqlite::Connection::open(env.0.path().join(".local/share/memory-mcp/memory.db")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut child = env.command("save blocked").spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"blocked").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    env.ok("access project read", "");
    db.execute_batch("ROLLBACK").unwrap();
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
    let config = fs::read_to_string(root.join(".config/memory-mcp/config.toml")).unwrap();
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
    fs::write(root.join(".memory.toml"), "[memory]\nproject = false\n").unwrap();
    assert!(read("nested").is_empty());
    fs::remove_file(root.join(".memory.toml")).unwrap();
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
fn portable_import_and_backup() {
    let env = Sandbox::ready();
    let root = env.0.path();
    let path = root.join("pi/projects/manual/sample");
    fs::create_dir_all(&path).unwrap();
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
    let backup = env.ok("backup --all", "");
    let db = rusqlite::Connection::open(root.join(".local/share/memory-mcp").join(backup.trim()))
        .unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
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
        "../.config/memory-mcp/config.toml",
        root.join("input/leak.md"),
    )
    .unwrap();
    assert!(!env.run("import input --from markdown", "").status.success());
    let path = root.join(".local/share/memory-mcp/memory.db");
    fs::hard_link(&path, root.join("duplicate")).unwrap();
    assert!(!env.run("list", "").status.success());
}

/// A setup preview never installs anything. Unrelated skills are not overwritten.
#[test]
fn skill_preview_and_conflicts() {
    let env = Sandbox::ready();
    let target = env.0.path().join(".agents/skills/memory");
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

/// The one-shot browser view refuses wrong URLs and never treats notes as markup.
#[test]
fn explorer_is_local_scoped_and_inert() {
    let env = Sandbox::ready();
    env.ok("save markup", "</script><em>untrusted</em>");
    env.ok("save hidden --scope global", "invisible-note");
    env.ok("access global off", "");
    let mut child = env.command("explore --no-open").spawn().unwrap();
    let mut url = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    let (address, key) = url
        .trim()
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    assert!(address.starts_with("127.0.0.1:"));
    let request = |path: &str, host: &str| {
        let mut stream = TcpStream::connect(address).unwrap();
        write!(stream, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    };
    assert!(request("wrong", address).starts_with("HTTP/1.1 404"));
    assert!(request(key, "example.org").starts_with("HTTP/1.1 404"));
    let page = request(key, address);
    assert!(page.contains("Cache-Control: no-store") && page.contains("\\u003c/script>"));
    assert!(!page.contains("<em>untrusted") && !page.contains("invisible-note"));
    assert!(child.wait().unwrap().success());
}
