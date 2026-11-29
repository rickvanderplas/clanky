# Abonnementslimieten

De overlay toont de limieten van het Claude-abonnement: het 5-uursvenster en de weeklimiet. Geen tokens en geen kosten.

## Weergave

- Een dun balkje onder de robot voor het 5-uursvenster.
- Een tweede, nog dunner balkje voor de weeklimiet.
- Kleur: neutraal tot 70%, waarschuwend tot 90%, alarmerend daarboven.
- Geen cijfers in beeld. Bij hover of sneltoets: beide percentages en de resettijd.
- Is er geen actuele meting, dan wordt het balkje grijs in plaats van een oude waarde te tonen.

## Bronnen

De bron is nog niet gekozen; dat gebeurt in fase 0. De opties, in volgorde van voorkeur:

### A. Statusline-invoer van Claude Code

*Te verifiëren: of de statusline-invoer velden voor de limieten bevat (percentage gebruikt en resettijd voor het 5-uurs- en het weekvenster), en vanaf welke versie.*

- Voordeel: officieel aangeleverd door Claude Code, geen inloggegevens nodig.
- Nadeel: de statusline bestaat alleen in de CLI. Werkt de gebruiker in de desktop-app, dan komt er via deze weg niets binnen.
- Uitwerking: een statusline-commando dat de limietvelden doorstuurt naar de listener en verder niets verandert aan een bestaande statusline.

### B. Lokale bron van de desktop-app

*Te verifiëren: of de desktop-app of Claude Code de limieten ergens lokaal beschikbaar maakt (hook-invoer, een bestand, een commando).*

- Alleen gebruiken als het een bedoelde, stabiele bron is; geen interne cache-bestanden uitlezen.

### C. Usage-endpoint met het inlogtoken

- Het endpoint waar `/usage` zelf uit put. Ongedocumenteerd, kan zonder aankondiging veranderen, en vereist het lezen van het inlogtoken van Claude Code.
- **Alleen met uitdrukkelijk akkoord van de gebruiker.** Zonder akkoord wordt deze optie niet gebouwd en niet uitgeprobeerd.
- Als het gebeurt: token alleen in het geheugen, nooit loggen of wegschrijven, verzoeken alleen naar het officiële domein, rustig pollen (orde van minuten).

### D. Geen betrouwbare bron

- Dan toont de overlay geen limietbalk en zegt dat eerlijk in het tray-menu, in plaats van een schatting te presenteren als meting.

## Beslissing

Leg na fase 0 aan de gebruiker voor wat A en B opleveren. Werkt geen van beide in de omgeving van de gebruiker, vraag dan of optie C gewenst is.

| | |
|---|---|
| Gekozen bron | *nog in te vullen* |
| Datum | *nog in te vullen* |
| Reden | *nog in te vullen* |
