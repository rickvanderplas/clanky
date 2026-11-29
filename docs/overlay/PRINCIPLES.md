# Overlay: principles and hard rules

The overlay module of Clanky (from the starter pack, originally called "Clanker"): a pixel-art robot shown above all windows (including games in borderless/windowed mode) with the live status of Claude Code, the subscription limits and short notification pings.

## Read first

- `PLAN.md`: phases, order and what "done" means per phase.
- `STATUSES.md`: statuses, hook mapping, priority and sounds.
- `USAGE.md`: how subscription limits are fetched and shown.
- `SPRITES.md`: sprite specification and where the supplied sheets go.

Work through the phases in `PLAN.md` in order. Phases 1 and 2 build on the existing `status` and `avatar` modules (see `../MODULES.md`). Only tick off a phase once its "done when" line is demonstrably met, and keep the checkboxes in that file up to date.

## Product principles

- **No walls of text.** The overlay shows an animation and at most a 2-3 word label. Details only on request (hover or hotkey).
- **Never in the way.** The window is click-through, never takes focus and does not appear in the taskbar or Alt-Tab.
- **Lightweight.** The app runs next to a game: no noticeable CPU/GPU use at rest, animations at a low frame rate.
- **"Needs you" is the most important status.** It must always stand out, visually and audibly.

## Technology

- **Tauri v2** with all logic in Rust (`clanky-core`); the thin web frontend only draws.
- Window: transparent, borderless, always-on-top, click-through, skip-taskbar.
- Claude Code **hooks** send events to a listener on `127.0.0.1` (loopback only, never on an external interface).
- Sound is generated in the app; no audio files.
- Settings in the app's own config files in the user's app data directory.

## Hard rules

- **No injection into games** and no exclusive-fullscreen tricks. Anti-cheat treats that as cheating. Borderless/windowed is the supported mode.
- **Hooks must never stall or break Claude Code.** The hook command has a short timeout, fails silently and always exits with code 0, even when the overlay is not running.
- **`~/.claude/settings.json` belongs to the user.** Merge hooks with what is already there, overwrite nothing, make a backup first and ask for consent before changing the file. Also provide a way to remove the hooks again.
- **Do not touch credentials.** Do not read Claude Code tokens or credential files and do not call undocumented endpoints without the user's explicit consent. See `USAGE.md`.
- **Never show or log session content.** The overlay only uses the event type and the tool name, never prompts, file contents or commands.
- **Verify assumptions about Claude Code** (hook names, hook input fields, statusline fields) against the current documentation before building on them. Unverified points are marked *To verify* in the docs.

## Way of working

- Small, working steps: every phase delivers something the user can see or hear on screen.
- Test the status logic with fake events before connecting the real hooks.
- Report honestly what has not been tested (for example: "not tried on top of a real game").
- Everything is in English: app UI, code, comments and documentation.
