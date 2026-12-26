<p align="center">
  <img src="assets/brand/aether_logo.png" width="88" alt="AetherPlayer Logo" />
</p>

<h1 align="center">AetherPlayer</h1>

<p align="center">
  A fast, native, zero-setup desktop cinema app for Stremio on Windows.
</p>

<p align="center">
  <a href="https://github.com/TReaperTR/aether-player/releases/tag/v0.7.0"><img src="https://img.shields.io/badge/Version-v0.7.0-09090c?style=flat-square" alt="Version v0.7.0" /></a>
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

AetherPlayer is a fast, lightweight Windows cinema app built for Stremio users — ready to watch seconds after you unzip it. Eight verified free addons come pre-loaded with zero account required, any missing video, P2P streaming, or subtitle engine sets itself up automatically, and you can stream or download movies and episodes with ready Turkish subtitles in a distraction-free cinema player.

## Features

- **Offline Downloads with Ready Turkish Subtitles (`İndirilenler`)** — Save movies and series episodes directly to your PC with 1 click from any Detail page, complete with pause/resume, customizable storage folder, automatic source failover, and bundled Turkish subtitles (with free AI translation fallback) ready for offline playback.
- **Netflix & Prime Video Cinema Comforts** — Remove titles from Continue Watching (`Devam Et'ten Kaldır`) with instant inline undo, hold `Space` for temporary `2×` speed, save & jump between **Scene Bookmarks** (`B` / `Shift+B`), enjoy quiet **Movie Post-Play** recommendations, and explore **Prime X-Ray** cast, Trivia, and non-blocking `Ctrl+Shift+I` live stream telemetry.
- **Crisp HDR10 / Dolby Vision & 5.1→2.0 Audio Fidelity** — Dynamic HDR tone-mapping stays intact across every clarity shader profile, Dolby Vision hybrid/profile-5 streams rank cleanly, and multi-channel 5.1/7.1 tracks downmix clearly to stereo speakers without muffled dialogue.
- **Featherweight RAM Footprint & 1-Click Search Tabs** — Downscaled image decoding, virtualized rails and episode lists, and pooled HTTP/2 networking keep Home RAM around ~120 MB even on huge catalogs, while **Arama** gives you instant 1-click `Tümü | Filmler | Diziler | Kişiler` tabs.
- **Zero-Touch Auto-Setup, 8-Addon Starter Pack & `<1s` Updates** — Works on a brand-new Windows PC with zero manual installs. Pre-loads 8 verified free addons plus the full Official and Community Stremio directory, supports 1-click `stremio://` browser links and Desktop/Start Menu shortcuts, and pre-stages future updates for `<1s` restarts.
- **Manual Subtitle Import, Live Sync Studio & Free AI Translation** — Load local `.srt`, `.ass`, `.vtt`, `.sub`, or `.zip` subtitles via picker or drag-and-drop, fix drift with PAL/NTSC FPS conversion, tap-to-sync, or embedded anchor auto-sync, and translate English subtitles into natural Turkish in seconds — free out of the box (Reverso Neural, Google Translate, or built-in offline GPU AI) with optional Gemini, Groq, OpenRouter, or Ollama keys.
- **Cinema Essentials, Discovery, Vault & 5 OLED Themes** — Floating Picture-in-Picture (`P`), Sleep Timer, **"Ne Dedi?"** (`R`), Auto-Play Next Episode, 5-mode Aspect/Zoom (`Z`), 1-click mood discovery, weekly episode calendar, Stremio Cloud sync, automatic JSON + CSV backups in `Documents\AetherPlayer`, `Ctrl+K` Command Palette, and lossless PNG captures (`F12`).

## Screenshots

<table>
  <tr>
    <td width="50%">
      <a href="assets/screenshots/detail.png">
        <img src="assets/screenshots/detail.png" alt="Movie and Series Detail" width="100%" />
      </a>
      <p align="center"><sub><strong>Detail View</strong> — ClearLogos, maturity &amp; HDR/DV badges, 1-click Offline Downloads &amp; episodes</sub></p>
    </td>
    <td width="50%">
      <a href="assets/screenshots/player.png">
        <img src="assets/screenshots/player.png" alt="Borderless Cinema Player" width="100%" />
      </a>
      <p align="center"><sub><strong>Cinema Player</strong> — Hardware HDR playback with X-Ray, Bookmarks, PiP &amp; edge-fade controls</sub></p>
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

1. **Download & Extract** `AetherPlayer-v0.7.0-windows-x64.zip` from [GitHub Releases](https://github.com/TReaperTR/aether-player/releases).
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
