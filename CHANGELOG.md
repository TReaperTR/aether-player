# Changelog

All notable changes to **AetherPlayer** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.0] - 2026-12-26

### Added
- **Offline Downloads with Ready Turkish Subtitles (`src/core/downloads.rs`, `src/core/stream_ranker.rs`, `src/core/win_integration.rs`, `src/player/server.rs`, `src/ui/downloads.rs`, `src/ui/shell.rs`, `src/ui/detail.rs`, `src/ui/command_palette.rs`, `src/app.rs`)**:
  - Added a dedicated **`İndirilenler`** (`Route::Downloads`) manager and sidebar navigation item with active/completed/paused filtering, live transfer speed/ETA telemetry, native Win32 folder picker (`pick_folder_dialog_async`), disk free-space guard (`disk_free_space_bytes`), and `Ctrl+K` Command Palette (`OpenDownloadsFolder`) shortcut.
  - Built a resumable HTTP/P2P download worker (`MAX_CONCURRENT_DOWNLOADS = 2`) with HTTP `Range` resume (`206`/`200`/`416`), 3-candidate automatic failover (`select_offline_download_candidates`), atomic `.part` promotion (`rename_file_atomic_win32`), atomic manifest persistence (`downloads.json` / `downloads.bak.json`), and torrent cleanup (`remove_torrent_async`).
  - Automatically bundles offline Turkish subtitles (with AI English-to-Turkish and embedded MKV/MP4 extraction fallbacks) plus 1-click **`İndir`** CTAs on Movie and Episode Detail views and direct offline playback (`play_offline_download`).
- **Netflix & Prime Video Cinema Comforts (`src/core/library.rs`, `src/api/reviews.rs`, `src/player/mpv_ffi.rs`, `src/ui/home.rs`, `src/ui/library.rs`, `src/ui/cinema_player.rs`, `src/ui/search.rs`, `src/ui/detail.rs`, `src/app.rs`)**:
  - **Remove from Continue Watching + Inline Undo**: Hover `×` (`Devam Et'ten Kaldır`, `hidden_from_continue_at`) across Home and Library `Devam Et` with an instant inline `Geri Al` undo pill and cloud sync protection.
  - **Hold-to-2× Playback Speed**: Hold `Space` (`hold_speed_active` + `on_key_up`) for temporary `2× Hızlı İleri` playback with a quiet top pill and instant restore on release.
  - **Scene Bookmarks (`B` / `Shift+B`)**: Save and cycle timestamped scene markers (`SceneBookmark`) per movie or episode directly inside Cinema Player.
  - **Movie Post-Play Recommendations**: Quiet end-of-movie next-watch card (`render_movie_post_play_card`) powered by IMDb `More Like This` (`fetch_imdb_more_like_this`).
  - **Prime X-Ray Trivia & Standalone `Ctrl+Shift+I` Live Stream Info**: Expanded Cinema X-Ray with IMDb Trivia (`fetch_imdb_trivia`, `XrayTab`) and live hardware/codec/HDR/cache telemetry (`query_live_telemetry`) that can also stay pinned non-blockingly via `Ctrl+Shift+I` (`render_telemetry_hud_overlay`).
  - **1-Click Search Tabs & Detail Micro-Badges**: Added borderless 1-click `Tümü | Filmler | Diziler | Kişiler` (`SearchTypeFilter::People`) tabs in `Arama`, plus quiet maturity rating, localized awards (`format_awards_tr`), and `4K`/`DV`/`HDR`/`Atmos` micro-badges (`collect_hero_micro_badges`) in Detail Hero.

