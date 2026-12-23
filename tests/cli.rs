//! End-to-end tests use separate processes and synthetic homes, never personal notes.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

/// Private disposable installation shared by independent CLI processes.
struct Sandbox(TempDir);

impl Sandbox {
    /// A named notebook without any dependency on network services.
    fn ready() -> Self {
        let env = Self(tempfile::tempdir().unwrap());
        for args in ["link sample", "on"] {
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

    /// Enable the private history setting, with an optional interval override.
    fn history(&self, hours: Option<u32>) {
        let config = self.0.path().join(".config/nolan-memories/config.toml");
        let mut settings: toml::Table = fs::read_to_string(&config).unwrap().parse().unwrap();
        let mut git = toml::Table::new();
        git.insert("auto_commit".into(), true.into());
        if let Some(hours) = hours {
            git.insert("interval_hours".into(), i64::from(hours).into());
        }
        settings.insert("git".into(), git.into());
        fs::write(config, toml::to_string(&settings).unwrap()).unwrap();
    }

    /// Fetch the optimistic concurrency token for an existing note.
    fn version(&self, id: &str) -> String {
        let note: Value = serde_json::from_str(&self.ok(&format!("read {id} --json"), "")).unwrap();
        note["version"].as_str().unwrap().to_owned()
    }
}

/// Inspect the real Markdown, not the CLI's in-memory representation of a note.
fn document(path: &Path) -> (Value, String) {
    let raw = fs::read_to_string(path).unwrap();
    let (yaml, body) = raw
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---\n")
        .unwrap();
    (serde_yaml_ng::from_str(yaml).unwrap(), body.to_owned())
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

/// No implicit activation, directory creation, or global fallback.
#[test]
fn private_by_default() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    let home = env.0.path();
    assert!(env.ok("context", "").is_empty());
    assert!(!home.join(".nolan-memories").exists());
    assert!(
        !env.run("save style --scope global", "private")
            .status
            .success()
    );
    env.ok("on global", "");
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
    assert_eq!(env.ok("list --scope project", ""), "No notes yet.\n");
    assert!(
        env.ok("read style --scope global", "")
            .contains("Independent")
    );
}

/// The inventory includes restored notebooks without revealing any note text or changing links.
#[test]
fn archive_overview() {
    let env = Sandbox::ready();
    env.ok("save preference --scope global", "Private global text");
    env.ok("save release", "Private project text");
    let home = env.0.path();
    let projects = home.join(".nolan-memories/projects");
    let group = projects.join("example.org/org/team");
    fs::create_dir_all(group.join("app")).unwrap();
    fs::write(group.join("decision.md"), "Private decision").unwrap();
    fs::write(group.join("app/first.md"), "One").unwrap();
    fs::write(group.join("app/second.md"), "Two").unwrap();
    fs::write(group.join("app/MEMORY.md"), "Stale index").unwrap();
    fs::write(group.join(".hidden.md"), "hidden").unwrap();
    symlink(group.join("app"), group.join("alias")).unwrap();
    symlink(group.join("decision.md"), group.join("redirect.md")).unwrap();
    fs::hard_link(group.join("app/second.md"), group.join("duplicate.md")).unwrap();
    // Neither end of a shared file is a valid notebook entry.
    let expected = json!({"global":1,"total":4,"project_notes":3,"projects":{
        "manual/sample":1,"example.org/org/team":1,"example.org/org/team/app":1
    }});
    let fresh = home.join("fresh");
    fs::create_dir(&fresh).unwrap();
    let config = home.join(".config/nolan-memories/config.toml");
    let before = fs::read(&config).unwrap();
    let run = |args: &str| {
        let output = env.command(args).current_dir(&fresh).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(
        serde_json::from_str::<Value>(&run("overview --json")).unwrap(),
        expected
    );
    let recap = run("overview");
    assert!(recap.contains("example.org/org/team/app") && !recap.contains("Private"));
    assert_eq!(run("list"), recap);
    assert_eq!(
        env.ok("list", ""),
        recap,
        "same inventory from a nonempty project"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&run("list --json")).unwrap(),
        expected
    );
    assert_eq!(run("list --scope project --json"), "[]\n");
    assert!(run("list --scope global").contains("Private global text"));
    assert!(!run("context").contains("Private project text"));
    assert_eq!(fs::read(config).unwrap(), before);
    fs::remove_file(group.join("duplicate.md")).unwrap();
    assert!(run("overview").contains("Notes: 5"));
}

/// Opt-outs apply to metadata as well as scoped reads; disabled is different from empty.
#[test]
fn overview_respects_restrictions() {
    let env = Sandbox::ready();
    env.ok("save style --scope global", "Preference");
    env.ok("save build", "Local");
    let overview = || serde_json::from_str::<Value>(&env.ok("overview --json", "")).unwrap();
    let settings = env.0.path().join(".nolan-memories.toml");
    fs::write(&settings, "[memory]\nproject = false\n").unwrap();
    assert_eq!(
        overview(),
        json!({"global":1,"project_notes":null,"projects":null,"total":1})
    );
    fs::write(&settings, "[memory]\nglobal = false\n").unwrap();
    assert_eq!(
        overview(),
        json!({"global":null,"project_notes":1,"projects":{"manual/sample":1},"total":1})
    );
    fs::remove_file(&settings).unwrap();
    env.ok("suspend", "");
    assert!(overview()["total"].is_null());
    env.ok("resume", "");
    assert_eq!(overview()["total"], 2);
    env.ok("untrust", "");
    assert!(overview()["projects"].is_null());
    env.ok("off", "");
    assert!(overview()["global"].is_null());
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
fn git(dir: &Path, args: &str) -> String {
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
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

/// No setup writes on list, even outside Git. Only a successful first save creates a notebook.
#[test]
fn automatic_project_without_git() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    let root = env.0.path();
    assert!(env.ok("list", "").contains("off"));
    assert_eq!(env.ok("list --scope project --json", ""), "[]\n");
    assert!(!root.join(".config").exists());
    env.ok("access project read", "");
    assert!(env.ok("list", "").contains("Projects: 0"));
    assert!(!root.join(".nolan-memories").exists());
    assert!(!env.run("save one", "blocked").status.success());
    env.ok("access project read-write", "");
    assert!(
        !env.run("save one --if-version stale", "blocked")
            .status
            .success()
    );
    assert!(!root.join(".nolan-memories").exists());
    env.ok("save one", "Local note");
    assert_eq!(env.ok("list --scope project", ""), "one: Local note\n");
    fs::create_dir(root.join("another")).unwrap();
    let other = env
        .command("list --scope project --json")
        .current_dir(root.join("another"))
        .output()
        .unwrap();
    assert_eq!(other.stdout, b"[]\n");
    env.ok("untrust", "");
    assert!(env.ok("context", "").is_empty());
    assert!(!env.run("save denied", "blocked").status.success());
    env.ok("trust", "");
    assert!(env.ok("read one", "").contains("Local note"));
}

/// Matching origins share restored notes without recording individual clones.
#[test]
fn automatic_git_discovery() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    let root = env.0.path();
    for folder in [root.to_owned(), root.join("clone")] {
        fs::create_dir_all(&folder).unwrap();
        git(&folder, "init -q");
        git(
            &folder,
            "remote add origin https://example.org/team/project.git",
        );
    }
    env.ok("access project read-write", "");
    let clone = |args: &str| {
        env.command(args)
            .current_dir(root.join("clone"))
            .output()
            .unwrap()
    };
    let config = root.join(".config/nolan-memories/config.toml");
    let before = fs::read(&config).unwrap();
    assert_eq!(clone("list --scope project --json").stdout, b"[]\n");
    env.ok("save design", "First clone");
    assert!(
        root.join(".nolan-memories/projects/example.org/team/project/design.md")
            .is_file()
    );
    assert_eq!(
        clone("list --scope project").stdout,
        b"design: First clone\n"
    );
    assert!(String::from_utf8_lossy(&clone("context").stdout).contains("First clone"));
    assert_eq!(fs::read(config).unwrap(), before);
    fs::write(
        root.join("clone/.nolan-memories.toml"),
        "[memory]\nproject=false",
    )
    .unwrap();
    assert!(!clone("read design").status.success());
    assert!(env.ok("read design", "").contains("First clone"));
    assert!(!root.join(".nolan-memories/.git/index").exists());
}

/// CLI and agents share switches without ever upgrading a read-only preference.
#[test]
fn switches_preserve_read_only_and_respect_opt_outs() {
    let env = Sandbox(tempfile::tempdir().unwrap());
    env.ok("on", "");
    let context: Value = serde_json::from_str(&env.ok("context --json", "")).unwrap();
    let command = format!(
        "tool memory_write --binding {}",
        context["binding"].as_str().unwrap()
    );
    env.ok(
        &command,
        r#"{"scope":"global","id":"prefs","action":"save","text":"Private preference"}"#,
    );
    env.ok("save release", "Project content");
    assert!(env.ok("context", "").contains("Private preference"));
    env.ok("access global read", "");
    env.ok("off global", "");
    assert!(!env.ok("context", "").contains("Private preference"));
    assert!(env.ok("context", "").contains("Project content"));
    env.ok("on global", "");
    env.ok("off", "");
    env.ok("on", "");
    assert!(env.run("read prefs --scope global", "").status.success());
    assert!(
        !env.run("save new --scope global", "blocked")
            .status
            .success()
    );
    env.ok("save new", "allowed");
    fs::write(
        env.0.path().join(".nolan-memories.toml"),
        "[memory]\nenabled=false\n",
    )
    .unwrap();
    assert!(env.ok("context", "").is_empty());
    assert!(
        !env.run(
            &command,
            r#"{"scope":"global","id":"other","action":"save","text":"Blocked"}"#
        )
        .status
        .success()
    );
}

/// An origin identifies the same notebook in a worktree or another clone.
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
    env.ok("on project", "");
    env.ok("save decision", "shared across worktrees");
    let config = fs::read_to_string(root.join(".config/nolan-memories/config.toml")).unwrap();
    assert!(!config.contains("example.org") && !config.contains("placeholder"));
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
    assert_eq!(read("clone"), read("branch"));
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
    assert_eq!(env.ok("list --scope project --json", ""), "[]\n");
    env.ok("import pi --from pi", "");
    env.ok("import pi --from pi --scope global", "");
    assert_eq!(env.ok("list --scope project", ""), "topic: café\n");
    assert!(env.ok("context", "").contains("Clear answers."));
    assert!(env.ok("import pi --from pi", "").contains("New notes: 0"));
    env.ok("export archive.json", "");
    env.ok("export notes --markdown", "");
    env.ok("import archive.json", "");
    env.ok("import notes --from markdown", "");
    fs::write(path.join("topic.md"), "conflict").unwrap();
    fs::write(path.join("new.md"), "other").unwrap();
    assert!(!env.run("import pi --from pi", "").status.success());
    assert_eq!(env.ok("list --scope project", ""), "topic: café\n");
    let repo = root.join(".nolan-memories");
    let (global, body) = document(&repo.join("global/MEMORY.md"));
    assert_eq!(global["scope"], "global");
    assert_eq!(
        body,
        "# Global memory\n\n- [style](#style)\n\n## style\nClear answers.\n"
    );
    let project = repo.join("projects/manual/sample");
    let (index, links) = document(&project.join("MEMORY.md"));
    assert_eq!(index["note_count"], 1);
    assert_eq!(links, "# Project memory\n\n- [topic](topic.md) — café\n");
    let original = document(&project.join("topic.md"));
    assert_eq!(original.1, "café\n");
    assert_eq!(document(&root.join("notes/topic.md")), original);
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
    assert_eq!(env.ok("list --scope global --json", ""), "[]\n");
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
    assert!(!env.run("list --scope project", "").status.success());
}

/// A single snapshot is shared by the CLI and hooks, with summaries only in both scopes.
#[test]
fn compact_snapshot_is_stable_and_searchable() {
    let env = Sandbox::ready();
    let event = r#"{"hook_event_name":"SessionStart"}"#;
    assert!(env.ok("hook", event).is_empty());
    for i in 0..5 {
        env.ok(
            &format!("save global-{i} --scope global"),
            &format!("Preference {i}\nGlobal details"),
        );
        env.ok(
            &format!("save project-{i}"),
            &format!("Decision {i}\nProject details-{i}"),
        );
    }
    let snapshot = env.ok("context", "");
    assert_eq!(snapshot, env.ok("hook", event));
    let json: Value = serde_json::from_str(&env.ok("context --json", "")).unwrap();
    assert_eq!(json["context"], snapshot.trim_end());
    assert!(snapshot.len() <= 1024);
    assert_eq!(snapshot.matches("Preference").count(), 3);
    assert_eq!(snapshot.matches("Decision").count(), 4);
    assert!(snapshot.contains("+2\nProject") && snapshot.contains("+1\nSearch"));
    assert!(snapshot.contains("Decision 4\nproject-3: Decision 3"));
    assert!(!snapshot.contains("details") && !snapshot.contains("project-0"));
    assert_eq!(snapshot.matches("memory_read").count(), 1);
    assert_eq!(env.ok("search details-0", ""), "project-0: Decision 0\n");
    let token = env.version("project-0");
    assert_eq!(
        env.ok("context", ""),
        snapshot,
        "usage is not a content edit"
    );
    env.ok(
        &format!("save project-0 --if-version {token}"),
        "Correction\nFull rationale",
    );
    let next = env.ok("context", "");
    assert!(next.contains("project-0: Correction\nproject-4:"));
    assert!(!next.contains("project-1:") && !next.contains("Full rationale"));
    env.ok("off global", "");
    assert!(!env.ok("context", "").contains("Global"));
}

/// Even four-byte characters, long slugs and unbroken words cannot overflow the prefix.
#[test]
fn snapshot_unicode_and_write_advice() {
    let env = Sandbox::ready();
    let ctx: Value = serde_json::from_str(&env.ok("context --json", "")).unwrap();
    let cmd = format!(
        "tool memory_write --binding {}",
        ctx["binding"].as_str().unwrap()
    );
    let title = format!("Keep this thought {}", "🪐".repeat(130));
    let body = format!("{title}\nUnabridged details");
    let input = json!({"scope":"project","id":"topic","action":"save","text":body});
    assert!(
        env.ok(&cmd, &input.to_string())
            .starts_with("Saved. For future notes")
    );
    let before: Value = serde_json::from_str(&env.ok("read topic --json", "")).unwrap();
    assert_eq!(before["body"], body);
    assert!(env.ok("context", "").contains("topic: Keep this thought…"));
    let update = json!({"scope":"project","id":"topic","action":"save","text":"é".repeat(120),"version":before["version"]});
    assert_eq!(env.ok(&cmd, &update.to_string()), "Saved.\n");
    let after: Value = serde_json::from_str(&env.ok("read topic --json", "")).unwrap();
    assert_eq!(before["metadata"]["id"], after["metadata"]["id"]);
    assert_ne!(before["version"], after["version"]);
    for scope in ["global", "project"] {
        for i in 0..5 {
            let id = format!("{}{i}", "a".repeat(63));
            env.ok(
                &format!("save {id} --scope {scope}"),
                &"🪐".repeat(if i == 4 { 121 } else { 120 }),
            );
        }
    }
    let snapshot = env.ok("hook", r#"{"hook_event_name":"SessionStart"}"#);
    assert!(snapshot.len() <= 1024);
    assert!(snapshot.contains("Global [read-write]") && snapshot.contains("Project [read-write]"));
    assert_eq!(
        snapshot.matches(&format!("{}4\n", "a".repeat(63))).count(),
        2
    );
    assert!(!snapshot.contains('�'));
}

/// Legacy notes tie by slug, and an exact ID beyond fifty body matches still wins.
#[test]
fn search_ranks_the_whole_notebook_before_limiting() {
    let env = Sandbox::ready();
    env.ok("init", "");
    let dir = env.0.path().join(".nolan-memories/projects/manual/sample");
    fs::create_dir_all(&dir).unwrap();
    for i in 0..60 {
        fs::write(dir.join(format!("a{i:02}.md")), "Summary\nNeedle in body").unwrap();
    }
    fs::write(dir.join("needle.md"), "Exact ID").unwrap();
    fs::write(dir.join("z.md"), "Title NEEDLE").unwrap();
    let snapshot = env.ok("context", "");
    assert!(snapshot.contains("a00: Summary\na01: Summary"));
    assert!(snapshot.contains("+58\n") && !snapshot.contains("needle:"));
    let result = env.ok("search NeEdLe", "");
    assert!(result.starts_with("needle: Exact ID\nz: Title NEEDLE\n"));
    assert_eq!(result.lines().count(), 50);
    assert_eq!(env.ok("context", ""), snapshot);
    assert_eq!(
        fs::read_to_string(dir.join("needle.md")).unwrap(),
        "Exact ID"
    );
}

/// Every adapter must agree on the package, version and executable shipped by Cargo.
#[test]
fn plugin_contract() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let json = |p: &Path| serde_json::from_slice::<Value>(&fs::read(p).unwrap()).unwrap();
    let root = root.join("plugins");
    let marketplace = json(&root.join("chatgpt/.claude-plugin/marketplace.json"));
    let plugin = &marketplace["plugins"][0];
    assert_eq!(plugin["name"], env!("CARGO_PKG_NAME"));
    assert_eq!(plugin["source"]["path"], "./");
    for (host, file) in [
        ("chatgpt", ".codex-plugin/plugin.json"),
        ("claude", ".claude-plugin/plugin.json"),
        ("pi", "package.json"),
    ] {
        let folder = root.join(host);
        let manifest = json(&folder.join(file));
        assert_eq!(manifest["name"], plugin["name"]);
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        if host == "pi" {
            for key in ["extensions", "prompts"] {
                assert!(
                    folder
                        .join(manifest["pi"][key][0].as_str().unwrap())
                        .is_file()
                );
            }
            continue;
        }
        let skill = fs::read_to_string(folder.join("skills/nolan-memories/SKILL.md")).unwrap();
        assert!(skill.contains("memory_read") && skill.contains("memory_write"));
        let hooks = json(&folder.join("hooks/hooks.json"));
        for event in ["SessionStart", "PreToolUse"] {
            assert_eq!(
                hooks["hooks"][event][0]["hooks"][0]["command"],
                "nolan hook"
            );
        }
        let mcp = json(&folder.join(".mcp.json"));
        assert_eq!(
            mcp["mcpServers"]["nolan"],
            json!({"type":"stdio", "command":"nolan", "args":["mcp"]})
        );
    }
    assert!(root.join("opencode/nolan.js").is_file());
}

/// Hooks omit child sessions and explicitly deny plan writes without granting reads.
#[test]
fn session_hooks() {
    let env = Sandbox::ready();
    env.ok("save example", "Synthetic note");
    let start = r#"{"hook_event_name":"SessionStart"}"#;
    assert!(env.ok("hook", start).contains("Synthetic note"));
    let mismatch = env.run("hook", r#"{"hook_event_name":"SessionStart","cwd":"/"}"#);
    assert!(!mismatch.status.success() && mismatch.stdout.is_empty());
    assert!(
        env.ok(
            "hook",
            r#"{"hook_event_name":"SessionStart","agent_id":"worker"}"#
        )
        .is_empty()
    );
    let write = r#"{"hook_event_name":"PreToolUse","tool_name":"mcp__nolan__memory_write","permission_mode":"plan"}"#;
    assert!(env.ok("hook", write).contains("deny"));
    assert!(env.ok("hook", &write.replace("write", "read")).is_empty());
    env.ok("off", "");
    assert!(env.ok("hook", start).is_empty());
}

/// Exercise real stdio framing, conflicts, revocation and relinking on a live connection.
#[test]
fn mcp_session() {
    let env = Sandbox::ready();
    let mut child = env.command("mcp").spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut request = |method: &str, params: Value| {
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":"test","method":method,"params":params})
        )
        .unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], "test");
        response
    };
    let init = request("initialize", json!({"protocolVersion":"2025-06-18"}));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let catalogue = request("tools/list", json!({}));
    let tools = catalogue["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    let guide = init["result"]["instructions"].as_str().unwrap();
    let descriptions: String = tools
        .iter()
        .map(|t| t["description"].as_str().unwrap())
        .collect();
    assert!(descriptions.contains("this project only") && descriptions.contains("update matches"));
    for host in ["chatgpt", "claude"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("plugins/{host}/skills/nolan-memories/SKILL.md"));
        let skill = fs::read_to_string(path).unwrap();
        let hint = skill
            .lines()
            .find(|line| line.starts_with("description:"))
            .unwrap();
        assert!(guide.len() + descriptions.len() + hint.len() <= 700);
    }
    let mut call =
        |name: &str, args: Value| request("tools/call", json!({"name":name,"arguments":args}));
    let save = json!({"scope":"project","id":"one","action":"save","text":"Synthetic"});
    assert_eq!(
        call("memory_write", save.clone())["result"]["isError"],
        false
    );
    assert_eq!(
        call("memory_write", save.clone())["result"]["isError"],
        true
    );
    assert!(call("trust", json!({}))["error"].is_object());
    let read = json!({"scope":"project","id":"one"});
    let note = call("memory_read", read.clone());
    assert!(
        note["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Synthetic")
    );
    env.ok("access project read", "");
    assert_eq!(
        call(
            "memory_write",
            json!({"scope":"project","id":"two","action":"save","text":"Blocked"})
        )["result"]["isError"],
        true
    );
    env.ok("link another", "");
    assert_eq!(
        call("memory_read", json!({"scope":"project"}))["result"]["isError"],
        true
    );
    env.ok("off", "");
    assert_eq!(call("memory_read", read)["result"]["isError"], true);
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

