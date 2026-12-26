---
name: workspace-architect
description: Workspace architecture skill for planning bounded Rust changes and preserving the Fero microkernel.
tags:
  - architecture
  - rust
  - workspace
required_env: []
---

# Workspace Architect

Use this skill before changing module boundaries or cross-crate contracts.

1. Keep `fero-protocol` transport-neutral and free of async I/O.
2. Keep `fero-core` headless: no terminal or GUI code.
3. Resolve capability conflicts in `.fero/` before `.agent/`, then global roots.
4. Keep JSON-RPC and SQLite schemas versioned and migration-safe.
5. Prefer small, explicit state transitions and evidence-based verification.
