<p align="center">
  <img src="docs/assets/clanky-hero.png" width="124" height="124" alt="Clanky, a small robot in a top hat, idling">
</p>

<h1 align="center">Clanky</h1>

<p align="center">
  A personal AI assistant that lives on your desktop.<br>
  Rust underneath, a little brass on top.
</p>

<p align="center">
  <a href="#getting-started">Getting started</a>&emsp;
  <a href="#how-it-is-built">How it is built</a>&emsp;
  <a href="docs/MODULES.md">Modules</a>&emsp;
  <a href="docs/SPRITES-MANIFEST.md">Sprites</a>
</p>

---

Clanky sits in the corner of your screen and shows what your assistant is doing: thinking, working, waiting on you, done. Every capability is a separate module, so new features are added without touching the rest. Desktop comes first; an iOS app will reuse the same core.

## How it is built

| Layer | Where | Role |
|---|---|---|
| Core | `crates/clanky-core` | Kernel, modules, events, services, settings, status and sprites. Pure Rust, no UI or Tauri dependencies. |
| Shell | `src-tauri` | Tauri v2 app. Starts the core and bridges it to the UI through commands and events. |
| Face | `src` | Thin TypeScript + Vite frontend. Draws what the core tells it to, nothing more. |

All logic stays in Rust. The frontend is a renderer, which keeps the core portable to iOS later.

## Getting started

Requires Rust (stable), Node 20+ and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.

```bash
npm install
npm run app:dev     # desktop app with hot reload
cargo test          # Rust core tests
npm run app:build   # build an installer
```

## Clanky's moods

Each status the core reports maps to a hand-drawn animation: 96 × 96 pixels, 60 fps.

| Status | Animation |
|---|---|
| `idle` | Idle, blinking and breathing |
| `thinking` | Thinking |
| `reading`, `writing`, `running`, `subagents`, `compacting` | Working |
| `needs_you` | Waiting for you |
| `done` | Success, plays once |
| `error` | Error, plays once |

Sprites and their manifest live in [`assets/sprites/clanky`](assets/sprites/clanky). The format is described in [docs/SPRITES-MANIFEST.md](docs/SPRITES-MANIFEST.md).

## CI and releases

Until 1.0.0 every build is a **dev build**, versioned by commit: the app shows `0.1.0-dev+<commit>`.

- **CI** (`.github/workflows/ci.yml`) runs on every push to `main` and every pull request: `cargo fmt`, Clippy (warnings are errors), tests, and installers for Linux, Windows and macOS.
- **Dev builds**: open the run under [Actions](../../actions/workflows/ci.yml) and download an artifact named `clanky-dev-<commit>-<os>`. Windows has a setup `.exe` and an `.msi`, macOS a `.dmg` (unsigned: right-click, Open), Linux an `.AppImage` and a `.deb`. Artifacts are kept for 30 days.
- **Release** (`.github/workflows/release.yml`) is not in use yet. From 1.0.0 on, pushing a tag such as `v1.0.0` (matching `version` in `src-tauri/tauri.conf.json`) builds installers for all three platforms into a draft GitHub Release to review and publish.

### Code signing (optional)

Release builds are unsigned until these repository secrets are set. macOS then signs, and notarizes when the Apple ID secrets are present too:

| Secret | Contents |
| --- | --- |
| `APPLE_CERTIFICATE` | Developer ID Application certificate, exported as `.p12` and base64-encoded |
| `APPLE_CERTIFICATE_PASSWORD` | Password of that `.p12` |
| `APPLE_SIGNING_IDENTITY` | e.g. `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID` | Apple ID email used for notarization |
| `APPLE_PASSWORD` | App-specific password for that Apple ID |
| `APPLE_TEAM_ID` | Apple Developer team ID |

Windows installers are unsigned for now, so SmartScreen shows a warning on first run.

## Project layout

```
crates/clanky-core/   kernel, modules and their logic (Rust)
src-tauri/            Tauri app: builds the kernel, commands and events (bridge.rs)
src/                  web frontend: draws the avatar, dev controls
assets/sprites/       sprite sets with manifest.json
tools/sprites/        scripts that build the sprites and the README image
docs/                 module guide, sprite manifest, overlay plan, server guide
deploy/               Docker Compose and systemd files for clanky-server
```

## Adding a module

Write a Rust type that implements `Module`, register it in `build_kernel` and, if the UI needs it, expose a command in the bridge. The full walkthrough is in [docs/MODULES.md](docs/MODULES.md).

## Documentation

- [Modules](docs/MODULES.md): how features plug into the kernel
- [Sprite manifest](docs/SPRITES-MANIFEST.md): animation format the app loads
- [Brand](docs/BRAND.md): colors, type and tone for anything Clanky shows
- [Running the server](docs/SERVER.md): the sync hub behind a Cloudflare Tunnel, with Docker or systemd
- [Status overlay](docs/overlay/PLAN.md): plan, principles and statuses for the desktop overlay

## License

The code is licensed under the [GNU Affero General Public License v3.0](LICENSE).

The Clanky name, character, sprites, icons, other artwork and brand guidelines are not covered by that license: all rights reserved. See [LICENSE-ASSETS.md](LICENSE-ASSETS.md).
