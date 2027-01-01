# EFT HQ — DESIGN.md (Phase 0 draft, Jan 1 2027)

Lean contract for the modern-UI redesign. Source: REDESIGN-PLAN.md +
Dispatch prototype (`prototype-dispatch-v232.html`, real snapshot data).
If this file and a phase brief disagree, this file wins on design,
the brief wins on scope. Jesse's live screen wins over both.

## Non-negotiables

- **No framework rewrite.** Rust + vanilla UI stays. Geometry, color,
  and microcopy rules port in; Tailwind/React/Leaflet do not.
- **Never remove information to fix presentation.** Convoluted =
  presentation problem until Jesse says delete. (Dec 31 lesson.)
- **Turn-in is not a design element.** Ready-to-turn-in is not
  reliably trackable (Jesse, Jan 1): no breakdown slice, filter, or
  headline metric built on it. Underlying data stays.
- **Numbers stay visible.** LEV is a number first; a bar may sit
  under it, never instead of it.
- **Invisible until chosen.** No perf cost, keybind ritual, or
  screen action outside normal play. Capture never in raid;
  capture freeze stands (level/trader/rep fine, dailies exception,
  hideout = manual level pickers only).
- **Map is the star.** Maps canvas stays big; all maps directly
  reachable (no scrolling switcher); quests + extracts on by
  default; pins never move off true coordinates.
- **Dispatch plans, Maps runs.** Dispatch = stash/planning,
  glanceably: what next / total / best map / why / future setup.
  Maps = in-raid run screen. NEED REP is Dispatch-only.
- **One list per map on Dispatch**, LEV-sorted, every doable quest
  a full card readable in place; any-map ride-alongs as-is at the
  bottom; no duplicated header; Open Run shows all doable quests.

## Hard ceilings (law, measured in DOM — not eyeballed)

| Surface | Ceiling | Composition |
|---|---|---|
| Dispatch chrome | ≤126px | 40 nav + 42 ranked map strip + 44 toolbar |
| Maps chrome | ≤78px | 40 nav + 38 context bar; controls float over canvas |
| Maps canvas share | ≥75% @1080p | layer/floor/zoom float, never dock |
| Dispatch split | 65 / 35 | right rail sticky |
| Accent roles (Dispatch) | ≤3 | see Color |
| Body text contrast | APCA Lc ≥75 | measured, not assumed |
| Motion | ≤300ms, exits faster, zero bounce | none on 100+×/day interactions |

No centered max-width tubes. Layout is fluid phone-to-wide in
principle, but the design target is Jesse's desktop: verify at
2048×1152 **and** 2560×1440 with real data volume.

## Tokens (from the prototype — the starting values)

```css
:root{
  --canvas:#0B0D10;    /* app background */
  --surface:#121418;   /* nav, strip, panels */
  --surface2:#171A20;  /* raised / selected */
  --surface3:#1D2027;  /* active tab, hover lift */
  --ink:#E9E7E2;       /* primary text, off-white */
  --ink2:#A7A49B;      /* secondary */
  --ink3:#6E6C66;      /* tertiary / counts — check Lc before body use */
  --hair:rgba(255,255,255,.07);   /* hairline dividers */
  --hair2:rgba(255,255,255,.12);  /* stronger hairline, borders */
  --emerald:#4CAF7D;   /* accent: go */
  --amber:#C99B3F;     /* accent: milestone / selected map bar */
  --crimson:#C4555E;   /* accent: pack / blocker */
  --num:"SF Mono",ui-monospace,"Cascadia Mono",Consolas,monospace;
}
```

- Darker background, never bright white. Glass sparingly, if at all;
  flat hairline rows are the default surface treatment.
- Type: "Segoe UI", system-ui for UI text (14px base in prototype);
  tabular numbers (`font-variant-numeric:tabular-nums` + `--num`)
  for every count, LEV, price, and timer — columns must not jitter.
- Radius: 6–7px on tabs/buttons/inputs. No pill-everything.
- Spacing: comfortable tap/click targets; density comes from
  removing chrome, not shrinking text below readability.

## Color — three accent roles, one meaning each

- **Emerald = go.** Doable now, active, safe to act.
- **Amber = milestone.** Selected map, rep/level threshold in reach.
- **Crimson = pack / blocker.** Must bring, or blocked — never both
  meanings in the same element; label says which.
- Color is never the only signal: every colored state also has a
  label, count, or position cue (extract classes on Maps are
  color-coded PMC/Scav/Shared/Co-op/UNTAR **and** named;
  Friend's Extract = 1 usable Scav extract per raid, not co-op).
- Off-map / dimmed steps: 45% opacity + muted map tag. Dimmed,
  never dropped.

## Dispatch

- **Four lenses on one list:** Priority (default) · By Zone ·
  By Action · By Prep. Lens switch re-sorts in place, spatial
  state preserved. Zone is first-class: it shows what chains in
  one area of a full-map sweep (Jesse's actual play pattern);
  the map view stays for the big picture.
- Ranked map strip: name · quest count · LEV · micro bar.
  Every map reachable without scrolling the strip.
- Right rail (sticky): breakdown bar (Priority mix only — no
  turn-in slice), zone clusters with real POI callout names
  (Cranes, Concordia, USEC Camp… — never "N quests here"),
  consolidated PACK, ride-alongs with full row treatment,
  blocked.
- Rows: flat, hairline-separated, verb-first microcopy.
  Duplicate multi-point objectives collapse to one verb+count line.
- **PACK ≠ GRAB, never one bucket.** PACK = stash-loaded gear you
  bring (counts, cautions adjacent). GRAB = in-raid pickups,
  inline "Grab:" text. Non-FiR / Gunsmith items are never a raid
  bring. Keys live under KEYS.
- BRING sits top, glanceable, stash split honest (have vs need).

## Maps

- 38px context bar: map dropdown, run counters, Arm toggles.
  Wiki links on Maps quests.
- BRING pinned in the rail as a Read-Do checklist: explicit
  counts, cautions next to the item they caution.
- Cluster headers use Phase 2 POI names; count-badge + fan-out
  declutter; pin payloads byte-identical across restyles.
- Base maps are vector SVGs with matched calibration — no AI
  regeneration (geometry drift), no pin/callout regression.
  Floor layers (Streets/Ground Zero, The Lab) are parked,
  unnumbered, awaiting Jesse's sequencing — not in this redesign.

## Motion

- ≤300ms, exits faster than entries, zero bounce, respect
  reduced-motion. Tasteful movement that stops when idle.
- No animation on interactions done 100+ times a day
  (lens switch, map switch, row expand).
- Watch mobile/narrow scroll perf: no blur/shadow/animation
  stacked on repeated cards.

## Verification (every phase)

- Fresh clean clone per phase; verify remote tip before push;
  **data before code**, serialized pushes, wait for each
  `latest` release.
- Check **every** CI job (Linux + Windows), not just the
  release signal. Windows-target check when capture/tests touched.
- DOM-measured chrome vs ceilings at 2048×1152 and 2560×1440,
  real data volume; above-the-fold quest count vs previous build.
- "Done" = Jesse's tray installed it and his live screen shows
  it. A green release alone is not done.
- Proportional testing: suite + integration point that matters,
  one review pass, no re-testing unchanged code.

## Parked (not this redesign)

React/Tailwind rewrite · Streets/Ground Zero floors, The Lab,
dark re-grade proof · wiki-gap quests (5 main + 46 Arena, held
Jan 1 — do not re-pitch) · walking-order routing (never asked) ·
share-as-image, hideout timers, squad sync (unapproved).
