# Overlay — principes en harde regels

De overlay-module van Clanky (startpakket, oorspronkelijk "Clanker"): een een pixel-art robotje boven alle vensters toont (ook boven games in borderless/windowed) met de live status van Claude Code, de abonnementslimieten en korte notificatie-pings.

## Lees eerst

- `PLAN.md` — fasen, volgorde en wat "klaar" per fase betekent.
- `STATUSSEN.md` — statussen, hook-mapping, prioriteit en geluiden.
- `USAGE.md` — hoe de abonnementslimieten worden opgehaald en getoond.
- `SPRITES.md` — sprite-specificatie en waar de aangeleverde sheets komen.

Werk de fasen in `PLAN.md` op volgorde af. Fase 1 en 2 bouwen voort op de bestaande modules `status` en `avatar` (zie `../MODULES.md`). Vink een fase pas af als de "klaar als"-regel aantoonbaar gehaald is, en houd de vinkjes in dat bestand bij.

## Productprincipes

- **Geen lappen tekst.** De overlay toont een animatie en hooguit een label van 2-3 woorden. Details alleen op verzoek (hover of sneltoets).
- **Nooit in de weg.** Het venster laat klikken door, pakt nooit focus en verschijnt niet in de taakbalk of Alt-Tab.
- **Licht.** De app draait naast een game: geen merkbaar CPU-/GPU-gebruik in rust, animaties op lage framerate (pixel-art heeft niet meer dan ~8-12 fps nodig).
- **"Heeft jou nodig" is de belangrijkste status.** Die moet altijd opvallen, in beeld en in geluid.

## Techniek

- **Tauri v2** (Rust-backend, webview-frontend). Frontend in TypeScript zonder zwaar framework; canvas of CSS voor de sprites.
- Venster: transparant, zonder rand, always-on-top, klik-door, skip-taskbar.
- Claude Code **hooks** sturen gebeurtenissen naar een listener op `127.0.0.1` (alleen loopback, nooit op een extern interface).
- Geluid wordt in de app gegenereerd (Web Audio); geen audiobestanden.
- Instellingen in een eigen configbestand in de app-datamap van de gebruiker.

## Harde regels

- **Geen injectie in games** en geen exclusive-fullscreen-trucs. Anti-cheat ziet dat als cheat. Borderless/windowed is de ondersteunde modus.
- **Hooks mogen Claude Code nooit ophouden of laten falen.** Het hook-commando heeft een korte timeout, faalt stil en eindigt altijd met exitcode 0, ook als de overlay niet draait.
- **`~/.claude/settings.json` is van de gebruiker.** Voeg hooks samen met wat er al staat, overschrijf niets, maak eerst een back-up en vraag om akkoord voordat je het bestand wijzigt. Lever ook een manier om de hooks weer te verwijderen.
- **Inloggegevens niet aanraken.** Lees geen tokens of credential-bestanden van Claude Code en roep geen ongedocumenteerde endpoints aan zonder uitdrukkelijk akkoord van de gebruiker. Zie `USAGE.md`.
- **Geen inhoud van sessies tonen of loggen.** De overlay gebruikt alleen het soort gebeurtenis en de toolnaam, nooit prompts, bestandsinhoud of commando's.
- **Verifieer aannames over Claude Code** (hook-namen, velden in de hook-invoer, statusline-velden) tegen de actuele documentatie voordat je erop bouwt. Punten die nog niet geverifieerd zijn, staan in de docs gemarkeerd met *Te verifiëren*.

## Werkwijze

- Kleine, werkende stappen: elke fase levert iets op dat de gebruiker op het scherm kan zien of horen.
- Test statuslogica met nepgebeurtenissen voordat de echte hooks worden aangesloten.
- Meld eerlijk wat niet getest is (bijvoorbeeld: "niet boven een echte game geprobeerd").
- Taal van de app en de documentatie: Nederlands. Code en identifiers: Engels.
