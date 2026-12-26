# Fero — Sistem Mimarisi (ARCHITECTURE.md)

## 1. Vizyon ve Temel İlkeler
**Fero**, "tak-çalıştır" (zero-config) felsefesiyle çalışan, yerel-öncelikli (local-first), yüksek performanslı ve kendi araçlarını üretebilen otonom bir çoklu-ajan (multi-agent) geliştirme ve otomasyon motorudur.

* **Mikroçekirdek (Microkernel) Kararlılığı:** Rust tabanlı çekirdek (`fero-core`) yalnızca süreç yönetimi, mesaj yönlendirme, izolasyon, durum makinesi ve olay veri yolundan sorumludur. Skill, araç, MCP ve komut mantığı eklenti katmanında yaşar.
* **Tek Merkez, Çoklu İstemci (Daemon + Thin Clients):** Arka planda çalışan tek bir `fero-core` daemon'ı; Realtime Terminal (`fero-tui`), Masaüstü Arayüzü (`fero-gui`) ve Sesli Asistan ("Hey Fero") istemcilerine canlı (realtime) ve senkronize hizmet verir.
* **Sıfır Token İsrafı:** Kod incelemede `tree-sitter` + `ripgrep` tabanlı AST haritalama, yetenek keşfinde `.fero/AGENT.md` üzerinden lazy loading, sürekli otomasyonlarda ise deterministik Rust bekçi katmanı kullanılır.
* **İzole ve Paralel Yürütme:** Alt ajanlar birbirini ezmeden paralel çalışır (Git Worktrees), ajanların ürettiği Python araçları `uv` ile izole alt süreçlerde koşar.

---

## 2. Rust Cargo Workspace Yapısı

Proje tek bir Rust Cargo Workspace altında modüler crate'lerden oluşur:

