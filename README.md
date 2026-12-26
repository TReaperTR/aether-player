<p align="center">
  <img src="assets/brand/aether_logo.png" width="88" alt="AetherPlayer Logo" />
</p>

<h1 align="center">AetherPlayer</h1>

<p align="center">
  A fast, native, zero-setup desktop cinema app for Stremio on Windows.
</p>

<p align="center">
  <a href="https://github.com/TReaperTR/aether-player/releases/tag/v0.6.0"><img src="https://img.shields.io/badge/Version-v0.6.0-09090c?style=flat-square" alt="Version v0.6.0" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11-111319?style=flat-square" alt="Windows 10/11" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue?style=flat-square" alt="MIT License" /></a>
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#download--run">Download</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="assets/screenshots/home.png" alt="AetherPlayer Home" width="100%" />
</p>

## What is AetherPlayer?

AetherPlayer is a fast, lightweight Windows cinema app built for Stremio users — ready to watch seconds after you unzip it. Eight verified free addons come pre-loaded with zero account required, any missing video, P2P streaming, or subtitle engine sets itself up automatically, and you get a distraction-free cinema player with manual subtitle import, live sync tools, and free AI Turkish translation.

## Features

- **Zero-Touch Auto-Setup** — Works on a brand-new Windows PC with zero manual installs. Automatically detects existing Stremio/system tools or quietly downloads and verifies missing video (`libmpv`), P2P streaming, and subtitle engines on first launch or Play, with a unified 4-engine Health Dashboard in Settings.
- **Instant 8-Addon Starter Pack & Full Addons Hub** — Launches ready to browse and stream with 8 verified free addons pre-loaded (Cinemeta, OpenSubtitles v3, Torrentio, Comet, MediaFusion, TMDB, Streaming Catalogs, Anime Kitsu), plus the full Official and Community Stremio directory — zero account required.
- **`stremio://` Links & 1-Click Shortcuts** — Enable `stremio://` browser links in 1 click (zero admin prompts) so clicking any community addon install link opens straight inside your running AetherPlayer window, and add Desktop & Start Menu shortcuts in 1 click.
- **Background Pre-Staged `<1s` Auto-Updates** — Silently downloads and verifies new releases in the background so updating is a single `<1s` restart whenever you're ready.
- **Manual Subtitle Import & Live Sync Studio** — Load local `.srt`, `.ass`, `.vtt`, `.sub`, or `.zip` subtitles via file picker or drag-and-drop. Fix drift in seconds with 1-click PAL/NTSC FPS conversion, tap-to-sync, embedded anchor auto-sync, Turkish encoding repair, and `.srt` export.
- **Turbo Glossary-Locked AI Translation** — Translate English subtitles into natural Turkish in seconds from your current playback position with consistent character names and clean SDH stripping — free out of the box (Reverso Neural, Google Translate, or built-in offline GPU AI) with optional Gemini, Groq, OpenRouter, or Ollama keys.
- **Cinema Essentials & 5-Source Smart Auto-Play** — Floating Picture-in-Picture (`P`), Sleep Timer, **"Ne Dedi?"** (`R`) instant rewind with temporary subtitles, Auto-Play Next Episode, 5-mode Aspect/Zoom (`Z`), per-episode watched checkmarks, **Geçmiş** watch history, and seamless 5-source failover.
- **Fresh Discovery, Calendar, Portable Vault & 5 OLED Themes** — 1-click mood chips, filter-aware **Ne İzlesem?** picks, weekly episode calendar, Stremio Cloud sync, automatic JSON + CSV backups in `Documents\AetherPlayer`, `Ctrl+K` Command Palette, and lossless PNG captures (`F12`).

## Screenshots

<table>
  <tr>
    <td width="50%">
      <a href="assets/screenshots/detail.png">
        <img src="assets/screenshots/detail.png" alt="Movie and Series Detail" width="100%" />
      </a>
      <p align="center"><sub><strong>Detail View</strong> — ClearLogos, speed badges, 16:9 episodes &amp; per-episode watched checkmarks</sub></p>
    </td>
    <td width="50%">
      <a href="assets/screenshots/player.png">
        <img src="assets/screenshots/player.png" alt="Borderless Cinema Player" width="100%" />
      </a>
      <p align="center"><sub><strong>Cinema Player</strong> — Hardware playback with PiP, Sleep Timer &amp; edge-fade controls</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <a href="assets/screenshots/ai_subtitles.png">
        <img src="assets/screenshots/ai_subtitles.png" alt="AI Subtitle Studio" width="100%" />
      </a>
      <p align="center"><sub><strong>Subtitle &amp; Sync Studio</strong> — Manual import, `.srt` export, live sync &amp; Turbo AI</sub></p>
    </td>
    <td width="50%">
      <a href="assets/screenshots/discover.png">
        <img src="assets/screenshots/discover.png" alt="Theme Discovery" width="100%" />
      </a>
      <p align="center"><sub><strong>Fresh Discovery</strong> — 1-click mood chips, filters &amp; Ne İzlesem? picks</sub></p>
    </td>
  </tr>
</table>

## Download & Run

1. **Download & Extract** `AetherPlayer-v0.6.0-windows-x64.zip` from [GitHub Releases](https://github.com/TReaperTR/aether-player/releases).
2. **Launch `aether-gpui.exe`** — Everything else happens automatically: 8 verified free addons come pre-loaded, missing video/P2P/subtitle engines download and verify themselves on first launch or Play, `stremio://` browser links and Desktop/Start Menu shortcuts can be enabled in 1 click, and future updates pre-download in the background for `<1s` restarts.

> **Optional Accounts & AI Keys:** No Stremio account or API key is required. You can link your Stremio account anytime to sync your cloud library, or add an optional Gemini, Groq, OpenRouter, or Ollama key in **Settings → AI Subtitles**.

<details>
<summary><strong>For Developers — Build from source</strong></summary>

AetherPlayer is built in Rust using [GPUI](https://www.gpui.rs/), dynamic `libmpv-2.dll` playback, and bundled GLSL clarity shaders. Requires Windows 10/11 (x64) and a stable Rust toolchain (no C compiler or OpenSSL required).

```powershell
git clone https://github.com/TReaperTR/aether-player.git
cd aether-player

# Run test suite
cargo test

# Build optimized Windows GUI binary
cargo build --release --locked

# Launch
.\target\release\aether-gpui.exe
```

See [CHANGELOG.md](CHANGELOG.md) for full release notes and version history.

</details>

## License & Disclaimer

Released under the [MIT License](LICENSE).

AetherPlayer is an independent desktop client compatible with the Stremio addon protocol. It does not host, provide, or distribute any media; all catalogs, streams, and subtitles come from user-configured addons and public metadata services.
