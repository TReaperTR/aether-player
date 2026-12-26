<p align="center">
  <img src="assets/brand/aether_logo.png" width="96" alt="AetherPlayer Logo" />
</p>

<h1 align="center">AetherPlayer</h1>

<p align="center">
  <strong>Native 120fps Rust + GPUI (Direct3D 11) + <code>libmpv</code> (<code>vo=gpu-next</code> D3D11) Desktop Cinema Client for Stremio.</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Version-v0.2.0-09090c?style=flat-square" alt="Version v0.2.0" />
  <img src="https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust" alt="Rust 2021" />
  <img src="https://img.shields.io/badge/UI-GPUI%200.3%20(D3D11)-111319?style=flat-square" alt="GPUI 0.3 Direct3D 11" />
  <img src="https://img.shields.io/badge/Video-libmpv%20gpu--next-E50914?style=flat-square" alt="libmpv gpu-next" />
  <a href="https://github.com/TReaperTR/aether-player/actions/workflows/ci.yml"><img src="https://github.com/TReaperTR/aether-player/actions/workflows/ci.yml/badge.svg" alt="Windows CI" /></a>
  <img src="https://img.shields.io/badge/Tests-369%20Passing-2ea043?style=flat-square" alt="369 Tests Passing" />
  <img src="https://img.shields.io/badge/License-MIT-blue?style=flat-square" alt="MIT License" />
</p>

AetherPlayer GPUI is a pure native Windows cinema player built on Zed's GPU-accelerated [GPUI 0.3.0](https://www.gpui.rs/) framework and dynamic `libmpv-2.dll` FFI — delivering instant startup, 120fps hardware-accelerated navigation, direct GPU `vo=gpu-next` (`gpu-api=d3d11`, `hwdec=d3d11va`) 60fps+ playback with real bundled MPV GLSL shaders composited underneath a transparent DirectComposition Apple TV+ HUD, live series Release Calendar, clickable cast/director filmography sheets, 100% local personalized taste recommendations & Sinefil watch stats, 1-to-1 Stremio Cloud Library sync (including 1-click browser Link login), and Netflix × Prime Video Discovery & Search — without Electron or WebView overhead.

---

## Quick Start (GitHub Release — Windows x64)

AetherPlayer ships as a portable single-binary Windows GUI application (`Subsystem = Windows GUI`, zero console window, zero VC++ Redistributable or OpenSSL dependencies):

