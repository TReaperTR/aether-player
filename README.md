<p align="center">
  <img src="assets/brand/aether_logo.png" width="88" alt="AetherPlayer Logo" />
</p>

<h1 align="center">AetherPlayer</h1>

<p align="center">
  A fast, native desktop cinema app for Stremio on Windows.
</p>

<p align="center">
  <a href="https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0"><img src="https://img.shields.io/badge/Version-v0.3.0-09090c?style=flat-square" alt="Version v0.3.0" /></a>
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

AetherPlayer is a fast, lightweight Windows cinema app built for Stremio users. Browse movies and series with silky-smooth scrolling, jump straight into the fastest free streams without needing a Debrid subscription, and watch inside a clean, distraction-free player with AI-powered Turkish subtitle translation.

## Features

- **Instant Fast-Start Playback** — Automatically picks the fastest, healthiest free stream (direct HTTP & P2P, no Debrid required) and rolls over smoothly if a source stalls.
- **Borderless Cinema Player** — Clean edge-fade controls, Night Mode audio balancing, chapter navigation, lossless PNG screenshots (`F12`), and built-in visual clarity presets for movies and anime.
- **Free One-Click Subtitle Translation** — Translate English subtitles into natural Turkish in one click with zero setup (Reverso Neural, Google Translate, or built-in offline GPU AI) — or optionally plug in Ollama, Gemini, Groq, or OpenRouter.
- **Smart Discovery & Search** — Instant search across movies, series, actors, directors, and 16+ curated themes (Post-Apocalyptic, Time Travel, Cyberpunk, and more), with inline trailer previews and clickable filmographies.
- **Series Release Calendar** — Track recently aired and upcoming episodes for the shows you follow in a weekly calendar view.
- **Stremio Cloud Sync & Local Stats** — Sign in with one click via Stremio Link to mirror your library and addons, get private on-device recommendations, and view your watch stats.
- **5 OLED Themes & Smooth Controls** — Switch between 5 dark themes and 4 UI sizes anytime, jump anywhere with `Ctrl+K`, and scroll effortlessly even through large libraries.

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
      <p align="center"><sub><strong>AI Subtitle Studio</strong> — One-click contextual English to Turkish translation</sub></p>
    </td>
    <td width="50%">
      <a href="assets/screenshots/discover.png">
        <img src="assets/screenshots/discover.png" alt="Theme Discovery" width="100%" />
      </a>
      <p align="center"><sub><strong>Smart Discovery</strong> — Curated themes, filters &amp; clean poster walls</sub></p>
    </td>
  </tr>
</table>

## Download & Run

1. **Download & Extract** `AetherPlayer-v0.3.0-windows-x64.zip` from [GitHub Releases](https://github.com/TReaperTR/aether-player/releases).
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
