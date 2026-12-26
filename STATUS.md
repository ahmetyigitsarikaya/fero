# Fero — Güncel Durum Analizi ve Teknik Rapor

**Tarih:** 2026-12-25  
**Çalışma Alanı:** `c:\Users\syntax\Desktop\Fero` (Rust Cargo Workspace, Windows birincil / Unix uyumlu)  
**Genel İlerleme:** **Faz 1–4A.5 (Otonom Tamamlama Motoru, Gizli Canlı Akışlı Terminal Yöneticisi, Birinci Sınıf `agent-brain` MCP Belleği, 5 Kritik Çekirdek/Swarm Düzeltmesi ve Konuşma-Öncelikli + İsteğe Bağlı Açılır Sağ Çekmece GUI Tasarımı) %100 tamamlandı ve doğrulandı.** Faz 4B (`fero-voice` — "Hey Fero") için hazır.

---

## 1. Yönetici Özeti

Fero, arka planda çalışan tek bir mikroçekirdek daemon (`fero-core`) ve ona JSON-RPC 2.0 (WebSocket + Windows Named Pipe / Unix Socket) üzerinden bağlanan ince istemcilerden (`fero-tui`, `fero-gui`) oluşan yerel-öncelikli otonom kodlama motorudur.

Son doğrulama kapısı itibarıyla:
- **`cargo fmt --all -- --check`:** Temiz (PASS)
- **`cargo clippy --workspace --all-targets -- -D warnings`:** 0 uyarı (PASS)
- **`cargo build --workspace`:** Başarılı (PASS — gömülü `dist/` ile bağımsız `fero-gui.exe` dahil)
- **`cargo test --workspace` + Frontend Vitest:** **112 / 112 Rust testi + 22 / 22 Frontend Vitest testi = 134 / 134 test geçti, 0 başarısız, 0 yoksayılan, 0 hang** (`fero-core`: 60 birim + 6 `phase4a5_e2e` + 9 `production_hardening_e2e` + 10 `swarm_v2_e2e`, `fero-protocol`: 12, `fero-tui`: 10, `fero-gui`: 5, `fero-gui/frontend`: 22)
- **Canlı Manuel E2E Testi:** `fero doctor`, canlı `fero run` (`list_dir` gizli dizin filtresi, `name` olmadan `spawn_subagents`, benzersiz `tool_call_id`, Otonom Tamamlama Koruyucusu), canlı Yönetilen Terminal RPC'leri (`run_shell` -> `terminal.list` -> `terminal.output` -> `terminal.stop`), JSONL sır redaksiyonu (0 sızıntı), gömülü `fero-gui.exe` (0 mock veri) ve `fero stop` %100 doğrulandı.

---

## 2. Crate Bazlı Kod ve Modül Envanteri

| Crate | Amaç | Ana Dosyalar | Test Sayısı | Durum |
| :--- | :--- | :--- | :---: | :--- |
| **`fero-protocol`** | Ortak wire tipleri, JSON-RPC 2.0, `DaemonEvent`, `AgentState`, izin profilleri, config şemaları | `capability.rs`, `config.rs`, `events.rs`, `permission.rs`, `rpc.rs`, `state.rs` | 12 | Tamamlandı |
| **`fero-core`** | Headless daemon: ReAct durum makinesi, SQLite WAL+FTS5, `uv` Python sandbox, `CapabilityWatcher`, `OpenAiCompatProvider`, WS/IPC sunucu | `state_machine.rs` (2313 satır), `llm.rs` (733 satır), `storage/sqlite.rs` (677 satır), `transport/transport_impl.rs` (653 satır), `registry/scanner.rs` (541 satır), `registry/watcher.rs` (344 satır), `config.rs` (338 satır), `transport/ipc.rs` (316 satır), `automation/schema.rs` (243 satır), `sandbox/uv_runner.rs` (231 satır), `permission.rs` (222 satır), `registry/indexer.rs` (207 satır), `input.rs` (200 satır), `tools.rs` (191 satır), `bus.rs` (183 satır), `transport/ws.rs` (173 satır), `lib.rs` (158 satır), `hooks.rs` (133 satır), `sandbox/pep723.rs` (126 satır), `transport/handler.rs` (107 satır), `main.rs` (98 satır) | 43 | Tamamlandı |
| **`fero-tui`** | İnce CLI + tam etkileşimli OLED-karanlık `ratatui` TUI istemcisi, otomatik daemon başlatma, slash komutları, HITL modalları | `main.rs` (1003 satır), `ui/mod.rs` (640 satır), `ui/widgets.rs` (289 satır), `client.rs` (230 satır), `ui/modal.rs` (160 satır), `lib.rs` (93 satır) + 3 entegrasyon test paketi (`headless_smoke.rs`, `live_transport_e2e.rs`, `phase2c_cli_e2e.rs`) | 8 (4 birim + 4 E2E) | Tamamlandı |
| **`fero-gui`** | Tauri v2 + React 18/TS 3-Pane AI IDE (`ModelsSettingsModal`, `TopBar` model seçici, `ChatPanel` Think/Reasoning/HITL v2, `LogsDiagnosticsView`) | `lib.rs`, `commands.rs` + `frontend/src/` (React/TS + Vitest) | 5 Rust + 10 Vitest | Tamamlandı |

