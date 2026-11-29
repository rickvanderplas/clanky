# Clanky

Personal AI assistant. All logic lives in Rust; features are added as separate modules. Desktop first, iOS later.

## Stack

- **Rust core** (`crates/clanky-core`): modules, events, services, settings, status and sprites. No UI or Tauri dependencies, so an iOS app can reuse it later.
- **Tauri v2** (`src-tauri`): desktop shell that starts the core and connects it to the UI through commands and events.
- **Thin web frontend** (`src`, TypeScript + Vite): only draws what Rust provides.

## Getting started

Requires Rust (stable), Node 20+ and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.

```bash
npm install
npm run app:dev     # desktop app with hot reload
cargo test          # Rust core tests
npm run app:build   # build an installer
```

## CI and releases

- **CI** (`.github/workflows/ci.yml`) runs on every push to `main` and every pull request: `cargo fmt`, Clippy (warnings are errors), tests and an app build on Linux, Windows and macOS.
- **Release** (`.github/workflows/release.yml`) builds installers for all three platforms and attaches them to a draft GitHub Release. To ship a version:
  1. Bump `version` in `src-tauri/tauri.conf.json` (the tag must match it).
  2. Push a tag: `git tag v0.1.0 && git push origin v0.1.0`.
  3. Review the draft release on GitHub and publish it.

  Outputs: `.dmg` (universal, Apple Silicon and Intel), `.msi` and `.exe` (Windows), `.AppImage`, `.deb` and `.rpm` (Linux). Running the workflow by hand builds the same installers as workflow artifacts without a release.

### Code signing (optional)

Builds are unsigned until these repository secrets are set. macOS then signs, and notarizes when the Apple ID secrets are present too:

| Secret | Contents |
| --- | --- |
| `APPLE_CERTIFICATE` | Developer ID Application certificate, exported as `.p12` and base64-encoded |
| `APPLE_CERTIFICATE_PASSWORD` | Password of that `.p12` |
| `APPLE_SIGNING_IDENTITY` | e.g. `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID` | Apple ID email used for notarization |
| `APPLE_PASSWORD` | App-specific password for that Apple ID |
| `APPLE_TEAM_ID` | Apple Developer team ID |

Windows installers are unsigned for now, so SmartScreen shows a warning on first run.

## Layout

```
crates/clanky-core/   kernel, modules and their logic (Rust)
src-tauri/            Tauri app: builds the kernel, commands and events (bridge.rs)
src/                  web frontend: draws the avatar, dev controls
assets/sprites/       sprite sets with manifest.json
tools/sprites/        scripts that build the sprites
docs/                 MODULES.md, SPRITES-MANIFEST.md, overlay/ (plan for the status overlay)
```

Adding a module: see [docs/MODULES.md](docs/MODULES.md).