/// Hidden tools are not callable, and notifications cannot cause side effects.
#[test]
fn mcp_read_only() {
    let env = Sandbox::ready();
    let input = r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_write","arguments":{"scope":"project","action":"save","id":"x","text":"blocked"}}}
"#;
    let output = env.ok("mcp --read-only", input);
    assert_eq!(output.lines().count(), 3);
    assert!(output.contains("memory_read") && !output.contains("memory_write"));
    assert!(output.contains("-32602"));
    assert_eq!(env.ok("list --scope project --json", ""), "[]\n");
    env.ok("off", "");
    assert!(!env.ok("mcp", input).contains("memory_read"));
}

/// The first save creates a private snapshot. Manual commits also reset the interval.
#[test]
fn automatic_history_interval() {
    let env = Sandbox::ready();
    let repo = env.0.path().join(".nolan-memories");
    env.history(None);
    env.ok("off global", "");
    env.ok("on global", "");
    env.ok("save example", "First");
    assert_eq!(git(&repo, "log -1 --format=%s"), "Update memories");
    assert_eq!(git(&repo, "remote"), "");
    assert_eq!(
        git(&repo, "ls-tree -r --name-only HEAD"),
        "projects/manual/sample/MEMORY.md\nprojects/manual/sample/example.md"
    );
    git(&repo, "diff --cached --exit-code");
    env.ok("save other --scope global", "Second");
    assert_eq!(git(&repo, "rev-list --count HEAD"), "1");

    // A real two-hour-old commit is too recent for the default, but due at one hour.
    let past = jiff::Timestamp::now().as_second() - 7200;
    assert!(
        Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_COMMITTER_DATE", format!("@{past} +0000"))
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "--allow-empty",
                "-qm",
                "Manual"
            ])
            .status()
            .unwrap()
            .success()
    );
    env.ok("save pending", "Third");
    assert_eq!(git(&repo, "log -1 --format=%s"), "Manual");
    env.history(Some(1));
    let version = env.version("example");
    assert_eq!(
        git(&repo, "log -1 --format=%s"),
        "Manual",
        "reads do not trigger commits"
    );
    env.ok(&format!("save example --if-version {version}"), "First");
    assert_eq!(
        git(&repo, "log -1 --format=%s"),
        "Manual",
        "an identical save is not a write"
    );
    env.ok(&format!("delete example --yes --if-version {version}"), "");
    assert_eq!(git(&repo, "rev-list --count HEAD"), "3");
    assert_eq!(
        git(&repo, "ls-tree -r --name-only HEAD"),
        "global/MEMORY.md\nprojects/manual/sample/MEMORY.md\nprojects/manual/sample/pending.md"
    );
    git(&repo, "diff HEAD --exit-code");
    env.history(Some(0));
    assert!(!env.run("status", "").status.success());
}