---

## 3. Fazlar Bazında Detaylı Durum

### Faz 1 & 1.5 — Çekirdek, Transport, Sandbox ve İndeksleyici ✅
- **Atomik Daemon Yaşam Döngüsü:** `.fero/state/daemon.json` (`pid`, `version`, `workspace_root`, `ws_url`, `ipc_endpoint`, `started_at`) atomik geçici dosya + rename ile yazılıyor ve PID doğrulamasıyla temizleniyor.
- **Çift Taşıma Katmanı (Dual Transport):**
  - WebSocket (`ws://127.0.0.1:<port>/ws`) — eşzamanlı istek işleme (`tokio::spawn` per frame) + canlı `EventEnvelope` yayını.
  - Native IPC (`\\.\pipe\fero-<12-char-sha256>` Windows Named Pipe / Unix Domain Socket).
- **Çift Kaynaklı Yetenek Keşfi (`CapabilityScanner` + `CapabilityIndexer`):**
  - Öncelik sırası: proje `.fero/` > proje `.agent/` > global `~/.fero/` > global `~/.agent/`.
  - SQLite FTS5 indeksleme + tetikleyiciler (`capabilities_ai/ad/au`) + otomatik `.fero/AGENT.md` üretimi.
- **İzole Python Sandbox (`UvToolRunner` + `SecretVault`):**
  - PyO3 olmadan `uv run --isolated` ile PEP 723 bağımlılık çözümlemesi.
  - `SecretVault` üzerinden yalnızca manifestte beyan edilen env anahtarlarının aktarımı ve zaman aşımında alt süreç ağacının sonlandırılması.

### Faz 2A & 2B — Çok Turlu Ajan Döngüsü, HITL, Snapshot/Rollback ve Canlı İzleyici ✅
- **ReAct Durum Makinesi (`AgentRuntime` — `crates/fero-core/src/state_machine.rs`):**
  - Çok turlu LLM + tool döngüsü (`Idle -> Planning -> Running -> WaitingForUser -> Resumed -> Running -> Completed/Failed/Cancelled`).
  - Oturum bazlı iptal desteği (`agent.cancel` + `CancellationToken`).
  - Yerleşik araçlar: `read_file`, `write_file`, `edit_file`, `list_dir`, `grep_search`, `run_shell` (stub/izin kapılı), `ask_user`, `search_capabilities`, `load_skill`, `invoke_python_tool`, `blackboard_put`, `blackboard_get`.
- **SQLite Async Mutex Deadlock Çözümü:**
  - `create_snapshot`, `snapshot_file_before_mutation`, `rollback_snapshot` ve `compact_session` içinde `storage.conn().await` kilitleri `bus.emit().await` öncesi sıkı `{ ... }` bloklarıyla serbest bırakılarak re-entrant kilitlenme tamamen giderildi.
- **Gerçek Dosya Snapshot & Byte-Exact Rollback:**
  - `write_file` / `edit_file` mutasyonları öncesinde `.fero/state/snapshots/<id>/` altına orijinal dosya baytları ve `manifest.json` kaydediliyor; `session.rollback` orijinal dosyaları bayt düzeyinde geri yüklüyor ve yeni oluşturulan dosyaları temizliyor.
