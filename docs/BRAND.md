# Clanky brand guidelines

Clanky is a small steampunk robot who lives on your desktop. The interface around him is modern and calm, with a steampunk wink: copper, anthracite and a couple of screw heads. It is never a full Victorian costume.

The look is called **copper glass**: warm anthracite glass with a copper rim, floating over whatever is on the desktop.

## Principles

1. **Clanky is the character, the UI is the instrument.** The sprite carries the personality. Panels stay quiet so he stands out.
2. **One wink, not a costume.** Copper rim, screw heads, a serif name. No gears on every surface, no parchment, no fake brass textures.
3. **Glass, not paint.** Panels let the desktop show through, so Clanky feels like part of the screen rather than a window on top of it.
4. **Plain words.** Clanky speaks in short, specific sentences. Buttons say what they do.
5. **Motion answers something.** Things move when Clanky wants attention or when you act. Nothing loops just to look busy.

## Colour

### Core palette

| Token | Hex | Use |
|---|---|---|
| `anthracite` | `#2E2826` | Solid panel colour; fallback when transparency is off |
| `anthracite-deep` | `#221E1C` | Input wells, title bars, sidebars (solid) |
| `copper` | `#C67B4B` | Rim, primary buttons, switches that are on, slider accent |
| `copper-light` | `#E3A27A` | Copper on dark: the name "Clanky", links, values |
| `copper-ink` | `#22140C` | Text on copper |
| `cream` | `#EFE6D2` | Primary text; your own chat replies (filled) |
| `muted` | `#C2B3A6` | Secondary text and descriptions |
| `line` | `#4A3D35` | Hairline dividers |
| `line-strong` | `#5A4A3F` | Control borders (segmented controls, switches, chips) |
| `hover` | `#463A33` | Hover and selected background |

Supporting values: copper hover `#D38A5A`, copper-light hover `#F0BC98`, placeholder text `#A89888`.

### Contrast

- `cream` and `muted` on `anthracite` pass WCAG AA for body text.
- Text on copper is always `copper-ink`, never white.
- Don't use colour alone to show a state. Switches also move their thumb; selected options also change fill.

## Glass

Every Clanky surface (chat bubble, settings window) is the same glass:

| Layer | Value |
|---|---|
| Tint | `rgba(46, 40, 37, 0.8)` for the bubble (the overlay can't blur the desktop), with a soft text shadow `0 1px 2px rgba(10, 8, 7, 0.45)` so text stays crisp. Full windows are liquid glass: the OS blur (acrylic with tint `rgba(40, 34, 31, 0.47)` on Windows, HUD vibrancy on macOS), then `rgba(40, 34, 31, 0.5)` plus a copper radial `rgba(198, 123, 75, 0.2)` at the bottom-right, and the same text shadow at 0.35 |
| Blur | `backdrop-filter: blur(18px) saturate(170%)` (22px for windows) |
| Rim | `1px solid rgba(214, 140, 96, 0.6)` |
| Top highlight | `inset 0 1px 0 rgba(255, 255, 255, 0.38)` plus a faint inner line `inset 0 0 0 1px rgba(255, 255, 255, 0.05)` (`--glass-edge`) |
| Bottom edge | `inset 0 -1px 0 rgba(255, 255, 255, 0.08)` |
| Sheen | soft white radial at the top-left (about 15%), copper radial `rgba(198, 123, 75, 0.3)` at the bottom-right |
| Shadow | `0 18px 44px rgba(8, 10, 14, 0.5)` |
| Inner well | `rgba(18, 14, 12, 0.42)` with a 1–2px inset shadow |

Rules:

- When the system asks for reduced transparency (`prefers-reduced-transparency`), drop the blur and use solid `anthracite`.
- Liquid glass: the desktop shows through as colour and soft, blurred shapes, never as readable text. Over the OS blur, keep the page tint between 0.45 and 0.6; without a blur (the bubble), keep it at 0.75 or above. Text on glass always gets the soft text shadow.
- Only one layer of glass. Don't put glass on glass.

## Typography

| Role | Typeface | Notes |
|---|---|---|
| Clanky's name, screen titles | **Young Serif** (regular) | Used sparingly. The name "Clanky" is always Young Serif in `copper-light`. |
| Everything else | **Schibsted Grotesk** (400, 500, 600, italic 400) | UI text, messages, buttons |

Scale (px): 13 small, 14 small body and buttons, 15 body and labels, 16 Clanky's messages, 19–20 Clanky's name, 24 about screen, 32 screen titles.

- Sentence case everywhere. No all-caps labels and no letter-spaced eyebrows.
- No monospace in the UI. The only exception is code shown as code.
- Use `font-variant-numeric: tabular-nums` for values that change, such as percentages.
- Line height: 1.5 for messages and descriptions, 1.15 for titles.

## Shape and spacing

- Radius follows hierarchy: windows and the bubble 16px, inner wells 11px, buttons and chips 8px, switches 6px with a 3px thumb.
- Settings are flat lists divided by `line` hairlines, not grids of cards.
- Touch and click targets are at least 44px high (close buttons, inputs). Chips and segmented options are 36px.

## The chat bubble

- Whenever Clanky says something, the bubble pops up as a **speech bubble** with only his latest reply, in full and with Markdown formatting. No header, input or history. It does not take focus.
- Hover over Clanky or the speech bubble and it grows into the **chat** (header, history, suggestions, input). Move away and it folds back to the speech bubble, unless you are typing. Clicking Clanky opens the chat and keeps it open until you close it.
- It always sits **under** Clanky and points up at him with a curved, comic-style tail. The tail is glass with a copper stroke.
- Clanky's messages are plain text on the glass, with no bubble behind them. Your replies are `cream` blocks with `anthracite` text, aligned right, with radius `8 8 2 8`.
- Clanky's messages may use Markdown (`src/markdown.ts`, also used in the project chat and Markdown artifacts). Headings in Young Serif, bold in `cream`, links and inline code in `copper-light`, list markers in `copper`, quotes with a 2px `copper` left rule. Code blocks sit in an inner well (`rgba(18, 14, 12, 0.5)`, inset shadow) with a faint copper rim `rgba(214, 140, 96, 0.22)`, radius 8, and the language in `muted` above the code. Your own replies stay plain text.
- Header: "Clanky" in Young Serif, then his current state in `muted` ("has something to say", "is thinking", "is listening"), and a close button.
- Suggested replies are outlined chips under the last message. Clicking one sends it.
- The input sits in a sunken well with a copper **Send** button. Enter sends, Esc closes.
- Two small slotted screw heads sit on the left edge of the bubble. That is the whole steampunk detail; don't add more.

## Context menus

Every surface has its own right-click menu, drawn by Clanky instead of the system or the webview (`src/contextmenu.ts`). Design board: "Context menus on every surface".

- Surface: glass `rgba(46,40,37,.78)`, blur 22px, 1px copper rim, radius 10, padding 6. Solid `#2E2826` with reduced transparency.
- Items 32px high, radius 6, Schibsted 14/500. Shortcuts right-aligned in `#A89888`. Mouse and keyboard share one highlight (`#463A33`).
- Danger items in `#F0B3A3`, always last after a separator. Disabled items in `#7D6D61` stay in place.
- At most 4 groups and 12 items, one submenu level (opens after 150 ms or with the Right key). Checkmarks only for toggles, no icons.
- Opens in 120 ms, scale .96 to 1 from the pointer (fade only with reduced motion), closes instantly, flips at the edges.
- Shift+F10 or the Menu key opens it at the focused element; arrows, Home, End, type-to-jump, Enter and Esc work; focus returns to the target.
- The top item is what a click or Enter would do. Every action is also reachable without the menu.
- Text fields keep Undo, Cut, Copy, Paste and Select all in this style, with Clanky's items below a separator.

## Motion

| Moment | Spec |
|---|---|
| Clanky wants to talk | Sprite switches to `waiting`, hops 5px (0.9s loop), and a copper "!" badge rocks ±8° |
| Bubble opens | 420ms, `cubic-bezier(.2, .9, .3, 1.25)`, scale 0.55 → 1 from the tail, fade in |
| Bubble closes | 180ms, `cubic-bezier(.4, 0, 1, 1)`, scale → 0.8, fade out |
| New message | 260ms, slides up 6px and fades in |
| Clanky is answering | Sprite switches to `thinking`; "Clanky is thinking..." in italic `muted` |
| Switches | Thumb slides in 280ms with a slight overshoot |

- The nudge lasts about 1.3s, then the bubble opens and Clanky "types" for about 0.8s.
- With `prefers-reduced-motion`, remove the hop, the overshoot and the badge rock. Use fades only.
- Nothing else animates by itself.

## Clanky (the sprite)

- Sprites are 96×96 frames at 60fps. See [SPRITES-MANIFEST.md](SPRITES-MANIFEST.md).
- Show him at native size, or scaled smoothly (75–150%). Don't use pixelated scaling and don't sharpen.
- Use the status that matches what is happening: `idle` by default, `waiting` (needs you) when he wants to talk, `thinking` while he answers.
- Don't recolour, crop, outline or put a glow behind him. Give him space: the bubble starts about 20px below his feet.

## Icons

- Thin stroke icons (about 2px at 24px), round caps, in `currentColor`.
- Only where a word would be worse, such as close and window controls. Buttons with text don't get icons.
- No emoji in the UI.

## Voice

Clanky talks like a quick-witted butler: short, specific and helpful, with an occasional dry remark that is never at your expense. Replies are one to three sentences, short enough to read in the speech bubble, unless you ask for more. With children he keeps it simple and kind.

| Do | Don't |
|---|---|
| "Your meeting starts in 10 minutes. Want me to open your notes?" | "Heads up!! Meeting time!" |
| "The build finished, but 2 tests failed. Want a summary of what broke?" | "Oops, something went wrong." |
| "Done. Third reminder about the dentist this week; I'm starting to think you're avoiding him." | "LOL you keep forgetting the dentist 😂" |
| "The server is down. I've restarted it and it's back. I'll keep an eye on it." (no joke during an outage) | "Well, that went spectacularly wrong, didn't it?" |
| Buttons: "Open notes", "Snooze 5 min", "Send" | Buttons: "OK", "Submit", "Let's go" |

All UI text is in English and in sentence case.

## Avoid

These make an interface look generated. Don't use them:

- Glowing status dots, neon accents and dot-grid backgrounds
- Monospace or all-caps labels, tracked-out eyebrows, numbered menus ("01 — General")
- Pills on everything, gradient hairlines, gradient washes as decoration
- Grids of identical rounded cards with the same soft shadow
- Meta strings joined with middle dots, or arrows appended to button text
- Emoji as icons