### Changed
- **Lower RAM Footprint, Virtualized Lists & Shared HTTP/2 Pooling (`src/ui/image_cache.rs`, `src/ui/home.rs`, `src/ui/detail.rs`, `src/main.rs`, `src/api/imdb_http.rs`, `src/api/stremio.rs`)**:
  - Upgraded `BoundedLruImageCache` to a dual-cap budget (`160` entries / `64 MiB` decoded CPU RAM) with bounded decode-time downscaling (`decode_and_downscale_image`), `#w=512` Continue Watching thumbnail hints, `UX340` IMDb suggestion posters for tighter D3D11 sprite atlas packing, and `live.metahub.space` -> `images.metahub.space` URL canonicalization (`canonicalize_image_url`).
  - Virtualized Home rails horizontally and vertically (`render_virtualized_horizontal_scroll_rail`, `compute_home_vertical_window`) alongside series episode lists (`EPISODES_VIRTUAL_OVERSCAN_ROWS`).
  - Consolidated all IMDb GraphQL requests onto a single shared HTTP/2 connection pool with staggered mirror failover (`src/api/imdb_http.rs`) and enabled pooled HTTP/2 clients across Stremio catalog and stream addon requests (`shared_stremio_http2_client`, `stream_addon_pooled_http2_client`).
- **HDR10 / Dolby Vision & 5.1→2.0 Audio Fidelity (`assets/shaders/*.glsl`, `src/player/mpv_ffi.rs`, `src/core/stream_ranker.rs`)**:
  - Migrated all 3 bundled GLSL clarity shaders to `//!HOOK OUTPUT`, preserved dynamic `hdr-compute-peak=yes` across every shader profile, added `is_dv_hybrid` / `is_dv_only` stream classification, and paired `ad-lavc-downmix=no` with `audio-normalize-downmix=yes` for crisp stereo dialogue downmixing.

### Fixed
- **Per-Stream HTTP Header Isolation (`src/player/mpv_ffi.rs`)**: Resets `user-agent` back to `DEFAULT_MPV_USER_AGENT` (`"libmpv"`) and clears stale `referrer` headers whenever switching from custom-header streams to standard streams.
- **Post-Update Single-Instance IPC Ownership (`src/main.rs`)**: `--updated-from` relaunches now retry named-Mutex acquisition (`acquire_post_update_single_instance_with`) while the exiting previous process shuts down, preserving `stremio://` deep-link forwarding after self-updates.
- **OpenAI Endpoint Normalization & Multi-Speaker Dialogue Breaks (`src/core/ai_subtitles.rs`, `src/core/subtitles.rs`)**: Normalizes root/versioned OpenAI-compatible base URLs (`normalize_openai_chat_completions_url`), preserves multi-speaker `\n- ` dialogue line breaks during Reverso/Google translations (`split_cue_speaker_turns`, `ensure_speaker_dash_preserved`), and keeps subtitle HTTP User-Agent synced with `CARGO_PKG_VERSION`.

## [0.6.0] - 2026-12-26

### Added
- **Zero-Touch Auto-Bootstrap Engine (`src/core/runtime_bootstrap.rs`, `src/core/local_ai.rs`, `src/player/mpv_ffi.rs`, `src/player/server.rs`, `src/core/ai_subtitles.rs`, `src/ui/cinema_player.rs`, `src/app.rs`)**:
  - **100% Automatic Verified Runtime Setup**: Fresh Windows installations with zero pre-installed Stremio, mpv, Node.js, or FFmpeg automatically download, streaming SHA-256 verify, unpack in pure Rust (including RFC 1952 `gunzip_bytes_with_limit` and hardened ZIP extraction), validate Windows x64 PE32+ headers (`verify_pe32_plus_x64`), and atomically install missing engines into `%APPDATA%\aether-gpui\runtime` via Win32 `MoveFileExW` — while always prioritizing existing local/Stremio/PATH installs first (`0 MB` downloaded when present).
  - **Pinned Official Upstream Runtimes**: Provisions `libmpv-2.dll` (mpv `v0.42.0` LGPL, Priority 7 in `mpv_ffi.rs`), Standalone P2P Streaming Server (`server.js` `v4.25.0` + `node.exe` `v20.20.2` LTS with `CASTING_DISABLED=1` and `NO_HTTPS_SERVER=1`, Priority 5b/6 in `server.rs`), and static `ffmpeg.exe` (`b6.1.1`, Priority 6 in `ai_subtitles.rs`) over a strict HTTPS host allowlist.
  - **Seamless Play-First Auto-Resume**: Pressing Play while a required engine is missing displays a calm in-player progress card (`render_bootstrap_progress_card`) and automatically resumes the queued `PendingPlaybackAction` the instant verification completes, with a primary **`Otomatik İndir ve Kur (~54 MB)`** CTA right beside manual offline fallback in the `libmpv` guide modal.
