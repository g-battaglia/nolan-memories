# Nolan reference

## Connect your agent

Install the [CLI](../README.md#get-started) on a trusted `PATH`. The plugins are in the [source checkout](../plugins), not bundled in the executable. Get them with `git clone https://github.com/g-battaglia/nolan-memories.git`. Use only one Nolan adapter per client. Start the agent in your project and run `nolan doctor` there to check access.

| Client | Setup |
| --- | --- |
| [Pi](../plugins/pi) | `pi -e /absolute/path/to/nolan-memories/plugins/pi`. Use `/memory` for the switches and `/recall <topic>` to search. Skip this if you already use `pi-memory`. |
| [Codex CLI / local Codex in ChatGPT Desktop](../plugins/chatgpt) | From the checkout, run `codex plugin marketplace add ./plugins/chatgpt` then `codex plugin add nolan-memories@nolan-memories`. Review and enable the hooks. |
| [Claude Code](../plugins/claude) | `claude --plugin-dir /absolute/path/to/nolan-memories/plugins/claude`. Review the hooks and MCP server. |
| [Muse Code](../plugins/claude) | From the checkout, run `muse plugins install ./plugins/claude` then `muse plugins inspect nolan-memories` before approving capabilities. |
| [OpenCode](../plugins/opencode) | Copy [nolan.js](../plugins/opencode/nolan.js) into your OpenCode `plugins/` directory. Install `@opencode-ai/plugin` in its parent configuration directory. |

Pi and OpenCode use native tools. Codex, Claude Code and Muse use startup and permission hooks plus `nolan mcp` over stdio. Hooks can restrict child sessions and plan writes only when the host reports that state. Use `nolan mcp --read-only` to prevent **all** writes, including usage counters. Restart MCP after changing projects or granting new access. ChatGPT web and mobile cannot reach this local process.

## Access

`nolan on` and `nolan off` control both scopes. Add `global` or `project` to change only one. `nolan access global read` makes global notes read-only, even across off/on cycles. Use `nolan access global read-write` to restore writes. Check effective permissions with `nolan status --json`.

Settings live outside the archive in `~/.config/nolan-memories/config.toml` (mode `0600`). A checkout can restrict access with `.nolan-memories.toml`:

```toml
[memory]
global = false  # Or project = false, or enabled = false for both
```

Nolan also honors Pi's `.pi/settings.json` memory opt-outs. Turning a scope off cannot retract earlier context or sandbox processes with your OS permissions.

## What the agent sees

Nolan sends at most 1,024 UTF-8 bytes: up to three global preferences and four project decisions, newest content first. The prefix contains only IDs and first lines. `+N` counts additional notes in that scope. Search still covers all bodies. Empty notebooks add no prefix. Usage counters never promote a note.

Keep one decision and its reason per note. Start with a standalone line of at most 120 characters. Longer lines get a reminder on agent saves, not a rejected or rewritten note. Update the existing ID when a decision changes. Skip logs, one-off permissions and work belonging to another repository.

After switching clients, close sessions still using the old store. Restart MCP and reload Pi when idle. Compare `nolan list --scope project --json` with the expected IDs and versions of each decision. Investigate missing or conflicting notes before importing; a successful write in an old session may have targeted its previous store.

## Read and edit

```sh
nolan search cursors
nolan read pagination --json
printf '%s\n' 'Use opaque cursors.' | nolan save pagination --if-version VERSION
nolan delete pagination --if-version VERSION --yes
```

Use the latest `version` from a read for each update or deletion. Global notes share a revision because they are `## slug` sections of one file. Commands default to project notes; use `--scope global` for personal preferences. `nolan list --json` returns archive counts, while `nolan list --scope project --json` shows summaries and usage without recording reads.

- `memory_read` accepts a `scope` and optionally a `query` or `id`. `memory_write` takes `scope`, `id`, `action` (`save` or `remove`), full `text` for saves and `version` for replacements or removal.
- Tool `id` is the filename slug: 1–64 lowercase letters, digits, `-` or `_`, beginning with a letter or digit. `memory` is reserved. The UUIDv7 in `metadata.id` stays with the note across edits and exports.
- Edit Markdown bodies directly. Leave generated indexes and YAML intact. A full read in a writable session increments `read_count` without changing the content version. Searches, previews and exports do not count. `update_count` counts body changes through Nolan, not manual edits.
- Global sections share 4 KiB. Projects hold up to 256 notes of 16 KiB each, excluding generated headers.

## Local commits and backup

`nolan init` or the first save creates `~/.nolan-memories` without a remote. [Automatic commits](../README.md#optional-git-history) are off by default. When enabled, saves, deletions, imports and migrations that write notes can trigger a local `Update memories` commit. Reads never trigger one. Pending changes, including usage counters, are collected across writable notebooks. A manual commit restarts the interval.

Nolan skips staged work, detached HEAD and in-progress Git operations. It uses a local `Nolan <nolan@localhost>` identity without hooks or signing. Git failures leave notes saved for a later attempt. If you rely on pre-commit checks or signing, keep commits manual.

A local commit is not an off-device backup. Review the history before pushing to a separate **private** remote. Deleting a note does not erase its history. To restore, clone into `~/.nolan-memories`, run `chmod 700 ~/.nolan-memories` and enable your scopes locally.

## Import and upgrade

```sh
nolan export ~/project-notes.json
nolan export ~/project-notes --markdown
nolan import ~/project-notes.json --dry-run
nolan import ~/project-notes --from markdown --dry-run
```

Remove `--dry-run` to import. Existing identical bodies are skipped and conflicts checked first. Files are replaced individually. Retry an interrupted import.

To upgrade older Markdown, update all clients first. Pause edits and Git sync, then run `nolan migrate --dry-run` followed by `nolan migrate`. This checks **all writable notebooks**, backs up changed originals under `~/.local/share/nolan-memories/backups/` and verifies the result. For old notes, UUID time reflects assignment, not creation.

## The name

[Giordano Bruno](https://plato.stanford.edu/entries/bruno/), born in Nola, called himself *il Nolano* (“the Nolan”). He studied the art of memory, including how to recall ideas by giving them a place in an imagined space.
