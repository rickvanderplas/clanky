# Modules

Alles wat Clanky kan, zit in een Rust-module. De kernel (`clanky-core`) start modules in volgorde van afhankelijkheden, geeft ze gedeelde diensten en ruimt ze op. Modules verwijzen niet naar elkaar; ze praten via **services** (vragen en opdrachten) en **events** (meldingen).

## Een module toevoegen

1. Schrijf de module in `crates/clanky-core/src/<naam>.rs` (of in een eigen crate onder `crates/`):

   ```rust
   use clanky_core::{Context, Module, ModuleError};
   use clanky_core::status::{StatusChanged, StatusService};
   use std::sync::Arc;

   pub struct WeatherService { /* ... */ }

   pub struct WeatherModule;

   impl Module for WeatherModule {
       fn id(&self) -> &'static str { "weather" }          // kebab-case; ook naam van het instellingenbestand
       fn name(&self) -> &'static str { "Weer" }
       fn depends_on(&self) -> &'static [&'static str] { &["status"] }
       fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
           let _status = ctx.require::<StatusService>()?;
           ctx.events.subscribe::<StatusChanged>(|e| { /* ... */ });
           let city: String = ctx.settings.get("city", "Amsterdam".to_string());
           ctx.provide(Arc::new(WeatherService { /* ... */ }))
       }
   }
   ```

2. Registreer hem in `build_kernel` in `src-tauri/src/lib.rs`. Volgorde maakt niet uit.
3. Moet de interface erbij? Voeg commands toe in `src-tauri/src/bridge.rs` (en in `generate_handler!`), en de bijbehorende functie in `src/bridge.ts`.

## Wat een module krijgt (`Context`)

| Veld | Waarvoor |
|---|---|
| `events` | `subscribe::<E>()` en `publish(e)`; elk type kan een event zijn. |
| `services` / `provide` / `require` | Diensten aanbieden en gebruiken, op type. |
| `settings` | Eigen instellingen (`get`, `set`), opgeslagen als `<config>/settings/<id>.json`. |

## Foutafhandeling

- Faalt `setup` (of panict hij), dan worden alleen die module en de modules die ervan afhangen overgeslagen. De rest draait door.
- Een panic in een event-handler stopt andere handlers niet.
- `Kernel::list()` (in de UI: command `modules_list`) toont per module `running`, `failed`, `skipped` of `stopped`, met reden.

## Huidige modules

| Module | Doet |
|---|---|
| `status` | Houdt de status bij (`idle`, `thinking`, `needs_you`, ...; zie `overlay/STATUSSEN.md`). `done` en `error` vallen na 3 s terug. Service `StatusService`, event `StatusChanged`. |
| `avatar` | Kiest per status de animatie uit het sprite-manifest. Service `AvatarService`; de UI krijgt een `AvatarView` via event `avatar:view`. |