- **Instant 8-Addon Guest Starter Pack (`src/api/stremio.rs`, `src/core/config.rs`)**:
  - Pre-loads all 8 verified zero-configuration free addons out of the box via `default_guest_addons()` (Cinemeta with intact pre-seeded catalogs, OpenSubtitles v3, Torrentio, Comet, MediaFusion, TMDB, Streaming Catalogs, Anime Kitsu) so brand-new users can browse and stream immediately without a Stremio account.
  - Adds zero-touch defaults (`auto_bootstrap_runtimes = true`, `auto_download_updates = true`, `first_run_completed = false`) with full legacy `config.json` backwards compatibility.
- **Pure Win32 `stremio://` Deep-Link Protocol, Single-Instance IPC & COM Shortcuts (`src/core/win_integration.rs`, `src/main.rs`, `src/app.rs`)**:
  - **Zero-UAC `stremio://` Protocol Handler**: Registers `HKCU\Software\Classes\stremio` with an `AetherPlayerManaged` safety guard so unregistering never removes another app's handler (e.g., Stremio Desktop). Supports `--install-addon <url>`, `--install-addon=<url>`, bare `stremio://` addon installs, and `stremio:///detail/<type>/<id>` deep links.
  - **Single-Instance Named Mutex + `HWND_MESSAGE` `WM_COPYDATA` IPC**: Forwards browser `stremio://` clicks directly into the already-running AetherPlayer window before Tokio/GPUI startup, cleanly bypasses single-instance locking for `--smoke-test`, `--demo-showcase`, and `--updated-from`, and releases the Mutex (`release_single_instance_mutex`) immediately prior to self-update binary swaps.
  - **Pure COM Desktop & Start Menu Shortcuts**: Creates `AetherPlayer.lnk` shortcuts on Desktop and Start Menu via native `IShellLinkW` + `IPersistFile` (`CoCreateInstance`) with zero PowerShell, VBScript, or `cmd.exe` spawns.
- **Background Pre-Staged `<1s` Auto-Updates (`src/core/updater.rs`, `src/ui/shell.rs`, `src/app.rs`)**:
  - Silently downloads, SHA-256 + PE32+ GUI verifies (with UTF-8 BOM tolerant `parse_sha256sums`), and pre-stages newer releases into `aether-gpui.new.exe` + `aether-gpui.new.json` (`StagedUpdateMeta`).
  - Preserves verified pre-staged updates across restarts (`detect_valid_staged_update_in_dir`) and presents a calm `"Yeniden Başlat ve Güncelle (<1 sn)"` top banner in `shell.rs` for instant updates.
- **Unified 4-Engine Health Dashboard & System Integration (`src/ui/addons_settings.rs`)**:
  - Consolidates engine diagnostics into a single **`Otomatik Kurulum & Motor Sağlığı`** 4-row card (Video Engine, P2P Streaming Server, FFmpeg Extractor, `8/8` Starter Pack) with zero-PII source labels, per-engine & batch install controls, **`Akıllı Güncelleyici`** toggles, and zero-UAC **`Sistem Entegrasyonu`** controls (`stremio://` handler & Desktop/Start Menu shortcuts).
