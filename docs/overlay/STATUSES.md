# Statuses, hooks and sound

## Statuses

Higher in the table wins when multiple sessions are doing different things. Labels are the Dutch UI text.

| # | Status | Label | Animation | Ping |
|---|---|---|---|---|
| 1 | `needs_you` | "Heeft je nodig" | waves, pulses | prominent, two rising tones |
| 2 | `error` | "Oeps" | startles, shakes | low, one tone |
| 3 | `done` | "Klaar" | short celebration | soft, one tone |
| 4 | `subagents` | "Hulpjes bezig" | mini robots around him | none |
| 5 | `running` | "Draait commando" | works with a wrench | none |
| 6 | `writing` | "Schrijft" | types | none |
| 7 | `reading` | "Leest" | flips pages, looks around | none |
| 8 | `thinking` | "Denkt" | thought bubble, gears | none |
| 9 | `compacting` | "Ruimt op" | sweeps | none |
| 10 | `idle` | none | breathes, blinks occasionally | none |

`done` and `error` are transient: after a few seconds they revert to the underlying status. `needs_you` stays until the session continues.

## From hook to status

*To verify in phase 0: exact event names and hook input field names.*

| Hook event | Condition | Status |
|---|---|---|
| `SessionStart` | none | `idle` (register session) |
| `UserPromptSubmit` | none | `thinking` |
| `PreToolUse` | tool is Read, Grep, Glob, WebFetch, WebSearch | `reading` |
| `PreToolUse` | tool is Edit, Write, NotebookEdit | `writing` |
| `PreToolUse` | tool is Bash, PowerShell | `running` |
| `PreToolUse` | tool is Agent/Task | `subagents` |
| `PreToolUse` | other tools (including MCP) | `running` |
| `PostToolUse` | none | `thinking` |
| tool failed | none | `error`, then `thinking` |
| `Notification` | permission or input requested | `needs_you` |
| `SubagentStop` | last subagent finished | `thinking` |
| `PreCompact` | none | `compacting` |
| `Stop` | none | `done`, then `idle` |
| `SessionEnd` | none | remove session |

From the hook input the listener only uses: the event, the session id and the tool name. No prompts, paths, commands or file contents.

## Multiple sessions

- A separate status is tracked per session id.
- The robot shows the status with the highest priority.
- With more than one active session, a small counter appears next to the robot.
- A session that stays silent for a long time falls back to `idle` and is then cleaned up (safety net for a missed `Stop` or `SessionEnd`).

## Hook command

- Forwards the hook input to `http://127.0.0.1:<port>/event`.
- Timeout of at most about one second.
- Fails silently and always exits with code 0.
- Writes nothing to stdout, so it does not affect the session.

*To verify in phase 0: whether Claude Code has a built-in HTTP hook type; otherwise a small forwarding script.*

## Sound

- Generated in the app: short sine or triangle tones with a fast fade-out, each shorter than half a second.
- The same ping plays at most once every few seconds.
- `needs_you` repeats once after a configurable time if there is no response (on by default, can be turned off).
- Volume and mute via the tray menu.
