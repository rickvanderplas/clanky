# Sprites

De gebruiker genereert de sprites zelf met ChatGPT en zet ze in `assets/sprites/raw/`. Claude Code snijdt en schoont ze op naar `assets/sprites/`.

## Specificatie

- Stijl: pixel-art robotje, vriendelijk, goed leesbaar op klein formaat (wordt getoond op ongeveer 64-96 px).
- Elke sheet: 1024 × 1024 px, raster van 4 × 4 cellen van 256 × 256 px.
- Eén rij per status, vier frames per rij, van links naar rechts.
- Robot gecentreerd in elke cel, voeten op dezelfde hoogte, zelfde formaat in elk frame.
- Achtergrond: effen magenta `#FF00FF` (wordt bij het opschonen transparant gemaakt). Beeldmodellen leveren zelden echte transparantie.
- Geen tekst, geen rasterlijnen, geen schaduw op de achtergrond, geen anti-aliasing.
- Beperkt palet (hooguit ongeveer 16 kleuren), donkere omlijning, zodat hij op elke game-achtergrond zichtbaar blijft.

## Indeling

| Sheet | Rij 1 | Rij 2 | Rij 3 | Rij 4 |
|---|---|---|---|---|
| `sheet-a.png` | idle (ademt, knippert) | denkt | leest | schrijft |
| `sheet-b.png` | draait commando | hulpjes bezig | heeft je nodig | klaar |
| `sheet-c.png` | fout | ruimt op | slaapt | reserve |

## Prompts voor ChatGPT

Genereer eerst één referentierobot en gebruik die als bijlage bij elke sheet, zodat het ontwerp gelijk blijft.

**Stap 1 — referentie**

> Ontwerp een pixel-art robotje als mascotte: klein, vriendelijk, compact lijf, groot hoofd met een schermpje als gezicht, een antenne. Vooraanzicht, staand, hele figuur in beeld. Echte pixel-art met harde pixels, geen anti-aliasing, hooguit 16 kleuren, donkere omlijning. Effen magenta achtergrond (#FF00FF), geen schaduw, geen tekst. Vierkant beeld.

**Stap 2 — per sheet** (referentie als bijlage meesturen)

> Maak een sprite sheet van precies dit robotje. Beeld van 1024×1024, verdeeld in een raster van 4 kolommen en 4 rijen met gelijke cellen. Elke rij is één animatie van 4 frames, van links naar rechts. De robot staat in elke cel gecentreerd, even groot, met de voeten op dezelfde hoogte. Zelfde ontwerp, kleuren en omlijning als de referentie. Echte pixel-art, harde pixels, geen anti-aliasing. Effen magenta achtergrond (#FF00FF), geen rasterlijnen, geen tekst, geen schaduw.
>
> Rij 1: …
> Rij 2: …
> Rij 3: …
> Rij 4: …

Rijbeschrijvingen:

- **idle** — staat stil, ademt licht, knippert in frame 3.
- **denkt** — hand aan de kin, antenne gloeit, een denkwolkje met tandwieltje dat per frame draait.
- **leest** — houdt een boekje of tablet vast en slaat een bladzijde om.
- **schrijft** — typt op een klein toetsenbordje, handen wisselen per frame.
- **draait commando** — draait met een moersleutel aan een bout, vonkjes in frame 2 en 4.
- **hulpjes bezig** — twee mini-robotjes cirkelen om hem heen.
- **heeft je nodig** — zwaait met één arm hoog, uitroepteken boven het hoofd, gezichtsschermpje licht op.
- **klaar** — springt met beide armen omhoog, vinkje op het gezichtsschermpje.
- **fout** — schrikt, antenne krom, kruisjes als ogen, schudt heen en weer.
- **ruimt op** — veegt met een bezempje.
- **slaapt** — ogen dicht, hoofd iets gezakt, een "z" die per frame hoger zweeft.
- **reserve** — neutraal staand, vier keer hetzelfde frame.

## Opschonen (fase 6)

1. Sheet in 16 cellen snijden.
2. Magenta vervangen door transparant, inclusief randpixels die naar magenta neigen.
3. Terugschalen naar het echte pixelraster (nearest neighbour) en het palet terugbrengen.
4. Frames op elkaar uitlijnen op de voeten.
5. Controleren op verspringen en flikkeren; afwijkende frames weglaten of dupliceren.

## Terugvaloptie

Blijven de frames onderling te veel verschillen, dan één pose per status gebruiken en de beweging in code doen: stuiteren, knipperen, schudden, pulseren en losse effecten (uitroepteken, vinkje, "z").