/// Agent writes use the same local-only history and cannot capture unrelated files or scopes.
#[test]
fn automatic_history_scope_and_tools() {
    let env = Sandbox::ready();
    let repo = env.0.path().join(".nolan-memories");
    env.ok("save private --scope global", "Not writable later");
    env.ok("save original", "Older note");
    env.ok("access global read", "");
    env.history(None);
    let folder = repo.join("projects/manual/sample");
    fs::write(folder.join("scratch.md"), "Unrelated").unwrap();
    fs::write(folder.join("other.txt"), "Unrelated").unwrap();
    let sibling = repo.join("projects/manual/sibling");
    fs::create_dir(&sibling).unwrap();
    symlink("../sample/original.md", sibling.join("link.md")).unwrap();
    let hooks = repo.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("post-commit");
    fs::write(&hook, "#!/bin/sh\ntouch unexpected\n").unwrap();
    fs::set_permissions(hook, fs::Permissions::from_mode(0o700)).unwrap();
    let context: Value = serde_json::from_str(&env.ok("context --json", "")).unwrap();
    let cmd = format!(
        "tool memory_write --binding {}",
        context["binding"].as_str().unwrap()
    );
    let args = r#"{"scope":"project","id":"topic","action":"save","text":"Decision"}"#;
    assert!(
        !env.run(&format!("{cmd} --read-only"), args)
            .status
            .success()
    );
    assert!(!repo.join(".git/index").exists());
    assert_eq!(env.ok(&cmd, args), "Saved.\n");
    assert_eq!(
        git(&repo, "ls-tree -r --name-only HEAD"),
        "projects/manual/sample/MEMORY.md\nprojects/manual/sample/original.md\nprojects/manual/sample/topic.md"
    );
    assert!(!repo.join("unexpected").exists());
}

