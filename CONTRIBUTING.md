# Contributing to AetherPlayer

Contributions, bug reports, and UI/UX refinements are welcome.

## Development Workflow

1. Fork the repository and create a focused branch from `main`.
2. Ensure your changes adhere to the project's core quality standards:
   - **Zero compiler warnings** (`cargo check --all-targets`).
   - **Zero Unicode emojis** in `src/ui/**` and `src/app.rs` (use custom GPUI `PathBuilder` vector icons).
   - **Privacy-first UI**: never render raw email addresses or secrets in UI code or backup exports.
   - **Anti-AI-slop design discipline**: prefer borderless typography, calm hairline dividers, feathered cinema scrims, and generous spacing over pill walls or nested card boxes.
3. Run the full verification suite before opening a pull request:
   ```powershell
   cargo test
   cargo build --release
   ```

## Reporting Issues

Please include your Windows version, GPU model, `libmpv-2.dll` version, and exact steps to reproduce (omitting any personal credentials, Stremio auth keys, or API keys).
