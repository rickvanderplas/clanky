# Plan

Eight phases, in order. Each phase has a "done when" line.

## Decisions

| Topic | Choice |
|---|---|
| Platform | Windows first (desktop), iOS later |
| Stack | Tauri v2, logic in Rust, thin web frontend |
| Avatar | Pixel-art robot; sprites in `assets/sprites/clanky/` |
| Usage | Subscription limits (5-hour and weekly limit), not tokens or cost |
| Sound | On, simple notification pings |
| Games | Borderless/windowed; exclusive fullscreen is not supported |

## Phase 0: Research

- [ ] Check the toolchain: Rust, Node, WebView2.
- [ ] Hooks: review the current list of events and hook input fields in the Claude Code documentation.
- [ ] Hooks: confirm they also fire for sessions in the desktop app, not only in the CLI.
- [ ] Usage: determine which source for the subscription limits is usable (see `USAGE.md`) and present the choice to the user.

**Done when:** the *To verify* items in `STATUSES.md` and `USAGE.md` are updated with what actually holds, and the usage source is chosen.

## Phase 1: Overlay window

- [ ] Window: transparent, borderless, always-on-top, click-through, no taskbar entry, no focus.
- [ ] Clanky visible with the idle animation.
- [ ] Remember position; default bottom-right on the primary screen.

**Done when:** the avatar stays visible above a game in borderless mode, clicks pass through and the game keeps focus.

## Phase 2: Listener and status logic

- [ ] HTTP listener on `127.0.0.1` with a fixed, configurable port.
- [ ] Status machine according to `STATUSES.md`, including priority across multiple sessions and timeouts back to idle.
- [ ] Test script that sends fake events and walks through all statuses.

**Done when:** the test script makes every status visible, in the right order and with the right priority.

## Phase 3: Connect hooks

- [ ] Hook command that forwards the event: short timeout, fails silently, always exit code 0.
- [ ] Install step that merges the hooks into `~/.claude/settings.json` (backup, ask for consent, overwrite nothing).
- [ ] Uninstall step that removes exactly our own hooks.

**Done when:** a real Claude Code session drives the overlay live, and Claude Code keeps working normally when the overlay is off.

## Phase 4: Subscription limits

- [ ] Implement the source chosen in phase 0.
- [ ] Bar below the robot according to `USAGE.md`.
- [ ] Details (percentages, reset time) on hover or hotkey.

**Done when:** the bar matches what `/usage` in Claude Code shows and updates by itself.

## Phase 5: Sound

- [ ] Generate three pings according to `STATUSES.md`.
- [ ] Volume and mute; no repeated pings for rapid successive events.

**Done when:** every ping plays at the right moment and mute silences everything.

## Phase 6: Sprites

- [x] Sprites per status in `assets/sprites/clanky/` with a manifest.
- [x] Animation linked per status; placeholder as fallback.

**Done when:** every status has its own recognisable animation without flickering or jumping frames.

## Phase 7: Finishing

- [ ] Tray icon: position, size, volume, mute, quit.
- [ ] Drag with a hotkey held.
- [ ] Start with Windows (option, off by default).
- [ ] Installer or standalone exe.

**Done when:** after a Windows restart the app works again without manual steps, with its saved settings.

## Later, maybe

- Choose between multiple screens.
- Dim automatically during quiet moments.
- Extra skins.