/// Busy, staged or broken repositories must not block a save or pollute the real index.
#[test]
fn automatic_history_preserves_user_work() {
    let env = Sandbox::ready();
    let repo = env.0.path().join(".nolan-memories");
    env.history(None);
    env.ok("init", "");
    let head = repo.join(".git/refs/heads/main");
    for marker in ["index.lock", "MERGE_HEAD", "rebase-merge"] {
        let path = repo.join(".git").join(marker);
        fs::write(&path, "Busy").unwrap();
        env.ok(
            &format!("save busy-{}", marker.to_lowercase().replace('.', "-")),
            "Still saved",
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "Busy");
        assert!(!head.exists());
        fs::remove_file(path).unwrap();
    }
    git(&repo, "add .gitignore");
    let index = repo.join(".git/index");
    let staged = fs::read(&index).unwrap();
    env.ok("save staged", "Saved with user staging");
    assert_eq!(fs::read(&index).unwrap(), staged);
    assert!(!head.exists());
    git(&repo, "rm --cached -q .gitignore");
    let clean = fs::read(&index).unwrap();
    let branch_lock = repo.join(".git/refs/heads/main.lock");
    fs::write(&branch_lock, "Busy").unwrap();
    assert_eq!(
        env.ok("save retry", "Saved despite Git failure"),
        "Saved.\n"
    );
    assert_eq!(fs::read(&index).unwrap(), clean);
    assert!(!repo.join(".git/index.lock").exists());
    assert!(!head.exists());
    fs::remove_file(branch_lock).unwrap();
    env.ok("save next", "Try again");
    assert!(
        git(&repo, "show HEAD:projects/manual/sample/retry.md")
            .contains("Saved despite Git failure")
    );
}

