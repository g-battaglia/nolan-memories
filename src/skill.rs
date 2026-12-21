//! The optional skill is just an instruction file. No agent config is rewritten.
use anyhow::{Result, ensure};
use serde_json::json;
use std::{fs, io::Write, path::Path};

/// One copy per discovery root. Never follow an existing skill symlink.
#[derive(clap::Args)]
pub struct Setup {
    /// Target ~/.claude/skills instead of the shared ~/.agents/skills directory.
    #[arg(long)]
    claude: bool,
    /// Remove only an unmodified copy of the bundled skill.
    #[arg(long)]
    remove: bool,
    /// Show the action without modifying anything.
    #[arg(long)]
    dry_run: bool,
}

/// Install atomically, never overwriting an unrelated user file.
pub fn setup(home: &Path, args: Setup, json: bool) -> Result<()> {
    let (root, skill) = if args.claude {
        (
            ".claude",
            include_str!("../plugin/claude/skills/nolan-memories/SKILL.md"),
        )
    } else {
        (
            ".agents",
            include_str!("../plugin/pi/skills/nolan-memories/SKILL.md"),
        )
    };
    let target = home.join(root).join("skills/nolan-memories");
    for path in target.ancestors().take(3) {
        ensure!(!path.is_symlink(), "skill path is a symlink");
    }
    let path = target.join("SKILL.md");
    ensure!(!path.is_symlink(), "skill file is a symlink");
    let exists = path.try_exists()?;
    if exists {
        ensure!(
            crate::policy::text(&path, 65536)? == skill,
            "existing skill differs; refusing to overwrite"
        );
    }
    let action = match (exists, args.remove) {
        (true, true) => "remove",
        (false, false) => "install",
        _ => "unchanged",
    };
    if !args.dry_run && action != "unchanged" {
        if args.remove {
            fs::remove_file(&path)?;
            let _ = fs::remove_dir(&target);
        } else {
            fs::create_dir_all(&target)?;
            let mut tmp = tempfile::NamedTempFile::new_in(&target)?;
            tmp.write_all(skill.as_bytes())?;
            tmp.persist_noclobber(&path)?;
        }
    }
    let report = json!({"action":action,"path":path,"dry_run":args.dry_run});
    crate::show(json, &report.to_string(), report);
    Ok(())
}

/// Report discovery candidates without changing files or starting agents.
pub fn doctor(home: &Path, json: bool) -> Result<()> {
    let report = json!({
        "binary":std::env::current_exe()?,
        "shared_skill":home.join(".agents/skills/nolan-memories/SKILL.md").is_file(),
        "claude_skill":home.join(".claude/skills/nolan-memories/SKILL.md").is_file()
    });
    crate::show(json, &serde_json::to_string_pretty(&report)?, report);
    Ok(())
}
