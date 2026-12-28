# EFT HQ — Refined Console Style Spec

Design tokens, color budget, typography, map-accent/backdrop rules, and density discipline for the live web UI (`ui/index.html`, `ui/style.css`, `ui/app.js`).

---

## 1. Surface & Border Tokens

| Role | Token | Value | Usage |
| --- | --- | --- | --- |
| Background | `--bg` | `#0a0b0d` | Page canvas, input wells, inset chips |
| Panel | `--surf` | `#101114` | Top bar, map rail, player card, flat bands, footer |
| Raised card | `--surf-raised` | `#15161a` | **Top 3 High-Leverage quest cards only** |
| Inset / hover | `--surf-2` | `#1a1b21` | Hover rows, active map row, open menus, secondary buttons |
| Hairline border | `--line` | `#26282e` | All structural 1px borders |
| Soft hairline | `--line-soft` | `rgba(38, 40, 46, 0.72)` | Intra-list row dividers |
| Raised shadow | `--shadow-card` | `0 2px 10px rgba(0, 0, 0, 0.42), inset 0 1px 0 rgba(255, 255, 255, 0.025)` | Raised cards only (never flat panels) |

---

## 2. Text Tokens

| Role | Token | Value |
| --- | --- | --- |
| Primary | `--text` | `#e8eaee` |
| Secondary | `--muted` | `#9aa1ad` |
| Faint | `--faint` | `#666c78` |

---

## 3. Typography & Type Scale

- **UI / Body font (`--sans`)**: `"Segoe UI", system-ui, -apple-system, sans-serif`
- **Numbers / Meta font (`--mono`)**: `ui-monospace, Consolas, monospace` with `font-variant-numeric: tabular-nums`

| Element | Size | Weight | Notes |
| --- | --- | --- | --- |
| Map title (`h1`) | `22px` | `600` (semibold) | Raid brief header |
| Quest names | `15px` | `600` (semibold) | High-leverage cards, Tasks rows (compact Opportunistic uses `13.5px` single-line) |
| Objectives / body | `12.5px–13px` | `400` | Full wrapping inside raised cards and Tasks |
| Section labels | `11px` | `600` | Uppercase, letter-spaced (`0.06em–0.07em`) |
| Captions / meta | `11px–12px` | `400` | Secondary (`--muted`) or faint (`--faint`), tabular mono for numeric counters |

---

## 4. Color Budget

Strict signal discipline — **no bright colors outside the two semantic signals and muted per-map accents**:

- **Amber (`#e5a93b`, soft `rgba(229, 169, 59, 0.14)`)** — ONLY for:
  - Leverage scores (`LEV` badges, opportunistic leverage chips)
  - Why-line highlights (`.hl-why`, `.task-why`)
  - Milestone signals (Kappa / Lightkeeper lens highlights, active milestone edge)
  - Need Rep **ON** state (filled amber-tinted pill with `✓`)
- **Alert (`#e06244`, soft `rgba(224, 98, 68, 0.14)`)** — ONLY for:
  - Blockers (hard-blocked and soft-blocked/key-needed tags)
  - Key / marker problems, parser errors, timer tags, unmapped seasonal tags
- Everything else (pre-raid Turn-in strip, healthy parser dot, completed daily status, controls) stays in neutral surface/text/border tokens.

---

## 5. Per-Map Accents (Muted)

Every map rail row has a `3px` left accent bar in its map color (`border-left: 3px solid var(--map-accent)`). The raid brief header uses the same `3px` left accent bar.

| Map | Accent Hex |
| --- | --- |
| Woods | `#7d9b57` |
| Customs | `#c96f4a` |
| Streets of Tarkov | `#5a7a9b` |
| Shoreline | `#4a8b8b` |
| Factory | `#9b8a4a` (Night Factory `#7a6d3c`) |
| Interchange | `#7a5a9b` |
| Ground Zero | `#8a8f98` |
| Any / Unknown | `#6b7280` |
| Reserve | `#747d5a` |
| Lighthouse | `#587287` |
| The Lab | `#567582` |
| The Labyrinth | `#735f75` |
| Terminal | `#5e7572` |

---

## 6. Map Art Backdrop Rules

- Bundled local art lives in `ui/assets/maps/*.webp`:
  `customs`, `factory`, `ground-zero`, `interchange`, `lighthouse`, `reserve`, `shoreline`, `streets-of-tarkov`, `terminal`, `the-lab`, `the-labyrinth`, `woods`.
- Selected map's brief header (`.stage-head.has-art`) layers the map art via `::before` at muted opacity (`0.42`, desaturated `saturate(0.5) brightness(0.85)`) under a dark gradient scrim (`::after`, `rgba(10,11,13,0.92)` → `rgba(16,17,20,0.68)` → `rgba(10,11,13,0.88)`).
- **Any / Unknown** has no map art and renders the neutral diagonal gradient (`.stage-head-neutral`).

---

## 7. Need Rep Chips

- **ON state**: Filled amber-tinted pill (`--amber-soft`, `1px solid --amber-border`), leading `✓` check glyph, primary text.
- **OFF state**: Hollow/faint pill (`background: transparent`, `1px dashed --line`, `opacity: 0.72`), faint text, no check glyph.
- **Explainer** (small, faint, one line directly beneath the strip):
  > `Need Rep: traders you're still pushing to their next loyalty level. Their rep quests rank higher. Click when a trader's rep is already banked.`

---

## 8. Density Discipline

- **Top 3 leverage quests only** render as full raised cards (`.hl-row` on `--surf-raised` with `--shadow-card`, trader portrait, `LEV` badge, why-line, full objectives, prep notes, segmented state control, inline notes).
- **Opportunistic** stays compact single-line rows inside a flat `--surf` panel (expand on click).
- **Collapsed sections** (Blocked, Unmapped seasonal / Unidentified, Daily / Operational) remain collapsed hairline bars in `--surf` with `11px` uppercase letter-spaced labels.
- **Tasks and Session views** use the full available width (no narrow centered column) with the same surface, border, typography, and color-budget tokens.
