# ![Nolan Memories — Git-backed memory for AI coding agents](.github/nolan.svg)

**Switch agents. Keep the decisions.**

Tell Claude Code why your API uses cursors. Pick up the same repository in Codex next week. The decision is still there, in a Markdown file you can open, edit and version yourself.

```console
$ printf '%s\n' 'Use cursors. New records can shift page numbers during a sync.' | nolan save pagination
Saved.

$ nolan search cursors
pagination: Use cursors. New records can shift page numbers during a sync.
```

`nolan` is a small Rust CLI that gives **Claude Code, Codex, Pi, OpenCode and Muse Code** a shared local notebook. It stores decisions, preferences and corrections, not chat transcripts. No database, daemon, cloud account, embeddings or extra LLM calls.

[Quick start](#quick-start) · [Agent plugins](#agent-plugins) · [Markdown layout](#where-your-notes-live) · [Private GitHub backup](#use-your-own-private-github-repository) · [Why Nolan?](#why-nolan)

## Quick start

On macOS or Linux, choose one installer. Both build the native `nolan` executable from source. You need Rust 1.89+ and Git 2.31+.

**With uv**

```sh
uv tool install git+https://github.com/g-battaglia/nolan-memories.git
```

**With Cargo**

```sh
cargo install --locked --git https://github.com/g-battaglia/nolan-memories.git
```

From a local checkout, use `uv tool install .` or `cargo install --locked --path .` instead. Neither installs agent plugins. Access starts **off**.

**Two switches, shared by all clients.** Use `/memory` in Pi or run:

```sh
nolan on project   # Decisions for each Git project
nolan on global    # Personal preferences across projects
nolan list         # All enabled notebooks and their counts
```

Use `nolan on` or `nolan off` to switch both at once. The first save creates the archive. From any project:

```sh
nolan list --scope project
printf '%s\n' 'Run cargo test --locked before release.' | nolan save release
nolan read release
```

Clones and worktrees with the same normalized Git `origin` automatically share project notes. Without an origin, Nolan uses a local directory fingerprint. No per-clone setup.

**Use Nolan only in projects you trust.** An origin is a name, not proof of identity. A checkout with a copied URL gets the same project access. When global memory is on, every enabled client can recall those preferences in any directory, unless excluded.

## See what's in your archive

```text
$ nolan list
Notes: 8  ·  Global: 2  ·  Project notes: 6  ·  Projects: 2
    4  github.com/example/api
    2  manual/docs
```

`nolan list` (also `nolan overview`) shows counts and project names, never note text. `nolan list --json` returns this inventory; disabled counts are `null`. For note summaries, use `nolan list --scope project` or `nolan list --scope global`, optionally with `--json`. Agent tools still list one scope at a time.

## Agent plugins

Every [adapter](plugins) provides **automatic context and two callable tools**, not just a prompt. The Rust CLI enforces notebook permissions on every call. The model cannot change the switches through these tools.

| Tool | What the agent can do |
| --- | --- |
| `memory_read` | List a `scope`, search by `query`, or read one `id` with its current `version`. |
| `memory_write` | Save a durable decision with `scope`, `id`, `action: save` and complete `text`. Updates and `action: remove` require the version from the latest read. Only request removal explicitly. |

Install the CLI first. Use a trusted `PATH` and run each installation command from this source checkout. **Start the client in your own trusted project**, not in the plugin directory. Use `nolan doctor` there to check effective access. Do not enable two plugins that register the same tools.

| Client | Integration |
| --- | --- |
| [Pi](plugins/pi) | Run `pi -e /absolute/path/to/nolan-memories/plugins/pi`. Native tools, transient snapshot, `Mem G:… P:…` footer, `/memory`, `/memory off` and `/recall <topic>`. Use instead of a separate `pi-memory` extension. |
| [Codex CLI / local Codex in ChatGPT Desktop](plugins/chatgpt) | `codex plugin marketplace add ./plugins/chatgpt` then `codex plugin add nolan-memories@nolan-memories`. Review and trust the plugin hooks in Codex. |
| [Claude Code](plugins/claude) | Start `claude --plugin-dir /absolute/path/to/nolan-memories/plugins/claude`. Review the hooks and local MCP server. |
| [Muse Code](plugins/claude) | Muse supports the same Claude-compatible bundle. Run `muse plugins install ./plugins/claude` and review `muse plugins inspect nolan-memories` before approving capabilities. |
| [OpenCode](plugins/opencode) | Copy [nolan.js](plugins/opencode/nolan.js) into your OpenCode `plugins/` directory. Install `@opencode-ai/plugin` alongside it in the parent configuration directory. The native adapter injects session context and requests permission for writes in Build only. |

Pi listens for plan and review restrictions, including full plan mode. A host that allowlists extensions by path may also block the reader. OpenCode skips child sessions. Codex, Claude Code and Muse use `SessionStart` and `PreToolUse` hooks plus a local `nolan mcp` process over stdio. Hooks must be enabled: they can deny child calls and plan writes **only when the host reports that state**. Host-specific menus and footers are not portable. A skill alone does not enforce these controls.

For other MCP clients, launch `nolan mcp` in the project directory, or `nolan mcp --read-only` to exclude writes. Restart the connection after changing projects or enabling new permissions. Revocation applies immediately to new calls, but cannot retract prior context. ChatGPT web and mobile cannot access this local process.

## Where your notes live

```text
~/.nolan-memories/                     # Your own Git repository
├── global/MEMORY.md                   # Personal preferences, one ## slug per note
└── projects/
    ├── github.com/example/api/
    │   ├── MEMORY.md                  # Generated index
    │   └── pagination.md              # The actual decision
    └── manual/my-project/
        ├── MEMORY.md
        └── release.md
```

Edit topic files directly in your favorite editor. Nolan searches their current contents and refreshes the project index on writes. Only the global `MEMORY.md` is a source file. Finish manual edits before concurrent changes or Git operations.

The notebook travels with you. **Permissions stay on the machine.** Settings, clone bindings and locks live separately in `~/.config/nolan-memories/`.

## Use your own private GitHub repository

This project's source code is public. **Your notes belong in a separate, private repository.** `nolan init` creates a local Git repository with no remote. Nolan never stages, commits, pushes or pulls your notes.

For a backup, create an **empty, private** GitHub repository in your own account. Verify visibility and collaborator access. Review every file, including generated indexes, before committing.

```sh
cd ~/.nolan-memories
git status --short --untracked-files=all
git remote add origin git@github.com:YOUR-ACCOUNT/YOUR-PRIVATE-REPO.git
git add -- .gitignore projects/github.com/example/api/pagination.md  # Use your actual paths
git diff --cached
git commit -m 'Save selected notes'
git push -u origin main
```

On another machine, clone your **private** repository into `~/.nolan-memories` before saving notes. Run `chmod 700 ~/.nolan-memories` and enable the scopes you want. Matching Git projects pick up the restored notes automatically. Git sync is manual. Removing a note does not erase it from Git history.

## Permissions, editing and portability

- **Project** is the default for reading, searching and writing. A disabled project never falls back to global notes. `nolan off project` and `nolan off global` work independently and keep your notes.
- **ON** allows reading and writing by default. If you previously selected read-only access, it stays read-only across OFF/ON cycles. `nolan status` shows effective switches. Use `nolan status --json` for exact modes and `nolan access global read` to restrict a scope to reading.
- Private settings: `~/.config/nolan-memories/config.toml` (mode `0600`). To restrict a checkout, put `[memory]` followed by `global = false`, `project = false` or `enabled = false` in `.nolan-memories.toml`. Pi's `.pi/settings.json` memory opt-outs are honored, too.

```sh
nolan read release --json
printf '%s\n' 'Run the integration suite before release.' | nolan save release --if-version VERSION
```

Replace `VERSION` with the latest token. Stale edits fail. To delete a note, use `nolan delete release --if-version VERSION --yes` with a fresh token. Global sections share a revision because they share a file.

<details>
<summary>Note limits, import and export</summary>

Use slugs of 1–64 lowercase letters, digits, `-` or `_`, beginning with a letter or digit. `memory` is reserved for the index. Global notes share 4 KiB. Projects hold up to 256 notes of 16 KiB each. Context previews show up to 160 characters from the first line within an 8 KiB project index.

```sh
nolan export ~/project-notes.json
nolan export ~/project-notes --markdown
nolan import ~/project-notes.json --dry-run
nolan import ~/project-notes --from markdown --dry-run
```

Import and export operate on the selected notebook. Add `--scope global` for personal preferences. Remove `--dry-run` to import. Identical notes are skipped and conflicts are checked before writing. Files are replaced atomically, not as one batch. Retry an interrupted import.

</details>

## Why Nolan?

[Giordano Bruno](https://plato.stanford.edu/entries/bruno/), the Italian philosopher born in Nola, called himself *il Nolano* — “the Nolan.” He studied the art of memory, including how to recall ideas by giving them a place in an imagined space. Nolan Memories borrows that idea: every project has a place, and every decision has a name.

## Privacy and security

**Markdown is not encrypted.** Never save secrets. Agents can send recalled text to their model provider or retain it in chat history. Disabling access cannot retract previously displayed notes. CLI permissions do not sandbox a process with your OS privileges.

Run `cargo test --locked` to test against disposable data. Report security issues privately through [GitHub Security Advisories](https://github.com/g-battaglia/nolan-memories/security/advisories/new), without notes or personal configuration.

[GNU Affero General Public License v3.0 only](LICENSE) · `AGPL-3.0-only`