1. **Download & Extract** `AetherPlayer-v0.2.0-windows-x64.zip` from [GitHub Releases](https://github.com/TReaperTR/aether-player/releases) (and optionally verify `SHA256SUMS.txt`).
2. **Provide `libmpv-2.dll`** *(one-time setup)*:
   - If **Stremio** or **Stremio Enhanced** is already installed, AetherPlayer auto-discovers `libmpv-2.dll` automatically — just double-click `aether-gpui.exe`!
   - On a fresh Windows PC, download `libmpv-2.dll` from [`mpv-dev-x86_64`](https://sourceforge.net/projects/mpv-player-windows/files/libmpv/) and drop it right beside `aether-gpui.exe` (if missing when starting playback, AetherPlayer opens a guided 2-step **`libmpv-2.dll Kurulumu Gerekli`** modal with direct download, install-folder shortcut, and live **`Yeniden Tara`**).

See [CHANGELOG.md](CHANGELOG.md) for full `v0.2.0` release notes.

---

## Key Features

### What's New in `v0.2.0` — Calendar, Person Filmography, Local Taste, Cinema DSP & Portability
- **Live Series Release Calendar (`Takvim` — `src/core/calendar.rs`, `src/ui/calendar.rs`, `src/ui/shell.rs`)**:
  - Dedicated **`Takvim`** sidebar route (with quiet unwatched recent-episode count badge) and `Ctrl+K` Command Palette entry (`Yayın Takvimi`).
  - Interactive 7-day (`Pzt..Paz`) week strip, `İzlenenleri Gizle` filter, strict Season 0 promo filtering, 6-hour persistent disk cache (`%APPDATA%\aether-gpui\calendar_cache.json`), and 3 chronological buckets (`Yeni Yayınlandı (Son 7 Gün)`, `Bu Hafta & Yaklaşanlar` capped at `+60d`, `Son Yayınlananlar (Son 30 Gün)`).
  - Responsive 3/4-column borderless 16:9 episode cards with Turkish relative countdowns (`Bugün`, `Dün`, `Yarın`, `3 gün sonra`), automatic series backdrop fallback for unaired episodes, and 1-click `Oynat` on aired episodes.
- **Clickable Cast, Director & Writer Filmography Sheet (`src/api/person.rs`, `src/ui/person_drawer.rs`)**:
  - Click any cast, director, or writer credit on `Route::Detail` or inside Cinema Player **X-Ray** (without interrupting playback) to open a right-anchored frosted **Person Filmography Sheet**.
  - Single-round-trip IMDb GraphQL `mainSearch(NAME)` lookup with 30-minute in-memory cache, `63×` lighter `UX280` circular `72×72` portrait (with monogram fallback), translated Turkish bio & localized professions (`Oyuncu`, `Yapımcı`, `Yönetmen`, `Senarist`), `Tümü | Filmler | Diziler` filter tabs, cameo/miscellaneous filtering, breakout-role ranking, and 3-column 2:3 filmography posters.
- **100% Local `"Senin Zevkine Göre"` Home Rail & Sinefil Watch Stats (`src/core/taste.rs`, `src/ui/home.rs`, `src/ui/library.rs`)**:
  - Zero-tracking local taste engine weighting watch status, favorites, ratings, and recency (with `0.75` Drama IDF damping and strict watched-title exclusion; hidden cleanly for guests or `< 3` genre-tagged titles) powering the smooth-scrollable **`Senin Zevkine Göre`** Home rail via multi-genre IMDb `advancedTitleSearch`.
  - Centered frosted **`İzleme İstatistikleri`** modal on `Kütüphane` (`İstatistikler` button & `Ctrl+K`): 4 flat KPI tiles (`Toplam İzleme`, `Kütüphane`, `Ortalama Puanın`, `Tamamlanan`), `4px` segmented status distribution strip, Top 6 localized genres, and conditional 10-bar rating histogram (`rated_count >= 5`).
- **Cinema Player Night Mode DRC, Audio Delay, Chapters, Screenshots & Binge Prefetch (`src/player/mpv_ffi.rs`, `src/ui/cinema_player.rs`, `src/app.rs`)**:
  - **Night Mode Audio (`Shift + D`)**: Idempotent `libmpv` dynamic range compression (`lavfi=[dynaudnorm=f=150:g=15:p=0.9:m=10:c=1]`) persisted across sessions + live **`±50ms` Audio Delay** stepper (`-5.0s..=+5.0s`) inside Gear -> `Ses Kanalı`.
  - **Native Chapters (`PgUp / PgDn`, `Ctrl+Left / Ctrl+Right`)**: Smart 3-second previous-chapter rule, hover seekbar chapter titles, and hairline-divided **`Bölümler (Sahne)`** chapter list inside Gear -> `Görüntü & Bilgi`.
  - **Lossless PNG Screenshots (`F12 / Ctrl+Shift+S`, `Shift + F12` with subtitles)**: Saves Turkish-safe `.png` captures to `Pictures/AetherPlayer/` with GPU `screenshot-to-file` and software BGRA->RGB fallback.
  - **Silent Next-Episode Stream Prefetch**: Pre-warms next-episode streams at `>= 75%` playback progress (`15`-min TTL, 0 UI wakeups) for instant binge transitions.
- **Fresh-PC `libmpv-2.dll` Onboarding, In-App GitHub Releases Updater & Windows CI (`src/core/updater.rs`, `.github/workflows/ci.yml`, `build.rs`, `src/main.rs`)**:
  - Native Windows GUI release binary (`#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`, MSVC `/MANIFEST:NO`, unified `AetherPlayer/0.2.0` User-Agent), explicit on-demand **`Güncellemeleri Kontrol Et`** SemVer check in `Ayarlar -> Yedek & Sistem` & `Ctrl+K`, and automated `windows-latest` CI workflow.

### Apple TV+ × Infuse 8 Detail Redesign & IINA × uosc × Vidstack Cinema Player
- **Full-Bleed Editorial Detail Page (`src/ui/detail.rs`, `src/ui/reviews.rs`, `src/core/translate.rs`, `src/api/stremio.rs`)**:
  - **Full-Bleed Cinematic Hero & Transparent ClearLogo**: Edge-to-edge widescreen backdrop with a 3-layer cinema vignette leaving top-right artwork luminous, flush left-aligned transparent Metahub ClearLogo (`metahub_logo_url` with crisp `42px` decoded fallback), single plain `·` metadata strip, pre-translated Turkish synopsis, single `44px` action row (`Oynat`/`Devam Et`, `Fragman`, `Kaynaklar · N`, consolidated **`İzliyorum ▾` / `Listeye Ekle ▾` Watch Popover** housing watch status, favorite, collections, and 1–10 rating), quiet `Akıllı Seçim` caption, and full **HTML entity decoding** (`decode_html_entities` fixing entities like `Jun&apos;ya Enoki` → `Jun'ya Enoki` across credits, synopses, episodes, and reviews while preserving URL query parameters).
  - **Full-Width 16:9 `Bölümler` Grid & Slide-Over `Kaynaklar` Cinema Sheet**: Responsive 3/4-column widescreen 16:9 episode stills with bottom scrim (`BÖLÜM N`, `Kaldığın Yer` + `3px` progress rail, `İzlendi`), 1-click smart episode playback (`play_episode_smart`), per-episode frosted `Kaynaklar` trigger (`open_sources_for_episode`), and an on-demand right-anchored Slide-Over **`Kaynaklar`** sheet (`detail_sources_open`, `120fps` `detail_sources_scroll`) featuring a single concise **`ÖNERİLEN`** banner, `Tümü | 4K | 1080p` + `Filtre ▾` bar, and monochrome hairline-divided rows (zero neon score dots or legacy split-column clutter) — followed by a **2-column editorial `İzleyici Yorumları`** section and full-width **`Benzer Yapımlar`** rail.
- **Anti-AI-Slop Cinema Player (`src/ui/cinema_player.rs`, `src/ui/player_panel.rs`, `src/app.rs`)**:
  - **Feathered Multi-Stop Edge Scrims & Borderless Transport**: Replaces opaque floating dock boxes and pill walls with transparent exponential top/bottom edge scrims, a 2-line editorial top bar with plain-text specs and only 2 quiet top-right icons (Always-On-Top Pin `T` + Shortcuts `?`), an Apple TV+ × uosc expanding scrub bar (`3px` idle with hidden thumb → `6px` + thumb + floating preview timestamp on hover/drag), and borderless GPU-vector transport controls (`42×42` Play/Pause, `-10`/`+10`, borderless volume slider, `Bölümler`, borderless quality `Kaynaklar`, `Altyazı CC`, Gear `Ayarlar`, single `Tam Ekran`).
  - **Unified Apple × Vidstack Gear Menu & Flat Frosted Drawers**: Consolidates playback `Hız`, `Ses Kanalı`, `GPU Shader` (all 5 bundled GLSL profiles + live GPU telemetry), and `Görüntü & Bilgi` (`Sığdır` / `Doldur` / `21:9` + `X-Ray`) into one layered `316px` Gear popover (`PlayerSettingsPage`), paired with zero-nested-box frosted drawers for **`Altyazı Stüdyosu`** (`500px`, borderless underline tabs, flat AI-to-Turkish banner & rows), **`Bölümler`** (`96×54` 16:9 stills + hairline dividers), **`Kaynaklar`** (`2px` left accent bar + check), and **`Klavye Kısayolları`** (flat 2-column hairline table with conflict-free `S` = Altyazı Stüdyosu, `G / H` = delay, `Shift + G` = GPU Shader).

### Native Brand Identity, 4-Tab Settings Clarity & Performance Engine
- **Native Brand Logo & Multi-Res Windows `.exe` / HiDPI Titlebar Icon (`assets/brand/*`, `build.rs`, `src/player/video_host.rs`)**:
  - Bundled obsidian-squircle brand artwork (`aether_logo.png` `512×512`, zero-copy embedded `aether_logo_128.png` `128×128`, and 7-frame `16..=256px` `aether_icon.ico` with transparent corners) embedded directly into `aether-gpui.exe` as Win32 `RT_ICON` / `RT_GROUP_ICON` + `RT_MANIFEST` via pure-Rust `build.rs` (zero MSVC / `rc.exe`).
  - Applied live to both `ICON_BIG` and PerMonitorV2 `ICON_SMALL` via `apply_window_icon_to_gpui_hwnd`, paired with the crisp `28×28` Sidebar squircle lockup, `44×44` System Brand & Engine card, and dynamic window title (`"<Title · S1 E2> — AetherPlayer"` during playback, `"AetherPlayer"` while browsing).
- **4-Tab Settings Clarity (`src/ui/addons_settings.rs`, `SettingsTab::ALL`)**:
  - Replaces long vertical setting walls with a sticky borderless 4-tab bar (**`Görünüm`** | **`Oynatma & GPU`** | **`AI Altyazı`** | **`Yedek & Sistem`**) backed by 120fps `SmoothScrollState` on both `Eklentiler` and `Ayarlar`.
  - Places the full **AI Altyazı** engine configuration cleanly above the fold (`Otomatik` / `Ollama` / `Gemini` / `Groq` / `OpenRouter` / `OpenAI Uyumlu`) and groups Engine Status (`libmpv` + `FFmpeg`), live VRAM/Disk cache telemetry + 1-click **`Önbelleği Temizle`**, and JSON Backup under **`Yedek & Sistem`**.
- **Bounded Memory, Zero-Wakeup Cinema & Fast-Seek Streaming (`src/ui/image_cache.rs`, `src/main.rs`, `src/player/mpv_ffi.rs`, `src/core/ai_subtitles.rs`)**:
  - **260-Entry Bounded LRU VRAM Cache (`BoundedLruImageCache`)**: Replaces unbounded `RetainAllImageCache`, deterministically releasing least-recently-used resolved poster textures from Direct3D 11 sprite atlas VRAM via `cx.drop_image(...)`.
  - **Bounded Disk Poster Cache (`500` files / `200 MiB`)**: Non-blocking startup background pruning (`aether-img-prune` thread -> `prune_disk_image_cache_if_needed`) plus live byte/file stats and 1-click RAM + Disk eviction.
  - **Zero-Wakeup Idle Fullscreen Cinema (`should_notify_mpv_update`)**: Suppresses redundant GPUI `cx.notify()` redraws during direct D3D11 fullscreen playback when the HUD and overlays are hidden and playback state is steady, dropping idle UI CPU/GPU wakeup load to `~0%`.
  - **Fast-Seek & Reconnect `libmpv` Tuning (`MPV_STREAM_TUNING_OPTIONS`)**: Applies best-effort `demuxer-readahead-secs=30`, `hr-seek=yes`, `hr-seek-framedrop=yes`, `cache-pause-initial=yes`, `cache-pause-wait=1`, and `stream-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_delay_max=5`, alongside a shared pooled HTTP/2 `ai_subtitle_pooled_client()` singleton.

### In-Player Binge Controls, Pro Shortcuts & Navigation Ergonomics
- **Full In-Player Binge & Recovery Controls (`src/ui/cinema_player.rs`, `src/app.rs`)**:
  - **`Bölümler` Popover (`E`)**: Top-right frosted episode drawer with `Sezon N` selector, `Önceki`/`Sonraki` quick steps, emerald `Oynatılıyor` indicator, Turkish episode overviews, and 1-click episode playback without leaving `Route::Player`.
  - **`Kaynaklar` Live Switcher (`Q`)**: Instant stream hot-swapping across ranked sources (`4K · HDR · HEVC · seed · size · addon`) with an `Aktif` pill and resume timestamp preservation — plus 1-click **`Sonraki Kaynağı Dene`** recovery on stream errors and true EOF Up-Next auto-advance.
  - **`?` Shortcuts Overlay & `T` Always-On-Top (`Üstte`)**: Centered frosted 2-column **`Klavye Kısayolları`** cheat-sheet covering all 20 pro shortcuts (`Space`, `←/→`, `Shift+←/→`, `0–9`, `↑/↓`/Mouse Wheel volume, `M`, `F`, `T`, `E`, `Q`, `N`, `S`, `A`, `V`, `[/]/Backspace`, `Z`, `G`, `X`, `?`, `Esc`) plus synchronized `HWND_TOPMOST` pinning across GPUI and behind-HUD `AetherVideoHost`.
- **Back/Forward History, Continue Watching Time & Detail `Benzer Yapımlar` (`src/ui/shell.rs`, `src/ui/home.rs`, `src/ui/detail.rs`, `src/ui/command_palette.rs`)**:
  - Topbar `< Geri` / `>` chevrons, hardware mouse Back/Forward (`MouseButton::Navigate`), `Alt+Left`/`Alt+Right`, and a live Sidebar Mini Now-Playing card with flush progress rail when browsing during background playback.
  - `İzlemeye Devam Et` displays exact remaining watch time (`"S1 E1 · 49 dk kaldı"`, `"2 sa 21 dk kaldı"`) with quiet translucent circular play indicators; Detail highlights series progress (`Kaldığın Yer` + `3px` resume bar, `İzlendi`) and appends a lazy smooth-scrollable **`Benzer Yapımlar`** horizontal rail below User Reviews.
  - Expanded **`Ctrl+K` Command Palette** adds direct jumps to all 4 Settings tabs, `Her Zaman Üstte Aç / Kapat`, and curated IMDb Discover themes with Turkish `İ`-safe search folding.

### Luxury Native 120fps Interface (Zero-Slop OLED Design)
- **5 Live-Switchable Built-in Themes** (`src/ui/theme.rs`):
  - **Cinema Fusion** (`#09090c` OLED base, crisp white `#f5f5f7` primary CTAs, restrained `#e50914` playback accent)
  - **Netflix Obsidian** (`#0a0a0a` carbon surface, sharp 6px radii)
  - **Prime Sapphire** (`#060b12` midnight navy, `#00a8e1` sapphire accents)
  - **Apple Liquid** (`#0c0c10` frosted elevated surfaces, `#0a84ff` accent)
  - **AMOLED Pure** (`#000000` true black, `#f5b841` warm cinema gold accent)
- **4-Step Live UI Scale**: `Kompakt`, `Standart`, `Büyük`, `4K TV` (live-switchable from Topbar or Settings).
- **Zero Unicode Emojis**: Enforced statically across all `src/ui/**` and `src/app.rs` modules with custom vector `PathBuilder` iconography.
- **Keyboard-First `Ctrl+K` Command Palette**: Instant search & navigation across routes, themes, collections, and addon diagnostics.

### Anti-AI-Slop Apple TV+ × Netflix × Zed Interface (`Ana Sayfa`, `Keşfet`, `Arama`, Detail-First Navigation & 120fps Smooth Scroll)
- **120fps Critically-Damped Smooth Scrolling & Mouse-Draggable Rails (`src/ui/scroll.rs`, `src/ui/mod.rs`)**:
  - Frame-rate-independent `SmoothScrollState` (`<0.5px` convergence snap for 0% idle CPU, 1:1 precision trackpad pass-through, GPUI zero-double-scroll `.overflow_hidden().track_scroll(&handle).on_scroll(...)`) powers vertical scrolling across `Ana Sayfa`, `Keşfet`, `Arama`, `Kütüphane`, `Detay`, `Quick-Preview`, and the Hover Stage review list.
  - Every horizontal rail (`İzlemeye Devam Et`, `Top 10 Trend Filmler`, `Top 10 Popüler Diziler`, `Stremio Kütüphanem`, `IMDb Başyapıtlar`, `Yeni Çıkanlar`, Genre rails, and Search local strip) supports **3 effortless mouse controls**: contextual frosted `<` / `>` edge buttons (appearing only when scrollable so Card #1 stays unobstructed at rest, gliding `640px` at 120fps), direct left-button click-and-drag panning (`6px` click-safe threshold + inertia), and `Shift+Wheel` / horizontal wheel scrolling.
- **Detail-First Navigation (Zero Blind Auto-Play)**:
  - Clicking any poster card, `Top 10` entry, `İzlemeye Devam Et` card, Home Hero **`İncele`**, Search Spotlight **`Sayfaya Git`**, Hover Stage **`Sayfaya Git`**, or Quick-Preview **`Sayfaya Git`** / episode always opens the full Movie/Series Detail page cleanly so you can inspect streams, Turkish synopsis, and reviews before clicking `Oynat`.
- **Editorial `Ana Sayfa` (`src/ui/home.rs`)**:
  - Dramatic `446px` full-bleed multi-slide Hero Billboard (`<` / `>` controls, progress dashes, pure-white `İncele`, frosted `Fragman`, `Önizle`, and `+` watchlist toggle) with Turkish genre/runtime localization — zero noisy 12-pill genre strip.
  - Flows directly from the hero fade into spacious smooth-scrollable rails with borderless `Tümü >` links: `İzlemeye Devam Et`, Netflix-style numbered **`Top 10 Trend Filmler`** & **`Top 10 Popüler Diziler`**, `Stremio Kütüphanem`, `IMDb Başyapıtlar`, `Yeni Çıkanlar`, `Bilim Kurgu & Gerilim`, `Aksiyon & Macera`, `Suç & Dram`, and `Animasyon & Fantastik`.
  - **Luxury Artwork-First Cinema Poster Cards (`src/ui/mod.rs`)**: Flush 6-column Swiss grid (`183×272px`), zero permanent 3-corner badge soup, subtle hover hairline, thin 3px bottom progress bar only when actively watching, and clean 2-line editorial footer.
- **Minimalist Single-Toolbar `Keşfet` & Live IMDb Theme Discovery (`src/ui/discover.rs`, `src/api/discover.rs`)**:
  - Replaces multi-row pill walls with ONE sticky `48px` hairline toolbar (`>= 88%` pure poster artwork at rest): borderless `Filmler | Diziler | Tümü` text tabs + server total counter (`48 / 704`) on the left + 5 quiet `34px` `8px`-radius floating dropdowns on the right:
    - **`Tema`** (`OpenDropdown::DiscoverTheme`): crisp `430px` 2-column Apple/Zed popover featuring an inline custom topic search input (`"Örn. post-apokaliptik, zaman yolculuğu..."`) + 16 curated live-verified IMDb themes (`Post-Apokaliptik`, `Distopya`, `Hayatta Kalma`, `Zombi & Salgın`, `Siberpunk & YZ`, `Zaman Yolculuğu`, `Uzay & Galaksi`, `Psikolojik Gerilim`, `Mafya & Suç`, `Soygun & Plan`, `Dedektif & Gizem`, `Karanlık Fantastik`, `Hapishane & Kaçış`, `Gerçek Hikaye`, `Savaş & Tarih`, `Anime`) powered by zero-API-key IMDb GraphQL `advancedTitleSearch` (`caching.graphql.imdb.com` + `api.graphql.imdb.com` simultaneous HTTP/2+IPv4 race, 30-min cache, 22× lighter `._V1_QL75_UX380_.jpg` posters, anti-noise vote floor, and cursor pagination `after_cursor`).
    - **`Tür`** (2-column 17-genre popover), **`Katalog`** (`IMDb Gelişmiş` + Cinemeta + synced user addon catalogs parsed from `manifest.catalogs`), **`Filtreler`** (server-side Era/Year `2025–2026`..`Klasikler` + Min IMDb `7.0+`..`8.5+` + `İzlediklerimi Gizle` with a quiet count badge only when active), and **`Sırala`** + ghost `Rastgele` trigger.
  - Conditional removable active-filter chips render ONLY when non-default (`0px` at rest), backed by O(1) memoized view caches and responsive 6/8/10-column pixel-flush Swiss poster grids (`compute_responsive_poster_card_size`).
- **Apple TV+ × Stremio Quick-Preview Cinema Sheet (`src/ui/preview_drawer.rs`)**:
  - Right-anchored responsive frosted sheet floating over the dimmed browse grid (`Esc` or click-outside light-dismiss preserving exact scroll position): full-bleed 16:9 backdrop fade (playing live muted inline trailer on banner hover), Turkish facts strip, Detail-first `Sayfaya Git` + `Fragmanı İzle` + watchlist toggle, auto-translated Turkish synopsis + quiet `Orijinal / TR` toggle, clean editorial cast text (zero actor pill clouds), borderless `Bölümler | Yorumlar (N)` tabs for series, 2-line Turkish episode overviews, and real Turkish-translated IMDb reviews.
- **Concept-Aware `Arama` Hub (`src/ui/search.rs`, `src/api/discover.rs`, `Route::Search` & `/` shortcut)**:
  - Recognizes 50+ Turkish & English topic/concept phrases (`"post-apokaliptik"`, `"post apokaliptik diziler"`, `"kıyamet sonrası"`, `"zaman yolculuğu"`, `"siberpunk"`, `"hayatta kalma"`, `"psikolojik gerilim"`, etc., stripping helper words and extracting media-type hints cleanly without false positives on literal title searches) via `resolve_concept_keywords` + `search_smart_with_concepts`.
  - Displays a subtle `Konu araması: {Tema}` editorial header bar with 1-click `Keşfet'te Filtrele →`, hydrated widescreen **Spotlight `#1 Match`** (with pre-warmed Turkish synopsis + `Sayfaya Git` / `Fragman` / `Önizle` / `+`), 0ms `Kütüphanemde` strip, calm 3×2 zero-state discovery cards (`Post-Apokaliptik & Distopya`, etc.), and O(1) memoized responsive `Filmler` / `Diziler` grids.

### Proactive Background Turkish Pre-Warm & Real IMDb User Reviews (`src/core/translate.rs`, `src/api/reviews.rs`, `src/ui/reviews.rs`)
- **Proactive Page-Wide Pre-Warm Queue + 3-Tier Pooled HTTP/2 Translation (`src/core/translate.rs`)**:
  - Automatically pre-warms Turkish synopses in the background as soon as `Ana Sayfa`, `Keşfet`, `Arama`, or `Kütüphane` loads (plus lightweight `120ms` silent pre-warm on poster touch without popping previews or waking `libmpv`) via polite `Semaphore(1)`-serialized `prewarm_turkish_batch` and O(1) single-lock `get_cached_turkish_map`, so hovering or opening titles renders Turkish synopses in **`0ms` (`<1ms`)** with zero wait.
  - Smart Turkish detector (`is_likely_turkish`) avoids redundant re-translation; persistent `%APPDATA%\aether-gpui\tr_cache.json` (2,500-entry cap, coalesced async `spawn_blocking` writes) pairs with 3-tier IPv4-resilient pooled HTTP/2 failover (**Google GTX** → **Mozhi Multi-Mirror** → **MyMemory**).
- **Two-Phase Progressive IMDb Reviews + 7-Day Disk Cache (`src/api/reviews.rs` & `src/ui/reviews.rs`)**:
  - Persistent `%APPDATA%\aether-gpui\reviews_cache.json` (7-day TTL, LRU-300 cap, async `spawn_blocking` writes) yields **`0ms` (`2–7µs`) warm Turkish reviews** on revisit.
  - Cold loads run a simultaneous `0ms`-stagger HTTP/2 mirror race (`caching.graphql.imdb.com` + `api.graphql.imdb.com`) via `fetch_title_reviews_raw` (`~270–570ms`) followed immediately by `translate_reviews_priority` (top 3 spoiler-free-prioritized reviews in one compact batch) and background `translate_reviews_remaining`.
  - Apple TV+ editorial review rows render inside **Big Hover Trailer Stage**, **Quick-Preview Sheet**, and **Detail** with aggregate score (`IMDb 8.4 · 833B oy`), spoiler-free ordering, 1-click **`Spoiler içerir · Yorumu Göster`** veils, `Devamını Oku` expansion, and per-review `Orijinal / TR` switching.

### Native In-App 1080p GPU Trailers & Live Big-Screen Hover Trailer Stage (`src/api/trailer.rs`, `src/player/preview_trailer.rs`, `src/ui/hover_stage.rs`, `src/ui/cinema_player.rs`)
- **Zero-API-Key Direct 1080p MP4/HLS Resolution (`src/api/trailer.rs`)**:
  - Parses & deduplicates both Cinemeta `meta.trailers` and `meta.trailerStreams` (`TrailerInfo`), backed by a 6-hour thread-safe in-memory cache and IMDb public GraphQL (`caching.graphql.imdb.com` → `api.graphql.imdb.com` Happy-Eyeballs IPv4 failover).
  - Smart trailer ranker skips short `<40s` TV spots/featurettes and selects `1080p MP4 → 720p MP4 → HLS → 480p MP4 → SD MP4` for universal D3D11 H.264 hwdec, with automatic YouTube/IMDb browser URL fallback if no direct stream exists.
- **Maximized Responsive Cinema Workspace & Balanced Stillness-Dwell Hover Stage (`src/player/preview_trailer.rs`, `src/ui/hover_stage.rs`, `src/app.rs`)**:
  - Launches cleanly **Maximized** (`start_maximized: true`, `WindowBounds::Maximized`, toggleable in `Ayarlar` or overridden with `--windowed`) with dynamic responsive viewport grids (`6` cols @ `1440px`, `8` cols @ `1920–2048px`, `10` cols @ `2560px`) and O(1) memoized Home/Discover/Search/Detail/Library view caches.
  - True **Stillness-Dwell** hover balance (`HoverDelayMode`: `Hızlı 0.8s`, default **`Dengeli 1.2s` (`1150ms`)**, `Yavaş 1.8s`, `Sadece Manuel`) resets dwell timers when pointer movement exceeds `10px`, suppresses auto-hover during active scrolling / `450ms` post-scroll cooldown / unfocused background windows (`window.is_window_active()`), fades smoothly in over `160ms` cubic ease-out, and delays `libmpv` preview decoding by `150ms` so cursor sweeps never interrupt 120fps browsing. Every poster also features a quiet subtle `28×28` bottom-right `Fragman` micro-icon for instant 1-click preview (even in `Sadece Manuel` mode).
  - Dedicated lazy secondary `libmpv` instance (`vo=libmpv`, `hwdec=auto-copy`, `848×480` opaque `A=255` BGRA SW frames, center-70% luminance pitch-black intro frame skipping, zero-wake `stop()` when idle, `28ms` `SKIP_RENDERING` cadence cap, deterministic `window.drop_image()` VRAM eviction, zero external OS windows) powers the centered responsive **Big Cinema Hover Trailer Stage** (`780–860px`) with live trailer, `0ms` pre-warmed Turkish synopsis, **`Sayfaya Git`**, `Tam Ekran Fragman`, `Önizleme`, `+ Listem`, and smooth-scrollable Turkish `İzleyici Yorumları`.

### True LLM AI Subtitle Translation Engine (`src/core/ai_subtitles.rs`, `src/ui/cinema_player.rs`, `src/ui/addons_settings.rs`)
- **100% Real LLM Contextual Cinema Translation (ZERO Google Translate)**:
  - Completely eliminates Google Translate from subtitle translation, supporting 5 real LLM providers configurable under `Ayarlar -> AI Altyazı Çevirisi`: **`Otomatik`** (auto-probes local Ollama `11434` → LM Studio `1234` → llama-server `8080` → API key prefix → env vars), **`Ollama`** (free local GPU/CPU with 1-click `Ollama Modellerini Tara`), **`Gemini`** (`gemini-2.5-flash`), **`Groq`** (`llama-3.3-70b-versatile`), **`OpenRouter`** (`google/gemma-4-31b-it:free`), and **`OpenAI Uyumlu`** — with 3 selectable translation tones (`Doğal Sinema`, `Birebir`, `Günlük`) and live `AI Bağlantısını Test Et` health check. API keys are `*`-masked in UI and automatically redacted from `.json` backups (`export_backup_json`).
  - **Progressive Fast-Start Live Reload & Embedded Track Extraction**: Translates Batch 0 (`15` cues) first with rolling dialogue context and formatting-tag (`<i>`/`<b>`) preservation, atomically writes partial/final WebVTT to `%APPDATA%\aether-gpui\ai-subs\` (`0ms` cache hit on repeat playback), and reloads in-place via MPV `sub-reload` (`add_or_reload_subtitle`, creating **0 duplicate tracks**). Supports BOTH online English subtitles (gzip/zip/UTF-8/UTF-16/CP1254) AND embedded MKV/MP4 English text tracks via auto-discovered `ffmpeg.exe` (`CREATE_NO_WINDOW`).
  - **1-Click Altyazı Stüdyosu UX**: Automatically shows a crisp **`Türkçe altyazı bulunamadı`** banner with active engine pill and pure-white **`İngilizce Altyazıyı AI ile Türkçeye Çevir`** + **`AI Çift Dil`** buttons whenever no Turkish subtitle exists and an English source is available, adds per-row **`AI -> TR`** actions on every English online/embedded subtitle row, and displays non-blocking live progress (`%`, cue count, model, `İptal`) inside Altyazı Stüdyosu and as a compact HUD badge.
- **Seamless In-App Cinema Player Trailer Mode (`src/ui/cinema_player.rs`)**:
  - Plays real 1080p trailers directly inside `Route::Player` on `vo=gpu-next` D3D11 with a monochrome **`FRAGMAN`** indicator badge and a prominent pure-white **`Filmi İzle` / `Diziyi İzle`** CTA for 1-click transition straight into the full feature.

### 1-to-1 Stremio Cloud Library Mirror, O(1) 839-Item Speed & Link Login
- **Anti-AI-Slop `Kütüphane` (`src/ui/library.rs` + `src/api/stremio.rs`)**:
  - Slim `52px` single-row Guest Connect hairline bar (`Tarayıcı ile Bağlan` 1-click `link.stremio.com` flow + `E-posta ile Giriş` centered Apple modal popover) and compact authenticated header row housing account status, inline `Filtrele...` search input, and `Eşitle`.
  - Single sticky `48px` toolbar with 7 spacious borderless text tabs (`Tümü`, `Stremio`, `Devam Et`, `İzliyorum`, `İzledim`, `İzleyeceğim`, `Favoriler`) + 3 quiet dropdowns (`Tip`, `Koleksiyon` with inline `+ Yeni Liste`, `Sırala`), backed by O(1) memoized library caches (`library_version`), `60`-card progressive pagination (`Daha Fazla Göster` + near-bottom auto-expand), and coalesced non-blocking `spawn_blocking` disk persistence for instant 120fps rendering on 839+ item cloud libraries.
- **Exact `stremio-core` `datastoreGet` & Two-Way `datastorePut` Parity (`src/core/library.rs`)**:
  - Full `libraryItem` parsing (`_id`, `_ctime`/`_mtime`, `removed`, `temp`, `posterShape`, `state.{lastWatched, timeOffset, duration, timeWatched, overallTimeWatched, timesWatched, flaggedWatched, video_id, watched, noNotif}`), episode tag parsing (`video_id` → `S4 E8`), Continue Watching separation (`temp: true`), lazy Cinemeta enrichment, two-way `datastorePut` sync, and privacy-safe JSON backup (never serializing `auth_key` or `password`).

### High-FPS Direct GPU Video (`vo=gpu-next` D3D11) & Real Bundled GLSL Shaders
- **Zero-Copy Direct3D 11 Behind-HUD Compositing (`src/player/video_host.rs` + `src/player/mpv_ffi.rs`)**:
  - Runs hardware `vo=gpu-next` (`gpu-api=d3d11`, `hwdec=d3d11va`, automatic `vo=gpu` and `vo=libmpv` SW fallback) on an unowned, borderless, zero-taskbar, click-through behind-sibling Win32 `AetherVideoHost` (`WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`) locked directly behind GPUI's `"Zed::Window"` via `SetWindowSubclass` — **0 ms / 0 B/s GPUI CPU upload**, locked **60.0 fps / 0 dropped frames**, steady memory with zero leaks, and **ZERO external MPV taskbar/titlebar windows**.
  - On `Route::Player`, GPUI switches cleanly to `WindowBackgroundAppearance::Transparent` (DirectComposition premultiplied alpha) so the Apple TV+ HUD, seekbar, Shader Popover, Subtitle Studio, and X-Ray render directly ON TOP of live GPU video; on browse routes, `AetherVideoHost` hides and GPUI returns to `WindowBackgroundAppearance::Opaque` for crisp ClearType text.
- **Bundled, Compiled MPV GLSL User Shaders (`assets/shaders/**` + `src/player/shaders.rs`)**:
  - Embedded via `include_str!` and materialized automatically to `%APPDATA%\aether-gpui\shaders\` with persistent `shader-cache`:
    - `aether_cas_sharpen.glsl` — Fast 5-tap AMD FidelityFX-style Contrast Adaptive Sharpening (`<0.3ms` GPU, zero ringing).
    - `aether_cinema_clarity.glsl` — OLED local micro-contrast, compressed shadow floor cleanup & subtle warm cinema clarity (`<0.35ms` GPU).
    - `aether_anime_crisp.glsl` — Sobel GPU anime ink-line darkening, anti-ringing edge tightening & flat-area artifact cleanup (`<0.5ms` GPU).
  - **5 Live GPU Shader Profiles** selectable from the floating **GPU Shader Motoru** popover inside `Route::Player`:
    - `Kapalı` (`Off`), `Saf 4K / HDR` (`Pure4kHdr`), `Sinema Netlik · CAS` (`CinemaClarity`), `Anime4K Keskin` (`AnimeCrisp`), and `Hızlı 1080p · CAS` (`Fast1080p`).
- **Live GPU Telemetry in Prime Video X-Ray & 3-Tab Apple Subtitle Studio (`src/ui/cinema_player.rs`)**:
  - X-Ray displays real live `render_fps / video_fps`, `dropped_frames`, `vo_backend` (`gpu-next`), `hwdec_active`, active `ShaderProfile`, and active `.glsl` shader chips alongside cast & synopsis.
  - Floating 3-Tab Apple Subtitle Studio (`Altyazılar` with OpenSubtitles v3 + TheSubtitleDB + CP1254 + Live EN→TR translation + Dual Subtitles, `Senkron` delay stepper, `Görünüm` presets), Skip Intro (`TheIntroDB v4 + AniSkip v2`), and Up-Next countdown.
  - Zero-C-compiler dynamic `libmpv-2.dll` discovery (`AETHER_LIBMPV_PATH` → exe dir → `%LOCALAPPDATA%\Programs\stremio-enhanced\libmpv-2.dll` → `%LOCALAPPDATA%\Programs\Stremio\libmpv-2.dll` → `PATH`).
- **Permanent Silent `127.0.0.1:11470` Streaming Server Auto-Launcher & Auto-Heal (`src/player/server.rs`, `src/app.rs`)**:
  - Automatically discovers local Stremio runtimes in priority order (`%LOCALAPPDATA%\Programs\Stremio\stremio-runtime.exe` + `server.js` with `FFMPEG_BIN`/`FFPROBE_BIN`/`NO_CORS=1`/`APP_PATH` → `LNV\Stremio-4` → `Stremio Service` → `stremio-enhanced` → `node.exe` + `server.js`).
  - Launches silently on app startup (`AetherApp::new`) and auto-heals seamlessly on torrent Play clicks via single-flight `StreamingBridge::ensure_server_running_async()` (`tokio::sync::Mutex`, `CREATE_NO_WINDOW` `0x08000000` with zero console flash, `150ms` health polling up to `10s`, plus tracker warm-registration via `POST /{infoHash}/create`), eliminating `"127.0.0.1:11470 kapalı"` errors on free P2P playback.
  - Binds AetherPlayer-spawned runtimes to a Windows `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` job object and invokes `shutdown_managed_streaming_server()` on clean exit so zero orphan processes remain — while never touching externally started Stremio Service instances. Also supports 1-click startup/refresh on the `Eklentiler` server status pill and displays **`Sunucu 11470`** in the Sidebar.
- **Username Privacy Across All UI Surfaces (`src/api/stremio.rs`, `src/ui/{shell,library,addons_settings}.rs`)**:
  - `StremioSession::display_username()` renders only the clean Stremio `fullname`/`username` (hydrating automatically on sync via `POST /api/getUser`) or the email local part before `@` (e.g. `cinema_fan`), never exposing email addresses or `@domain` anywhere in the Sidebar, Library header, or Addons account card.

### Progressive 77-Addon Stream Aggregator, No-Debrid Free Stream Priority & Smart Stream Ranker
- **No-Debrid Mode by Default (`has_debrid: false`) & Free P2P/HTTP Priority (`src/core/config.rs`, `src/core/stream_ranker.rs`, `src/api/stremio.rs`)**:
  - Defaults cleanly to **`has_debrid = false`** (100% backwards-compatible with existing `config.json`) so users without a paid Real-Debrid / AllDebrid / TorBox / Premiumize subscription never get broken `[RD+]` / `Torrentio RD` picks in `Önerilen`, `En Hızlı`, or the stream list.
  - `InstalledAddon::is_debrid_addon()` skips paid Debrid addons completely (0 wasted network requests/latency) and prioritizes fast free P2P/HTTP addons (`Torrentio`, `Torrentio Lite`, `ThePirateBay+`, `Nuvio`, `WebStreamr`, `MediaFusion`, `Comet`, `Peerflix`, `Kickass`, `YTS`, `Jackettio`) into Tier 0, while `is_debrid_stream()` + `rank_streams_with_options(..., include_debrid)` guarantees zero paid Debrid leakage across `best`, `fastest`, `max_quality`, `spotlight`, `ranked`, and `failover_queue`.
  - Clean 1-click user controls: **`Debrid Kaynaklarını Göster`** toggle inside Detail's `Filtre ▾` popover (automatically hiding Debrid-only `Anında` when disabled), **`Debrid Aboneliği (RD+ / AD+ / TB+)`** (`Kapalı` / `Açık`) in `Ayarlar`, and subtle monochrome `Debrid · Pasif` indicators on Debrid addons in `Eklentiler`.
- **Progressive Stream Aggregation + Dead-Addon Circuit Breaker (`src/api/stremio.rs`, `src/core/stream_ranker.rs`)**: `Semaphore(14)` bounded concurrency with pooled HTTP/2+IPv4 sockets, `4.5s` per-addon timeout, priority-first scheduling, and `FailedAddonTracker` (cools down addons failing twice in a row for 10 minutes, resettable via manual `Yenile`) — delivering top 4K streams in **`~180–250ms`** without blocking on slow/dead addons, ranked 0–100 with `Önerilen` / `En Hızlı` Spotlight cards, instant filters, and Top-3 automatic playback failover.
- **Addon Health Scanner (`src/ui/addons_settings.rs`)**: Measures real `ms` manifest latency and classifies `Sağlıklı`, `Yavaş`, and `Hatalı` (HTML / non-JSON) addons.

---

## Architecture

```text
aether-gpui/
├── .github/workflows/ci.yml        # Automated Windows MSVC build (-D warnings) + offline unit & hygiene CI
├── Cargo.toml                      # v0.2.0 — GPUI 0.3.0 (D3D11), reqwest (Schannel), tokio, libloading
├── CHANGELOG.md                    # Keep a Changelog history (v0.2.0 & v0.1.0)
├── build.rs                        # Pure-Rust Win32 .res generator (RT_ICON + RT_GROUP_ICON + RT_MANIFEST + MSVC /MANIFEST:NO)
├── assets/
│   ├── brand/
│   │   ├── aether_logo.png             # 512x512 RGBA obsidian-squircle brand logo (transparent corners)
│   │   ├── aether_logo_128.png         # 128x128 RGBA zero-copy embedded UI logo
│   │   └── aether_icon.ico             # 7-frame multi-res Windows icon (16..=256px)
│   └── shaders/
│       ├── aether_cas_sharpen.glsl     # Bundled AMD FidelityFX-style CAS MPV GLSL hook
│       ├── aether_cinema_clarity.glsl  # Bundled OLED micro-contrast & clarity MPV GLSL hook
│       └── aether_anime_crisp.glsl     # Bundled GPU anime line-darkening & edge sharpen hook
├── src/
│   ├── main.rs                     # Windows GUI release subsystem, GPUI bootstrap, Tokio bridge, atomic image cache & disk pruning
│   ├── app.rs                      # AetherApp root state, BoundedLruImageCache, calendar/person/taste/updater/prefetch/DSP wiring & CLI flags
│   ├── api/
│   │   ├── discover.rs             # Live IMDb GraphQL advancedTitleSearch (16 themes, multi-genre taste recs, 22x resized posters) & TR/EN concept search
│   │   ├── person.rs               # Single-RTT IMDb PersonFilmography GraphQL API, 30-min cache, UX280 portraits, cameo/misc filter & TR localization
│   │   ├── stremio.rs              # Happy-Eyeballs auth/Link login, datastoreGet/Put, O(1) RAM meta cache, EnrichedMetaPatch & progressive streams
│   │   ├── trailer.rs              # IMDb GraphQL 1080p MP4/HLS trailer resolver, smart ranker & 6-hour in-memory cache
│   │   └── reviews.rs              # Simultaneous-race IMDb GraphQL reviews, 7-day disk cache & two-phase priority TR translation
│   ├── core/
│   │   ├── ai_subtitles.rs         # True LLM subtitle translation engine (Ollama/Gemini/Groq/OpenRouter/OpenAI), pooled HTTP/2 client, VTT cache & FFmpeg MKV extraction
│   │   ├── calendar.rs             # Live series Release Calendar engine (Season 0 filter, +60d cap, 7-day week strip & 6-hour disk cache)
│   │   ├── config.rs               # AppConfig persistence (start_maximized, HoverDelayMode, night_mode_audio, AiSubtitleConfig, has_debrid default false)
│   │   ├── library.rs              # 1-to-1 Stremio cloud merge, genre/runtime metadata backfill, watch-status CRUD, collections & key-redacted JSON backup
│   │   ├── stream_ranker.rs        # 0-100 stream scorer, Debrid detection/filtering (include_debrid), Spotlight picks & failover queue
│   │   ├── subtitles.rs            # Multi-source search, CP1254/SRT/VTT, AI EN->TR delegation, Skip-Intro (zero Google Translate)
│   │   ├── taste.rs                # 100% local Taste Engine (Drama IDF damping, watched exclusion) & Sinefil LibraryWatchStats
│   │   ├── translate.rs            # Turkish detector, proactive Semaphore(1) prewarm_turkish_batch, O(1) tr_cache.json & 3-tier pooled HTTP/2 engine
│   │   └── updater.rs              # On-demand GitHub Releases SemVer 2.0.0 update checker with trusted repo URL validation
│   ├── player/
│   │   ├── video_host.rs           # Unowned behind-GPUI Win32 D3D11 video host HWND, HiDPI window icon & synchronized Always-On-Top
│   │   ├── shaders.rs              # Bundled GLSL shader materializer & 5-profile ShaderProfile engine
│   │   ├── mpv_ffi.rs              # Dynamic libmpv-2.dll FFI, vo=gpu-next/gpu/libmpv, Night Mode DRC, audio delay, chapters, PNG screenshots & tuning
│   │   ├── preview_trailer.rs      # Lightweight secondary libmpv inline hover trailer engine (848x480 BGRA, black-frame skip, 28ms throttle)
│   │   ├── render_ctx.rs           # Embedded vo=libmpv SW BGRA render fallback
│   │   └── server.rs               # Silent 127.0.0.1:11470 auto-launcher (CREATE_NO_WINDOW, Win32 Job Object), auto-heal & tracker /create bridge
│   └── ui/
│       ├── mod.rs                  # Shared borderless tabs, floating popovers, horizontal scroll rails, luxury poster card & vector icons
│       ├── image_cache.rs          # 260-entry BoundedLruImageCache with resolved-first VRAM eviction via cx.drop_image
│       ├── scroll.rs               # 120fps critically-damped SmoothScrollState & click-safe RailDragState engine
│       ├── theme.rs                # 5 OLED themes + popover/sheet tokens + 4-step UI scaling
│       ├── shell.rs                # 28x28 brand lockup Sidebar (with Takvim), Back/Forward Topbar, mini Now-Playing card & OSD toast
│       ├── home.rs                 # Editorial Hero Billboard, Continue Watching remaining time, personalized Senin Zevkine Göre & Top 10 rails
│       ├── calendar.rs             # Release Calendar view (7-day Pzt..Paz strip, 16:9 episode still cards, backdrop fallback & hide-watched filter)
│       ├── person_drawer.rs        # Right-anchored frosted Person Filmography Sheet (72x72 circular portrait, TR bio, tabs & 3-col filmography)
│       ├── discover.rs             # Single 48px dropdown toolbar (Tema/Tür/Katalog/Filtreler/Sırala/Rastgele) & smooth responsive poster wall
│       ├── preview_drawer.rs       # Apple TV+ x Stremio Quick-Preview Sheet (Detail-first Sayfaya Git, live banner trailer, TR episodes & reviews)
│       ├── hover_stage.rs          # Centered Big 780px Cinema Hover Trailer Stage (live video, TR synopsis, Sayfaya Git & embedded TR reviews)
│       ├── reviews.rs              # Editorial 2-column Apple TV+ IMDb user reviews section (decoded HTML entities, TR translation, spoiler veil, Orijinal/TR)
│       ├── search.rs               # Minimalist Arama Hub (inline dropdowns, Detail-first Spotlight #1 & smooth responsive grids)
│       ├── detail.rs               # Full-bleed Apple TV+ x Infuse 8 Detail (ClearLogo, clickable cast/director/writer, 16:9 Bölümler & Slide-Over Kaynaklar)
│       ├── library.rs              # Slim Stremio header, 7-tab toolbar, İzleme İstatistikleri modal, O(1) memoized counts & 60-item paginated grid
│       ├── cinema_player.rs        # Feathered-scrim Route::Player HUD, Night Mode DRC, ±50ms audio delay, chapters, F12 screenshot, clickable X-Ray & 26 shortcuts
│       ├── player_panel.rs         # Harmonized borderless browse-mode companion bar & quick Cinema Player re-entry
│       ├── addons_settings.rs      # 4-Tab Settings, v0.2.0 Brand/Updater card, fresh-PC libmpv links, Cache telemetry & Addon Health Scanner
│       └── command_palette.rs      # Keyboard-navigable Ctrl+K Command Palette (Takvim, İstatistikler, Güncelleme, Settings tabs, Pin & IMDb themes)
└── tests/
    └── qa_integration.rs           # v0.2.0 Calendar/Taste/Stats/Person/Updater/DSP/Portability/Zero-PII invariants, Brand PNG/ICO, zero-emoji & D3D11 smoke
```

---

## Building & Running on Windows

### Prerequisites
- **Windows 10 / 11 (x64)** with **Rust** (`rustup` stable toolchain).
- **`libmpv-2.dll`** placed beside the binary, on `PATH`, pointed to via `AETHER_LIBMPV_PATH`, or auto-discovered from an existing Stremio / Stremio Enhanced installation.
- Optional: **Stremio local streaming runtime** (`stremio-runtime.exe` + `server.js`) for P2P torrent streams (auto-discovered & launched silently on `127.0.0.1:11470`), plus **Ollama** or a **Gemini / Groq / OpenRouter / OpenAI** API key for contextual LLM subtitle translation.

```powershell
git clone https://github.com/TReaperTR/aether-player.git
cd aether-player

# Run full unit + integration test suite
cargo test

# Build optimized native release binary
cargo build --release

# Launch AetherPlayer
.\target\release\aether-gpui.exe
```

### Launch Flags

| Flag | Description |
| --- | --- |
| `--smoke-test` | Opens a D3D11 GPUI window, presents 2 frames, prints `GPUI_SMOKE_OK: frame 2 presented on D3D11`, and exits cleanly. |
| `--windowed` | Launches in a centered `1440×900` window instead of the default maximized cinema layout. |
| `--route=discover\|search\|calendar\|library\|addons\|settings\|player` | Launches directly into the specified view (including `Takvim` Release Calendar and full-window `Route::Player`). |
| `--settings-tab=appearance\|playback\|ai\|backup` | Opens `Ayarlar` directly on one of the 4 Settings tabs (`Görünüm`, `Oynatma & GPU`, `AI Altyazı`, `Yedek & Sistem`). |
| `--person=<name>` | Opens the right-anchored frosted **Person Filmography Sheet** immediately on launch (e.g. `--detail=series:tt12637874 --person="Walton Goggins"`). |
| `--demo-libmpv-missing` | Opens the fresh-PC **`libmpv-2.dll Kurulumu Gerekli`** onboarding setup guide modal on launch. |
| `--demo-player-chapters` | Opens the full-window Cinema Player seeded with 5 chapters and Gear -> `Görüntü & Bilgi` showing `Ekran Görüntüsü Al (F12)` and `Bölümler (Sahne)`. |
| `--demo-player-popover=episodes\|sources\|shortcuts\|settings` | Launches the full-window Cinema Player with seeded episodes/streams and the `Bölümler`, `Kaynaklar`, `?` `Klavye Kısayolları`, or unified Gear `Ayarlar` popover open. |
| `--discover-theme=<slug\|topic>` | Opens `Keşfet` directly with a live IMDb curated theme (e.g. `--discover-theme=post-apocalyptic`) or custom topic active. |
| `--search=<query>` | Opens the dedicated `Arama` Hub pre-populated with live concept + multi-source results (e.g. `--search="post apokaliptik diziler"` or `--search=tt15239678`). |
| `--detail=<type>:<imdb_id>` | Opens a title directly (e.g. `--detail=movie:tt15239678` or `--detail=series:tt43613803`). |
| `--open-detail-sources` | Opens the right-anchored Slide-Over `Kaynaklar` Cinema Sheet automatically on `Route::Detail`. |
| `--preview=<type>:<imdb_id>` | Opens the Apple TV+ Quick-Preview Cinema Sheet directly over the active browse view (e.g. `--route=discover --preview=series:tt16358384`). |
| `--preview-tab=reviews\|episodes` | Opens the Quick-Preview Sheet directly on the `Yorumlar` or `Bölümler` tab (e.g. `--preview=movie:tt15239678 --preview-tab=reviews`). |
| `--hover-preview=<type>:<imdb_id>\|demo` | Opens the centered Big 16:9 Cinema Hover Trailer Stage pinned on launch with live decoded trailer frames and Turkish synopsis (e.g. `--route=discover --discover-theme=post-apocalyptic --hover-preview=series:tt12637874`). |
| `--open-dropdown=<menu>` | Opens a floating dropdown popover on launch (`stats`, `watch`, `theme`, `genre`, `catalog`, `filters`, `sort`, `library-type`, `library-collection`, `library-sort`, `detail-filter`, `stremio-email`). |
| `--trailer=<type>:<imdb_id>` | Resolves and plays the title's 1080p trailer directly inside the in-app `vo=gpu-next` D3D11 Cinema Player (e.g. `--trailer=movie:tt15239678`). |
| `--scroll-y=<px>` | Scrolls the active vertical smooth-scroll view immediately to `<px>` on launch (e.g. `--scroll-y=748` to frame Top 10 rails). |
| `--theme=fusion\|netflix\|prime\|apple_glass\|amoled` | Overrides the active cinema theme on launch. |
| `--demo-ai-sub` / `--demo-player=ai-sub` | Opens the full-window Cinema Player + Altyazı Stüdyosu with English-only candidates (`Fallout S01E01`) showcasing the smart AI Turkish translation CTA banner and per-row `AI -> TR` triggers. |
| `--demo-player` | Opens the full-window in-app `vo=gpu-next` D3D11 Cinema Player with live 60fps video, feathered edge scrims, borderless controls, and Skip Intro pill. |
| `--demo-player=shaders` | Opens the full-window Cinema Player with the Gear `Ayarlar` → `GPU Shader` 5-profile sub-page active. |
| `--demo-player=xray` | Opens the full-window Cinema Player with the Prime Video **X-Ray** cast & live GPU/FPS/GLSL telemetry overlay active. |
| `--demo-player=subtitles` | Opens the full-window Cinema Player with the floating 3-Tab Apple Subtitle Studio popover active. |
| `--open-studio` | Opens the browse-mode companion bar and Subtitle Studio on launch. |
| `--open-palette` | Opens the `Ctrl+K` Command Palette overlay on launch. |

### Verification Coverage (`cargo test` — 369/369 PASS, 0 Warnings)
- **195 Unit Tests**: Release Calendar (`Season 0` filtering, `+60d` cap, 7-day `Pzt..Paz` week strip, Turkish relative labels & disk cache round-trip), Local Taste Engine & Watch Stats (guest gate, Drama `0.75` IDF damping, recency boost, watched exclusion, Turkish watch-time formatting & 10-bin rating histogram), Person Filmography parser (cameo/miscellaneous exclusion, `UX280` portrait resizing, Turkish profession localization & minor-category filtering), GitHub Releases SemVer 2.0.0 updater (mock HTTP 200/404/429, draft/prerelease/untrusted-URL rejection), Night Mode DRC (`@nightmode:lavfi=[dynaudnorm=...]`), `±50ms` audio delay clamping/reset, chapter navigation 3s rule, Turkish-safe PNG screenshot capture (GPU + SW BGRA->RGB fallback), next-episode prefetch TTL, atomic image cache writes, `decode_html_entities`, `metahub_logo_url`, `BoundedLruImageCache` (260 cap), disk poster cache pruning, `MPV_STREAM_TUNING_OPTIONS`, `should_notify_mpv_update`, `SettingsTab`, Back/Forward history, `Ctrl+K` Command Palette, 16 `DiscoverTheme` slugs, LLM `ai_subtitles`, `11470` server auto-launch/Job Object, username privacy, No-Debrid ranking, `SmoothScrollState`, reviews/trailers, `PreviewTrailerPlayer`, GLSL shaders, and behind-HUD `VideoHost`.
- **174 Integration Tests (`tests/qa_integration.rs`)**: `v020_calendar_taste_watch_stats_and_person_invariants`, `v020_updater_semver_and_playback_dsp_invariants`, `v020_ui_surfaces_and_zero_pii_hygiene_audit`, `html_entity_decoder_and_metahub_logo_url_preserve_urls`, Detail & Cinema Player anti-AI-slop invariants, Brand 7-frame PNG/ICO & pure-Rust `build.rs` PE validation, performance invariants, 4-tab Settings & holistic zero-emoji / zero-`session.email` / zero-Google-Translate / zero-PII static audits; plus live IMDb `advancedTitleSearch` & concept search, `0ms` Turkish prewarm cache, mock LLM progressive VTT pipeline, live `127.0.0.1:11470` auto-start, No-Debrid real-account audit, progressive reviews, trailers, GPU GLSL shaders, 65-frame BGRA stress, and native D3D11 GPUI `--smoke-test`.
- **GitHub Actions CI (`.github/workflows/ci.yml`)**: Runs `RUSTFLAGS=-D warnings cargo check --all-targets` plus **195** hermetic offline unit & hygiene integration tests on `windows-latest` MSVC on every push and PR.

---

## License & Disclaimer

Released under the [MIT License](LICENSE).

AetherPlayer is an independent open-source Stremio-protocol desktop client. It does not host, provide, or distribute any media content; all catalogs, streams, and subtitles come strictly from user-configured Stremio addons and public metadata APIs.
