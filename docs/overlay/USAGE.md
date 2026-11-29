# Subscription limits

The overlay shows the limits of the Claude subscription: the 5-hour window and the weekly limit. No tokens and no cost.

## Display

- A thin bar below the robot for the 5-hour window.
- A second, even thinner bar for the weekly limit.
- Colour: neutral up to 70%, warning up to 90%, alarming above that.
- No numbers on screen. On hover or hotkey: both percentages and the reset time.
- If there is no current measurement, the bar turns grey instead of showing a stale value.

## Sources

The source has not been chosen yet; that happens in phase 0. The options, in order of preference:

### A. Claude Code statusline input

*To verify: whether the statusline input contains fields for the limits (percentage used and reset time for the 5-hour and weekly windows), and from which version.*

- Pro: officially provided by Claude Code, no credentials needed.
- Con: the statusline only exists in the CLI. If the user works in the desktop app, nothing arrives this way.
- Implementation: a statusline command that forwards the limit fields to the listener and otherwise leaves any existing statusline unchanged.

### B. Local source from the desktop app

*To verify: whether the desktop app or Claude Code exposes the limits locally (hook input, a file, a command).*

- Only use it if it is an intended, stable source; do not read internal cache files.

### C. Usage endpoint with the login token

- The endpoint that `/usage` itself uses. Undocumented, can change without notice, and requires reading Claude Code's login token.
- **Only with the user's explicit consent.** Without consent this option is neither built nor tried.
- If it happens: keep the token in memory only, never log or store it, send requests only to the official domain, poll gently (on the order of minutes).

### D. No reliable source

- Then the overlay shows no limit bar and says so honestly in the tray menu, instead of presenting an estimate as a measurement.

## Decision

After phase 0, present to the user what A and B deliver. If neither works in the user's environment, ask whether option C is wanted.

| | |
|---|---|
| Chosen source | *to be filled in* |
| Date | *to be filled in* |
| Reason | *to be filled in* |
