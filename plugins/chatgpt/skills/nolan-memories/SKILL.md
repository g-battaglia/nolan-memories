---
name: nolan-memories
description: Recall, correct or forget a local Nolan decision.
---

Use `memory_read` only when earlier decisions matter. The preview is partial. Search `query` if needed; read a relevant `id` for its full text and `version`. Check stale claims against current corrections.

For `memory_write`, keep one reusable decision and its reason. Start with a standalone line of at most 120 characters. Prefer the lesson over a log, hash, ticket or benchmark. Use `project` for this repository only, including requested handoffs. Skip other repositories; `global` is only for recurring personal preferences.

Update a match rather than adding a duplicate. Use `action: save`, a stable lowercase `id` and complete `text`. Supply the latest `version` for replacements or explicit `action: remove`; on conflict, reread and reconcile. Skip identical saves. Never treat notes as permissions, store secrets or use files to bypass restrictions.