/// By default Git is manual. Manual changes outrank a stale index.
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
    assert_eq!(
        env.ok("list --scope project", ""),
        "example: Edited by hand\n"
    );
    assert!(
        !env.run(&format!("save example --if-version {previous}"), "stale")
            .status
            .success()
    );
    env.ok("save second", "another");
    let (index, links) = document(&folder.join("MEMORY.md"));
    assert_eq!(index["scope"], "project");
    assert_eq!(index["note_count"], 2);
    assert!(index["generated_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(
        links,
        "# Project memory\n\n- [example](example.md) — Edited by hand\n- [second](second.md) — another\n"
    );
    assert_eq!(
        env.ok("list --scope project", ""),
        "example: Edited by hand\nsecond: another\n"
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
    let (header, body) = document(&global);
    assert_eq!(header["notes"]["one"]["read_count"], 1);
    assert_eq!(header["notes"]["two"]["read_count"], 0);
    assert_eq!(
        body,
        "# Global memory\n\n- [one](#one)\n- [two](#two)\n\n## one\nfirst\n\n## two\nsecond\n"
    );
    fs::write(global, "## one\nfirst\n## one\nambiguous\n").unwrap();
    assert!(!env.run("list --scope global", "").status.success());
    env.ok("save local", "project unaffected");
    assert!(env.ok("context", "").contains("project unaffected"));
}

/// Full recalls count once; previews and metadata-only writes cannot invalidate an edit token.
#[test]
fn automatic_usage_and_revisions() {
    let env = Sandbox::ready();
    let dir = env.0.path().join(".nolan-memories/projects/manual/sample");
    let file = dir.join("decision.md");
    env.ok("save decision", "First line\nExtra detail");
    let (initial, body) = document(&file);
    assert_eq!(body, "First line\nExtra detail\n");
    assert_eq!(initial["slug"], "decision");
    let id = uuid::Uuid::parse_str(initial["id"].as_str().unwrap()).unwrap();
    assert_eq!(id.get_version_num(), 7);
    assert_eq!(initial["scope"], "project");
    assert_eq!(initial["read_count"], 0);
    assert_eq!(initial["update_count"], 0);
    assert!(initial["last_read_at"].is_null());
    assert!(initial["created_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(initial["created_at"], initial["updated_at"]);
    assert_eq!(env.ok("list --scope project", ""), "decision: First line\n");
    assert!(env.ok("search read_count", "").is_empty());
    assert!(!env.ok("context", "").contains("created_at"));
    env.ok("export backup.json", "");
    assert!(!env.run("read missing", "").status.success());
    assert_eq!(document(&file).0, initial);

    let version = env.version("decision");
    let context: Value = serde_json::from_str(&env.ok("context --json", "")).unwrap();
    let tool = format!(
        "tool memory_read --binding {}",
        context["binding"].as_str().unwrap()
    );
    env.ok(&tool, r#"{"scope":"project","query":"detail"}"#);
    let args = r#"{"scope":"project","id":"decision"}"#;
    let reply: Value = serde_json::from_str(&env.ok(&tool, args)).unwrap();
    assert_eq!(reply["version"], version);
    assert_eq!(reply["body"], "First line\nExtra detail");
    assert_eq!(reply["metadata"]["read_count"], 2);
    let (read, contents) = document(&file);
    assert_eq!(contents, body);
    assert_eq!(read["read_count"], 2);
    assert!(read["last_read_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(read["updated_at"], initial["updated_at"]);
    let save = format!("save decision --if-version {version}");
    env.ok(&save, &body);
    assert_eq!(document(&file).0, read);
    env.ok(&save, "Changed");
    let (edited, _) = document(&file);
    assert_eq!(edited["id"], initial["id"]);
    assert_eq!(edited["update_count"], 1);
    assert_eq!(edited["read_count"], 2);
    assert_eq!(edited["created_at"], initial["created_at"]);
    assert_eq!(edited["last_read_at"], read["last_read_at"]);
    assert!(!env.run(&save, "stale").status.success());
    assert_eq!(document(&file).0, edited);
    let token = env.version("decision");
    env.ok(&format!("delete decision --if-version {token} --yes"), "");
    let (index, links) = document(&dir.join("MEMORY.md"));
    assert_eq!(index["note_count"], 0);
    assert!(!links.contains("decision"));
}

/// The lock makes independent CLI processes contribute exactly one read each.
#[test]
fn concurrent_recalls_preserve_content_tokens() {
    let env = Sandbox::ready();
    for scope in ["project", "global"] {
        env.ok(&format!("save topic --scope {scope}"), "Original");
        let cmd = format!("read topic --scope {scope} --json");
        let versions = std::thread::scope(|s| {
            let calls: Vec<_> = (0..5).map(|_| s.spawn(|| env.ok(&cmd, ""))).collect();
            calls
                .into_iter()
                .map(|c| serde_json::from_str::<Value>(&c.join().unwrap()).unwrap())
                .collect::<Vec<_>>()
        });
        assert!(
            versions
                .iter()
                .all(|note| note["version"] == versions[0]["version"])
        );
        let version = versions[0]["version"].as_str().unwrap();
        env.ok(
            &format!("save topic --scope {scope} --if-version {version}"),
            "Updated",
        );
        let list: Value =
            serde_json::from_str(&env.ok(&format!("list --scope {scope} --json"), "")).unwrap();
        assert_eq!(list[0]["metadata"]["read_count"], 5);
        assert_eq!(list[0]["metadata"]["update_count"], 1);
    }
}

/// Old notes upgrade lazily; restricted reads never migrate files or touch their counters.
#[test]
fn legacy_markdown_and_read_only_recalls() {
    let env = Sandbox::ready();
    env.ok("save sibling", "Unrelated");
    let file = env
        .0
        .path()
        .join(".nolan-memories/projects/manual/sample/legacy.md");
    let body = "---\r\ntitle: Existing YAML\r\n---\r\n\r\nA manual note.  \r\n";
    fs::write(&file, body).unwrap();
    env.ok("access project read", "");
    let version = env.version("legacy");
    assert_eq!(fs::read_to_string(&file).unwrap(), body);
    env.ok("access project read-write", "");
    let requests = r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_read","arguments":{"scope":"project","id":"legacy"}}}
"#;
    assert!(
        env.ok("mcp --read-only", requests)
            .contains("A manual note")
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), body);
    assert!(env.ok("mcp", requests).contains("A manual note"));
    let (header, restored) = document(&file);
    assert_eq!(header["read_count"], 1);
    assert_eq!(restored, body);
    assert_eq!(version, env.version("legacy"));
    assert_eq!(document(&file).0["read_count"], 2);
    let malformed = "---\nnolan: 1\nread_count: not-a-number\n---\nPrivate body\n";
    fs::write(&file, malformed).unwrap();
    assert!(!env.run("read legacy", "").status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), malformed);
}

/// Global migration keeps the source sections and tracks each heading independently.
#[test]
fn legacy_global_recall_preserves_siblings() {
    let env = Sandbox::ready();
    env.ok("save first --scope global", "Temporary");
    let path = env.0.path().join(".nolan-memories/global/MEMORY.md");
    let sections = "## first\r\nOne\r\n\r\n## second\r\nTwo\r\n";
    fs::write(&path, format!("\n{sections}")).unwrap();
    let token = env.version("first --scope global");
    assert_eq!(token, env.version("second --scope global"));
    let (header, body) = document(&path);
    assert!(body.ends_with(sections));
    assert_eq!(header["notes"]["first"]["read_count"], 1);
    assert_eq!(header["notes"]["second"]["read_count"], 1);
    env.ok(
        &format!("save first --scope global --if-version {token}"),
        "Changed",
    );
    let (updated, _) = document(&path);
    assert_eq!(updated["notes"]["second"], header["notes"]["second"]);
    assert_eq!(updated["notes"]["first"]["update_count"], 1);
    let before = fs::read(&path).unwrap();
    assert!(!env.run("read missing --scope global", "").status.success());
    env.ok("access global read", "");
    env.ok("read first --scope global", "");
    assert_eq!(fs::read(path).unwrap(), before);
}

/// Model-supplied text cannot set counters; restoring an archive preserves history.
#[test]
fn metadata_round_trip_and_body_isolation() {
    let env = Sandbox::ready();
    let body = "---\nnolan: 1\nread_count: 900\n---\nThis is just text.";
    env.ok("save demo", body);
    let note: Value = serde_json::from_str(&env.ok("read demo --json", "")).unwrap();
    assert_eq!(note["metadata"]["read_count"], 1);
    assert_eq!(note["body"], body);
    env.ok("export backup.json", "");
    env.ok("export backup --markdown", "");
    for source in ["backup.json", "backup --from markdown"] {
        let version = env.version("demo");
        env.ok(&format!("delete demo --if-version {version} --yes"), "");
        env.ok(&format!("import {source}"), "");
        let list: Value = serde_json::from_str(&env.ok("list --scope project --json", "")).unwrap();
        assert_eq!(list[0]["metadata"], note["metadata"]);
    }
    let large = "x".repeat(16 * 1024 - 1);
    env.ok("save large", &large);
    let note: Value = serde_json::from_str(&env.ok("read large --json", "")).unwrap();
    assert_eq!(note["body"], large);
}

/// An upgrade is archive-wide, preserves original bytes and assigns each logical note one UUID.
#[test]
fn migrate_archive_with_verified_backup() {
    let env = Sandbox::ready();
    env.ok("init", "");
    let home = env.0.path();
    let root = home.join(".nolan-memories");
    let global = root.join("global/MEMORY.md");
    let project = root.join("projects/manual/sample");
    let other = root.join("projects/example.org/group/repo");
    for dir in [root.join("global"), project.clone(), other.clone()] {
        fs::create_dir_all(dir).unwrap();
    }
    let sections = "## shared\r\nFirst\r\n\r\n## second\r\nOther\r\n";
    let body = "Plain text  \r\n\r\nKeep this formatting.\r\n";
    let draft = "---\nnolan: 1\nscope: project\nid: shared\ncreated_at: 2025-01-01T00:00:00Z\nupdated_at: 2025-01-02T00:00:00Z\nupdate_count: 2\nread_count: 17\nlast_read_at: 2025-02-01T00:00:00Z\n---\nOld draft\n";
    fs::write(&global, sections).unwrap();
    fs::write(project.join("shared.md"), body).unwrap();
    fs::write(project.join("MEMORY.md"), "Stale index").unwrap();
    fs::write(other.join("shared.md"), draft).unwrap();
    let preview: Value = serde_json::from_str(&env.ok("migrate --dry-run --json", "")).unwrap();
    assert_eq!(preview["notes"], 4);
    assert_eq!(preview["new_ids"], 4);
    assert_eq!(preview["projects"], 2);
    assert_eq!(preview["files"], 5);
    assert!(!home.join(".local/share/nolan-memories").exists());
    assert_eq!(fs::read_to_string(&global).unwrap(), sections);
    assert_eq!(fs::read_to_string(project.join("shared.md")).unwrap(), body);
    let result: Value = serde_json::from_str(&env.ok("migrate --json", "")).unwrap();
    let backup = Path::new(result["backup"].as_str().unwrap());
    assert!(
        backup.starts_with(
            home.canonicalize()
                .unwrap()
                .join(".local/share/nolan-memories/backups")
        )
    );
    assert_eq!(
        fs::metadata(backup).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::read_to_string(backup.join("global/MEMORY.md")).unwrap(),
        sections
    );
    assert_eq!(
        fs::read_to_string(backup.join("projects/manual/sample/shared.md")).unwrap(),
        body
    );
    let (header, text) = document(&global);
    assert!(text.ends_with(sections));
    let (a, text) = document(&project.join("shared.md"));
    assert_eq!(text, body);
    let (b, text) = document(&other.join("shared.md"));
    assert_eq!(text, "Old draft\n");
    assert_eq!(b["read_count"], 17);
    assert_eq!(b["update_count"], 2);
    assert_eq!(b["last_read_at"], "2025-02-01T00:00:00Z");
    assert_eq!(a["read_count"], 0);
    let mut ids = std::collections::BTreeSet::new();
    for entry in [
        &header["notes"]["shared"],
        &header["notes"]["second"],
        &a,
        &b,
    ] {
        let id = uuid::Uuid::parse_str(entry["id"].as_str().unwrap()).unwrap();
        assert_eq!(id.get_version_num(), 7);
        assert!(ids.insert(id));
    }
    let index = project.join("MEMORY.md");
    assert!(document(&index).1.contains("[shared](shared.md)"));
    assert!(other.join("MEMORY.md").is_file());
    let before = fs::read(&index).unwrap();
    let repeat: Value = serde_json::from_str(&env.ok("migrate --json", "")).unwrap();
    assert_eq!(repeat["files"], 0);
    assert_eq!(repeat["new_ids"], 0);
    assert!(repeat["backup"].is_null());
    assert_eq!(fs::read(index).unwrap(), before);
    assert_eq!(document(&project.join("shared.md")).0, a);
}

/// An unsafe file must abort the entire preflight, and restrictions also apply to maintenance.
#[test]
fn migrate_respects_access_and_validates_before_writing() {
    let env = Sandbox::ready();
    env.ok("save example", "Old");
    let root = env.0.path().join(".nolan-memories");
    let project = root.join("projects/manual/sample/example.md");
    fs::write(&project, "Plain").unwrap();
    let broken = root.join("projects/manual/z");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("invalid.md"), "---\nnolan: 1\n").unwrap();
    assert!(!env.run("migrate", "").status.success());
    assert_eq!(fs::read_to_string(&project).unwrap(), "Plain");
    env.ok("access project read", "");
    let report: Value = serde_json::from_str(&env.ok("migrate --json", "")).unwrap();
    assert_eq!(report["projects"], 0);
    assert_eq!(fs::read_to_string(&project).unwrap(), "Plain");
    env.ok("off", "");
    assert!(!env.run("migrate", "").status.success());
}

/// Refuse symlinked storage, including a project replaced after trust was granted.
#[test]
fn reject_notebook_redirection() {
    let env = Sandbox::ready();
    env.ok("init", "");
    let root = env.0.path().join(".nolan-memories");
    symlink(env.0.path(), root.join("projects")).unwrap();
    assert!(!env.run("overview", "").status.success());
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
