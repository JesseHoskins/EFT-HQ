# eft-hq — Tarkov Season 2 progress hub

A single Rust binary that tracks Escape from Tarkov Season 2 (PvP Season)
progress from the game's local log files. No daemon, no cloud, no account.

## Modes

```
eft-hq digest [--logs-dir DIR] [--data-dir DIR] [--config FILE]
eft-hq serve  [--logs-dir DIR] [--data-dir DIR] [--port 47812] [--config FILE]
```

- **digest** — one-shot: reads only new log bytes since the saved cursor,
  appends normalized events to `events.ndjson`, rebuilds `snapshot.json`, exits.
- **serve** — binds **127.0.0.1 only** (default port 47812) and serves the UI
  plus `GET /api/snapshot`, `POST /api/refresh`, `PATCH /api/manual`.

Config file (JSON, flags override it):
`{"logs_dir": "...", "data_dir": "...", "port": 47812, "utc_offset_minutes": -300}`

The data dir defaults to `data/` next to the exe. The logs dir is the game's
`Logs` folder (per-launch `log_YYYY.MM.DD_H-MM-SS_<build>` subfolders) — never
hard-coded; pass `--logs-dir` or set it in the config.

## What it reads (and never reads)

| File | Use |
|---|---|
| `*notifications*.log` | Quest started/failed/finished (message types 10/11/12), flea sales/expiry, insurance purchase/return/failure |
| `application_*.log` | Session mode, raid starts (map, shortId, PMC/Scav heuristic), reconnect dedupe |
| `network-connection_*.log` | Raid connect/disconnect boundaries (fallback durations) |
| `output_*.log` | Substring pre-filter only: `payloadType=userMatchOver` raid ends, `"Level": N` observations |
| `backend_*.log` | **Never opened** — it contains a tokenized session URL |

Timestamps: log headers are local time; the digest measures the real UTC
offset per session from the `dt` field inside trader messages (fallback:
`utc_offset_minutes` from config) and stores all events in UTC.

## Privacy (enforced by tests)

Events and the snapshot contain **allowlisted primitives only**: 24-hex game
IDs, closed enums, integers, UTC timestamps. Raw log lines, IPs, profile /
account IDs, player chat (message type 1 is skipped wholesale), nicknames and
Windows paths can never reach `events.ndjson` or `snapshot.json` — the
integration suite feeds all of them in as canaries and asserts none survive.

## State files (data dir)

- `cursor.json` — per-file byte offsets + header hashes; cursor advances only
  past complete (brace-balanced) records; non-newest session folders are
  sealed after one full pass.
- `events.ndjson` — append-only event log, deduped by `sha256(session|file|offset)`.
- `manual.json` — hand/UI-maintained state (quest %, notes, level). Seeded
  with Jesse's Dec 28, 2026 state.
- `snapshot.json` — materialized view, hard-capped under 30 KB. Merge rule:
  a log "finished" beats any older manual %; otherwise the newer of
  (manual update, last log event) wins.
- `tarkov-meta.json` — tarkov.dev cache built by `scripts/fetch_meta.py`
  (465 quests / 5,780 items / 243 crafts at build time). Refresh any time:
  `python3 scripts/fetch_meta.py`.
- `season_overrides.json` — hand-maintained quests the dataset lacks
  (the Season 2 UNTAR line). Takes precedence over meta.

## UI

Four views, Next Raid default: map ranking by active-quest count with a
loadout strip; Task Cards with inline steppers / done checkboxes (PATCH
`/api/manual`); Keep Radar (FiR needs of active quests + one step ahead,
with hideout-craft alternatives); Session (level, raids, flea/insurance
signals, parser health, Refresh button).

## Build & test

```
cargo build --release
cargo test            # includes the sanitized Dec 27 golden fixture
```

Windows `.exe`: built by GitHub Actions on `windows-latest`
(`.github/workflows/build.yml`, artifact `eft-hq-windows`). Cross-building
from Linux needs `gcc-mingw-w64-x86-64`, which this dev VM lacks.

## Known limits

- Logs carry events, not state: no mid-quest %, kills, loot value, trader
  standings, skills or stash contents exist in any log file (verified against
  the parser ecosystem). Quest % stays manual by design.
- Raid *outcome* (survived/KIA) is not in the logs; snapshot outcomes are
  `null` unless a future source provides them.
- PMC vs Scav uses the GameStarting→GameStarted gap heuristic (>3 s = PMC)
  and is tagged `inferred`; raids without a GameStarting line report `Unknown`.
- No `network-connection_*.log` sample was available in the reference logs,
  so that parser is tolerant-by-design and durations primarily come from
  application start + `userMatchOver` pairing.
- Insurance *failure* detection is a heuristic (message type 8 whose
  template/text mentions failure); no failure notice existed in the
  reference session to verify against.
