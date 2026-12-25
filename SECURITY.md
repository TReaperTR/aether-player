# Security & Privacy Policy

## Data Storage & Credential Handling

- AetherPlayer stores session tokens, preferences, caches, and user library data **exclusively locally** under `%APPDATA%\aether-gpui\`.
- No telemetry, analytics, or personal data is transmitted by the application to any third-party tracking server.
- AI Subtitle API keys (Gemini, Groq, OpenRouter, OpenAI-compatible) are masked in the UI and **automatically stripped** during `.json` backup export (`export_backup_json`).
- User emails are never displayed on screen (`StremioSession::display_username()`).

## Reporting a Vulnerability

If you discover a security issue, please report it privately via GitHub Security Advisories on this repository instead of opening a public issue.