```text
fero/
├── Cargo.toml                  # Workspace tanımı
├── ARCHITECTURE.md
├── crates/
│   ├── fero-protocol/          # Ortak veri tipleri, JSON-RPC, Event Bus şemaları, izin profilleri
│   ├── fero-core/              # Headless daemon, orkestratör, sandbox, watcher, SQLite store
│   ├── fero-tui/               # ratatui tabanlı canlı terminal istemcisi
│   └── fero-gui/               # Tauri v2 (Rust backend + React/TS frontend) masaüstü uygulaması
└── .fero/                      # Proje içi (veya ~/.fero global) yetenek ve otomasyon dizini
    ├── AGENT.md                # Otomatik üretilen hafif skill/tool indeksi (Lazy Load girişi)
    ├── mcp.json                # Harici MCP sunucu tanımları
    ├── skills/                 # Markdown tabanlı skill talimatları ve referanslar
    ├── tools/                  # Kullanıcı veya ajan tarafından yazılmış PEP 723 Python (.py) araçları
    └── automations/            # Deterministik tetikleyici ve denetim kuralları (.toml)
3. Katmanlı Mimari3.1. fero-protocol (Ortak Sözleşme Katmanı)Tüm bileşenlerin konuştuğu tek tip veri yapıları ve iletişim protokolüdür.Taşıma Katmanı (Transport): Yerel IPC (Linux/macOS: Unix Domain Socket, Windows: Named Pipe) ve GUI/uzak istemciler için WebSocket.Protokol: Çift yönlü JSON-RPC 2.0 + Streaming Event akışı.Birleşik Yetenek Şeması (Unified Capability): Yerel Python araçları, MCP araçları, Skill'ler ve Slash komutları (/build, /review) çekirdeğe aynı JSON şemasıyla kayıt olur. Ajan tarafında kaynak farkı soyutlanır.3.2. fero-core (Headless Daemon)Arka planda çalışan ana motordur. Terminal veya GUI kapansa dahi aktif görevler ve otomasyonlar kesintisiz devam eder.a) Ajan Döngüsü ve Human-in-the-Loop Durum MakinesiHer ajan ve alt ajan bağımsız bir asenkron durum makinesi (State Machine) olarak çalışır:Durumlar: Idle -> Planning -> Running -> WaitingForUser -> Resumed -> Completed / Failed / CancelledSoru Sorma ve Onay Akışı: Bir ajan kullanıcıya netleştirici soru sormak veya izin almak istediğinde thread'i bloklamaz; durumu WaitingForUser yapıp Event Bus'a InputRequest olayı fırlatır. Kullanıcı TUI, GUI veya sesli arayüzden hangisinden yanıt verirse ajan kaldığı bağlamdan devam eder.b) Süreç ve Python Sandbox Yöneticisi (uv + IPC)Ajanların ürettiği veya .fero/tools/ altındaki Python araçları PyO3 ile gömülmez; uv run --isolated <script.py> komutuyla bağımsız alt süreç olarak başlatılır.Bağımlılıklar dosya başındaki PEP 723 bloğundan uv tarafından önbellekli ve milisaniyeler içinde çözülür.Haberleşme stdin/stdout üzerinden JSON-RPC ile yapılır.Çekirdek her alt sürece CPU/RAM sınırı, zaman aşımı (timeout) ve işletim sistemi seviyesi izolasyon (Linux: bwrap/cgroups, Windows: Job Objects) uygular. Takılan veya taşan süreç çekirdeği etkilemeden sonlandırılır.c) Paralel Çoklu Ajan ve İzolasyon (Swarm Engine)Git Worktrees: Eş zamanlı kod düzenleyen her alt ajan için izole bir geçici Git Worktree oluşturulur. Değişiklikler yalnızca testler ve kontroller geçerse ana çalışma ağacına birleştirilir.Blackboard (Ortak Hafıza): Alt ajanlar birbirine uzun metin özetleri göndermek yerine bellek içi (in-memory) ve SQLite destekli ortak bir Event Bus / Blackboard üzerinden bulguları (hata çözümleri, API şemaları, mimari kararlar) anlık paylaşır.Hibrit Model Yönlendirici (Provider Trait): Bulut (Anthropic, OpenAI, Google vb.) ve yerel (llama-server / OpenAI-uyumlu) sağlayıcıları tek bir LlmProvider trait'i arkasında toplar. Orchestrator güçlü modelle plan yaparken; arama, özetleme, test yazma ve basit refactor işleri hızlı/yerel modellere dağıtılır. Rate-limit durumunda otomatik retry ve fallback uygular.d) Token Tasarruflu Kod İndeksleyicitree-sitter + ripgrep: Proje açılışında ve dosya değişikliklerinde kod tabanının AST (fonksiyon imzaları, sınıflar, modül bağımlılıkları) haritası çıkarılır. Ajanlar tüm dosyayı okumak yerine yalnızca ilgili sembol aralığını çeker.e) Oturum Kalıcılığı, Rollback ve Compaction (SQLite)Event Sourcing: Tüm konuşmalar, tool çağrıları, token/maliyet metrikleri ve dosya diff snapshot'ları yerel SQLite veritabanına yazılır. Herhangi bir adıma tek komutla geri dönülebilir (rollback).Otomatik Sıkıştırma (Compaction): Bağlam penceresi belirlenen eşiğe (%75-80) ulaştığında arka planda hızlı bir model eski tool çıktılarını özetleyerek ana ajanın bağlamını temizler.3.3. .fero/ Eklenti ve Lazy-Loading MotoruOtomatik İndeksleyici: fero-core açılışta ve dosya değişikliğinde .fero/skills/, .fero/tools/ ve .fero/mcp.json dosyalarının başlık/meta verilerini tarayarak .fero/AGENT.md dosyasını otomatik güncel tutar.2 Aşamalı Lazy Loading:Ajan oturum başında yalnızca hafif .fero/AGENT.md indeksini (veya yüzlerce skill arasında SQLite FTS5 ile filtrelenmiş en alakalı adayları) görür.İhtiyaç duyduğunda çekirdeğin sunduğu load_skill(name) veya invoke_tool(name) çağrısıyla tam talimatı o an bağlama yükler.Yaşam Döngüsü Kancaları (Hooks): Eklentiler on_user_prompt, before_tool_call, after_tool_call, on_file_edit ve on_agent_complete olaylarına abone olabilir.4. Güvenlik Profilleri ve Sır Yönetimi (Permission Gate)Kullanıcı oturum bazında veya otomasyon kuralı bazında 3 güvenlik profilinden birini seçebilir:ProfilDosya Okuma / ASTProje İçi Dosya YazmaKod / Shell / uv ÇalıştırmaAğ / Harici MCPSafeOtomatikOnay isterOnay isterOnay isterDevOtomatikOtomatikOnay ister (beyaz liste hariç)Onay isterTurboOtomatikOtomatikOtomatikOtomatikTurbo Emniyet Sibobu: Turbo profili sıfır onay sorarak tam otonom çalışır; ancak her işlem öncesi otomatik Git Worktree izolasyonu veya SQLite/Git snapshot alınarak geri dönüş garantilenir.Sır İzolasyonu (Vault): Sistem .env değişkenleri ajanların çalıştırdığı araçlara toplu olarak aktarılmaz. Her araç veya MCP sunucusu yalnızca manifestinde açıkça izin verilen ortam değişkenlerine erişebilir.5. Sıfır Token Bekçili Otomasyon MotoruSürekli çalışan denetleme ve arka plan görevleri iki aşamalı yürütülür:Deterministik Bekçi Katmanı (Rust — 0 Token):Dosya İzleyici (notify): Belirli glob desenlerindeki değişiklikleri izler.Zamanlayıcı (Cron / Interval): Periyodik kontrolleri tetikler.Log / Süreç / Webhook Dinleyici: Hata loglarını, çöken yerel servisleri veya gelen HTTP webhook'larını yakalar.Ön Koşul (Condition): İsteğe bağlı olarak önce ucuz bir kabuk/Python sağlık kontrolü çalıştırılır; yalnızca koşul sağlanırsa (ör. exit code != 0) LLM uyandırılır.Ajan Uyanışı ve Emniyet Sibopları (Circuit Breaker):Tetiklenen kural ilgili skill ve güvenlik profiliyle bir arka plan ajanı başlatır.Cooldown: Aynı kuralın üst üste tetiklenmesini engeller.Max Retry & Token Budget: Belirlenen deneme veya günlük token limiti aşılırsa kural otomatik duraklatılır ve TUI/GUI'ye bildirim düşer.Örnek .fero/automations/watch-tests.toml:Ini, TOMLname = "watch-rust-tests"
enabled = true
profile = "dev"

[trigger]
type = "file_change"
paths = ["crates/**/*.rs"]
debounce_ms = 1500

[condition]
command = "cargo test --quiet"
run_on_nonzero_exit = true

[action]
skill = "rust-debugger"
prompt = "Başarısız olan testleri analiz et, izole worktree üzerinde düzelt ve diff önerisi oluştur."

[limits]
cooldown_sec = 300
max_retries = 3
daily_token_budget = 150000
6. İstemci Katmanları (TUI, GUI, Voice)İstemciTeknolojiTemel SorumlulukCLI / TUI (fero-tui)Rust + ratatuiSıfır gecikmeli terminal akışı, paralel ajan durum çubukları, tek tuşla onay/red, hızlı profil geçişi (fero up, fero turbo, fero watch).Masaüstü (fero-gui)Tauri v2 + React/TSParalel ajan görev ağacı, görsel diff inceleme ve tek tıkla rollback, .fero/ skill/tool/otomasyon yöneticisi, canlı maliyet/token grafiği.Sesli Arayüz (fero-voice)İstemci Modülü (Faz 4)Yerel wake-word ("Hey Fero") + düşük gecikmeli STT/TTS köprüsü. Daemon'a standart istemci gibi bağlanarak sesli komut gönderir ve InputRequest sorularını sesli yanıtlar.7. Geliştirme Fazları (Roadmap)Faz 1 — Çekirdek ve Protokol (MVP): Cargo workspace kurulumu, fero-protocol şemaları, fero-core daemon iskeleti (IPC/WebSocket Event Bus), LlmProvider trait'i, SQLite oturum kaydı ve uv tabanlı izole Python tool yürütücüsü.Faz 2 — Yetenek Motoru ve TUI: .fero/ tarayıcısı, otomatik AGENT.md indeksleyici + lazy loading, güvenlik profilleri (Safe/Dev/Turbo), Human-in-the-Loop durum makinesi ve fero-tui (ratatui) canlı arayüzü.Faz 3 — Çoklu Ajan, AST ve Otomasyon: tree-sitter + ripgrep kod haritası, paralel Git Worktree yöneticisi, Blackboard ortak hafıza, MCP köprüsü ve sıfır token bekçili otomasyon motoru (.fero/automations/).Faz 4 — GUI ve Sesli Asistan: Tauri v2 tabanlı fero-gui masaüstü uygulaması, canlı TUI-GUI senkronizasyonu ve "Hey Fero" sesli istemci entegrasyonu.