- **Otomatik Sıkıştırma (Compaction):**
  - `max_context_tokens * compaction_threshold_ratio` eşiği aşıldığında eski mesajlar `compacted = 1` olarak işaretlenip kompakt özet kontrol noktası ekleniyor.
- **Canlı `.fero/` ve `.agent/` İzleyicisi (`CapabilityWatcher`):**
  - `notify` v7.0 ile ~500ms debounce, Windows `\` -> `/` normalizasyonu, `.fero/state` ve `.fero/AGENT.md` hariç tutularak sonsuz döngüsüz `CapabilityIndexUpdated` yayını.
- **Canlı LLM Sağlayıcı Bağlantısı (`.fero/config.toml`):**
  - `resolve_zero_config()` artık `.fero/config.toml` (ve global `~/.fero/config.toml` + `FERO_PROVIDER`, `FERO_BASE_URL`, `FERO_MODEL`, `FERO_API_KEY` env override'ları) üzerinden `OpenAiCompatProvider` ve opsiyonel `fallback` zincirini kuruyor.
  - `MockLlmProvider` yalnızca `--mock` / `FERO_MOCK=1` veya testler için kullanılıyor.
  - `127.0.0.1` / `localhost` yerel uç noktalarında `api_key_env` boşsa `Authorization` başlığı atlanarak yerel `llama-server` sıfır-ayar çalıştırılıyor; uzak sağlayıcılarda eksik API anahtarı açık hata döndürüyor.
  - `SseAssembler`, çok parçalı (multi-chunk) `delta.tool_calls`, `usage` ve `[DONE]` karelerini eksiksiz birleştiriyor.

### Faz 2C — Sıfır-Ayar Otomatik Daemon, CLI ve Tam `ratatui` TUI ✅
- **CLI Komutları (`fero-tui/src/main.rs`):**
  - `fero up [--profile safe|dev|turbo] [--mock]` — daemon yoksa arka planda sessiz (`CREATE_NO_WINDOW`) başlatıp tam TUI'yi açar.
  - `fero turbo [--mock]` — Turbo profiliyle hızlı başlatma.
  - `fero run "<prompt>" [--profile ...] [--mock] [--session <id>]` — headless tek seferlik çalıştırma (`TokenDelta` -> `stdout`, durum/tool -> `stderr`, etkileşimli HITL desteği).
  - `fero stop` — çalışan daemon'ı `daemon.shutdown` ile kapatır, stale `daemon.json` varsa temizler.
  - `fero config init [--force]` — `.fero/config.toml` şablonu üretir (var olan dosyanın üzerine `--force` olmadan yazmaz).
  - `fero status`, `fero profile`, `fero index`, `fero test-tool`, `fero daemon`.
- **Tam Etkileşimli OLED-Karanlık `ratatui` TUI (`fero-tui/src/ui/`):**
  - **Üst Bilgi Şeridi (`widgets.rs`):** `FERO` rozeti, proje adı, canlı `active_provider/active_model` (ör. `local/qwen3.5-9b`), renk kodlu `[SAFE]` / `[DEV]` / `[TURBO]`, yetenek sayısı, canlı `tokens / max_context_tokens` (ör. `tok: X/32768`) ve bağlantı göstergesi.
  - **Akış Görünümü (`widgets.rs`):** Kullanıcı mesajları, akışkan asistan markdown/kod blokları, animasyonlu spinner ve `OK (ms)` / `DENIED` / `ERR` rozetli araç kartları, `PageUp`/`PageDown`/`Shift+Up/Down`/fare tekerleği ile kaydırma ve otomatik takip.
  - **HITL Modalı (`modal.rs`):** `PermissionApproval` (`[y]` bir kez, `[a]` oturum boyunca, `[n]` red) ve `ClarificationQuestion` (ok tuşları / `1-9` seçenek + serbest metin girişi).
  - **Giriş Çubuğu ve Slash Komutları (`mod.rs`):** Tek satır imleç düzenleme, geçmiş (`Up`/`Down`), `Ctrl+C` (çalışırken iptal, boştayken daemon'ı kapatmadan çıkış) ve `/help`, `/skills`, `/skill`, `/profile`, `/snapshots`, `/rollback`, `/compact`, `/new`, `/cancel`, `/clear`, `/quit`.

---

## 4. Mevcut `.fero/` Çalışma Alanı Durumu

Proje kökündeki `.fero/` dizini aktif durumda:
- `.fero/config.toml`: `active_provider = "local"`, `base_url = "http://127.0.0.1:18080/v1"`, `model = "qwen3.5-9b"`, `max_context_tokens = 32768`, `default_profile = "dev"`.
- `.fero/skills/workspace-architect/SKILL.md`: Örnek proje skill'i.
- `.fero/tools/echo_inspector.py`: Örnek PEP 723 Python aracı.
- `.fero/automations/watch-tests.toml`: Faz 3 otomasyon kural şablonu.
- `.fero/AGENT.md`: Otomatik üretilmiş yetenek indeksi.
- `.fero/state/`: `fero.db` (SQLite WAL) ve `daemon.json` çalışma durumu.

### Faz 3A — Gerçek `run_shell`, `tree-sitter` AST Motoru ve Canlı MCP Köprüsü ✅
- **Gerçek `run_shell` Alt Süreç Yürütme (`tools.rs`, `permission.rs`):**
  - Windows'ta `powershell.exe -NoProfile -NonInteractive -Command` (veya opsiyonel `shell="cmd"`), Unix'te `sh -c`, çalışma alanı doğrulamalı `cwd`, `kill_on_drop(true)`, yapılandırılabilir `timeout_ms` (varsayılan `30_000`, tavan `300_000`), `SecretVault` ortam izolasyonu ve `stdout`/`stderr` için 24 KB UTF-8 güvenli kırpma.
  - `Dev` profilinde sıkı salt-okunur komut beyaz listesi (`git status/diff/log/...`, `cargo check/test/...`, `ls`, `dir`, `pwd`, `rg`); `&&`, `||`, `;`, `|`, `>`, `<`, `` ` ``, `$(`, yeni satır içeren komutlar enjeksiyon korumasıyla `RequireApproval`'a yükseltiliyor.
