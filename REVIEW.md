# eft-hq Code Review

Note: the parser module is `src/parser.rs` (referenced as `src/parse.rs` in the brief).

## High

1. **[Privacy]** Unfiltered `shortId:` flows verbatim into `events.ndjson` and `cursor.json` — `src/parser.rs:403-415`
   - `field_after(&msg, "shortId:")` copies everything up to `,` or `'` with no length cap or character allowlist; if the log format shifts, tokens, IPs, paths, or URLs leak into `raid.started`/`raid.reconnected` and `cursor.json`.
   - Fix: allowlist `short_id` (e.g. `<= 16` ASCII alphanumeric/hyphen chars) and reject non-matching values.
2. **[Privacy]** `backend` guard bypassed by `contains("notifications")` — `src/state.rs:169-171`
   - `file_kind` checks `name.contains("notifications")` before checking for `backend`, so a file like `backend-notifications_000.log` would be opened and read.
   - Fix: return `None` first when `name.to_ascii_lowercase().starts_with("backend")`, and match `starts_with("push-notifications")`.
3. **[Containment]** Unbalanced JSON block permanently stalls `parse_notifications` — `src/parser.rs:186-207`
   - A malformed `{` without matching `}` (or extra `}` driving `depth < 0`) leaves `complete == false` and executes `break`, freezing the file cursor forever with `parse_errors == 0`.
   - Fix: cap buffered JSON block size/lines (or bail on `depth < 0`), increment `parse_errors`, and advance past the corrupt record.
4. **[Windows / Containment]** `read_prefix` swallows open errors and resets cursor to 0 — `src/state.rs:256-260`, `src/state.rs:321-330`
   - On a transient Windows sharing violation or AV lock, `read_prefix` returns empty bytes, its SHA-256 differs from `fc.header_hash`, and the digest silently resets `fc.offset = 0` and overwrites `fc.header_hash` with the empty hash.
   - Fix: return `io::Result<Vec<u8>>` from `read_prefix` and skip the file for this run on error instead of resetting `fc.offset`.
5. **[Network]** Broad substring matching causes false `net.connect`/`net.disconnect` events — `src/parser.rs:456-463`
   - Lowercase `contains("disconnect")` / `contains("connect")` matches keepalives, timeouts, lobby/relay messages, and `"reconnecting"` without checking the log channel or message grammar.
   - Fix: restrict `parse_network` to exact game-server connection lines/channels once verified against a real `network-connection_*.log` sample.
