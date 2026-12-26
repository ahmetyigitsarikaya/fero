# Fero

Local-first AI coding & desktop-interaction workbench built in Rust (`fero-protocol`, `fero-core`, `fero-tui`, `fero-gui`).

## Plug-and-Play Quick Start

### Option A — Prebuilt Windows Release
1. Download `fero-windows-x86_64.zip` from **Releases** and extract it to a folder.
2. Run `fero-gui.exe` (standalone Tauri v2 desktop app — embeds `dist/` with zero Node/Vite runtime required) or `fero.exe` (CLI/TUI).

### Option B — Build from Source (Release)
Requirements: Rust `1.80+` (plus Node.js `20+` only if modifying frontend).

```powershell
# Optional: rebuild embedded frontend assets
npm --prefix crates\fero-gui\frontend ci
npm --prefix crates\fero-gui\frontend run build

# Build optimized release binaries (fero.exe, fero-core.exe, fero-gui.exe)
cargo build --release --workspace

# Launch desktop workbench
.\target\release\fero-gui.exe
```

## Using Fero in Another Project

### 1. Embedded Rust Library (`fero-core` + `fero-protocol`)
Add both crates to your project's `Cargo.toml`:

```toml
[dependencies]
fero-core = { path = "../Fero/crates/fero-core" }
fero-protocol = { path = "../Fero/crates/fero-protocol" }
```

Create a `Daemon::new(cfg).await?` instance, subscribe to `daemon.bus.subscribe()`, create an isolated `SessionKind::CustomIntegration("your-app".into())` session, and register custom tools via `ToolProvider` + `CapabilityToolRegistry`.

### 2. Language-Agnostic JSON-RPC 2.0 (WebSocket / Named Pipe)
`fero-core` writes its local `ws_url` (`ws://127.0.0.1:<port>`) and Windows Named Pipe (`\\.\pipe\fero-<hash>`) to `.fero/state/daemon.json`. Any Node.js, Python, Go, or C# client can connect over WebSocket and invoke `session.create`, `agent.prompt`, `interaction.*`, `voice.*`, and `swarm.*`.

## Architecture
- `crates/fero-protocol`: Shared JSON-RPC 2.0 schema, `DaemonEvent`, `SessionKind`, `VoiceConfig`, `InteractionConfig`.
- `crates/fero-core`: Headless microkernel daemon & embeddable library (LLM router, Swarm DAG + Git worktrees, SQLite + FTS5, `UnifiedToolExecutor`, Voice Chat v2, FeroInteraction UIA + background Win32 input).
- `crates/fero-tui`: Thin CLI & terminal UI (`fero`).
- `crates/fero-gui`: Standalone Tauri v2 desktop workbench (`fero-gui`).

## Security & Privacy
- API keys are never stored in repo config (`api_key_env` references environment variables only) and are redacted from JSONL logs.
- Local runtime state (`.fero/state/`, `.fero/logs/`, `*.db*`, `.env*`) is excluded via `.gitignore`.
