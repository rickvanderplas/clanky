# Modules

Alles wat Clanky kan, zit in een module. De kernel (`src/core/`) start modules, geeft ze gedeelde diensten en ruimt ze op. Modules importeren elkaar niet; ze praten via **services** en **events**.

## Een module toevoegen (frontend)

1. Maak `src/modules/<id>/index.ts`:

   ```ts
   import { defineModule } from "../../core";

   export default defineModule({
     id: "weather",               // kebab-case, uniek; ook de naam van het instellingenbestand
     name: "Weer",
     dependsOn: ["status"],       // optioneel: start pas na deze modules
     async setup(ctx) {
       const status = ctx.services.get("status");
       const off = ctx.events.on("status:changed", ({ status }) => { /* ... */ });
       ctx.onDispose(off);         // alles wat je opent, ruim je hier op
     },
   });
   ```

2. Zet hem in de lijst in `src/modules/index.ts`. Volgorde maakt niet uit.

## Wat een module krijgt (`ctx`)

| Veld | Waarvoor |
|---|---|
| `events` | Getypeerde event-bus: `on`, `once`, `emit`. |
| `services` | `provide` om iets aan te bieden, `get`/`tryGet` om iets te gebruiken. |
| `settings` | Eigen instellingen (`get`, `set`, `onChange`), opgeslagen als `<config>/settings/<id>.json`. |
| `assets` | Sprite-sets registreren en laden. |
| `platform` | `kind` (`tauri`/`web`/`memory`) en `invoke` voor Rust-commands. |
| `ui` | `mount("stage" \| "panel", element)` om DOM te tonen. |
| `log` | Logger met de module-id als prefix. |
| `onDispose` | Opruimactie bij stoppen. |

## Events en services typeren

Breid de centrale interfaces uit in je module, dan zijn `emit`, `on` en `get` overal getypeerd:

```ts
declare module "../../core/events" {
  interface ClankyEvents { "weather:updated": { tempC: number } }
}
declare module "../../core/services" {
  interface ClankyServices { weather: WeatherService }
}
```

## Foutafhandeling

- Faalt `setup`, dan wordt alleen die module (en wat ervan afhangt) overgeslagen. De rest draait door.
- Een fout in een event-handler stopt andere handlers niet.
- `kernel.list()` toont per module `running`, `failed`, `skipped` of `stopped`, met reden.

## Rust-kant (optioneel)

Heeft een module systeemtoegang nodig (bestanden, netwerk-listener, tray, ...), dan krijgt hij een Tauri-plugin:

1. `src-tauri/src/modules/<naam>.rs` met `pub fn init<R: Runtime>() -> TauriPlugin<R>` en zijn commands.
2. Toevoegen in `register` in `src-tauri/src/modules/mod.rs`.
3. Commands aanmelden in `src-tauri/build.rs` (`InlinedPlugin`) en `"<naam>:default"` toevoegen in `src-tauri/capabilities/default.json`.
4. Aanroepen vanuit de frontend met `ctx.platform.invoke("plugin:<naam>|<command>", { ... })`.

De plugin `clanky-core` levert nu `app_info`, `settings_load` en `settings_save`.

## Huidige modules

| Module | Doet |
|---|---|
| `status` | Houdt de status bij (`idle`, `thinking`, `needs_you`, ...; zie `overlay/STATUSSEN.md`). Service `status`, event `status:changed`. |
| `avatar` | Toont Clanky als sprite en volgt de status. Valt terug op een placeholder zolang er geen sprites zijn. |
| `devtools` | Alleen in development: knoppen om elke status te testen. |
