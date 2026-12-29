<p align="center"><img src="assets/icon.png" width="120" alt="EFT HQ"></p>

# EFT HQ

A local progress hub for **Escape from Tarkov — Season 2 (PvP Season)**.

EFT HQ is a single Rust binary that reads the game's own log files and turns
them into a decision surface for the one question that matters between raids:
**where do I go next, and what do I bring?** It tracks your quests, raids,
trader standings and cash, ranks your maps by what they unlock, and tells you
which items are worth keeping — all on your own machine. No account, no cloud,
no daemon phoning home.

## Features

- **Dispatch view** — maps ranked by runnable quests and downstream value.
  Each map's brief shows what to bring, the top-3 quests that should decide
  the raid (with a one-line reason for each), and everything else as compact
  opportunistic rows.
- **Leverage scoring** — quests are scored by what they *lead to*: storage
  cases, purchase unlocks, and trader loyalty breakpoints pull score through
  their prerequisite chains, so a quest that unlocks a Medicine Case outranks
  a quest that merely unlocks four more quests. Every score prints its reason.
- **Tactical states** — mark quests Ready / Almost / Blocked / Turn in.
  Blocked quests mute themselves out of map rankings; ready turn-ins collect
  in a pre-raid strip.
- **Item check** — search any item from the top bar and get an instant
  verdict: keep (with counts and which quests need it) or safe to sell. A
  global Watch-For strip lists every found-in-raid item your active quests
  still need.
- **Tasks view** — active quests, daily/operational tasks (tracked as events
  with their rewards), unidentified seasonal quests held in a quarantine
  group until they're mapped, and completed quests.
- **Session view** — every raid parsed from your logs with its duration,
  plus parser health (events, parse errors, unidentified quests).
- **Need Rep tracking** — per-trader toggles that boost rep quests when
  you're close to a loyalty breakpoint. The auto rule works off each
  trader's *actual* next loyalty level and rep gap.
- **Optional screen capture** (off by default) — reads your trader standings
  and wallet from the Trading and Stash screens so they stay current on
  their own. See *Screen capture* below.

## Install

1. Download `eft-hq-windows.zip` from the
   [latest release](https://github.com/JesseHoskins/eft-hq/releases/tag/latest)
   and unzip it anywhere.
2. Double-click **`eft-hq.exe`**. It runs in the system tray — no window,
   no console — and starts the hub in the background. Double-click the
   tray icon (or right-click it → **Open hub**) to open the hub at
   [http://127.0.0.1:47812](http://127.0.0.1:47812).

On first run it finds the game's standard Logs folder automatically; if
your game lives somewhere else, it asks you to pick the Logs folder once
and remembers it.

The tray menu is the whole interface: **Open hub**, **Refresh**,
**Capture** (the optional screen reader, off by default), **Check for
updates**, **Start with Windows** (off unless you turn it on), and
**Quit** — quitting the tray stops the hub. Updates are checked
automatically at startup and install in place; your data files are
always preserved. (`eft-hq.bat` is still in the folder as a fallback
launcher.)

## How it works

EFT HQ parses the log files the game already writes to
`C:\Battlestate Games\Escape from Tarkov\Logs`. A one-shot **digest** reads
only the new bytes since the last run (tracked by a cursor), appends
normalized events, and rebuilds a compact snapshot the UI renders.

| Log file | What it's used for |
|---|---|
| `push-notifications` | Quest started / failed / finished, flea and insurance signals, daily-task rewards |
| `application` | Session mode, raid starts and map |
| `network-connection` | Raid connect/disconnect boundaries (raid durations) |
| `output` | Character level observations |
| `backend` | **Never opened** — it contains a tokenized session URL |

Quest, item and trader metadata comes from the
[tarkov.dev](https://tarkov.dev) PvP Season dataset
(`scripts/fetch_meta.py`, cached locally). Seasonal quests the dataset
doesn't carry yet can be defined in `data/season_overrides.json`; when the
dataset adds them, its entries take over automatically.

### Commands

```
eft-hq digest [--logs-dir DIR] [--data-dir DIR] [--config FILE]
eft-hq serve  [--logs-dir DIR] [--data-dir DIR] [--port 47812] [--config FILE]
```

- **digest** — one-shot parse and snapshot rebuild, then exit.
- **serve** — binds **127.0.0.1 only** (default port 47812) and serves the
  UI and a small local API (`GET /api/snapshot`, `POST /api/refresh`,
  `PATCH /api/manual`, `GET/PATCH /api/capture`).

## Screen capture

Capture is **opt-in and off by default** (Session tab → Capture toggle).
When enabled, it uses **Windows Graphics Capture** — the same compositor
API as OBS and Discord — to read two screens:

- **Trading** — every trader's loyalty level and rep, plus your wallet
  (₽ / € / $), written into your standings automatically.
- **Stash** — wallet totals.

The safety properties are structural, not promises:

- It never opens, reads, or injects into the game process; no memory
  access, no input simulation, no hooks. It only receives pixels of the
  game window while that window is in the foreground.
- Frames are classified from a 160×90 thumbnail every 2 seconds and
  processed **in memory only** — no screenshots are ever written to disk.
- **Capture suspends completely while a raid is active** (raid state comes
  from the log pipeline): zero frames are pulled in-raid.
- OCR reads are validated before anything is written (a Trading read must
  parse at least 7 of 9 trader reps); rejected reads are discarded. Every
  accepted and discarded read is recorded in `data/capture.log`.

## Privacy

Events and the snapshot contain **allowlisted primitives only**: game IDs,
closed enums, integers, UTC timestamps. Raw log lines, IP addresses,
account/profile IDs, player chat and nicknames can never reach the stored
data — the integration test suite feeds all of them in as canaries and
asserts none survive. Everything runs locally; the only network traffic is
the launcher's release check and the optional metadata refresh.

## Data files

All state lives in `data/` next to the executable:

- `cursor.json` — per-file byte offsets; advances only past complete records.
- `events.ndjson` — append-only, deduplicated event log (UTC).
- `manual.json` — your maintained state: quest progress and notes, trader
  standings, wallet. Edited by hand or through the UI.
- `snapshot.json` — the materialized view the UI renders (< 512 KB).
- `tarkov-meta.json` — tarkov.dev metadata cache (quests, items, crafts).
- `season_overrides.json` — hand-mapped seasonal quests.
- `anchors.json` — the leverage model's breakpoint anchors.
- `capture.json` / `capture.log` — capture on/off and its read log.

## Build from source

```
cargo build --release
cargo test
```

CI (GitHub Actions) builds and tests on Windows and Linux and publishes
the rolling `latest` release on every push to `main`. Capture is
Windows-only; the log pipeline and UI build and run on Linux as well.

## Known limitations

- Logs carry **events, not state**: kills, XP, loot value and mid-quest
  percentages don't exist in any log file. Quest percentages stay manual;
  raid outcomes (survived / KIA) are not recorded by the game in logs.
- Daily quest *objectives* never appear in logs, so dailies are tracked as
  events (trader, timing, status, rewards) rather than full quest cards.
- Brand-new seasonal quests may appear as unidentified until they're
  mapped in `season_overrides.json` or the dataset catches up.
- Capture OCR is best-effort by design — that's what the validation gates
  and the read log are for.

## Disclaimer

Unofficial fan project. Not affiliated with Battlestate Games.
*Escape from Tarkov* is a trademark of Battlestate Games. EFT HQ only reads
log files the game writes and, optionally, pixels of the game window; use
it at your own discretion.
