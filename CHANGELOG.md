# Changelog

All notable changes to **AetherPlayer** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.1] - 2026-12-26

### Added
- **3-Layer Zero-Data-Loss Vault (`src/core/library.rs`, `src/app.rs`, `src/ui/addons_settings.rs`)**:
  - **Self-Healing Atomic Storage**: Atomic `.tmp` + `sync_all()` writes with rolling `library.bak.json` rotation and automatic startup recovery from `.bak`, `Documents\AetherPlayer\aether-backup-latest.json`, or daily snapshots if primary `library.json` is missing or damaged.
  - **Synchronous Shutdown & Player-Exit Flush**: Saves active watch progress (`time_pos`), `library.json`, `config.json`, and the portable Documents mirror synchronously on player exit and window close (`Drop`).
  - **Portable `Documents\AetherPlayer\` Mirror + 14-Day Snapshots + CSV Export**: Automatically keeps a redacted portable JSON backup and 14-day rolling snapshots outside hidden `AppData`, exports Excel/Trakt/Letterboxd-ready UTF-8 CSV (`aether-library-export.csv`), supports non-destructive smart-merge restore, and adds 1-click **"Buluta Şimdi Gönder"** chunked Stremio Cloud backup with retry queue.

### Fixed
- **Google Translate HTTP 429 & HTML Error Scrubbing (`src/core/ai_subtitles.rs`, `src/app.rs`)**:
  - Routed Google Translate through a multi-mirror failover chain (`client=at` -> `client=gtx` -> `mozhi.adminforge.de` -> Reverso Neural safety net) so per-IP `client=gtx` rate limits no longer fail health checks or episode translation.
  - Scrubbed raw HTML error pages (`<html><head><title>Sorry...</title>`) into clean Turkish status messages.
  - Prioritized instant zero-VRAM **Reverso Neural (`FreeCloud`, ~0.25s/batch)** in `Otomatik (Ücretsiz)` mode while keeping **Google Translate** and **Built-In Local GPU AI** directly selectable in 1 click.

## [0.3.0] - 2026-12-26

### Added
- **Jet-Speed Non-Debrid Playback Engine (`src/core/stream_ranker.rs`, `src/player/server.rs`, `src/player/mpv_ffi.rs`, `src/api/stremio.rs`, `src/app.rs`)**:
  - **No-Debrid Jet-Start Scoring & Speed Badges (`SpeedTier`)**: Prioritizes fast-start free HTTP and high-seed/compact P2P streams over slow low-seed remuxes, isolates fake-HTTP notice traps (`Shluflix`, `Orion`, bare root URLs), deduplicates canonical `(infoHash, fileIdx)` entries while unioning trackers, excludes 0-seed torrents from smart picks/failover when live candidates exist, and surfaces monochrome `SpeedTier` badges (`Anında HTTP`, `Jet · N seed`, `Hızlı · N seed`) across Detail and Player stream lists.
  - **Two-Wave Stream Scheduler & RAM Stream Cache**: Runs speculative stream scans in parallel with cached Detail metadata at T=0, keeps a 5-minute 40-entry RAM cache, triggers Smart Play immediately on Wave-0 elite free addon completion, excludes legacy `*.herokuapp.com` hosts from Tier 0, and trips a 1-strike 30-minute circuit breaker on DNS/HTML errors.
  - **Verified P2P Tracker Injection & Non-Blocking Server Warmup**: Injects 14 live-verified public UDP/HTTP trackers plus `dht:{hash}` with proper `tracker:` prefixes in both `?tr=` URLs and `/create` requests, and fires torrent warmup asynchronously (`0ms` blocking wait).
  - **True First-Frame Adaptive Failover & Fast-Open `libmpv` Tuning**: Reuses a warm-idle `libmpv` session across player exits, applies verified API-2.7 fast-open options (`cache-pause-wait=0.5`, `demuxer-lavf-analyzeduration=2`), decouples resume seeking from subtitle/skip-intro loading, and validates genuine `first_frame_ready` playback with adaptive `5s` HTTP / `9s` P2P stall-failover and GPUI OSD feedback.
- **Instant `<150ms` Search Hub & Reliable Keyboard Input (`src/api/stremio.rs`, `src/ui/search.rs`, `src/ui/mod.rs`, `src/app.rs`)**:
  - **3-Stage Instant Search + `Kişiler` Strip**: Adds pooled IMDb Suggestion search with Turkish UTF-8 query encoding, editorial/game filtering, live circular actor/director chips (`Kişiler` -> 1-click filmography drawer), non-blocking Stage-2 addon enrichment, and Up/Down/Enter keyboard result navigation.
  - **Zero-Trap Pro Text Input**: Fixes all 7 Search focus traps (auto-focus on `Route::Search`, window focus recovery, query preservation across Detail/Back, route-leave focus cleanup), adds Turkish Windows `AltGr` + `Ctrl+A/C/X/V/Backspace` editing, and unifies `on_mouse_down` + `IBeam` + unclipped caret + `X` clear button across Search, Library, Discover, Addons, and Settings.
- **Cross-Screen UI Polish (`src/ui/home.rs`, `src/ui/shell.rs`, `src/ui/addons_settings.rs`, `src/ui/discover.rs`, `src/ui/library.rs`, `src/ui/calendar.rs`, `src/ui/player_panel.rs`)**:
  - Upgraded Home Hero Billboard to transparent Metahub ClearLogos and the 3-layer OLED cinema vignette.
  - Overhauled `Eklentiler` with a slim `52px` Stremio Account bar, `44px` single-row custom URL installer, quiet monochrome health dot counters, and flat hairline-divided addon rows.
  - Added a crisp `2.5px` active sidebar accent bar with clean section grouping (`GÖZAT`, `KÜTÜPHANE`, `SİSTEM`), unified typography and hairline borders across all screens, and ensured warm-idle `libmpv` pre-warming never triggers the companion bar or `"Oynatıcıya Dön"` before actual playback starts.
- **Zero-Cost, Zero-API-Key Subtitle Translation Suite & Native Win32 Zero-CMD Launch (`src/core/local_ai.rs`, `src/core/ai_subtitles.rs`, `src/ui/addons_settings.rs`, `src/app.rs`)**:
  - Added 4 free, zero-API-key user-selectable subtitle translation engines out of the box: `Otomatik (Ücretsiz)`, `Ücretsiz Bulut (Reverso Nöral · 0 MB / ~0.3s)`, `Google Translate (0 MB / ~0.15s)`, and `Ücretsiz Yerel AI (GPU)` (1-click managed portable `llama.cpp` Vulkan runtime with `Gemma 3 4B`, `Qwen 2.5 3B`, or `Qwen 2.5 7B`, auto-idle shutdown, `CREATE_NO_WINDOW` + `KillOnCloseJob`).
  - Moved custom Model & API Key settings (`Ollama`, `Gemini`, `Groq`, `OpenRouter`, `OpenAI Uyumlu`) into a clean collapsible `"Özel Model & API Anahtarı (İsteğe Bağlı)"` section collapsed by default.
  - Replaced `cmd /C start` browser opening with native Win32 `ShellExecuteW` so `cmd.exe` is never spawned anywhere in the application.
- **Zero-PII Visual Showcase & Human-First Documentation (`--demo-showcase`, `assets/screenshots/*`, `README.md`)**:
  - Added `--demo-showcase` and `--trailer-seek=<secs>` guest capture mode (zero personal disk reads/writes, live 1080p cinema frames behind Cinema HUD and AI Subtitle Studio).
  - Rewrote `README.md` into a concise, human-first guide with 5 optimized zero-PII desktop screenshots.

## [0.2.0] - 2026-12-26

### Added
- **Live Series Release Calendar (`Route::Calendar`, `Takvim`)**:
  - New `Takvim` sidebar navigation item with a quiet unwatched recent-episode count badge and `Ctrl+K` Command Palette entry (`Yayın Takvimi`).
  - Interactive 7-day (`Pzt..Paz`) week strip, `İzlenenleri Gizle` filter, and 3 chronological buckets (`Yeni Yayınlandı (Son 7 Gün)`, `Bu Hafta & Yaklaşanlar` capped at `+60d` with quiet far-future count, and `Son Yayınlananlar (Son 30 Gün)`).
  - Borderless responsive 3/4-column 16:9 episode still cards with Turkish countdown labels (`Bugün`, `Dün`, `Yarın`, `3 gün sonra`), automatic series backdrop fallback for unaired episodes, 1-click `Oynat` on aired episodes, strict Season 0 promo filtering, and 6-hour persistent disk caching (`%APPDATA%\aether-gpui\calendar_cache.json`).
- **Clickable Cast, Director & Writer Filmography Sheet (`src/api/person.rs`, `src/ui/person_drawer.rs`)**:
  - Click any cast, director, or writer credit on `Route::Detail` or inside Cinema Player X-Ray (without pausing playback) to open a right-anchored frosted **Person Filmography Sheet**.
  - Single-round-trip IMDb GraphQL `mainSearch(NAME)` lookup with 30-minute in-memory cache, `63×` lighter `UX280` circular portrait (`72×72` with monogram fallback), Turkish bio + profession localization, `Tümü | Filmler | Diziler` filter tabs, cameo/miscellaneous filtering, breakout-role ranking, and 3-column 2:3 filmography posters.
- **100% Local Personalized `"Senin Zevkine Göre"` Home Rail (`src/core/taste.rs`, `src/ui/home.rs`)**:
  - Zero-tracking local taste engine computing weighted genre preferences (with `0.75` Drama IDF damping, recency boost, era & media-type preference, and strict watched-title exclusion) from your local/synced library (hidden cleanly for guests or `< 3` meaningful titles).
  - Feeds directly into multi-genre IMDb `advancedTitleSearch` (`allGenreIds` with `anyGenreIds` fallback) and smooth-scrollable Home rail with 1-click `Tümü >` Discover jump.
- **Minimalist Sinefil Watch Stats Modal (`src/core/taste.rs`, `src/ui/library.rs`)**:
  - New `İstatistikler` trigger on `Kütüphane` (and `Ctrl+K` -> `İzleme İstatistikleri`) presenting 4 flat KPI tiles (`Toplam İzleme`, `Kütüphane`, `Ortalama Puanın`, `Tamamlanan`), a 4px segmented watch-status strip, Top 6 localized genres, and a conditional 10-bar rating histogram (`rated_count >= 5`).
- **Cinema Player DSP, Chapters, Screenshots & Next-Episode Stream Prefetch (`src/player/mpv_ffi.rs`, `src/ui/cinema_player.rs`, `src/app.rs`)**:
  - **Night Mode Dynamic Range Compression (`Shift + D`)**: Idempotent `libmpv` `lavfi=[dynaudnorm=f=150:g=15:p=0.9:m=10:c=1]` filter persisted in `config.json` and accessible inside Gear -> `Ses Kanalı`.
  - **Live Audio Delay (`±50ms` stepper)**: Live `audio-delay` calibration (`-5.0s..=+5.0s`) inside Gear -> `Ses Kanalı` with 1-click reset and automatic reset on stream change.
  - **Native Chapters Navigation (`PgUp / PgDn`, `Ctrl+Left / Ctrl+Right`)**: Smart 3-second previous-chapter rule, hover seekbar chapter titles, and a hairline-divided `Bölümler (Sahne)` chapter list inside Gear -> `Görüntü & Bilgi`.
  - **Lossless PNG Frame Screenshots (`F12 / Ctrl+Shift+S`, `Shift + F12` with subtitles)**: Saves sanitized Turkish-safe `.png` captures to `Pictures/AetherPlayer/` with GPU direct `screenshot-to-file` and software BGRA->RGB fallback.
  - **Silent Next-Episode Stream Prefetcher**: Pre-warms next episode streams at `>= 75%` playback progress (`15`-minute TTL, 0 UI wakeups) for near-instant binge transitions.
- **Fresh-PC `libmpv-2.dll` Onboarding & In-App GitHub Releases Updater (`src/core/updater.rs`, `src/ui/addons_settings.rs`, `src/app.rs`)**:
  - Clean frosted **`libmpv-2.dll Kurulumu Gerekli`** setup guide modal (with 2-step instructions, `libmpv İndir`, `Uygulama Klasörünü Aç`, and live `Yeniden Tara`) plus inline links in `Ayarlar -> Yedek & Sistem` when `libmpv-2.dll` is missing on a fresh Windows PC.
  - Explicit on-demand **`Güncellemeleri Kontrol Et`** button in `Ayarlar -> Yedek & Sistem` and `Ctrl+K` Command Palette (SemVer 2.0.0 comparison, trusted repository URL validation, zero background/startup network nags).
- **GitHub Actions Windows CI (`.github/workflows/ci.yml`)**:
  - Automated `windows-latest` MSVC build verification (`RUSTFLAGS=-D warnings cargo check --all-targets`) and full offline unit + hygiene integration test suite on every push to `main` and pull request.

### Changed
- **Zero Console Window Flash in Release Builds (`src/main.rs`)**: Enabled `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` so double-clicking `aether-gpui.exe` in Windows Explorer launches directly as a native GUI application (`Subsystem = 2`).
- **MSVC Embedded Manifest Compatibility (`build.rs`)**: Added automatic `cargo:rustc-link-arg=/MANIFEST:NO` on MSVC toolchains so pure-Rust `aether_resources.res` (`RT_MANIFEST` + 7-frame `RT_ICON`) links cleanly on both GNU and MSVC targets.
- **Unified HTTP User-Agent & OpenRouter Referer**: Standardized all HTTP clients to `AetherPlayer/0.2.0` and updated OpenRouter `HTTP-Referer` to `https://github.com/TReaperTR/aether-player`.
- **Faster Startup & Smoother Hero Transitions (`src/main.rs`, `src/app.rs`)**: Parallelized startup disk cache warming (`tr_cache.json` + `reviews_cache.json`), atomic temp-write image caching, and background adjacent Hero backdrop prefetching.

---

## [0.1.0] - 2026-12-25

### Added
- Initial public release of **AetherPlayer** — native 120fps Rust + GPUI 0.3.0 (Direct3D 11) + dynamic `libmpv-2.dll` (`vo=gpu-next` D3D11) desktop cinema client for Stremio.
- Full-bleed Apple TV+ × Infuse 8 Detail page with transparent Metahub ClearLogos, 16:9 `Bölümler` grid, Slide-Over `Kaynaklar` sheet, HTML entity decoding, and 2-column Turkish IMDb user reviews.
- Anti-AI-slop Cinema Player with feathered edge scrims, borderless GPU-vector controls, unified Gear `Ayarlar` popover, bundled MPV GLSL user shaders (`CAS`, `Cinema Clarity`, `Anime Crisp`), Prime Video X-Ray telemetry, 3-tab Subtitle Studio, Skip Intro, and in-player `Bölümler`/`Kaynaklar`/`?` overlays.
- True LLM AI Subtitle Translation Engine (`Ollama`, `Gemini`, `Groq`, `OpenRouter`, `OpenAI Compatible`, zero Google Translate) with progressive fast-start live `sub-reload` and embedded MKV/MP4 extraction via `ffmpeg.exe`.
- 1-to-1 Stremio Cloud Library sync (`datastoreGet`/`datastorePut` + 1-click browser Link login), No-Debrid free P2P stream ranking, silent `127.0.0.1:11470` streaming server auto-launcher with Win32 Job Object cleanup, live IMDb GraphQL theme/concept discovery, 120fps smooth scrolling, 5 OLED themes, 260-entry bounded LRU VRAM cache, and pure-Rust Win32 icon/manifest embedding.
