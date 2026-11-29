# Statussen, hooks en geluid

## Statussen

Hoger in de tabel wint als meerdere sessies tegelijk iets anders doen.

| # | Status | Label | Animatie | Ping |
|---|---|---|---|---|
| 1 | `needs_you` | "Heeft je nodig" | zwaait, pulseert | opvallend, twee tonen omhoog |
| 2 | `error` | "Oeps" | schrikt, schudt | laag, één toon |
| 3 | `done` | "Klaar" | korte viering | zacht, één toon |
| 4 | `subagents` | "Hulpjes bezig" | mini-robotjes eromheen | — |
| 5 | `running` | "Draait commando" | sleutelt | — |
| 6 | `writing` | "Schrijft" | typt | — |
| 7 | `reading` | "Leest" | bladert, kijkt rond | — |
| 8 | `thinking` | "Denkt" | denkwolkje, tandwieltjes | — |
| 9 | `compacting` | "Ruimt op" | veegt | — |
| 10 | `idle` | geen | ademt, knippert af en toe | — |

`done` en `error` zijn kortstondig: na een paar seconden terug naar de onderliggende status. `needs_you` blijft staan tot de sessie weer verdergaat.

## Van hook naar status

*Te verifiëren in fase 0: exacte namen van de events en van de velden in de hook-invoer.*

| Hook-event | Voorwaarde | Status |
|---|---|---|
| `SessionStart` | — | `idle` (sessie registreren) |
| `UserPromptSubmit` | — | `thinking` |
| `PreToolUse` | tool is Read, Grep, Glob, WebFetch, WebSearch | `reading` |
| `PreToolUse` | tool is Edit, Write, NotebookEdit | `writing` |
| `PreToolUse` | tool is Bash, PowerShell | `running` |
| `PreToolUse` | tool is Agent/Task | `subagents` |
| `PreToolUse` | overige tools (o.a. MCP) | `running` |
| `PostToolUse` | — | `thinking` |
| tool mislukt | — | `error`, daarna `thinking` |
| `Notification` | toestemming of invoer gevraagd | `needs_you` |
| `SubagentStop` | laatste subagent klaar | `thinking` |
| `PreCompact` | — | `compacting` |
| `Stop` | — | `done`, daarna `idle` |
| `SessionEnd` | — | sessie verwijderen |

De listener gebruikt uit de hook-invoer alleen: het event, de sessie-id en de toolnaam. Geen prompts, paden, commando's of bestandsinhoud.

## Meerdere sessies

- Per sessie-id wordt een eigen status bijgehouden.
- De robot toont de status met de hoogste prioriteit.
- Bij meer dan één actieve sessie staat er een klein tellertje naast de robot.
- Een sessie die lang niets meldt, vervalt vanzelf naar `idle` en wordt daarna opgeruimd (vangnet voor een gemiste `Stop` of `SessionEnd`).

## Hook-commando

- Stuurt de hook-invoer door naar `http://127.0.0.1:<poort>/event`.
- Timeout van hooguit ongeveer een seconde.
- Faalt stil en eindigt altijd met exitcode 0.
- Schrijft niets naar stdout, zodat het de sessie niet beïnvloedt.

*Te verifiëren in fase 0: of Claude Code een ingebouwd HTTP-hooktype heeft; anders een klein doorstuurscript.*

## Geluid

- Gegenereerd met Web Audio: korte sinus- of driehoekstonen met een snelle fade-out, elk korter dan een halve seconde.
- Dezelfde ping klinkt niet vaker dan eens per paar seconden.
- `needs_you` herhaalt één keer na een instelbare tijd als er niet gereageerd is (standaard aan, uit te zetten).
- Volume en mute via het tray-menu.
