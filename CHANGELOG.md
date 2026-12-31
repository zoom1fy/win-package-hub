# Changelog

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2027-01-01

### Features

- Rust workspace with a UI-agnostic domain core (`wingui-core`) and runtime (`wingui-runtime`): job queue, batches, cancellation, retry, event bus with `seq`/`revision`, SQLite history, settings, query caches with invalidation, file logs and retention.
- Winget integration through the COM API (`Microsoft.Management.Deployment`): catalog search, package details, installed packages, available upgrades, install/uninstall/upgrade with progress and cancellation, CLI fallback for pin/export.
- Tauri 2 desktop shell with typed IPC commands and generated TypeScript bindings; React/TypeScript UI with Discover, Installed, Updates, Activity/history/log viewer, Sources and Settings.
- Read-only sources list and Discover source filter (search only `winget`/`msstore` or all sources).
- Elevation helper (`wingui-helper.exe`): restricted named pipe, SID verification, machine-scope install/uninstall/upgrade routed through the helper with UAC on demand, helper state UI, admin retry and `helper_lost` recovery.
- Real-data UX: ARP/MSIX records, unknown versions, source badges, Russian job titles, action-aware phase labels, completion toasts, package-agreement retry, completion notifications, tray icon with close-to-tray, single instance, exit confirmation for active jobs.
- Diagnostics: rolling app logs, panic hook, retention pruning, diagnostics export via native save dialog, front-end error reporting.
- CI and release automation: GitHub Actions for frontend/Rust checks and Windows build, automatic release PRs from Conventional Commits, automatic version tags after green CI on `main`, and Windows release artifacts (portable zip with `wingui.exe`, `wingui-helper.exe`, `Microsoft.Management.Deployment.winmd` and checksums).

### Known limitations

- Real UAC / machine-scope install flow requires manual verification on a packaged build.
- NSIS installer and code signing are not configured yet; release artifacts are unsigned portable archives.
- Source management is read-only (add/remove/refresh and source agreements are planned); pin/export UI, import flow, updater and full English localization are not implemented yet.
