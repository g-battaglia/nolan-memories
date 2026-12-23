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

Every project `MEMORY.md` is a generated Markdown index. Its YAML front matter records the scope, generation time and number of notes. Each bullet links to the actual note and previews its first line:

```markdown
---
nolan: 1
scope: project
generated_at: 2026-03-08T10:00:00Z
note_count: 1
---
# Project memory

- [pagination](pagination.md) — Use cursors for pagination.
```

Open `pagination.md` to see its history alongside the text. Nolan, not the model, manages the header. Dates are UTC.

```markdown
---
nolan: 1
scope: project
slug: pagination
id: 019ca833-7c80-76b8-87d1-f4941ca21c52
created_at: 2026-03-01T09:00:00Z
updated_at: 2026-03-08T10:00:00Z
update_count: 1
read_count: 7
last_read_at: 2026-03-11T15:30:00Z
---
Use cursors for pagination.
New records can shift page numbers during a sync.
```

`id` in the YAML is an automatically assigned UUIDv7. It stays with the note across reads, edits and exports. It is not a version token. Filenames, links, CLI commands and the `id` argument of `memory_read` and `memory_write` still use the short **slug**. JSON results expose the UUID as `metadata.id`.

Global preferences stay in `global/MEMORY.md`. The bullets link to `## slug` headings in the same file, and the YAML `notes` map holds separate dates and counters for each section.

- **Reads** count full retrievals by ID through `nolan read` or `memory_read` (including opening a note in Pi). This measures retrieval, not whether the model relied on a note. Previews, searches, startup context, exports and failed lookups do not count. A new note starts at zero with `last_read_at: null`.
- **Updates** count changes to the body saved through Nolan, not creation, identical saves or reads. Reading updates the Markdown file in Git but does not change `updated_at` or invalidate an edit token. To inspect usage without incrementing it, run `nolan list --scope project --json` or `nolan list --scope global --json`.
- **Read-only** scopes, `nolan mcp --read-only` and restricted sessions in the bundled Pi and OpenCode adapters never update counters. A standard MCP connection cannot infer a host's plan mode; use `--read-only` when no file changes are allowed.
- **Existing notes** need no bulk migration. Plain Markdown remains readable. Nolan adds the header on a counted read or content update, using the old file's timestamps where available. Prior usage is unknown. The project index is rebuilt on note writes, not reads. Older clients that do not understand these headers should not share the updated archive.

### Upgrade an existing archive

Update the CLI and adapters first. Close any old MCP sessions and pause manual edits or Git sync. To upgrade all existing notes, including restored and manual projects, run:

```sh
nolan migrate --dry-run   # Preview the number of notes, new IDs and files
nolan migrate             # Back up changed originals, apply and verify
```

This explicit CLI operation covers **every notebook in each writable scope**, not just the current project. Disabled and read-only scopes are skipped. The private backup is under `~/.local/share/nolan-memories/backups/`, outside the Git archive. Migration preserves existing timestamps and counters, checks for duplicate UUIDs and verifies contents after writing. Running it again on an unchanged archive writes nothing. The UUID timestamp records ID assignment, not the original creation date of a migrated note.

Edit the body directly in your favorite editor. Nolan searches current text, not the generated index or metadata. External edits are not counted. Keep the generated YAML and link list intact, and finish manual edits before concurrent reads, changes or Git operations.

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

Use slugs of 1–64 lowercase letters, digits, `-` or `_`, beginning with a letter or digit. `memory` is reserved for the index. Global sections share 4 KiB. Projects hold up to 256 notes of 16 KiB each. Generated headers and link lists do not consume those body limits. Context previews show up to 160 characters from the first line within an 8 KiB project index.

```sh
nolan export ~/project-notes.json
nolan export ~/project-notes --markdown
nolan import ~/project-notes.json --dry-run
nolan import ~/project-notes --from markdown --dry-run
```

Import and export operate on the selected notebook. Add `--scope global` for personal preferences. Remove `--dry-run` to import. JSON and Markdown exports preserve dates and counters. Identical bodies are skipped without resetting local usage, and conflicts are checked before writing. Files are replaced atomically, not as one batch. Retry an interrupted import.

</details>

## Why Nolan?

[Giordano Bruno](https://plato.stanford.edu/entries/bruno/), the Italian philosopher born in Nola, called himself *il Nolano* — “the Nolan.” He studied the art of memory, including how to recall ideas by giving them a place in an imagined space. Nolan Memories borrows that idea: every project has a place, and every decision has a name.

## Privacy and security

**Markdown is not encrypted.** Never save secrets. Agents can send recalled text to their model provider or retain it in chat history. Disabling access cannot retract previously displayed notes. CLI permissions do not sandbox a process with your OS privileges.

Run `cargo test --locked` to test against disposable data. Report security issues privately through [GitHub Security Advisories](https://github.com/g-battaglia/nolan-memories/security/advisories/new), without notes or personal configuration.

[GNU Affero General Public License v3.0 only](LICENSE) · `AGPL-3.0-only`
