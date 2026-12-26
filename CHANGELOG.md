# Changelog

All notable changes to **AetherPlayer** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
