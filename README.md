# Clanky

Persoonlijke AI-assistent. Alle logica zit in Rust; functies komen erbij als losse modules. Desktop eerst, iOS later.

## Stack

- **Rust-kern** (`crates/clanky-core`): modules, events, services, instellingen, status en sprites. Geen UI- of Tauri-afhankelijkheden, zodat iOS hem later kan hergebruiken.
- **Tauri v2** (`src-tauri`): desktop-schil die de kern start en via commands en events aan de interface koppelt.
- **Dunne webfrontend** (`src`, TypeScript + Vite): tekent alleen wat Rust aanlevert.

## Starten

Vereist: Rust (stable), Node 20+ en de [Tauri-vereisten](https://v2.tauri.app/start/prerequisites/) voor je OS.

```bash
npm install
npm run app:dev     # desktop-app met hot reload
cargo test          # tests van de Rust-kern
npm run app:build   # installer bouwen
```

## Opbouw

```
crates/clanky-core/   kernel, modules en hun logica (Rust)
src-tauri/            Tauri-app: kernel opbouwen, commands en events (bridge.rs)
src/                  webfrontend: avatar tekenen, devtools
assets/sprites/       sprite-sets met manifest.json
docs/                 MODULES.md, SPRITES-MANIFEST.md, overlay/ (plan voor de status-overlay)
```

Een module toevoegen: zie [docs/MODULES.md](docs/MODULES.md).