- **Automated GitHub Releases Pipeline (`.github/workflows/release.yml`, `.github/workflows/ci.yml`)**:
  - Adds tag-triggered (`v*`) and `workflow_dispatch` (with `dry_run`) Windows x64 release workflow enforcing Tag == `Cargo.toml` SemVer guard, `RUSTFLAGS=-D warnings`, full offline unit + integration test suite (including `v060_*`), `cargo build --release --locked`, PE32+ `Subsystem == 2` (`WINDOWS_GUI`) verification, flat 4-file ZIP layout, strict UTF-8 no-BOM LF GNU `SHA256SUMS.txt` validation, and idempotent GitHub Release publishing with extracted `CHANGELOG.md` notes and checksum table.

### Fixed
- **Behind-HUD Always-on-Top Z-Order Race (`src/player/video_host.rs`)**: Replaced racy cross-thread `SWP_ASYNCWINDOWPOS` demotion with FIFO `WM_APP_DEMOTE_NOTOPMOST` + pure Z-order `SetWindowPos` enforcement so unpinning always keeps `AetherVideoHost` strictly behind the GPUI HUD.
- **Responsive UI Polish at `1280×827` (`src/app.rs`, `src/ui/addons_settings.rs`)**: Prevented orphan button wrapping in the `libmpv` guide modal, prevented `"Stremio hesabı bağlı değil"` label truncation in the `Eklentiler` account bar, and populated clean zero-PII ready health snapshots in `--demo-showcase` mode.

## [0.5.0] - 2026-12-26

### Added
- **1:1 Stremio Community & Official Addons Hub + 1-Click Starter Pack (`src/api/stremio.rs`, `src/ui/addons_settings.rs`, `src/app.rs`)**:
  - **Full Account-Free Addon Directory (`Yüklü | Topluluk | Resmi`)**: Fetches and merges the official and community Stremio addon catalogs (130+ community & official addons) with real addon logos, live 8-category pills (`Tümü`, `Önerilen`, `Akış`, `Katalog`, `Altyazı`, `Filmler`, `Diziler`, `Anime`), Turkish-aware instant search, and direct `Yapılandır` links for configurable addons.
  - **1-Click `Hızlı Başlangıç Paketi` (8 Verified Free Addons)**: Curates 15 live-verified addons including an 8-addon zero-configuration Starter Pack (Cinemeta, OpenSubtitles v3, Torrentio, Comet, MediaFusion, TMDB, Streaming Catalogs, Anime Kitsu) installable in one click with zero Stremio account required.
  - **Non-Destructive Cloud Addon Merge (`StremioSession::merge_synced_addons`)**: Preserves local enable/disable toggles and user-installed addons cleanly when syncing with a Stremio account.
- **1-Click In-App GitHub Auto-Updater (`src/core/updater.rs`, `src/core/local_ai.rs`, `src/ui/shell.rs`, `src/ui/addons_settings.rs`, `src/main.rs`)**:
  - **Silent Startup Check & Non-Intrusive Update Banner**: Quietly checks GitHub Releases on launch (configurable via `Açılışta Otomatik Güncelleme Kontrolü` in `Ayarlar -> Yedek & Sistem`, dismissible per version) and renders a sleek top update banner (`render_update_banner`) when a newer version is available.
  - **Cryptographic SHA-256 + Windows GUI PE32+ Verification**: Implements pure-Rust FIPS 180-4 `Sha256`, GNU `SHA256SUMS.txt` verification for both the release `.zip` and extracted `aether-gpui.exe`, pure-Rust ZIP extraction (`extract_zip_entry_bytes` with CRC32 & size caps), strict HTTPS host allowlisting, and `verify_windows_gui_pe` (`AMD64`, `PE32+`, `Subsystem == 2`).
  - **Zero-Shell Atomic Win32 Swap & Relaunch**: Replaces the executable in place using pure Win32 `MoveFileExW` (`apply_staged_update_and_spawn`) with immediate rollback on error, launches `--updated-from=<version>`, and silently cleans up `aether-gpui.old.exe` on next startup.
