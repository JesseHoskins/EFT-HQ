# Agent Instructions — EFT HQ

**Read [DESIGN.md](DESIGN.md) first before any UI, CSS, layout, or copy change.**
If `DESIGN.md` and a phase brief disagree, `DESIGN.md` wins on design, the brief wins on scope, and the live screen wins over both.

## Key rules
- **Rust + vanilla UI only.** No Tailwind, React, Leaflet, or new UI frameworks.
- **Never remove information to fix presentation.**
- **Turn-in ("ready to hand in") is not a design element** — build no breakdown slice, filter, or headline metric around it. Keep underlying data intact.
- **Leverage numbers stay visible** as numbers first.
- **Public repo (`JesseHoskins/eft-hq`).** No hard-coded single-user defaults.
- **Delivery:** Verify remote tip before any push; publish via CI releases only (never hand-install). Check every CI job (Linux + Windows).
- **MCP component lookups** (`affectui`, `shadcn`) are for on-demand reference only — do not dump component code into the repo.
- **Legacy reference:** `docs/style-spec.md` describes the pre-redesign v2.x palette. `ui/style.css` stages `DESIGN.md` tokens alongside the legacy tokens until restyle phases swap them in (note: `DESIGN.md`'s `--amber: #C99B3F` is currently staged as `--amber-next` to avoid overriding live `--amber: #e5a93b`).