6. **[Network]** Raid end pairing ignores sessions, duration bounds, and `net.disconnect` fallback — `src/state.rs:497-524`
   - `if ends.is_empty()` checks `raid.match_over` globally across all history (one old event disables `net.disconnect` forever), FIFO pairing has no max duration or session scope (one missed end steals a later raid's end), and `net.connect` is never used.
   - Fix: pair starts and ends per session with a bounded max raid duration, falling back to `net.disconnect` per raid (accounting for `raid.reconnected`).

## Medium

7. **[Privacy]** `map` fallback and `session.mode` are not closed enums — `src/parser.rs:317-327`, `src/parser.rs:386-393`
   - `normalize_location` passes through any `<= 40`-char ASCII string, and `session.mode` accepts unbounded ASCII alphanumeric text (no length cap or allowlist).
   - Fix: map `session.mode` to a closed enum and cap/allowlist `normalize_location` against known map names (defaulting to `"Unknown"`).
8. **[Privacy]** `health.game_version` copies an unvalidated `log_*` directory suffix — `src/state.rs:219-223`, `src/state.rs:588`
   - Any substring after the last `_` containing `.` (even an IP or hostname in a renamed folder) lands in `snapshot.json`.
   - Fix: validate `build` as dot-separated ASCII digits only.
9. **[Windows / Containment]** TOCTOU between `fs::metadata` and `read_exact` aborts entire digest — `src/state.rs:248-266`, `src/state.rs:332-339`
   - On Windows, NTFS directory metadata can lag active writes, and rotation/truncation between `metadata()` and `read_exact()` yields `UnexpectedEof`, aborting `run_digest` before saving cursor/snapshot.
   - Fix: open each file once, read from `fc.offset` with `read_to_end`, and contain per-file I/O errors instead of aborting the whole digest.
10. **[Containment]** `parse_output` drops fragment events across runs and latches `level_max` — `src/parser.rs:487`, `src/parser.rs:515-541`
    - `last_ts` is local to each call, so a fragment line after an incremental offset has `last_ts == None`: `userMatchOver` is silently dropped, and `level_max` is updated at line 530 before checking `last_ts`.
    - Fix: persist `last_ts` per file in `cursor.json` and update `level_max` only after emitting `level.observed` (with context beyond bare `"Level":`).
11. **[Network]** `parse_network` assumes 5+ `|` columns and cannot count parse errors — `src/parser.rs:62-71`, `src/parser.rs:341-344`, `src/parser.rs:437-468`
    - If a real `network-connection_*.log` has a different delimiter, ISO `T` timestamp, or only 4 columns (`ts|level|channel|msg`), `header_parts` silently yields empty `msg` and drops lines with `parse_errors == 0`; `LineOutcome` and `OutputOutcome` lack `parse_errors`.
    - Fix: add `parse_errors` to `LineOutcome`/`OutputOutcome` and count unrecognized header/format lines in `parse_network`.
12. **[Network / Windows]** Unanchored `tz_correction` defaults to `0` with no CLI flag — `src/state.rs:270-273`, `src/main.rs:19`, `src/parser.rs:235-239`
    - Sessions without a `ChatMessageReceived` line use UTC offset `0` unless `--config` sets `utc_offset_minutes` (no `--utc-offset` flag exists), and `tz_anchor` is taken even from type 1 chat messages.
    - Fix: add `--utc-offset` (or local offset fallback) and anchor `tz_anchor` only from non-chat event types (`2, 8, 10, 11, 12`).
13. **[Windows]** `--config` silently ignores invalid JSON (e.g. unescaped backslashes) — `src/main.rs:25-41`
    - Windows paths like `"C:\Battlestate\..."` fail JSON parsing and are silently dropped, leaving `logs_dir: None` or stale defaults with no error output.
    - Fix: return an explicit error on unreadable or invalid `--config` files.
14. **[Containment]** Corrupt state files and unreadable log dirs fail silently — `src/state.rs:64-69`, `src/state.rs:86-92`, `src/state.rs:204-212`, `src/state.rs:226-233`
    - `read_json` resets corrupt `cursor.json`/`manual.json` to defaults (risking wipe on next write), `load_events` drops malformed NDJSON lines, and `read_dir` swallows errors returning `Ok` with 0 sessions.
    - Fix: surface errors for unreadable `logs_dir` and report/quarantine corrupt state or NDJSON lines rather than silently discarding them.

## Low

15. **[Windows]** `atomic_write` uses fixed `.tmp` extension without retry — `src/state.rs:55-62`
    - Two processes (`digest` + `serve`) share the same `.tmp` path, and `fs::rename` can hit transient `ERROR_ACCESS_DENIED` on Windows if Defender/indexer holds the target file.
    - Fix: include PID/counter in the temp filename and retry `rename` briefly on sharing/access errors.
16. **[Windows]** `file_kind` is case-sensitive on NTFS — `src/state.rs:169-181`
    - Uppercase/mixed-case log filenames would be skipped silently on case-insensitive Windows volumes.
    - Fix: lowercase `name` once before prefix matching.
17. **[Windows]** `fsync` per event in digest loop — `src/state.rs:94-108`, `src/state.rs:304`
    - Calling `append_events` with one event at a time triggers `sync_all()` per event, which is slow on Windows NTFS.
    - Fix: collect new events for the file and append + `sync_all()` once per batch.
18. **[Windows]** `scripts/fetch_meta.py` error path and file handle hygiene — `scripts/fetch_meta.py:42-43`, `scripts/fetch_meta.py:128`
    - Line 42 omits `os.makedirs`, both `open(OUT, "w")` calls omit `with` and `encoding="utf-8"`, and the fallback JSON omits `"traders": {}` (tolerated by `#[serde(default)]`).
    - Fix: call `os.makedirs(os.path.dirname(OUT), exist_ok=True)` before writing, use `with open(OUT, "w", encoding="utf-8")`, and include `"traders": {}`.
19. **[Containment]** Partial header line at EOF skipped in `parse_notifications` — `src/parser.rs:212-215`
    - A trailing header line without `\n` that does not yet contain `"ChatMessageReceived"` is consumed immediately instead of waiting for the next run.
    - Fix: break when `i == lines.len() - 1 && !data.ends_with(b"\n")`, matching the other parsers.
20. **[Containment]** `parse_application` / `parse_output` silent fallbacks and missing validation — `src/parser.rs:395-430`, `src/parser.rs:525-539`, `src/server.rs:103-109`
    - Unknown `scene preset path:maps/*`, missing `GameStarting:`, non-numeric `"Level":` values, and missing flea `_tpl` are not counted; `PATCH /api/manual` has no body size limit or `key`/`note` caps (user-local only).
    - Fix: count malformed entries in `parse_errors` and cap request body / field sizes in `patch_manual`.

## Verified Clean

- **CRLF line endings (`src/parser.rs:74-93`)**: `lines_with_len` strips `\r` before `\n` while preserving raw byte offsets for `cursor.json`; `parse_application`, `parse_network`, and `parse_output` wait when `!data.ends_with(b"\n")`.
- **Filesystem path separators**: All filesystem paths use `Path::join` / `PathBuf` (no hardcoded `/` or `\`); `src/state.rs:247` uses `/` only for logical cursor keys, and `src/parser.rs:394` matches Unity asset paths.
- **Windows file sharing**: Rust `std::fs::File::open` opens files with full read/write/delete sharing flags on Windows, so it does not block EFT from writing active logs.
- **No `backend_*.log` access and no raw chat/output leakage**: `file_kind` skips `backend_*`; `m.get("text")` (`src/parser.rs:289-290`) is only checked for `"fail"` in memory; `parse_output` emits only `"raid.match_over"` and integer `level`; `src/server.rs:84` binds strictly to `127.0.0.1`.