- **Manual Subtitle Import, Live Sync Innovations & Glossary-Locked AI (`src/core/subtitles.rs`, `src/core/ai_subtitles.rs`, `src/player/video_host.rs`, `src/ui/cinema_player.rs`, `src/app.rs`)**:
  - **Native File Picker & Drag-and-Drop**: Load local `.srt`, `.ass`, `.ssa`, `.vtt`, `.sub` (MicroDVD & SubViewer), `.zip`, or `.gz` subtitle files via `Dosyadan Yükle (.srt/.ass)` (`open_subtitle_file_dialog_async`) or drag-and-drop directly onto the player window (`.on_drop::<ExternalPaths>`), with 1-click `.srt` export (`cues_to_srt`) and hardened VTT export sanitization (`cues_to_vtt`).
  - **Live Sync Studio & Per-Episode Persistence (`SubPrefsStore`)**: Added 1-click PAL↔NTSC FPS rescaling (`rescale_cues_fps`), 2-point affine drift calibration (`compute_two_point_affine`), pure-Rust `<5ms` embedded-to-online anchor auto-sync (`compute_anchor_alignment`), tap-to-sync cue alignment, CP1254-as-CP1252 (`ý/þ/ð`) Turkish mojibake repair, hardened ASS vector drawing filtering, and 500-entry LRU per-episode sync/manual persistence (`sub_prefs.json`).
  - **Glossary-Locked Turbo AI Translation & Smart SDH Stripping**: Automatically extracts up to 18 recurring proper nouns (`extract_proper_noun_glossary`) and strips hearing-impaired tags (`clean_sdh_text`, configurable via `strip_sdh`) before translating with single-probe resolved backends (`translate_cues_with_resolved_backend`).
- **Netflix & Apple TV+ Cinema Essentials (`src/player/video_host.rs`, `src/ui/cinema_player.rs`, `src/ui/detail.rs`, `src/ui/library.rs`, `src/ui/home.rs`, `src/core/library.rs`, `src/app.rs`)**:
  - **Floating Picture-in-Picture (`P`)**: Borderless always-on-top mini-player (`enter_pip_mode` / `exit_pip_mode` / `begin_pip_window_drag`) with clean drag-to-move, double-click restore, and dedicated PiP icon beside Pin in the Cinema HUD.
  - **Sleep Timer, `"Ne Dedi?"` (`R`), Auto-Play Next Episode & 5-Mode Aspect/Zoom (`Z`)**: Added `SleepTimerMode` (`15 / 30 / 45 / 60 dk` & `Bölüm Sonu`), instant 10-second rewind with temporary subtitles (`what_did_they_say`), configurable Auto-Play Next Episode countdown & Auto-Skip Recap (`auto_play_next_episode`, `auto_skip_recap`), and 5-mode Aspect/Zoom (`Fit`, `Fill`, `16:9`, `4:3`, `2.35:1` via `set_video_aspect_override`).
  - **Per-Episode Watched, Watch History (`Geçmiş`) & Recommendation Dismiss**: Added per-episode checkmark toggles and 1-click `Sezonu İzlendi İşaretle` on series Detail pages, a chronological `Geçmiş` watch history tab in `Kütüphane` with clean `1280px` toolbar wrapping, and `"İlgilenmiyorum"` dismiss with inline undo pill on `"Senin Zevkine Göre"`.

### Changed
- **Player Speed & Reliability Upgrade (`7.4 -> 9.6/10`) (`src/player/mpv_ffi.rs`, `src/app.rs`)**:
  - Tuned fast-open demuxing (`demuxer-lavf-probesize=2000000`, `demuxer-lavf-analyzeduration=1.5`), enabled universal hardware decoding (`hwdec-codecs=all`), added automatic HTTP reconnect on network errors (`reconnect_on_network_error=1`), switched seekbar scrubbing to instant keyframe seeks (`seek_absolute_keyframes`), upgraded mute handling (`set_muted`), and replaced polling with zero-idle-CPU blocking event wait (`wait_event_raw(-1.0)`) plus stale-event isolation (`PlaylistEntryTracker`).

