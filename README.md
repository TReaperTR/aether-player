<p align="center">
  <img src="assets/brand/aether_logo.png" width="88" alt="AetherPlayer Logo" />
</p>

<h1 align="center">AetherPlayer</h1>

<p align="center">
  A fast, native desktop cinema app for Stremio on Windows.
</p>

<p align="center">
  <a href="https://github.com/TReaperTR/aether-player/releases/tag/v0.4.0"><img src="https://img.shields.io/badge/Version-v0.4.0-09090c?style=flat-square" alt="Version v0.4.0" /></a>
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

AetherPlayer is a fast, lightweight Windows cinema app built for Stremio users. Browse fresh movies and series with silky-smooth scrolling, jump straight into the healthiest free streams without needing a Debrid subscription, and watch inside a clean, distraction-free player with self-healing Turkish subtitles and turbo AI translation.

## Features

- **5-Source Smart Auto-Play & Instant Recovery** — Automatically picks the fastest free stream (direct HTTP & P2P, no Debrid required), rolls over seamlessly across up to 5 sources if one stalls, and lets you switch streams or episodes anytime with one-click **Kaynak / Bölüm Seç**.
- **Self-Healing Turkish Subtitles** — Searches 4+ free subtitle sources (OpenSubtitles, TheSubtitleDB, YIFYSubtitles, Gestdown) with automatic encoding repair, one-click **"Bozuk / Uyumsuz? Sonrakini Dene"** recovery, and inline timing sync right inside the player.
- **Ultra-Fast Turbo AI Translation** — Translate English subtitles into natural Turkish in seconds right from your current playback position — free out of the box (Reverso Neural, Google Translate, or built-in offline GPU AI) with optional Gemini, Groq, OpenRouter, or Ollama keys.
- **Borderless Cinema Player** — Clean edge-fade controls, Night Mode audio balancing, automatic intro skipping, chapter navigation, lossless PNG screenshots (`F12`), and built-in visual clarity presets for movies and anime.
- **Fresh Discovery & Fluid 120Hz Library** — Explore curated 1-click mood chips, filter-aware **Ne İzlesem?** picks, instant search across titles and actors, inline trailer previews, and effortless 120Hz scrolling even across massive libraries.
- **Series Calendar, Cloud Sync & Backup Vault** — Follow upcoming episodes in a weekly calendar, mirror your Stremio library in one click, and keep automatic portable JSON + CSV backups in `Documents\AetherPlayer`.
- **5 OLED Themes & Instant Controls** — Switch between 5 dark themes and 4 UI sizes anytime, jump anywhere with `Ctrl+K`, and enjoy responsive layouts from laptops to 4K monitors.

## Screenshots

<table>
  <tr>
    <td width="50%">
      <a href="assets/screenshots/detail.png">
        <img src="assets/screenshots/detail.png" alt="Movie and Series Detail" width="100%" />
      </a>
      <p align="center"><sub><strong>Detail View</strong> — ClearLogos, Turkish synopsis, speed badges &amp; 16:9 episodes</sub></p>
    </td>
    <td width="50%">
      <a href="assets/screenshots/player.png">
        <img src="assets/screenshots/player.png" alt="Borderless Cinema Player" width="100%" />
      </a>
      <p align="center"><sub><strong>Cinema Player</strong> — Borderless hardware playback with edge-fade controls</sub></p>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <a href="assets/screenshots/ai_subtitles.png">
        <img src="assets/screenshots/ai_subtitles.png" alt="AI Subtitle Studio" width="100%" />
      </a>
      <p align="center"><sub><strong>Subtitle &amp; AI Studio</strong> — Self-healing Turkish sources, inline sync &amp; Turbo AI</sub></p>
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

1. **Download & Extract** `AetherPlayer-v0.4.0-windows-x64.zip` from [GitHub Releases](https://github.com/TReaperTR/aether-player/releases).
2. **`libmpv-2.dll` (one-time setup)** — Automatically detected if Stremio is already installed. Otherwise, download `libmpv-2.dll` from [`mpv-player-windows`](https://sourceforge.net/projects/mpv-player-windows/files/libmpv/) and drop it beside `aether-gpui.exe` (an in-app setup guide walks you through it if missing).
3. **Launch `aether-gpui.exe`** — Browse immediately as a guest, or connect your Stremio account in one click.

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
