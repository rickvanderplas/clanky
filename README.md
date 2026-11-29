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