- **`tree-sitter` AST Kod Haritası ve Sembol Okuyucu (`crates/fero-core/src/ast/`):**
  - Windows MSVC üzerinde sıfır uyarıyla derlenen `tree-sitter` 0.25 + Rust/Python/TypeScript/TSX/JavaScript gramerleri, `(path, mtime, size)` önbelleklemesi.
  - Yerleşik araçlar: `ast_map` ve `read_symbol` (yalnızca hedeflenen satır aralığını numaralı döndürür) + `ast.map` / `ast.symbol` RPC'leri + TUI `/map [path]` komutu.
- **Canlı Stdio MCP Köprüsü (`crates/fero-core/src/mcp/`):**
  - 4 katmanlı öncelik (`.fero/` > `.agent/` > `~/.fero/` > `~/.agent/`) ve güvenli `${ENV_VAR}` çözümlemesi (`SecretVault` filtreli).
  - `initialize` (`2024-11-05`) -> `notifications/initialized` -> `tools/list` / `tools/call` stdio JSON-RPC 2.0 istemcisi, `McpManager` ile tembel başlatma, yeniden bağlanma, SQLite FTS5 + `.fero/AGENT.md` kaydı, `ActionKind::McpCall` izin kapısı, `daemon.shutdown` sırasında temiz alt süreç sonlandırma, `mcp.status` / `mcp.refresh` / `mcp.call` RPC'leri ve TUI `/mcp` komutu.

### Faz 3B — Global Proje Hafızası, Paralel Git Worktree / Swarm ve Sıfır-Token Otomasyon Motoru ✅
- **Global Proje Kayıt Defteri ve Geçiş (`crates/fero-core/src/projects/` + `fero-protocol` + `fero-tui`):**
  - `FERO_HOME` destekli `~/.fero/projects.json` atomik depolama (`ProjectRecord`, benzersiz case-insensitive takma ad ve normalize kök dizin).
  - RPC'ler: `project.register`, `project.list`, `project.remove`, `project.current`, `project.open`.
  - CLI & TUI: `fero project add/list/open/run/remove` + `/projects`, `/project add [name]`, `/open <name>`.
