# ADR 0004: The same Clanky on every device

- Status: accepted
- Date: 2026-11-29
- Builds on: [ADR 0001](0001-agent-harness.md) (headless service, paired devices, storage), [ADR 0003](0003-projects-and-artifacts.md) (projects, memory, artifacts, threads)

## Context

Everything Clanky knows lives in `clanky.db` on one computer. A person with a desktop, a laptop and later a phone gets three different Clankys: different projects, different memory, different settings. The requirement is the opposite: projects, memory, artifacts, threads and settings are the same on every device of that person, and on every device of the household as far as their rights go.

ADR 0001 already plans `clanky-server`, the same harness as a headless service that devices pair with. The choice made here is to use that server as the hub for sync, instead of syncing files through cloud storage or peer to peer.

## Decision overview

```
          ┌─────────────── clanky-server (hub) ───────────────┐
          │ clanky.db (source of truth) · change log · rights │
          │ runs Clanky threads while devices sleep           │
          └───────▲───────────────▲───────────────▲───────────┘
       HTTPS + WS │               │               │
            ┌─────┴────┐    ┌─────┴────┐    ┌─────┴────┐
            │ desktop  │    │ laptop   │    │ phone    │
            │ replica  │    │ replica  │    │ replica  │
            └──────────┘    └──────────┘    └──────────┘
```

Each device keeps its own SQLite database as a replica. It works offline, records its changes in an outbox and exchanges them with the hub when it can reach it. The hub orders all changes, checks rights and sends each device only what its user may read.

Without a server configured, Clanky works as it does now: one device, local only.

### 1. What is synced

| Data | Synced | Notes |
| --- | --- | --- |
| Projects (name, instructions, members, archived) | yes | |
| Project sources | yes, with a local path per device | see 5 |
| Memory (private, household, project) | yes | only to devices of people who may read it |
| Artifacts and all versions | yes | |
| Threads, thread messages, decisions, project chat | yes | |
| Users, profiles, identities, permission overrides | yes | managed on the hub |
| Conversations (chat history) | yes | |
| Preferences: size, frame rate, chat behaviour, sleep | yes | shared settings |
| Agent settings: provider choice, models, thread limits, modules on or off | yes | shared settings |
| Window position, start at login, stay on top | no | device settings |
| API keys, PINs, device tokens | no | keychain of each machine, see 6 |
| Audit log | yes, append only | |

Settings get a scope in code: `Shared` or `Device`. A module declares the scope of each key; unknown keys are device settings, so nothing is synced by accident.

### 2. Ids

Records get ids that can be made offline without clashing: random 53-bit integers, the largest a JavaScript number holds exactly, so ids survive the trip through the UI. With a hundred thousand records the chance of a clash is below one in a million, and the types (`ProjectId(u64)` and friends) stay as they are. The hub rejects a clash and the device makes a new id.

### 3. Change log

Every write to a synced table also writes a change: `(id, table, record id, operation, payload, device, clock)`. The clock is a hybrid logical clock (wall time plus a counter), so changes from different devices can be ordered even when their clocks drift.

- A device pushes its outbox, then pulls every change after the last hub sequence number it has seen.
- The hub gives each accepted change a sequence number and pushes "new changes" over a WebSocket, so devices update within a second while online.
- A new device, or one that was away longer than the hub keeps its log, pulls a full snapshot first.

### 4. Conflicts

Most data never conflicts because it is append only: memory entries, artifact versions, thread messages, chat lines and the audit log are only added. For the rest:

- **Records** (project, thread state, a memory's text after an edit): the change with the latest clock wins, per record. Settings are merged per key.
- **Deletes** are tombstones, so a delete on one device and an edit on another end with the record deleted. Memory delete keeps its undo window on the device before it is sent.
- **Artifact versions** made at the same time on two devices are both kept; the hub numbers them in the order it received them, so nothing is overwritten.
- **Decisions** are answered once: the first answer the hub receives counts, a later one is rejected and the device shows the answer that won.

### 5. Sources and paths

A path such as `C:\code\clanky` only means something on one machine. A source is stored once, with a shared identity, and each device keeps its own path for it:

- a repository is matched by its remote URL, so every device that has a clone finds it;
- a folder or file is linked per device; on a device without it the project shows "Not on this device" with a button to link it.

### 6. Secrets

API keys stay out of the database and out of sync. The hub keeps its own keys (keychain or a secret file readable only by the service) for the turns it runs. A device keeps its own keys only for work it runs itself, such as offline turns or coding runs. Device tokens follow ADR 0001: the hub stores only a hash, and a device can be revoked.

### 7. Where work runs

- **Chat turns** run on the hub when it is reachable, so every device sees the same conversation and memory at once. Offline, a device runs the turn itself with its own provider and syncs the result later.
- **Clanky threads** run on the hub, so they continue while the laptop is closed.
- **Coding threads** need a checkout, so they run on a device that has the repository (the one that started them, or another one the person picks). Their progress, decisions and results sync like any other thread.

### 8. Rights

The hub enforces ADR 0001 and ADR 0003 for every change it accepts and every record it sends. A device replica holds only what its user may read: another person's private memory never reaches it, and a project only reaches the devices of its members.

### 9. Transport and hosting

`clanky-server` speaks HTTPS with a WebSocket for change notifications and streamed turns, as planned in ADR 0001. It runs on an always-on machine: a home server or NAS, or a small VPS. It does not need to be on the public internet; a private network between the devices is enough and is the recommended setup. TLS is required for any connection that leaves the machine.

### 10. Moving to sync

When a device first pairs with an empty hub, its `clanky.db` is uploaded as the starting state. A second device that already has local data merges it in: its records are pushed as changes, ids that clash are remapped, and duplicate projects are not merged automatically but listed so the person can merge or keep them.

## Decisions taken

1. **Hub**: Clanky's own server (`clanky-server`) is the source of truth; devices are replicas that work offline.
2. **Secrets** are never synced; the hub has its own keys for the work it runs.

## Plan

1. Storage: random ids, setting scopes (`Shared` and `Device`), change log and hybrid logical clock in `clanky-agent` storage.
2. `clanky-sync` crate: protocol types, merge rules, and tests with two replicas and a hub in memory.
3. `clanky-server`: pairing, device tokens, sync endpoints, WebSocket, thread runner on the hub.
4. Desktop: "Connect to a server" in settings, pairing and sync status. Designed first, in the design canvas.
5. Source path mapping and "Not on this device"; coding threads on a chosen device.

## Consequences

- The desktop app keeps working with no server at all; sync is an addition, not a dependency.
- Every write to a synced table goes through one storage path that also records the change, so modules can't bypass sync.
- The hub becomes the most sensitive machine: it holds everyone's memory. It must be kept updated and backed up, and encryption at rest (ADR 0001, SQLCipher) moves up the list.
- Running threads on the hub means the hub needs model access; a household that only uses local models needs that model reachable from the hub.
