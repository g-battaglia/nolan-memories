# ![Nolan Memories — Git-backed memory for AI coding agents](.github/nolan.svg)

Nolan is a small Markdown notebook shared by **Pi, Codex, Claude Code, OpenCode and Muse Code**. Save a decision in one agent and the others can recall it when you open the same project.

One Rust binary, two switches, plain files you can edit. No server, database or extra model calls.

## Get started

On macOS or Linux, install with [uv](https://docs.astral.sh/uv/) or Cargo. Both build from source and need Rust 1.89+ and Git 2.31+.

```sh
uv tool install git+https://github.com/g-battaglia/nolan-memories.git
# or
cargo install --locked --git https://github.com/g-battaglia/nolan-memories.git
```

Both switches start **off**. From a project you trust:

```sh
nolan on project   # A separate notebook for each project
nolan on global    # Personal preferences shared across projects

printf '%s\n' 'Use cursors. New records can shift page numbers during a sync.' | nolan save pagination
nolan read pagination
```

Run `nolan list` for an overview or `nolan list --scope project` for this project's notes. `nolan off` disables both scopes without deleting anything.

[Connect your agent](docs/guide.md#connect-your-agent) to load context automatically. The CLI works on its own, too.

## How it works

Plugins call `memory_read` and `memory_write` through native tools or local MCP. The same `nolan` binary checks permissions and reads or writes Markdown for every client.

```text
~/.nolan-memories/
├── global/MEMORY.md                     # Personal preferences
└── projects/github.com/example/api/
    ├── MEMORY.md                        # Generated links and previews
    └── pagination.md                    # Your note
```

Clones and worktrees with the same Git `origin` share notes automatically. Without an origin, Nolan uses a local directory fingerprint. An origin is a name, not proof of identity. Only enable memory in trusted checkouts.

## Optional Git history

Notes live in their own local Git repository, separate from your code. To enable automatic commits, add this to `~/.config/nolan-memories/config.toml`:

```toml
[git]
auto_commit = true
interval_hours = 24
```

A new archive gets its first commit on the first save. After that, Nolan waits at least 24 hours and commits on the next change. Set any positive number of whole hours. Reads never trigger a commit. **Push and pull are always manual.**

Notes are unencrypted. Keep the repository private and never store secrets. Recalled text can reach your model provider.

[Usage and configuration](docs/guide.md) · [Report a security issue](https://github.com/g-battaglia/nolan-memories/security/advisories/new) · [AGPL-3.0-only](LICENSE)