### Fixed
- **UTF-8 Non-ASCII Slicing Safety (`src/api/stremio.rs`, `src/core/subtitles.rs`, `src/core/stream_ranker.rs`, `src/player/server.rs`)**: Eliminated potential UTF-8 char-boundary panics when parsing multi-byte Turkish or symbol prefixes in manifest URLs, magnet links, tracker strings, and subtitle text.
- **Library, Backup Merge & Calendar Accuracy (`src/core/library.rs`, `src/core/calendar.rs`)**:
  - Removing a `Planned`-only title from Watchlist now clears `Planned` and cleans up the empty record cleanly.
  - Non-destructive backup merges now preserve newer episode progress and resume timestamps while unioning `watched_episodes` and merging `watch_history`.
  - Brief accidental plays (`<= 3s` or `0s` cloud offset) on a current episode are no longer falsely marked as watched in `Takvim`.
- **Zero-PII Demo Showcase Redaction (`src/ui/addons_settings.rs`)**: Redacted local `libmpv-2.dll` user filesystem paths in `--demo-showcase` mode so showcase captures never expose personal paths.

## [0.4.0] - 2026-12-26

### Added
- **Turbo Parallel AI Subtitle Engine — 15x–30x Faster Episode Translation (`src/core/ai_subtitles.rs`, `src/app.rs`, `src/ui/addons_settings.rs`)**:
  - **Gemini Zero-Overhead `thinkingConfig`**: Automatically tunes `thinkingBudget: 0` for `gemini-2.5-flash*`, `thinkingBudget: 128` for `gemini-2.5-pro*`, and `thinkingLevel: "minimal"` for `gemini-3*`, with automatic HTTP 400 retry without `thinkingConfig` for custom/legacy models.
  - **Compact Ultra-Low-Token `id|text` Protocol**: Encodes cloud LLM subtitle batches (`Gemini`, `OpenRouter`, `OpenAiCompatible`, `Groq`) as compact `<id>|<text>` lines with multiline sentinel restoration (~45–50% fewer output tokens) while preserving HTML tags (`<i>`/`<b>`) and full JSON fallback parsing.
  - **Whole-Episode Deduplication & Playback-Cursor Priority Ordering**: Collapses repeated dialogue cues across an episode and translates starting right at the active playback timestamp (`time_pos > 1.0`) so live Turkish subtitles appear in ~1 second before rippling forward and backfilling earlier cues.
  - **True Parallel Bounded-Concurrency Pipeline + Adaptive 429 AIMD**: Runs Phase 2 batches concurrently (`FuturesUnordered`, up to 5 parallel waves on Gemini/OpenRouter/OpenAI, 4 on Reverso/Google, 3 on Groq, 2 on local runtimes) with HTTP/2 pooling, instant cooperative cancellation, `Auto` failover across workers, and Gemini speed preset chips (`gemini-2.5-flash`, `gemini-2.5-flash-lite`) in `Ayarlar -> AI Altyazı`.
- **Smart Play 5× Failover & Interactive Source / Episode Recovery (`src/core/stream_ranker.rs`, `src/player/mpv_ffi.rs`, `src/app.rs`, `src/ui/cinema_player.rs`)**:
  - **5-Candidate Diverse Failover Queue (`FAILOVER_MAX_CANDIDATES = 5`)**: Expands automatic stream failover from 3 to 5 distinct sources across addons, transports, and release groups with context-aware `RankContext` ranking (wrong-episode rejection, binge-group continuity, and session blacklisting).
  - **Instant Source Skip & Calm Connecting Strip**: Added `skip_current_failover_candidate()` wired to the floating `render_connecting_strip` (`Sonraki Kaynağı Dene` + `Kaynak / Bölüm Seç`) so users never wait on slow peers.
  - **Unified Interactive Recovery Overlay (`Kaynaklar` / `render_recovery_overlay`)**: Always-accessible in-player Source & Episode Recovery drawer (`player_recovery_open`) with ranked streams, 1-click refresh, episode switching, and automatic launch if all 5 failover candidates fail.
