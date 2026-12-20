# Obtainer

[Português](README.pt-BR.md)

Keeps portable Windows apps up to date from their release pages, like [Obtainium](https://obtainium.imranr.dev/) does for Android. Add a repository link; Obtainer checks for new releases, downloads the Windows build and updates the app folder in place.

> Inspired by [Obtainium](https://github.com/ImranR98/Obtainium). Obtainer is an independent project with no relation to the original Obtainium project or its authors.

<p align="center">
  <img src="docs/screenshot.png" alt="Obtainer window" width="820">
</p>

## Features

- Sources: **GitHub**, **GitLab** and **Gitea/Forgejo** (any other host, e.g. Codeberg, git.eden-emu.dev, git.ryujinx.app).
- Picks the Windows asset automatically (`.zip`, `.7z` or `.exe`; prefers x64, skips Linux/macOS/ARM, installers and debug symbols). A regex filter overrides the choice.
- Shows the **stable** release and, when newer, the **pre-release** side by side. A pre-release installs into a separate sibling folder, e.g. `PCSX2 (pre-release v2.9.243)`, so the stable install is untouched.
- Updates in place: user files (saves, configs) stay; a running app is detected and nothing is overwritten.
- Saved install folders: new apps go to `<folder>\<name>`, or pick a one-off custom folder.
- Single `.exe`, no installer, no runtime.

## Usage

1. Download `Obtainer.exe` from the latest [release](../../releases/latest) and run it.
2. **Add app**: paste a repository link (e.g. `https://github.com/PCSX2/pcsx2`), choose the folder, click **Add**.
3. **Install / Update** installs the stable release; the **Pre-release** column installs the pre-release.
4. **Edit** changes name, filter, executable, folder, or marks an app you already have as up to date.

Interface in English (default), Spanish or Portuguese (Brazil): **Settings → Language / Idioma**.

### GitHub rate limit

Without a token GitHub allows 60 requests per hour. Create a [fine-grained token](https://github.com/settings/personal-access-tokens/new) with **Public repositories (read-only)** and no permissions, then paste it in **Settings → GitHub token** (5000 requests per hour).

The app list and token are stored in `%APPDATA%\Obtainer\config.json`.

## Building

```powershell
cargo build --release
```

Local builds use the `stable-x86_64-pc-windows-gnullvm` toolchain (see `rust-toolchain.toml`), which needs [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) in `PATH`. With Visual Studio Build Tools installed, use MSVC instead: `cargo +stable-x86_64-pc-windows-msvc build --release`.

Tests: `cargo test`. Network tests against real services: `cargo test -- --ignored`.

Every push to `master` builds on GitHub Actions and publishes a new release.
