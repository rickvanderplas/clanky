# Clanky

Persoonlijke, crossplatform AI-assistent. Functies komen erbij als losse modules.

## Stack

- **Tauri v2** (Rust) voor het venster en systeemtoegang: klein, snel, werkt op Windows, macOS en Linux, later ook mobiel.
- **TypeScript + Vite** voor de interface, zonder UI-framework.
- **Vitest** voor tests.

## Starten

Vereist: Node 20+, Rust (stable) en de [Tauri-vereisten](https://v2.tauri.app/start/prerequisites/) voor je OS.

```bash
npm install
npm run app:dev     # desktop-app met hot reload
npm run dev         # alleen de interface in de browser (http://localhost:1420)
npm test            # tests
npm run app:build   # installer bouwen
```

## Opbouw

```
src/core/        kernel, events, services, instellingen, assets, platform
src/modules/     één map per functie (status, avatar, devtools, ...)
src-tauri/       Rust-kant; per module een Tauri-plugin in src/modules/
assets/          statische bestanden, o.a. sprites/<set>/manifest.json
docs/            MODULES.md, SPRITES-MANIFEST.md, overlay/ (plan voor de status-overlay)
```

Een module toevoegen: zie [docs/MODULES.md](docs/MODULES.md).