- **Paralel Git Worktree Yöneticisi ve Swarm Koordinatörü (`crates/fero-core/src/worktree/` & `swarm/`):**
  - `.fero/state/worktrees/<task_id>/` üzerinde `fero/task/<short_id>` dalları; `create`, `diff_summary`, çakışma durumunda temiz `git merge --abort` yapan serileştirilmiş `merge_back`, `cleanup` ve `prune_orphans`.
  - `SwarmCoordinator` (`JoinSet` + `Semaphore` `max_parallel_agents`), paylaşımlı `Blackboard`, ebeveyn `CancellationToken` yayılımı, yerleşik `spawn_subagents` aracı, `swarm.spawn`/`swarm.status`/`worktree.*` RPC'leri ve `/worktrees` komutu.
- **Sıfır-Token Otomasyon İzleyicisi ve Zamanlayıcısı (`crates/fero-core/src/automation/`):**
  - `globset` + `notify` dosya değişikliği tetikleyicisi, 5/6 alanlı UTC `cron` eşleştiricisi (`cron.rs`), sıfır-token `[condition]` kabuk ön kontrolü, SQLite `automation_state` (v4 migrasyonu) ile `cooldown_sec`, `max_retries` ve `daily_token_budget` devre kesicileri.
  - `DaemonEvent::AutomationTriggered` / `BudgetWarning` yayınları, hot-reload, `automation.*` RPC'leri, `fero watch` / `fero automation list/trigger` ve `/automations` / `/trigger <name>`.

### Faz 4A, 4A.2 & 4A.3 — Masaüstü 3-Pane AI IDE (`fero-gui`: Tauri v2 + React 18 + TypeScript + Vite) ✅
- **İnce Tauri v2 Arka Ucu (`crates/fero-gui/src/`):**
  - `commands.rs`: `list_projects`, `pick_project_folder`, `add_project` (varsayılan `seed_skills = true` ile global/şablon skill'leri yeni projenin `.fero/skills/` dizinine kopyalar), `remove_project`, `ensure_project_daemon`, `stop_project_daemon`, `open_path_in_os`, `read_project_tree`, `read_project_file`, `write_project_file`, `build_html_preview_bundle`.
  - Global model/provider yönetimi (`~/.fero/config.toml` + canlı `model.list` / `model.set` RPC'leri) ve Windows `\\?\` önekini temizleyip UTF-8 zorlayan gerçek `run_shell` yürütücüsü.
- **3-Pane AI IDE Workbench (`crates/fero-gui/frontend/src/`):**
  - Monotonik `connectionEpoch` ve `activeProjectId` sabitlemesi, yarışsız canlı HITL (`ask_user` / `PermissionApproval`), `flex: 1 1 0; min-height: 0; overflow-y: auto` akıllı otomatik kaydırmalı + `↓ Jump to latest` butonlu Chat akışı.
  - Canlı `<think>` Reasoning akordeonu, mini-terminal `run_shell` kartları, satır numaralı birleşik `+`/`-` diff kartları (`Before/After` geçişli), `ToolCallArgsDelta` ile Center `Code` panelinde canlı `AI Writing <path>...` kod akışı (`Follow AI: ON/OFF`), ve TopBar'da canlı global Model Selector (`local` / `openrouter` / `mock` + özel model adı).

---

## 5. Sıradaki Adım (Faz 4B Yol Haritası)

### Faz 4B — Sesli İstemci (`fero-voice` — "Hey Fero")
1. Yerel wake-word ("Hey Fero") + düşük gecikmeli STT/TTS köprüsü üzerinden `fero-core` daemon'ına standart JSON-RPC 2.0 ince istemci bağlantısı ve sesli `InputRequest` yanıtlama.

### Faz 4 — Masaüstü Arayüzü (`fero-gui`) ve Sesli İstemci (`fero-voice`)
1. **Tauri v2 `fero-gui`:** `crates/fero-gui` rezervasyonundan gerçek masaüstü arayüzüne geçiş (görev ağacı, görsel diff/rollback, canlı token grafiği).
2. **`fero-voice`:** Yerel wake-word + STT/TTS köprüsü üzerinden `fero-core` daemon'ına ince istemci bağlantısı.