- **Self-Healing Multi-Source Turkish Subtitles (`src/core/subtitles.rs`, `src/app.rs`, `src/ui/cinema_player.rs`)**:
  - **4+ Free Subtitle Sources**: Added **YIFYSubtitles** (movies with automatic `.zip` extraction & referer handling) and **Gestdown / Addic7ed** (strict season/episode series matching) alongside OpenSubtitles v3, TheSubtitleDB, and user addons.
  - **Download Validation & Turkish Mojibake Repair**: Every fetched subtitle passes through `download_and_validate_subtitle_to_vtt` and `repair_turkish_mojibake` to reject HTML error pages/empty payloads and fix garbled UTF-8/Windows-1254 Turkish characters automatically.
  - **1-Click Subtitle Studio Recovery & Inline Sync Bar**: Added always-available **"Bozuk / Uyumsuz? Sonrakini Dene"** (`reject_current_and_try_next_turkish`), **"İnternetten Yeniden Ara"** (`force_rescan_subtitles_from_internet`), **"En İyi İngilizceyi AI ile Çevir"** (`translate_best_english_with_ai`), and an inline `-0.5s / -0.1s / Sıfırla / +0.1s / +0.5s` sync strip.
  - **Zero-Allocation Regex Hoisting**: Hoisted all compiled subtitle regexes into a single `OnceLock<SubRegexes>` (`sub_re()`) with zero inline `Regex::new` calls in hot parsing/scoring paths.
- **Fresh Catalogs & Discovery Upgrade (`src/api/stremio.rs`, `src/api/discover.rs`, `src/ui/discover.rs`)**:
  - **2h Series / 24h Movie Freshness TTL & Future-Release Date Cap**: Refreshes ongoing series detail metadata every 2 hours (`META_DETAIL_SERIES_TTL_SECS`), caps `Newest` / recent IMDb Discover queries at today's date (`build_advanced_discover_variables_as_of`) to exclude unreleased future clutter, and seeds startup catalogs once without redundant disk reads (`seed_global_catalog_cache`).
  - **1-Click Mood Chips & Filter-Aware `Ne İzlesem?`**: Added a quick theme/mood strip to `Keşfet`, cleaner `1280px` toolbar wrapping, and filter-aware `Ne İzlesem?` random recommendations.
- **120Hz Viewport Row Virtualization (`src/ui/library.rs`, `src/ui/discover.rs`)**:
  - Virtualized large Library and Discover poster walls to mount only visible rows plus a 2-row overscan window (`compute_library_virtual_window`, `compute_discover_virtual_window`), keeping 120Hz scrolling fluid on massive libraries.

### Fixed
- **Resume Position Preservation on Pre-Connect Probes (`src/core/library.rs`)**: Prevented failed/pre-connect `(0.0s, 0.0s)` stream probes on the same movie/episode from wiping saved `resume_position_sec` and `duration_sec`, while properly resetting progress when switching to a new episode.
- **Settings, Responsive Layout & Overlay Polish (`src/ui/addons_settings.rs`, `src/ui/command_palette.rs`, `src/ui/shell.rs`, `src/ui/detail.rs`, `src/ui/mod.rs`)**:
  - Exposed **`Gece Modu Ses (Dengeli Dinamik)`** (`night_mode_audio`) and **`Jeneriği Otomatik Atla`** (`auto_skip_intro`) toggles plus updated 5-source failover copy in `Ayarlar -> Oynatma & GPU`.
  - Added `.occlude()` backdrop isolation to Command Palette (`command_palette.rs`), Turkish runtime formatting (`format_runtime_tr`: `2 sa 46 dk`), and refined `1280px` topbar search sizing to eliminate clipping.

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
