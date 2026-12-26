<p align="center">
  <img src="assets/brand/aether_logo.png" width="88" alt="AetherPlayer Logo" />
</p>

<h1 align="center">AetherPlayer</h1>

<p align="center">
  A fast, native desktop cinema app for Stremio on Windows.
</p>

<p align="center">
  <a href="https://github.com/TReaperTR/aether-player/releases/tag/v0.5.0"><img src="https://img.shields.io/badge/Version-v0.5.0-09090c?style=flat-square" alt="Version v0.5.0" /></a>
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

AetherPlayer is a fast, lightweight Windows cinema app built for Stremio users. Browse fresh movies and series with silky-smooth scrolling, install Stremio community addons with zero account required, jump straight into the healthiest free streams without a Debrid subscription, and enjoy a distraction-free player with manual subtitle import, live sync tools, and glossary-locked AI Turkish translation.

## Features

- **1:1 Stremio Addons Hub & 1-Click Starter Pack** — Browse the full Official and Community addon catalog with logos, category filters, and Turkish search, or click **Hızlı Başlangıç Paketi** to install 8 verified free addons at once — works immediately with zero Stremio account required.
- **1-Click In-App GitHub Auto-Updater** — Get a quiet notification banner whenever a new release arrives, verify every download automatically with SHA-256, and update and relaunch seamlessly right inside the app.
- **Manual Subtitle Import & Live Sync Studio** — Load local `.srt`, `.ass`, `.vtt`, `.sub`, or `.zip` subtitles via the native file picker or drag-and-drop right onto the player. Fix drift in seconds with 1-click PAL/NTSC FPS conversion, tap-to-sync, embedded anchor auto-sync, Turkish encoding repair, and `.srt` export.
- **Turbo Glossary-Locked AI Translation** — Translate English subtitles into natural Turkish in seconds right from your current playback position with consistent character names and clean SDH stripping — free out of the box (Reverso Neural, Google Translate, or built-in offline GPU AI) with optional Gemini, Groq, OpenRouter, or Ollama keys.
- **Netflix & Apple TV+ Cinema Essentials** — Floating Picture-in-Picture (`P`), Sleep Timer (`15 / 30 / 45 / 60 min` or End of Episode), **"Ne Dedi?"** (`R`) instant rewind with temporary subtitles, Auto-Play Next Episode countdown, 5-mode Aspect/Zoom (`Z`), per-episode watched checkmarks, and a chronological **Geçmiş** watch history.
- **5-Source Smart Auto-Play & Instant Recovery** — Picks the fastest free direct HTTP or P2P stream automatically, fails over seamlessly across up to 5 sources, and gives you 1-click **Kaynak / Bölüm Seç** anytime.
- **Fresh Discovery, Calendar & Portable Vault** — Explore 1-click mood chips and filter-aware **Ne İzlesem?** picks, follow upcoming episodes in a weekly calendar, sync with Stremio Cloud, and keep automatic JSON + CSV backups in `Documents\AetherPlayer`.
- **5 OLED Themes & Instant Controls** — Switch between 5 dark themes and 4 UI sizes anytime, jump anywhere with `Ctrl+K`, and capture lossless PNG frames (`F12`).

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

1. **Download & Extract** `AetherPlayer-v0.5.0-windows-x64.zip` from [GitHub Releases](https://github.com/TReaperTR/aether-player/releases).
2. **`libmpv-2.dll` (one-time setup)** — Automatically detected if Stremio is already installed. Otherwise, download `libmpv-2.dll` from [`mpv-player-windows`](https://sourceforge.net/projects/mpv-player-windows/files/libmpv/) and drop it beside `aether-gpui.exe` (an in-app setup guide walks you through it if missing).
3. **Launch `aether-gpui.exe`** — Start watching immediately with the 1-Click Starter Pack, or connect your Stremio account anytime.

> **Optional Custom AI Keys:** Free subtitle translation works out of the box with zero setup. Power users can also enable the built-in offline GPU AI or add an optional Gemini, Groq, OpenRouter, or Ollama key in **Settings → AI Subtitles**.

<details>
<summary><strong>For Developers — Build from source &amp; architecture</strong></summary>

AetherPlayer is built in Rust using [GPUI](https://www.gpui.rs/), dynamic `libmpv-2.dll` playback, and bundled GLSL clarity shaders. Requires Windows 10/11 (x64) and a stable Rust toolchain (no C compiler or OpenSSL required).

```powershell
git clone https://github.com/TReaperTR/aether-player.git
cd aether-player

# Run test suite
cargo test

# Build optimized Windows GUI binary
cargo build --release

# Launch
.\target\release\aether-gpui.exe
```

See [CHANGELOG.md](CHANGELOG.md) for full release notes and version history.

</details>

## License & Disclaimer

Released under the [MIT License](LICENSE).

AetherPlayer is an independent desktop client compatible with the Stremio addon protocol. It does not host, provide, or distribute any media; all catalogs, streams, and subtitles come from user-configured addons and public metadata services.
