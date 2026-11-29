# Plan

Acht fasen, op volgorde. Elke fase heeft een "klaar als"-regel.

## Vastgelegde keuzes

| Onderwerp | Keuze |
|---|---|
| Platform | Windows 11 |
| Stack | Tauri v2, TypeScript-frontend |
| Avatar | Pixel-art robotje; sprites levert de gebruiker aan (gegenereerd met ChatGPT) |
| Usage | Abonnementslimieten (5-uurs- en weeklimiet), niet tokens of kosten |
| Geluid | Aan, simpele notificatie-pings |
| Games | Borderless/windowed; exclusive fullscreen wordt niet ondersteund |

## Fase 0 — Uitzoeken

- [ ] Toolchain controleren: Rust, Node, WebView2.
- [ ] Hooks: actuele lijst van events en de velden in de hook-invoer nalopen in de Claude Code-documentatie.
- [ ] Hooks: bevestigen dat ze ook vuren voor sessies in de desktop-app, niet alleen in de CLI.
- [ ] Usage: vaststellen welke bron voor de abonnementslimieten bruikbaar is (zie `USAGE.md`) en de keuze aan de gebruiker voorleggen.

**Klaar als:** de *Te verifiëren*-punten in `STATUSSEN.md` en `USAGE.md` zijn bijgewerkt met wat er werkelijk geldt, en de usage-bron is gekozen.

## Fase 1 — Overlay-venster

- [ ] Tauri-project opzetten.
- [ ] Venster: transparant, randloos, always-on-top, klik-door, geen taakbalk, geen focus.
- [ ] Placeholder-robot (een paar gekleurde pixels volstaat) die zichtbaar ademt.
- [ ] Positie onthouden; standaard rechtsonder op het primaire scherm.

**Klaar als:** de placeholder zichtbaar blijft boven een game in borderless-modus, klikken erdoorheen gaan en de game focus houdt.

## Fase 2 — Listener en statuslogica

- [ ] HTTP-listener op `127.0.0.1` met een vaste, instelbare poort.
- [ ] Statusmachine volgens `STATUSSEN.md`, inclusief prioriteit bij meerdere sessies en time-outs terug naar idle.
- [ ] Testscript dat nepgebeurtenissen stuurt en alle statussen doorloopt.

**Klaar als:** het testscript elke status zichtbaar maakt op de placeholder, in de juiste volgorde en met de juiste prioriteit.

## Fase 3 — Hooks aansluiten

- [ ] Hook-commando dat de gebeurtenis doorstuurt: korte timeout, stil falen, altijd exitcode 0.
- [ ] Installatiestap die de hooks samenvoegt in `~/.claude/settings.json` (back-up, akkoord vragen, niets overschrijven).
- [ ] Verwijderstap die precies de eigen hooks weer weghaalt.

**Klaar als:** een echte Claude Code-sessie de overlay live aanstuurt, en Claude Code normaal blijft werken als de overlay uit staat.

## Fase 4 — Abonnementslimieten

- [ ] Gekozen bron uit fase 0 implementeren.
- [ ] Balkje onder de robot volgens `USAGE.md`.
- [ ] Details (percentages, resettijd) bij hover of sneltoets.

**Klaar als:** het balkje overeenkomt met wat `/usage` in Claude Code laat zien en vanzelf bijwerkt.

## Fase 5 — Geluid

- [ ] Drie pings genereren volgens `STATUSSEN.md`.
- [ ] Volume en mute; geen herhaalde pings bij snel opeenvolgende gebeurtenissen.

**Klaar als:** elke ping op het juiste moment klinkt en mute alles stil maakt.

## Fase 6 — Sprites

- [ ] Aangeleverde sheets inlezen, snijden en opschonen volgens `SPRITES.md`.
- [ ] Animatie per status koppelen; placeholder vervangen.
- [ ] Terugvaloptie: losse poses met beweging in code, als de frames onderling te veel verschillen.

**Klaar als:** elke status een eigen, herkenbare animatie heeft zonder flikkerende of verspringende frames.

## Fase 7 — Afwerking

- [ ] Tray-icoon: positie, grootte, volume, mute, afsluiten.
- [ ] Verslepen met een sneltoets ingedrukt.
- [ ] Opstarten met Windows (optie, standaard uit).
- [ ] Installer of losse exe.

**Klaar als:** de app na een herstart van Windows zonder handwerk weer werkt met de bewaarde instellingen.

## Later, misschien

- Meerdere schermen kiezen.
- Automatisch dimmen tijdens rustige momenten.
- Extra skins.
