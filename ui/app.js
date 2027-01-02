"use strict";

/* EFT HQ — v1.3 client
 * Snapshot schema contract: GET /api/snapshot, POST /api/refresh, PATCH /api/manual.
 * All dynamic text/attributes escaped via esc(); URLs validated via safeUrl().
 */

const KAPPA_SLUGS = new Set([
  "chemical-part-1",
  "chemical-part-2",
  "chemical-part-3",
  "sew-it-good-part-1",
  "sew-it-good-part-2",
  "the-tarkov-shooter-part-1",
  "the-tarkov-shooter-part-2",
  "the-tarkov-shooter-part-3",
  "the-tarkov-shooter-part-4",
  "shooter-born-in-heaven",
  "collector",
]);

const LIGHTKEEPER_SLUGS = new Set([
  "trust-but-verify",
  "false-call",
  "someone-called",
  "clip-their-wings",
  "fallen-bird",
  "dangerous-ambitions",
  "bite-the-dust",
  "a-time-to-throw-stones",
  "a-time-to-gather-stones",
  "the-other-side",
  "getting-acquainted",
]);

const TSTATES = ["ready", "almost", "blocked", "turnin"];
const TSTATE_LABELS = {
  ready: "Ready",
  almost: "Almost",
  blocked: "Blocked",
  turnin: "Turn in",
};

// Muted, desaturated per-map accents (quiet so amber/alert signal colors still rule).
const MAP_ACCENTS = {
  "Woods": { edge: "#7d9b57", text: "#c4d6ab" },
  "Customs": { edge: "#c96f4a", text: "#e2b29c" },
  "Streets of Tarkov": { edge: "#5a7a9b", text: "#adc2d6" },
  "Shoreline": { edge: "#4a8b8b", text: "#a6cccc" },
  "Factory": { edge: "#9b8a4a", text: "#d3c8a1" },
  "Night Factory": { edge: "#7a6d3c", text: "#bfb58f" },
  "Interchange": { edge: "#7a5a9b", text: "#c2b0d6" },
  "Ground Zero": { edge: "#8a8f98", text: "#c8ccd1" },
  "Reserve": { edge: "#747d5a", text: "#bfc6ab" },
  "Lighthouse": { edge: "#587287", text: "#aebfc9" },
  "The Lab": { edge: "#567582", text: "#abc2cb" },
  "The Labyrinth": { edge: "#735f75", text: "#c2b4c4" },
  "Terminal": { edge: "#5e7572", text: "#b0c2bf" },
  "Any / Unknown": { edge: "#6b7280", text: "#c6ccd4" },
  "Anywhere": { edge: "#6b7280", text: "#c6ccd4" },
};

// Muted per-trader initial medallions.
const TRADER_META = {
  "Prapor": { init: "PR", color: "#7d6c5a" },
  "Therapist": { init: "TH", color: "#7e6568" },
  "Fence": { init: "FE", color: "#686c70" },
  "Skier": { init: "SK", color: "#5e727c" },
  "Peacekeeper": { init: "PK", color: "#5b7085" },
  "Mechanic": { init: "ME", color: "#756d5e" },
  "Ragman": { init: "RA", color: "#6b7565" },
  "Jaeger": { init: "JA", color: "#667160" },
  "Lightkeeper": { init: "LK", color: "#766d82" },
  "BTR Driver": { init: "BT", color: "#6c6960" },
  "Ref": { init: "RE", color: "#756679" },
};

// Bundled local trader portraits (High-Leverage cards only).
const TRADER_PORTRAITS = {
  "Prapor": "/assets/traders/prapor.webp",
  "Therapist": "/assets/traders/therapist.webp",
  "Fence": "/assets/traders/fence.webp",
  "Skier": "/assets/traders/skier.webp",
  "Peacekeeper": "/assets/traders/peacekeeper.webp",
  "Mechanic": "/assets/traders/mechanic.webp",
  "Ragman": "/assets/traders/ragman.webp",
  "Jaeger": "/assets/traders/jaeger.webp",
  "Lightkeeper": "/assets/traders/lightkeeper.webp",
};

// Bundled local map art (Anywhere intentionally has NO image).
const MAP_ART = {
  "Customs": { src: "/assets/maps/customs.webp", night: false },
  "Woods": { src: "/assets/maps/woods.webp", night: false },
  "Interchange": { src: "/assets/maps/interchange.webp", night: false },
  "Streets of Tarkov": { src: "/assets/maps/streets-of-tarkov.webp", night: false },
  "Shoreline": { src: "/assets/maps/shoreline.webp", night: false },
  "Factory": { src: "/assets/maps/factory.webp", night: false },
  "Night Factory": { src: "/assets/maps/factory.webp", night: true },
  "Reserve": { src: "/assets/maps/reserve.webp", night: false },
  "Lighthouse": { src: "/assets/maps/lighthouse.webp", night: false },
  "Ground Zero": { src: "/assets/maps/ground-zero.webp", night: false },
  "The Lab": { src: "/assets/maps/the-lab.webp", night: false },
  "The Labyrinth": { src: "/assets/maps/the-labyrinth.webp", night: false },
  "Terminal": { src: "/assets/maps/terminal.webp", night: false },
};

const MARKER_PATTERNS = [
  { re: /\bms\s?-?2000(?:\s+marker)?\b/i, label: "MS2000 Marker" },
  { re: /\bwi-?fi\s+camera\b/i, label: "Wi-Fi Camera" },
  { re: /\bsignal\s+jammer\b/i, label: "Signal Jammer" },
  { re: /\bleatherman\s+multitool\b|\bmultitool\b/i, label: "Multitool" },
  { re: /\bradio\s+transmitter\b|\bsacred\s+amulet\b/i, label: "Transmitter / Amulet" },
];
const GENERIC_MARKER_RE = /\b(marker|beacon|jammer|wi-?fi\s+camera)\b/i;

const ACTIVE_OBJ_RE = /\b(mark|marker|ms\s?-?2000|stash|plant|place|install|camera|jammer|beacon|locate|document|folder|package|drive|keycard|pick\s?up|visit|survive\s+and\s+extract|survive|extract\s+with|extract\s+from|find\s+the|inspect|reach|unlock|open)\b/i;
const PASSIVE_OBJ_RE = /\b(eliminate|kill|neutralize|headshot|shoot|hand\s+over|deliver|collect|obtain|find\s+in\s+raid|turn\s+in)\b/i;
const HEX24_RE = /^[0-9a-f]{24}$/i;

let S = null;
let activeView = "dispatch";
let selectedMap = null;
let lens = "all";
let dispatchLens = "priority"; // priority | zone | action | prep (NEW, separate from milestone `lens`)
let weightsOpen = false;
let dispatchClusterFilter = null;
let bgOpen = true;
let questArtMap = {};
let questArtLoaded = false;
let lastQuestArtSig = "";
const questDetailCache = new Map();
const dispatchRowCtx = new Map();
let openQuestDetailKey = null;
let openQuestDetailCtx = null;
let openQuestDetailSeq = 0;
const dispatchMapLoadingIds = new Set();
const dispatchMapMissingIds = new Set();
let unidOpen = false;
let unidHasAutoOpened = false;
let dailiesOpen = false;
let editingNoteKey = null;
let openStateKey = null;        // compact state picker popover currently open
let lootGroups = new Set(); // empty = All
let lootViewMode = "table"; // per-session: "table" | "grid"
// v2.19 Items: economy mode is a view over ONE unified table. ecoView
// "traders" forces the traders-only view even if the market is open;
// anything else follows the snapshot's flea_open state (manual override
// or a real flea event). showPreFleaEst adds the muted pre-flea
// estimate column in traders-only mode; off by default.
let ecoView = null;
let showPreFleaEst = false;
// v2.23 Items: the need sets are filters on the one loot list, not a
// stacked Watch For section. lootNeedSets holds the active set keys
// ("now" | "up"); empty = unfiltered. The derivation behind the sets
// is unchanged — see computeLootNeedSets().
const lootNeedSets = new Set();
let targetSel = null;
// v2.19 Targets master-detail: selected route per target (defaults to
// the server's closest route) and stepper expansion state (downstream
// steps expanded on click; the completed block's toggle).
let targetRouteSel = {};
let targetStepsOpen = new Set();
let lootNameQuery = "";
const LOOT_GROUP_LABELS = [
  ["all", "All"], ["key", "Keys"], ["barter", "Barter"], ["fuel", "Fuel"],
  ["food", "Food & Drink"], ["meds", "Meds"], ["ammo", "Ammo"],
  ["weap", "Weapons & Mods"], ["gear", "Gear"], ["other", "Other"],
];

function lootApiUrl() {
  // v2.23: while a need filter is active the client needs EVERY
  // priced row, not the top-200 by price — a needed item (canned
  // stew, bolts) would otherwise be trimmed by the ranking before
  // the filter ever sees it. The need filter itself keeps the
  // rendered list small.
  const limit = lootNeedSets.size ? 10000 : 200;
  if (!lootGroups.size) return `/api/loot?limit=${limit}`;
  const sorted = [...lootGroups].sort().join(",");
  return `/api/loot?limit=${limit}&group=${encodeURIComponent(sorted)}`;
}

async function fetchFilteredLoot() {
  const res = await fetch(lootApiUrl());
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  S.loot = await res.json();
}

async function toggleLootGroup(code) {
  if (code === "all") {
    if (!lootGroups.size) return;
    lootGroups.clear();
  } else if (lootGroups.has(code)) {
    lootGroups.delete(code);
  } else {
    lootGroups.add(code);
  }
  try {
    await fetchFilteredLoot();
    showError("");
  } catch (err) {
    showError(`Loot filter failed: ${err.message}`);
  }
  render();
}

function setLootViewMode(mode) {
  const next = mode === "grid" ? "grid" : "table";
  if (next === lootViewMode) return;
  lootViewMode = next;
  render();
}

function filterLootRowsByName(rows) {
  if (!Array.isArray(rows)) return [];
  let out = rows;
  // v2.23: an active need-set filter narrows the list first; the name
  // filter then composes on top of it (and of the category chips,
  // which the server already applied to loot.unified).
  if (lootNeedSets.size) {
    out = out.filter((r) => lootNeedContextFor(r) != null);
  }
  const q = lootNameQuery.trim().toLowerCase();
  if (!q) return out;
  return out.filter((r) => String(r?.name || r?.item || "").toLowerCase().includes(q));
}

function effectiveFlea(loot) {
  return !!(loot && loot.flea_open) && ecoView !== "traders";
}

function updateLootLists() {
  const loot = S?.loot && typeof S.loot === "object" ? S.loot : null;
  const wrap = $("#loot-unified-content");
  if (!wrap) return;
  const rows = filterLootRowsByName(loot?.unified);
  wrap.innerHTML = renderUnifiedLootHtml(rows, effectiveFlea(loot));
}
// v2.20A Tasks ledger filter/expansion state (per-session).
let tasksTraderFilter = "all";
let tasksStateFilter = "open";
let tasksMapFilter = "all";
let tasksTextFilter = "";
const tasksExpanded = new Set();
let sessionRawOpen = false;
let healthErrorsOpen = false;
let healthUnrecognizedOpen = false;
let searchOpen = false;
let searchActiveIdx = -1;
let searchLastMatches = [];
let searchNavEntries = [];
let questUniverseRaw = [];
let questUniverseLoaded = false;
let questSearchIndex = [];
let errorTimer = null;
let captureStatus = null;
let capturePending = false;
let capturePollTimer = null;
let capturePollInFlight = false;
let logsPickerPending = false;
let logsPickerMsg = "";
let logsPickerErr = "";
let logsPathFallbackOpen = false;
let logsPathInput = "";
const ACTIVITY_PAGE_SIZE = 20;
const activityDayExpanded = new Map();
const activityDayVisibleCount = new Map();
let settingsData = null;
let settingsLoaded = false;
const settingsPending = new Set();
let updateCheckPending = false;
let updateCheckResult = null;
let updateApplyState = null; // null | "pending" | "requested" | error string
// Maps view state (lazy-loaded only when the user opens Maps; zero cost otherwise).
let mapsList = null;
let mapsListLoaded = false;
let mapsListLoading = false;
let mapsListError = "";
let mapsListSig = "";
let mapsListStale = false;
let mapSelectedId = "woods";
const mapDataCache = new Map();
const mapDataSigs = new Map();
const mapDataStaleIds = new Set();
let lastDispatchStripSig = null;
let lastDispatchToolbarSig = null;
let lastDispatchBriefSig = null;
let lastDispatchRailSig = null;
let lastDispatchLogsBannerSig = null;
let lastHealthChipHtml = null;
let lastMapsSwitcherSig = null;
let lastMapsPackSig = null;
let lastMapsLegendSig = null;
let mapLoadingId = null;
let mapError = "";
let mapTraderFilter = "all";
let mapShowQuests = true;
// v2.28: extracts default ON, matching the server-side fresh-settings
// default (a stored pref still wins via applySettingsFromSnapshot).
let mapShowExtracts = true;
// Transits default ON, mirroring Quests and Extracts.
let mapShowTransits = true;
// v2.28: Factory floor selector + Reserve Bunkers toggle state. These
// only restyle the shipped SVG's own groups — pins are never filtered
// by floor (objectives carry no floor data).
let mapFactoryFloor = "Ground_Floor";
let mapReserveBunkers = true;
let mapSelectedPinKey = null;
let mapSelectedZoneIdx = 0;
let mapSelectedExtractId = null;
let mapSelectedTransitId = null;
let mapLoadedImageUrl = "";
let mapActiveSvg = null;
let mapActiveSvgViewBox = null;
let mapActiveSvgHost = null;
let mapSvgWantedUrl = "";
let mapAnimFrame = null;
let mapUseImgFallback = false;
const mapSvgCache = new Map();
let mapWired = false;
let mapDragState = null;
let mapResizeObs = null;
// v2.20B: Maps layer toggles persist their own state (server config via
// /api/settings); applied once from the first snapshot that carries them.
let mapsLayerPrefsApplied = false;
// v2.22: the Maps BRING strip collapse pref persists through the same
// settings store (shut by default, a one-line summary in its place).
// Applied once, like the layer prefs; after that the in-page toggle
// is the source of truth. (The Items Watch For collapse pref went
// away with the section itself in v2.23.)
let mapsBringOpen = false;
let collapsePrefsApplied = false;
// v2.20B: pack-strip key highlight on Maps (quest keys whose pins light up).
const mapHighlightQuestKeys = new Set();
let mapHighlightLabel = "";
// v2.20B: right-rail quest groups collapsed by the user.
const mapCollapsedQuests = new Set();
// v2.29: pin-cluster declutter state — the cluster (by member pin
// keys) currently fanned open on the canvas, the fitted scale the
// cluster math is anchored to, and the rail's cluster sections the
// user collapsed (keyed "<mapId>:<cluster name>").
let mapOpenCluster = null;
let mapFitScale = 0;
const mapCollapsedClusters = new Set();
// v2.29: rail section toggles — maps whose Skipped band is expanded
// (their skipped pins render muted), ride-along band, extracts rows.
const mapSkippedOpen = new Set();
let mapRideBandOpen = false;
let mapExtractsOpen = false;
let mapTransitsOpen = true;
// v2.20B: Dispatch "Open on Map" deep link target, resolved once the
// maps list has loaded.
let pendingMapName = "";
const mapViewState = {
  scale: 1,
  minScale: 0.5,
  maxScale: 6,
  tx: 0,
  ty: 0,
  baseW: 1000,
  baseH: 964,
  fitted: false,
};
const expandedOppKeys = new Set();
const packedItems = new Set();
// v2.29: BRING buckets expanded past the 12-chip cap (per variant+kind).
const expandedPackKinds = new Set();
// v2.29 (The Sweep): per-map SKIP state — Map<map name, Set<quest
// key>> of quests the player took OUT of a map's run. The run is
// every doable quest by default; Skip is the opt-out that replaces
// v2.25B's +Raid stacking (raid_stack is ignored, not converted —
// a stack meant "extra in," never "skip the rest"; the server store
// stays for compat). Seeded once from settings (raid_skip), written
// back through PATCH /api/settings, same discipline as raid_stack.
const raidSkip = new Map();
let raidSkipApplied = false;
// v2.29: per-map ARMED Conditional state — Map<map name, Set<quest
// key>> of special-entry quests (transit-in / night-only / kit
// conflict) the player armed into a map's run. Conditionals default
// OUT of pins and BRING; arming is the one surviving opt-in. Seeded
// once from settings (raid_armed), same discipline as raid_skip.
// (v2.26's maps_show_all scope choice is retired: there is one
// scope now — the sweep — so the client no longer reads or writes
// that store either.)
const raidArmed = new Map();
let raidArmedApplied = false;
const pendingKeys = new Set();
const pendingMappingKeys = new Set();
const pendingRepTraders = new Set();

const $ = (sel) => document.querySelector(sel);

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  }[c]));
}

function safeUrl(u) {
  if (!u) return "";
  try {
    const parsed = new URL(String(u));
    return parsed.protocol === "https:" || parsed.protocol === "http:" ? parsed.href : "";
  } catch {
    return "";
  }
}

function safeAssetUrl(u) {
  if (!u) return "";
  const s = String(u).trim();
  if (s.startsWith("/") && !s.startsWith("//")) return s;
  return safeUrl(s);
}

function slugify(name) {
  return String(name ?? "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

function isUnidentifiedQuest(q) {
  return !!(q && (q.unmapped_seasonal === true || q.unidentified || HEX24_RE.test(String(q.name || ""))));
}

function isUnmappedSeasonal(q) {
  return !!(q && (q.unmapped_seasonal === true || isUnidentifiedQuest(q)));
}

function isTurnInQuest(q) {
  return !!(q && (q.tstate === "turnin" || q.tstate === "turn_in"));
}

function isReadyToTurnIn(q) {
  if (!q || !isLiveQuest(q) || isUnidentifiedQuest(q)) return false;
  if (typeof q.ready_to_turn_in === "boolean") return q.ready_to_turn_in || isTurnInQuest(q);
  return isTurnInQuest(q) || (q.pct != null && Number(q.pct) >= 100);
}

function hasLeverageScore(q) {
  return q && typeof q.leverage === "number" && Number.isFinite(q.leverage) && !isUnmappedSeasonal(q);
}

function fmtLeverage(q) {
  return hasLeverageScore(q) ? q.leverage.toFixed(1) : "—";
}

function questDisplayName(q) {
  return isUnidentifiedQuest(q) ? "Unidentified seasonal task" : String(q.name || "");
}

function shortQuestId(q) {
  const raw = String(
    q?.id ||
      (HEX24_RE.test(String(q?.name || "")) ? q.name : "") ||
      (HEX24_RE.test(String(q?.key || "")) ? q.key : "") ||
      q?.short_id ||
      q?.name ||
      ""
  );
  if (raw.length > 11) {
    return `${raw.slice(0, 6)}\u2026${raw.slice(-4)}`;
  }
  return raw;
}

function mapAccentStyle(mapName) {
  const a = MAP_ACCENTS[mapName] || MAP_ACCENTS["Any / Unknown"];
  return `--map-accent:${a.edge};--map-accent-text:${a.text}`;
}

function renderTraderBadge(trader) {
  if (!trader) return "";
  const t = TRADER_META[trader] || { init: String(trader).slice(0, 2).toUpperCase(), color: "#5f6672" };
  return `<span class="trader-badge"><span class="trader-dot" style="--trader-bg:${t.color}" aria-hidden="true">${esc(t.init)}</span><span>${esc(trader)}</span></span>`;
}

function renderTraderDot(trader) {
  if (!trader) return "";
  const t = TRADER_META[trader] || { init: String(trader).slice(0, 2).toUpperCase(), color: "#5f6672" };
  return `<span class="trader-dot" style="--trader-bg:${t.color}" aria-hidden="true">${esc(t.init)}</span>`;
}

function renderTraderPortrait(trader) {
  if (!trader) return "";
  const src = TRADER_PORTRAITS[trader];
  if (!src) return renderTraderDot(trader);
  const t = TRADER_META[trader] || { init: String(trader).slice(0, 2).toUpperCase(), color: "#5f6672" };
  return `<span class="hl-portrait-wrap" title="${esc(trader)}">
    <img class="hl-portrait" src="${esc(src)}" alt="${esc(trader)}" loading="lazy">
    <span class="trader-dot hl-portrait-fallback hidden" style="--trader-bg:${t.color}" aria-hidden="true">${esc(t.init)}</span>
  </span>`;
}

function renderItemIcon(url) {
  const safe = safeUrl(url);
  if (!safe) return "";
  return `<img class="item-icon" src="${esc(safe)}" alt="" loading="lazy" decoding="async">`;
}

function fmtLocalDateTime(iso) {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return fmtTs(iso);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

function fmtDur(s) {
  if (s == null || !Number.isFinite(Number(s)) || Number(s) < 0) return "—";
  const sec = Math.round(Number(s));
  return `${Math.floor(sec / 60)}m ${String(sec % 60).padStart(2, "0")}s`;
}

// v2.20A: ONE timestamp format across the whole UI — the viewer's
// local timezone, "Dec 30, 10:45 PM" style. Raw UTC strings and mixed
// 12h/24h renderings are gone; every call site that used to print a
// `... UTC` string now renders through here (or fmtLocalDateTime,
// which is the same format).
function fmtTs(s) {
  if (!s) return "";
  const d = new Date(s);
  if (Number.isNaN(d.getTime())) return String(s).replace("T", " ").replace(/Z$/, "");
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

function fmtAgo(iso) {
  if (!iso) return "";
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return "";
  const sec = Math.max(0, Math.round((Date.now() - t) / 1000));
  if (sec < 60) return `${sec}s ago`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}m ago`;
  const hr = Math.floor(min / 60);
  if (hr < 48) return `${hr}h ago`;
  const days = Math.floor(hr / 24);
  return `${days}d ago`;
}

function plural(n, singular, pluralForm) {
  return `${n} ${n === 1 ? singular : (pluralForm || singular + "s")}`;
}

function showError(msg) {
  const bar = $("#err-bar");
  if (!bar) return;
  if (!msg) {
    bar.classList.add("hidden");
    bar.innerHTML = "";
    return;
  }
  bar.classList.remove("hidden");
  bar.innerHTML = `<span>${esc(msg)}</span><button type="button" id="err-dismiss">Dismiss</button>`;
  const btn = $("#err-dismiss");
  if (btn) btn.addEventListener("click", () => showError(""));
  clearTimeout(errorTimer);
  errorTimer = setTimeout(() => showError(""), 8000);
}

// ---------- Data helpers ----------
function isLiveQuest(q) {
  return q.state === "active" || q.state === "failed";
}

function isBlockedQuest(q) {
  if (!q) return false;
  if (q.state === "active" || q.state === "completed") return false;
  return q.tstate === "blocked" || q.blocked_kind === "hard" || q.blocked_kind === "soft";
}

function blockedKindOf(q) {
  if (!q) return null;
  if (q.state === "active" || q.state === "completed") return null;
  if (q.blocked_kind === "soft") return "soft";
  if (q.blocked_kind === "hard") return "hard";
  if (q.tstate === "blocked") return "hard";
  return null;
}

function blockedReasonText(q) {
  const kind = blockedKindOf(q);
  if (kind === "soft") {
    const keys = Array.isArray(q.blocked_keys) && q.blocked_keys.length
      ? q.blocked_keys
      : (Array.isArray(q.keys) ? q.keys : []);
    return keys.length
      ? `Needs ${keys.join(", ")} — check squad`
      : "Needs key — check squad";
  }
  return q.note ? q.note : "Blocked (level / prereq)";
}

function isRunnableQuest(q) {
  return isLiveQuest(q) && !isBlockedQuest(q);
}

// v2.24: quests with no map in their data (collect/kill-anywhere, hand-ins)
// get a first-class Dispatch slate named "Anywhere" instead of the old
// "Any / Unknown" error-bucket label.
// v2.25B: the Anywhere slate is REPLACED by objective-structure
// classification (see questClass): stash/menu actions get their own
// pinned slate, any-map progress quests become ride-along chips on
// every map's brief, and undocumented seasonals sit in Stash/Menu
// tagged. ANYWHERE_MAP survives as the Tasks label for mapless
// quests (questMapName) and for legacy snapshot buckets.
const ANYWHERE_MAP = "Anywhere";
const STASH_SLATE = "Stash / Menu";

function questMapName(q) {
  return q.map || ANYWHERE_MAP;
}

function questMapNames(q) {
  // v2.8: multi-map quests appear under each of their maps in Dispatch.
  const list = Array.isArray(q.maps) ? q.maps.filter((m) => typeof m === "string" && m) : [];
  return list.length ? list : [questMapName(q)];
}

// v2.20B: Night Factory is Factory. tarkov.dev models the night variant
// as its own map, which split one quest pool across two near-identical
// rows. Fold it everywhere a map name is consumed. (v2.24: genuinely
// night-required quests are identified by questRequiresNight() instead.)
function normalizeQuestMapName(name) {
  return name === "Night Factory" ? "Factory" : name;
}

// v2.24: honest night markers. Being listed on the Night Factory variant
// means a quest is AVAILABLE at night, not that night is required — the old
// availability-based "Night" badge read as a requirement and is gone.
// A quest is "Night only" only when its objective data itself demands
// nighttime: an explicit night condition in the objective text
// ("night-time Factory", "at night", "during the night") or a clock window
// that wraps midnight / starts in the evening / ends in the early morning
// (e.g. "during 21:00-06:00"). "Night Factory" mentions (availability) and
// equipment mentions ("night scope", "night vision") never count.
// v2.24.1: a small curated list (season_overrides.json `night_only_quests`)
// covers quests that are night-only in practice but state no time condition
// in their objective text; the server carries it into the snapshot as the
// per-quest `night_only` flag, honored here alongside the detection below.
const NIGHT_WINDOW_RE = /(\d{1,2}):(\d{2})\s*[-–—]\s*(\d{1,2}):(\d{2})/;

function questRequiresNight(q) {
  if (q?.night_only) return true;
  for (const raw of q?.objectives || []) {
    const t = String(raw || "").replace(/night factory/gi, " ");
    if (/night[-\s]?time/i.test(t) || /\bat night\b/i.test(t) || /\bduring the night\b/i.test(t)) {
      return true;
    }
    const m = t.match(NIGHT_WINDOW_RE);
    if (m) {
      const start = Number(m[1]) + Number(m[2]) / 60;
      const end = Number(m[3]) + Number(m[4]) / 60;
      if (end <= start || start >= 18 || end <= 7) return true;
    }
  }
  return false;
}

// v2.25B: mapless-quest classification. The server classifies from
// objective structure and stamps `quest_class` on the snapshot quest
// ("stash" | "ridealong" | "undocumented"); null means the quest has
// a map and is not classified. The fallback below only serves
// snapshots built by older binaries, deriving the same split from
// what those snapshots carry (FIR obligations, objective text).
function questClass(q) {
  const names = questMapNames(q).map(normalizeQuestMapName);
  // v2.29: a quest whose resolved maps include a real map is not
  // mapless, whatever a snapshot stamped on it (the server no longer
  // stamps a class when a map resolved — see state.rs; this guard
  // keeps pre-fix snapshots consistent too, so the client's
  // population and the map view agree: Who's in Charge Here is a
  // Streets quest, not an undocumented mapless one).
  if (names.some((m) => m !== ANYWHERE_MAP)) return null;
  const c = q?.quest_class;
  if (c === "stash" || c === "ridealong" || c === "undocumented") return c;
  const b = q?.bring && typeof q.bring === "object" ? q.bring : null;
  const bringEmpty = !b || ["keys", "fir_items", "items", "kit", "stash", "quest_items", "markers"]
    .every((k) => !(Array.isArray(b[k]) && b[k].length));
  const objs = Array.isArray(q?.objectives) ? q.objectives : [];
  if (!objs.length && bringEmpty) return "undocumented";
  const firs = (b?.fir_items || []).length || (q?.fir_items || []).length;
  if (firs > 0) return "ridealong";
  if (objs.some((o) => /eliminate|kill|destroy/i.test(String(o || "")))) return "ridealong";
  return "stash";
}

function isMaplessQuest(q) {
  return questClass(q) !== null;
}

// v2.25B: the one-line action digest. Server-built from structured
// objective fields only (q.digest); the fallback is the shortened
// first objective — text is never dressed up as structure.
function questDigest(q) {
  if (q?.digest) return String(q.digest);
  const first = (q?.objectives || []).find((o) => String(o || "").trim());
  if (!first) return "";
  const t = String(first).trim();
  return t.length > 90 ? `${t.slice(0, 90).trimEnd()}…` : t;
}

// v2.25B: why a quest is NOT freely stackable on this map — a
// transit that starts on another map, a night-only requirement, or
// a kit/armor condition from its structured objectives. Returns the
// label to print, or null when the quest stacks cleanly.
function questConflict(q, mapName) {
  const objs = Array.isArray(q?.obj_struct) ? q.obj_struct : [];
  for (const o of objs) {
    if (o?.type === "extract" && o?.transit) {
      const dep = (o.maps || [])[0];
      if (dep && dep !== mapName) return `Transit: ${dep} → ${mapName}`;
    }
  }
  if (questRequiresNight(q)) return "Night only";
  const kit = (q?.bring?.kit || []).map((k) => k?.name || k?.item).filter(Boolean);
  if (kit.length) return `Kit: ${kit[0]}`;
  const wearing = [...new Set(objs.flatMap((o) => o?.wearing || []))];
  if (wearing.length) return `Kit: ${wearing.slice(0, 2).join(" + ")}`;
  const notWearing = [...new Set(objs.flatMap((o) => o?.not_wearing || []))];
  if (notWearing.length >= 5 && notWearing.every((n) => /armor|armour|carrier|rig|vest/i.test(n))) {
    return "Kit: No armor";
  }
  if (notWearing.length) return `Kit: no ${notWearing[0]}`;
  return null;
}

function questMilestone(q) {
  const slug = slugify(q.name);
  if (KAPPA_SLUGS.has(slug)) return "kappa";
  if (LIGHTKEEPER_SLUGS.has(slug)) return "lightkeeper";
  return null;
}

function matchesLens(q) {
  if (lens === "all") return false;
  const ms = questMilestone(q);
  if (lens === "kappa") return ms === "kappa";
  if (lens === "lightkeeper") return ms === "lightkeeper";
  return false;
}

function unlockWeight(q) {
  const n = Number(q.unlocks);
  return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
}

function detectMarkers(q) {
  const text = [...(q.objectives || []), q.note || ""].join(" ");
  if (!text.trim()) return [];
  const found = [];
  for (const pat of MARKER_PATTERNS) {
    if (pat.re.test(text)) found.push(pat.label);
  }
  if (!found.length && GENERIC_MARKER_RE.test(text)) {
    found.push("Marker / beacon");
  }
  return found;
}

function isPassiveQuest(q) {
  if (!isRunnableQuest(q)) return false;
  if (isTurnInQuest(q)) return false;
  if (typeof q.passive === "boolean") return q.passive;
  if (q.tstate === "almost") return false;
  if (q.note && q.note.trim()) return false;
  if (unlockWeight(q) > 0) return false;
  if (matchesLens(q)) return false;
  if ((q.keys || []).length > 0) return false;
  if (detectMarkers(q).length > 0) return false;
  const objs = q.objectives || [];
  if (!objs.length) return false;
  return objs.every((o) => {
    const t = String(o || "");
    return PASSIVE_OBJ_RE.test(t) && !ACTIVE_OBJ_RE.test(t);
  });
}

function tstatePriority(ts) {
  if (ts === "turnin" || ts === "turn_in") return 0;
  if (ts === "almost") return 1;
  return 2;
}

function compareLeverage(a, b) {
  const ha = hasLeverageScore(a);
  const hb = hasLeverageScore(b);
  if (ha && hb) {
    if (b.leverage !== a.leverage) return b.leverage - a.leverage;
    const ua = unlockWeight(a), ub = unlockWeight(b);
    if (ua !== ub) return ub - ua;
    return questDisplayName(a).localeCompare(questDisplayName(b));
  }
  if (ha !== hb) return ha ? -1 : 1;

  const ma = matchesLens(a) ? 0 : 1;
  const mb = matchesLens(b) ? 0 : 1;
  if (ma !== mb) return ma - mb;

  const sig = (q) => (unlockWeight(q) > 0 || q.tstate === "almost" || isTurnInQuest(q) || !!(q.note && q.note.trim())) ? 0 : 1;
  const sa = sig(a), sb = sig(b);
  if (sa !== sb) return sa - sb;

  const ua = unlockWeight(a), ub = unlockWeight(b);
  if (ua !== ub) return ub - ua;

  const ta = tstatePriority(a.tstate), tb = tstatePriority(b.tstate);
  if (ta !== tb) return ta - tb;

  const na = a.note && a.note.trim() ? 0 : 1;
  const nb = b.note && b.note.trim() ? 0 : 1;
  if (na !== nb) return na - nb;

  return questDisplayName(a).localeCompare(questDisplayName(b));
}

function compareOpportunistic(a, b) {
  const pa = isPassiveQuest(a) ? 1 : 0;
  const pb = isPassiveQuest(b) ? 1 : 0;
  if (pa !== pb) return pa - pb;
  const ha = hasLeverageScore(a);
  const hb = hasLeverageScore(b);
  if (ha && hb && b.leverage !== a.leverage) return b.leverage - a.leverage;
  if (ha !== hb) return ha ? -1 : 1;
  const ua = unlockWeight(a), ub = unlockWeight(b);
  if (ua !== ub) return ub - ua;
  const ta = tstatePriority(a.tstate), tb = tstatePriority(b.tstate);
  if (ta !== tb) return ta - tb;
  return questDisplayName(a).localeCompare(questDisplayName(b));
}

function buildUnlockChain(q) {
  const u = unlockWeight(q);
  if (!q.next_name && u === 0) return "";
  const parts = [questDisplayName(q)];
  const seen = new Set([questDisplayName(q).toLowerCase()]);
  const byName = new Map();
  for (const item of S?.quests || []) {
    if (item.name) byName.set(String(item.name).toLowerCase(), item);
  }
  let nextName = q.next_name || null;
  let hops = 0;
  while (nextName && hops < 6) {
    const low = String(nextName).toLowerCase();
    if (seen.has(low)) break;
    seen.add(low);
    parts.push(nextName);
    hops += 1;
    const nextQuest = byName.get(low);
    nextName = nextQuest?.next_name || null;
  }
  const chainStr = parts.join(" → ");
  if (u > hops) {
    return `${chainStr} (unlocks +${u} total)`;
  }
  return `${chainStr} (unlocks +${u})`;
}

function lastRaidByMap() {
  const out = new Map();
  for (const m of S?.maps || []) {
    if (m.last_raid_utc) out.set(m.map, m.last_raid_utc);
  }
  for (const r of S?.raids || []) {
    const m = normalizeQuestMapName(r.map || ANYWHERE_MAP);
    if (!r.start_utc) continue;
    const prev = out.get(m);
    if (!prev || r.start_utc > prev) out.set(m, r.start_utc);
  }
  return out;
}

function unidentifiedQuests() {
  return (S?.quests || []).filter(isUnidentifiedQuest);
}

// v2.18: max-dominant map importance — the map's highest ready-quest
// leverage counts in full; each remaining ready quest is discounted by
// gamma^rank (gamma = 0.65, the leverage model's gamma). Mirrors
// map_importance() in src/state.rs — keep the two in sync.
function mapImportance(levs) {
  const sorted = levs.filter((v) => Number.isFinite(v)).sort((a, b) => b - a);
  let score = 0;
  let w = 1;
  for (const v of sorted) {
    score += v * w;
    w *= 0.65;
  }
  return Math.round(score * 10) / 10;
}

function computeMaps() {
  const recency = lastRaidByMap();
  const byMap = new Map();
  for (const q of S?.quests || []) {
    if (!isLiveQuest(q)) continue;
    // Quarantined unidentified quests are excluded from all map counts/summaries.
    if (isUnidentifiedQuest(q)) continue;
    // v2.25B: mapless quests are no longer bucketed under a slate —
    // they surface as the Stash/Menu slate and the ride-along band.
    if (isMaplessQuest(q)) continue;
    // v2.20B: fold Night Factory into Factory (see normalizeQuestMapName);
    // dedupe after folding so a day+night quest counts once.
    for (const m of [...new Set(questMapNames(q).map(normalizeQuestMapName))]) {
      if (!byMap.has(m)) {
        byMap.set(m, {
          map: m,
          runnable: [],
          blocked: [],
          unlock_sum: 0,
          unlock_max: 0,
          levs: [],
          keyCount: 0,
          firCount: 0,
          markerCount: 0,
          milestoneCount: 0,
          last_raid_utc: recency.get(m) || null,
        });
      }
      const entry = byMap.get(m);
      if (isBlockedQuest(q)) {
        entry.blocked.push(q);
      } else {
        entry.runnable.push(q);
        const u = unlockWeight(q);
        entry.unlock_sum += u;
        if (u > entry.unlock_max) entry.unlock_max = u;
        const lev = Number(q.leverage);
        entry.levs.push(Number.isFinite(lev) ? lev : 0);
        entry.keyCount += (q.keys || []).length;
        entry.firCount += (q.fir_items || []).length;
        // v2.25B: real marker requirements from the bring derivation
        // when the snapshot carries them; text detection only for
        // snapshots built before the marker extraction existed.
        entry.markerCount += (Array.isArray(q.bring?.markers) ? q.bring.markers : detectMarkers(q)).length;
        if (matchesLens(q)) entry.milestoneCount += 1;
      }
    }
  }
  // v2.18: order by importance (max-dominant leverage of ready quests),
  // ready count as tiebreak. Row numbers are unchanged — only the order.
  // (v2.24 pinned an Anywhere slate after the real maps; v2.25B
  // removed the slate — mapless quests never enter these buckets.)
  return [...byMap.values()]
    .map((e) => ({ ...e, importance: mapImportance(e.levs) }))
    .sort((a, b) => {
      if (b.importance !== a.importance) return b.importance - a.importance;
      if (b.runnable.length !== a.runnable.length) return b.runnable.length - a.runnable.length;
      return a.map.localeCompare(b.map);
    });
}

// ---------- Item search dropdown (uses S.item_index from backend) ----------
function resolveItemIndexIcon(id, icon) {
  if (icon === undefined || icon === null) {
    return S?.item_icon_base ? `${S.item_icon_base}${id}-icon.webp` : "";
  }
  return icon ? String(icon) : "";
}

function parseItemIndexEntry(entry) {
  if (!Array.isArray(entry) || entry.length < 2) return null;
  const id = String(entry[0] ?? "");
  const name = String(entry[1] ?? "");
  const iconRaw = entry.length >= 3 ? entry[2] : undefined;
  const needsRaw = entry.length >= 4 && Array.isArray(entry[3]) ? entry[3] : [];
  const needs = needsRaw
    .map((n) => ({
      quest: String(n?.quest || ""),
      count: Number(n?.count) > 0 ? Number(n.count) : 1,
      ahead: !!n?.ahead,
      blocked: !!n?.blocked,
    }))
    .filter((n) => n.quest);
  const hideoutRaw = entry.length >= 5 && Array.isArray(entry[4]) ? entry[4] : [];
  const hideoutNeeds = hideoutRaw
    .map((h) => ({
      station: String(h?.station || ""),
      next_level: h?.next_level != null && Number.isFinite(Number(h.next_level)) ? Number(h.next_level) : null,
      count: Number(h?.count) > 0 ? Number(h.count) : 1,
    }))
    .filter((h) => h.station);
  const futureRaw = entry.length >= 6 && Array.isArray(entry[5]) ? entry[5] : [];
  const futureNeeds = futureRaw
    .map((n) => ({
      quest: String(n?.quest || ""),
      quest_id: String(n?.quest_id || ""),
      count: Number(n?.count) > 0 ? Number(n.count) : 1,
      kind: String(n?.kind || "item"),
      fir: !!n?.fir,
      distance: n?.distance != null && Number.isFinite(Number(n.distance)) ? Number(n.distance) : null,
    }))
    .filter((n) => n.quest)
    .sort((a, b) => {
      const da = a.distance == null ? 9999 : a.distance;
      const db = b.distance == null ? 9999 : b.distance;
      return da - db || a.quest.localeCompare(b.quest);
    });
  return {
    id,
    name,
    icon: resolveItemIndexIcon(id, iconRaw),
    needs,
    hideoutNeeds,
    futureNeeds,
  };
}

function splitItemQuestNeeds(item) {
  const activeNeeds = [];
  const aheadNeeds = [];
  for (const n of item.needs || []) {
    if (n.ahead) aheadNeeds.push(n);
    else activeNeeds.push(n);
  }
  const futureList = [...(item.futureNeeds || [])];
  for (const n of aheadNeeds) {
    if (!futureList.some((f) => f.quest === n.quest)) {
      futureList.push({ quest: n.quest, count: n.count, kind: "item", fir: false, distance: null });
    }
  }
  return { activeNeeds, hideoutNeeds: item.hideoutNeeds || [], futureNeeds: futureList };
}

function itemVerdictClass(item) {
  const { activeNeeds, hideoutNeeds, futureNeeds } = splitItemQuestNeeds(item);
  if (activeNeeds.length > 0) return "keep";
  if (hideoutNeeds.length > 0) return "hideout";
  if (futureNeeds.length > 0) return "future";
  return "sell";
}

function formatHideoutNeedLine(h) {
  const lvl = h.next_level != null ? h.next_level : "";
  const target = lvl !== "" ? `${h.station} ${lvl}` : h.station;
  return `Needed for ${target} (×${h.count})`;
}

function formatItemVerdictText(item) {
  const { activeNeeds, hideoutNeeds, futureNeeds } = splitItemQuestNeeds(item);
  if (activeNeeds.length > 0) {
    return `KEEP FOR QUEST — ${activeNeeds.map((n) => `${n.count} for ${n.quest}`).join(", ")}`;
  }
  if (hideoutNeeds.length > 0) {
    return `KEEP FOR HIDEOUT — ${hideoutNeeds.map(formatHideoutNeedLine).join(" · ")}`;
  }
  if (futureNeeds.length > 0) {
    const first = futureNeeds[0];
    const distTag = first.distance != null ? (first.distance <= 1 ? " (next)" : ` (+${first.distance})`) : "";
    return `KEEP FOR FUTURE — ${first.quest}${distTag}`;
  }
  return "SAFE TO SELL";
}

function searchItemIndex(query) {
  const q = query.trim().toLowerCase();
  if (!q || !Array.isArray(S?.item_index)) return [];
  const hits = [];
  for (const raw of S.item_index) {
    const item = parseItemIndexEntry(raw);
    if (!item) continue;
    const nameLow = item.name.toLowerCase();
    const idLow = item.id.toLowerCase();
    if (!nameLow.includes(q) && !idLow.includes(q)) continue;
    const rank = nameLow === q ? 0 : (nameLow.startsWith(q) ? 1 : (idLow === q ? 2 : 3));
    hits.push({ item, rank });
  }
  hits.sort((a, b) => {
    if (a.rank !== b.rank) return a.rank - b.rank;
    const priority = (it) => {
      const { activeNeeds, hideoutNeeds, futureNeeds } = splitItemQuestNeeds(it);
      if (activeNeeds.length > 0) return 0;
      if (hideoutNeeds.length > 0) return 1;
      if (futureNeeds.length > 0) return 2;
      return 3;
    };
    const an = priority(a.item);
    const bn = priority(b.item);
    if (an !== bn) return an - bn;
    return a.item.name.localeCompare(b.item.name);
  });
  return hits.slice(0, 8).map((h) => h.item);
}

function buildQuestSearchIndex() {
  const byId = new Map();
  const byKey = new Map();
  if (Array.isArray(S?.quests)) {
    for (const q of S.quests) {
      if (!q) continue;
      if (q.id) byId.set(String(q.id), q);
      if (q.key) byKey.set(String(q.key).toLowerCase(), q);
    }
  }
  const idx = [];
  for (const raw of questUniverseRaw) {
    if (!raw || !raw.name) continue;
    const id = raw.id ? String(raw.id) : "";
    const key = raw.key ? String(raw.key) : slugify(raw.name);
    const sq = (id && byId.get(id)) || (key && byKey.get(key.toLowerCase())) || null;
    let status = "";
    if (sq?.state === "active") status = "Active";
    else if (sq?.state === "completed") status = "Done";
    const maps = Array.isArray(raw.maps) ? raw.maps.filter((m) => typeof m === "string" && m) : [];
    const map = (typeof raw.map === "string" && raw.map) ? raw.map : (maps[0] || "");
    idx.push({
      id,
      key,
      name: String(raw.name),
      nameLow: String(raw.name).toLowerCase(),
      trader: raw.trader ? String(raw.trader) : "",
      map,
      maps,
      wiki: raw.wiki ? String(raw.wiki) : "",
      kappa_required: raw.kappa_required === true,
      lightkeeper_required: raw.lightkeeper_required === true,
      status,
    });
  }
  questSearchIndex = idx;
}

async function fetchQuestIndex(force = false) {
  if (questUniverseLoaded && !force) return questUniverseRaw;
  try {
    const r = await fetch("/api/quest-index");
    if (r.ok) {
      const data = await r.json();
      questUniverseRaw = Array.isArray(data?.quests) ? data.quests : [];
      questUniverseLoaded = true;
      buildQuestSearchIndex();
      if (searchOpen && $("#item-check")?.value.trim()) {
        renderItemVerdict({ open: true });
      }
    }
  } catch {
    // Optional; item search continues working unchanged.
  }
  return questUniverseRaw;
}

function searchQuestIndex(query) {
  const q = String(query || "").trim().toLowerCase();
  if (!q || !questSearchIndex.length) return [];
  const hits = [];
  for (const entry of questSearchIndex) {
    const idx = entry.nameLow.indexOf(q);
    if (idx === -1) continue;
    const rank = entry.nameLow === q ? 0 : (idx === 0 ? 1 : 2);
    hits.push({ entry, rank });
  }
  hits.sort((a, b) => {
    if (a.rank !== b.rank) return a.rank - b.rank;
    return a.entry.name.localeCompare(b.entry.name);
  });
  return hits.slice(0, 8).map((h) => h.entry);
}

function renderSearchQuestThumb(entry) {
  const file = questArtFileFor(entry);
  const init = traderInitialsFor(entry?.trader);
  const color = TRADER_META[entry?.trader]?.color || "#3a3f4a";
  if (file) {
    return `<span class="search-q-thumb has-art" style="--thumb-accent:${color}" data-trader-init="${esc(init)}" aria-hidden="true"><img class="d-row-thumb-img" src="/data/${esc(file)}" alt="" loading="lazy" decoding="async"></span>`;
  }
  return `<span class="search-q-thumb is-fallback" style="--thumb-accent:${color}" data-trader-init="${esc(init)}" aria-hidden="true"><span class="d-row-thumb-fallback">${esc(init)}</span></span>`;
}

function openQuestFromSearch(entry) {
  if (!entry) return;
  closeItemResults();
  const liveQ = Array.isArray(S?.quests)
    ? S.quests.find((q) => (entry.id && q.id && String(q.id) === String(entry.id)) || (entry.key && q.key === entry.key))
    : null;
  if (liveQ && isLiveQuest(liveQ)) {
    const stored = dispatchRowCtx.get(liveQ.key);
    if (stored) {
      openQuestDetail(liveQ.key);
    } else {
      const isRide = questClass(liveQ) === "ridealong";
      const isSt = questClass(liveQ) === "stash";
      const primaryMap = entry.map || (entry.maps && entry.maps[0]) || null;
      openQuestDetail(liveQ.key, {
        mapName: (isRide || isSt) ? null : primaryMap,
        rideAlong: isRide,
        isStash: isSt,
        conflict: primaryMap ? questConflict(liveQ, primaryMap) : null,
      });
    }
    return;
  }
  const qKey = liveQ?.key || entry.key || entry.id;
  if (!qKey) return;
  const primaryMap = entry.map || (entry.maps && entry.maps[0]) || null;
  openQuestDetailKey = qKey;
  openQuestDetailCtx = {
    mapName: primaryMap,
    nonActive: true,
    searchEntry: entry,
    statusLabel: entry.status || "",
  };
  const mySeq = ++openQuestDetailSeq;
  renderQuestDetailOverlay();
  document.querySelectorAll("#raid-brief .d-row.is-selected").forEach((el) => el.classList.remove("is-selected"));
  const detailArg = { id: entry.id || liveQ?.id || "", key: qKey };
  fetchQuestDetail(detailArg).then(() => {
    if (mySeq !== openQuestDetailSeq || openQuestDetailKey !== qKey) return;
    renderQuestDetailOverlay();
  });
  if (primaryMap && primaryMap !== STASH_SLATE && !dispatchMapDataForName(primaryMap)) {
    ensureDispatchMapData(primaryMap).then(() => {
      if (mySeq === openQuestDetailSeq && openQuestDetailKey === qKey) renderQuestDetailOverlay();
    });
  }
}

function closeItemResults() {
  searchOpen = false;
  searchActiveIdx = -1;
  const list = $("#item-results");
  const input = $("#item-check");
  if (list) list.classList.add("hidden");
  if (input) input.setAttribute("aria-expanded", "false");
}

function renderItemResultIcon(url) {
  const safe = safeUrl(url);
  if (!safe) {
    return `<span class="item-result-icon" aria-hidden="true"><span class="item-result-fallback"></span></span>`;
  }
  return `<span class="item-result-icon" aria-hidden="true"><img class="item-result-img" src="${esc(safe)}" alt="" loading="lazy" decoding="async"><span class="item-result-fallback hidden"></span></span>`;
}

function renderItemVerdict(options = {}) {
  const input = $("#item-check");
  const out = $("#item-verdict");
  const list = $("#item-results");
  if (!input || !out) return;
  const query = input.value.trim();
  if (!query || !S) {
    out.textContent = "";
    out.className = "verdict";
    searchLastMatches = [];
    searchNavEntries = [];
    closeItemResults();
    if (list) list.innerHTML = "";
    return;
  }

  const matches = searchItemIndex(query);
  const questMatches = searchQuestIndex(query);
  searchLastMatches = matches;
  searchNavEntries = [
    ...matches.map((item) => ({ kind: "item", item })),
    ...questMatches.map((quest) => ({ kind: "quest", quest })),
  ];
  if (searchActiveIdx >= searchNavEntries.length) searchActiveIdx = -1;

  if (!matches.length) {
    if (questMatches.length > 0) {
      out.textContent = "";
      out.className = "verdict";
    } else {
      out.textContent = "No matching item";
      out.className = "verdict none";
    }
  } else {
    const top = matches[0];
    const vText = formatItemVerdictText(top);
    const vCls = itemVerdictClass(top);
    out.textContent = `${top.name} — ${vText}`;
    out.className = `verdict ${vCls}`;
  }

  if (!list) return;
  if (options.open === true) searchOpen = true;
  if (options.open === false) searchOpen = false;

  if (!searchOpen) {
    list.classList.add("hidden");
    input.setAttribute("aria-expanded", "false");
    return;
  }

  input.setAttribute("aria-expanded", "true");
  list.classList.remove("hidden");

  if (!matches.length && !questMatches.length) {
    list.innerHTML = `<div class="item-result-empty" role="option" aria-selected="false">No matching items or quests</div>`;
    return;
  }

  const sections = [];
  if (matches.length) {
    const itemRows = matches.map((item, idx) => {
      const { activeNeeds, hideoutNeeds, futureNeeds } = splitItemQuestNeeds(item);
      const lines = [];
      if (activeNeeds.length > 0) {
        const qText = `KEEP FOR QUEST — ${activeNeeds.map((n) => `${n.count} for ${n.quest}`).join(", ")}`;
        lines.push(`<span class="item-result-verdict keep">${esc(qText)}</span>`);
      }
      if (hideoutNeeds.length > 0) {
        for (const h of hideoutNeeds) {
          lines.push(`<span class="item-result-verdict hideout">${esc(`KEEP FOR HIDEOUT — ${formatHideoutNeedLine(h)}`)}</span>`);
        }
      }
      if (futureNeeds.length > 0) {
        const fText = futureNeeds.slice(0, 3).map((n) => {
          const d = n.distance != null ? (n.distance <= 1 ? " (next)" : ` (+${n.distance})`) : "";
          return `${n.quest}${n.count > 1 ? ` ×${n.count}` : ""}${d}`;
        }).join(", ");
        lines.push(`<span class="item-result-verdict future">${esc(`KEEP FOR FUTURE — ${fText}`)}</span>`);
      }
      if (!activeNeeds.length && !hideoutNeeds.length && !futureNeeds.length) {
        lines.push(`<span class="item-result-verdict sell">SAFE TO SELL</span>`);
      }
      const activeCls = idx === searchActiveIdx ? " active" : "";
      return `<div class="item-result-row${activeCls}" role="option" aria-selected="${idx === searchActiveIdx ? "true" : "false"}" data-nav-idx="${idx}" data-item-idx="${idx}">
        ${renderItemResultIcon(item.icon)}
        <span class="item-result-name">${esc(item.name)}</span>
        <span class="item-result-verdicts">${lines.join("")}</span>
      </div>`;
    }).join("");
    sections.push(`<div class="search-group"><div class="search-group-hdr" role="presentation">Items</div>${itemRows}</div>`);
  }

  if (questMatches.length) {
    const baseIdx = matches.length;
    const questRows = questMatches.map((entry, qi) => {
      const navIdx = baseIdx + qi;
      const activeCls = navIdx === searchActiveIdx ? " active" : "";
      const metaParts = [];
      if (entry.trader) metaParts.push(esc(entry.trader));
      if (entry.map) metaParts.push(esc(entry.map));
      const statusHtml = entry.status
        ? `<span class="search-q-status ${entry.status === "Active" ? "is-active" : "is-done"}">${esc(entry.status)}</span>`
        : "";
      return `<div class="search-q-row${activeCls}" role="option" aria-selected="${navIdx === searchActiveIdx ? "true" : "false"}" data-nav-idx="${navIdx}" data-quest-idx="${qi}">
        ${renderSearchQuestThumb(entry)}
        <span class="search-q-body">
          <span class="search-q-top">
            <span class="search-q-name">${esc(entry.name)}</span>
            ${statusHtml}
          </span>
          ${metaParts.length ? `<span class="search-q-meta">${metaParts.join(" · ")}</span>` : ""}
        </span>
      </div>`;
    }).join("");
    sections.push(`<div class="search-group"><div class="search-group-hdr" role="presentation">Quests</div>${questRows}</div>`);
  }

  list.innerHTML = sections.join("");

  if (searchActiveIdx >= 0) {
    const activeEl = list.querySelector(`[data-nav-idx="${searchActiveIdx}"]`);
    if (activeEl) activeEl.scrollIntoView({ block: "nearest" });
  }

  list.querySelectorAll("[data-nav-idx]").forEach((row) => {
    row.addEventListener("mousedown", (e) => {
      e.preventDefault();
      const navIdx = Number(row.dataset.navIdx);
      const picked = searchNavEntries[navIdx];
      if (!picked) return;
      if (picked.kind === "item") {
        input.value = picked.item.name;
        searchActiveIdx = -1;
        renderItemVerdict({ open: false });
      } else if (picked.kind === "quest") {
        openQuestFromSearch(picked.quest);
      }
    });
  });
}

// ---------- API ----------
async function fetchSnapshot(url, opts) {
  const r = await fetch(url, opts);
  let data = null;
  try {
    data = await r.json();
  } catch {
    data = null;
  }
  if (!r.ok) {
    throw new Error(data?.error || `HTTP ${r.status}`);
  }
  if (data?.error) {
    throw new Error(data.error);
  }
  return data;
}

function atomicReplaceHtml(el, html) {
  if (!el) return;
  const tpl = document.createElement("template");
  tpl.innerHTML = html;
  const prevScroll = el.scrollTop;
  el.replaceChildren(tpl.content);
  if (el.scrollTop !== prevScroll) el.scrollTop = prevScroll;
}

function resetDispatchRenderSigs() {
  lastDispatchStripSig = null;
  lastDispatchToolbarSig = null;
  lastDispatchBriefSig = null;
  lastDispatchRailSig = null;
}

function resetMapsRenderSigs() {
  lastMapsSwitcherSig = null;
  lastMapsPackSig = null;
  lastMapsLegendSig = null;
}

function markMapsCacheStaleAndRevalidate() {
  dispatchMapMissingIds.clear();
  mapsListStale = true;
  for (const id of mapDataCache.keys()) mapDataStaleIds.add(id);
  if (activeView === "maps") {
    ensureMapsLoaded(true, { revalidate: true });
  } else if (activeView === "dispatch" && selectedMap && selectedMap !== STASH_SLATE) {
    ensureDispatchMapData(selectedMap, { revalidate: true });
  }
}

async function load(url = "/api/snapshot", opts) {
  try {
    S = await fetchSnapshot(url, opts);
    if (!questArtLoaded) fetchQuestArt();
    if (!questUniverseLoaded) fetchQuestIndex();
    else buildQuestSearchIndex();
    if (S?.capture && typeof S.capture === "object") {
      captureStatus = S.capture;
    }
    applySettingsFromSnapshot(S);
    if (lootGroups.size > 0 || lootNeedSets.size > 0) {
      try { await fetchFilteredLoot(); } catch { /* keep snapshot loot */ }
    }
    showError("");
    render();
    markMapsCacheStaleAndRevalidate();
    syncCapturePolling();
  } catch (err) {
    showError(`Failed to load snapshot: ${err.message}`);
  }
}

function currentCapture() {
  const base = captureStatus && typeof captureStatus === "object"
    ? captureStatus
    : (S?.capture && typeof S.capture === "object" ? S.capture : null);
  const wallet = (base && Object.prototype.hasOwnProperty.call(base, "wallet"))
    ? (base.wallet && typeof base.wallet === "object" ? base.wallet : null)
    : (S?.wallet && typeof S.wallet === "object" ? S.wallet : null);
  return {
    enabled: !!(base && base.enabled),
    running: !!(base && base.running),
    eft_window_found: !!(base && base.eft_window_found),
    eft_foreground: !!(base && base.eft_foreground),
    raid_suspended: !!(base && base.raid_suspended),
    ocr_backend: base?.ocr_backend || "",
    last_read_utc: base?.last_read_utc || null,
    last_screen: base?.last_screen || null,
    last_standings_utc: base?.last_standings_utc || S?.standings_captured_utc || null,
    wallet,
    last_note: base?.last_note || null,
    last_error: base?.last_error || null,
  };
}

function fmtCurrencyInt(n) {
  const v = Number(n);
  return Number.isFinite(v) && v >= 0 ? Math.round(v).toLocaleString("en-US") : "—";
}

function fmtCaptureTime(iso) {
  if (!iso) return "never";
  return fmtLocalDateTime(iso) || "never";
}

function isValidTimestamp(iso) {
  if (!iso) return false;
  return !Number.isNaN(Date.parse(iso));
}

function fmtWalletTime(iso) {
  if (!isValidTimestamp(iso)) return "unknown";
  const abs = fmtLocalDateTime(iso);
  const ago = fmtAgo(iso);
  if (abs && ago) return `${abs} · ${ago}`;
  return abs || ago || "unknown";
}

function syncCapturePolling() {
  // v2.20A: capture status is displayed in Settings (it used to be
  // Session), so Settings is the view that polls for live status.
  const shouldPoll = activeView === "settings" || currentCapture().enabled;
  if (shouldPoll && !capturePollTimer) {
    capturePollTimer = setInterval(() => {
      if (activeView === "settings" || currentCapture().enabled) {
        fetchCaptureStatus();
      } else {
        syncCapturePolling();
      }
    }, 5000);
  } else if (!shouldPoll && capturePollTimer) {
    clearInterval(capturePollTimer);
    capturePollTimer = null;
  }
}

async function fetchCaptureStatus() {
  if (capturePollInFlight || capturePending) return;
  capturePollInFlight = true;
  try {
    const prevReadUtc = S?.capture?.last_read_utc || captureStatus?.last_read_utc || null;
    const prevWalletUtc = S?.capture?.wallet?.captured_utc || captureStatus?.wallet?.captured_utc || S?.wallet?.captured_utc || null;
    const prevStandingsUtc = S?.capture?.last_standings_utc || captureStatus?.last_standings_utc || S?.standings_captured_utc || null;
    const r = await fetch("/api/capture");
    if (!r.ok) return;
    const data = await r.json();
    if (!data || typeof data !== "object" || data.error) return;
    captureStatus = data;
    if (S) {
      S.capture = data;
      if (Object.prototype.hasOwnProperty.call(data, "wallet")) {
        S.wallet = data.wallet || null;
      }
    }
    const readChanged = !!(data.last_read_utc && data.last_read_utc !== prevReadUtc);
    const nextWalletUtc = data.wallet?.captured_utc || null;
    const walletChanged = !!(nextWalletUtc && nextWalletUtc !== prevWalletUtc);
    const standingsChanged = !!(data.last_standings_utc && data.last_standings_utc !== prevStandingsUtc);
    if (readChanged || walletChanged || standingsChanged) {
      await load();
    } else if (activeView === "settings") {
      renderCaptureSection();
    }
    syncCapturePolling();
  } catch {
    // Silent during background status poll.
  } finally {
    capturePollInFlight = false;
  }
}

async function toggleCapture() {
  if (capturePending) return;
  const prev = captureStatus ? { ...captureStatus } : (S?.capture ? { ...S.capture } : null);
  const prevEnabled = currentCapture().enabled;
  const nextEnabled = !prevEnabled;
  capturePending = true;
  captureStatus = { ...currentCapture(), enabled: nextEnabled };
  if (S) S.capture = captureStatus;
  renderCaptureSection();
  try {
    const data = await fetchSnapshot("/api/capture", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled: nextEnabled }),
    });
    captureStatus = data;
    if (S) {
      S.capture = data;
      if (Object.prototype.hasOwnProperty.call(data, "wallet")) {
        S.wallet = data.wallet || null;
      }
    }
    showError("");
  } catch (err) {
    captureStatus = prev ? prev : { ...currentCapture(), enabled: prevEnabled };
    if (S) S.capture = captureStatus;
    showError(`Capture toggle failed: ${err.message}`);
  } finally {
    capturePending = false;
    renderCaptureSection();
    syncCapturePolling();
  }
}

async function patchManual(key, body, optimisticFn, revertFn) {
  if (pendingKeys.has(key)) return;
  pendingKeys.add(key);
  if (optimisticFn) {
    optimisticFn();
    render();
  }
  try {
    const nextSnap = await fetchSnapshot("/api/manual", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ key, ...body }),
    });
    S = nextSnap;
    invalidateMapsCache();
    showError("");
  } catch (err) {
    if (revertFn) revertFn();
    showError(`Save failed: ${err.message}`);
  } finally {
    pendingKeys.delete(key);
    render();
  }
}

function setQuestTstate(key, nextState) {
  const q = (S?.quests || []).find((x) => x.key === key);
  if (!q) return;
  const prevState = Object.prototype.hasOwnProperty.call(q, "tstate") ? q.tstate : undefined;
  const target = prevState === nextState ? null : nextState;
  openStateKey = null;
  patchManual(
    key,
    { tstate: target },
    () => {
      if (target === null) delete q.tstate;
      else q.tstate = target;
    },
    () => {
      if (prevState === undefined) delete q.tstate;
      else q.tstate = prevState;
    }
  );
}

async function patchNeedRep(trader, nextVal) {
  if (!trader || pendingRepTraders.has(trader)) return;
  pendingRepTraders.add(trader);
  const entry = (S?.rep_toggles || []).find((t) => t.trader === trader);
  const prevNeed = entry ? entry.need_rep : undefined;
  const prevOverride = entry ? entry.override : undefined;
  if (entry) {
    entry.override = nextVal;
    entry.need_rep = nextVal === null ? !!entry.auto_default : !!nextVal;
    renderRepToggleBar();
  }
  try {
    const nextSnap = await fetchSnapshot("/api/manual", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ need_rep: { [trader]: nextVal } }),
    });
    S = nextSnap;
    showError("");
  } catch (err) {
    if (entry) {
      entry.need_rep = prevNeed;
      entry.override = prevOverride;
    }
    showError(`Rep toggle failed: ${err.message}`);
  } finally {
    pendingRepTraders.delete(trader);
    render();
  }
}

async function patchFleaOverride(nextVal) {
  try {
    const nextSnap = await fetchSnapshot("/api/manual", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ flea_open_override: nextVal }),
    });
    S = nextSnap;
    showError("");
  } catch (err) {
    showError(`Flea toggle failed: ${err.message}`);
  }
  render();
}

// v2.21: hideout levels are manual-only. The Hideout view is a slim
// list of level steppers — one per station — saved through the same
// PATCH /api/manual hideout_levels path the server never removed.
// Levels persist in manual.json (source "manual") and survive
// snapshot rebuilds and restarts; screen capture no longer reads them.
const pendingHideoutStations = new Set();

async function patchHideoutLevel(name, level) {
  if (!name || pendingHideoutStations.has(name)) return;
  pendingHideoutStations.add(name);
  const st = (S?.hideout?.stations || []).find((x) => x.name === name);
  const prevLevel = st ? st.level : undefined;
  if (st) st.level = level;
  renderHideout();
  try {
    const nextSnap = await fetchSnapshot("/api/manual", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ hideout_levels: { [name]: level } }),
    });
    S = nextSnap;
    showError("");
  } catch (err) {
    if (st && prevLevel !== undefined) st.level = prevLevel;
    showError(`Hideout level save failed: ${err.message}`);
  } finally {
    pendingHideoutStations.delete(name);
    render();
  }
}

function renderHideout() {
  const root = $("#hideout-list");
  if (!root) return;
  const stations = Array.isArray(S?.hideout?.stations) ? S.hideout.stations : [];
  if (!stations.length) {
    root.innerHTML = `<div class="empty-msg">No hideout station data in the hub yet.</div>`;
    return;
  }
  root.innerHTML = stations.map((st) => {
    const name = String(st.name || "");
    const max = Number.isFinite(Number(st.max_level)) ? Number(st.max_level) : 0;
    const cur = st.level == null ? 0 : Number(st.level);
    const pending = pendingHideoutStations.has(name);
    return `<div class="hideout-row">
      <span class="hideout-name">${esc(name)}</span>
      <span class="stepper hideout-stepper">
        <button type="button" data-hideout-dec="${esc(name)}" ${cur <= 0 || pending ? "disabled" : ""} aria-label="Decrease ${esc(name)} level">−</button>
        <span class="pct num">${cur} / ${max}</span>
        <button type="button" data-hideout-inc="${esc(name)}" ${cur >= max || pending ? "disabled" : ""} aria-label="Increase ${esc(name)} level">+</button>
      </span>
    </div>`;
  }).join("");
  root.querySelectorAll("[data-hideout-dec]").forEach((b) => {
    b.addEventListener("click", () => {
      const st = (S?.hideout?.stations || []).find((x) => x.name === b.dataset.hideoutDec);
      if (st) patchHideoutLevel(st.name, Math.max(0, (st.level == null ? 0 : Number(st.level)) - 1));
    });
  });
  root.querySelectorAll("[data-hideout-inc]").forEach((b) => {
    b.addEventListener("click", () => {
      const st = (S?.hideout?.stations || []).find((x) => x.name === b.dataset.hideoutInc);
      if (st) patchHideoutLevel(st.name, Math.min(Number(st.max_level) || 0, (st.level == null ? 0 : Number(st.level)) + 1));
    });
  });
}

async function confirmQuestMapping(questId, name, trader, rawOcr) {
  const key = String(questId || "");
  if (!key || pendingMappingKeys.has(key)) return;
  pendingMappingKeys.add(key);
  render();
  try {
    const nextSnap = await fetchSnapshot("/api/quest-mapping/confirm", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        quest_id: key,
        name: String(name || ""),
        trader: String(trader || ""),
        raw_ocr: String(rawOcr || ""),
      }),
    });
    S = nextSnap;
    invalidateMapsCache();
    showError("");
  } catch (err) {
    showError(`Failed to confirm quest mapping: ${err.message}`);
  } finally {
    pendingMappingKeys.delete(key);
    render();
  }
}

async function rejectQuestMapping(questId, name) {
  const key = String(questId || "");
  if (!key || pendingMappingKeys.has(key)) return;
  pendingMappingKeys.add(key);
  render();
  try {
    const nextSnap = await fetchSnapshot("/api/quest-mapping/reject", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        quest_id: key,
        name: String(name || ""),
      }),
    });
    S = nextSnap;
    invalidateMapsCache();
    showError("");
  } catch (err) {
    showError(`Failed to reject quest mapping: ${err.message}`);
  } finally {
    pendingMappingKeys.delete(key);
    render();
  }
}

// ---------- Rendering ----------
function syncStickyOffsets() {
  const root = document.documentElement;
  const topbar = document.querySelector("header.topbar");
  const watch = $("#watch-for-global");
  const strip = $("#dispatch-map-strip");
  const toolbar = $("#dispatch-toolbar");
  const topH = topbar ? Math.round(topbar.getBoundingClientRect().height) : 40;
  const watchVisible = watch && !watch.classList.contains("hidden");
  const watchH = watchVisible ? Math.round(watch.getBoundingClientRect().height) : 0;
  const stripH = strip && activeView === "dispatch" ? Math.round(strip.getBoundingClientRect().height) : 0;
  const toolbarH = toolbar && activeView === "dispatch" ? Math.round(toolbar.getBoundingClientRect().height) : 0;
  const nextTop = `${topH}px`;
  const nextWatch = `${watchH}px`;
  const nextDispatchChrome = `${topH + stripH + toolbarH || 126}px`;
  if (root.style.getPropertyValue("--topbar-h") !== nextTop) {
    root.style.setProperty("--topbar-h", nextTop);
  }
  if (root.style.getPropertyValue("--watch-h") !== nextWatch) {
    root.style.setProperty("--watch-h", nextWatch);
  }
  if (root.style.getPropertyValue("--dispatch-chrome-h") !== nextDispatchChrome) {
    root.style.setProperty("--dispatch-chrome-h", nextDispatchChrome);
  }
}

function render() {
  if (!S) return;
  renderTopBar();
  renderHealthChip();
  renderRepToggleBar();
  renderGlobalWatchFor();
  renderPreRaidStrip();
  renderItemVerdict();
  if (activeView === "dispatch") renderDispatch();
  renderTasks();
  renderItems();
  renderTargets();
  renderHideout();
  renderSession();
  renderSettings();
  if (activeView === "maps") {
    renderMaps();
  }
  renderFooter();
  syncStickyOffsets();
}

function renderRepToggleBar() {
  const el = $("#rep-toggle-bar");
  if (!el) return;
  // Phase 3: NEED REP moved into the Weights popover in Dispatch's toolbar.
  el.classList.add("hidden");
  el.innerHTML = "";
}

function renderPreRaidStrip() {
  const el = $("#pre-raid-strip");
  if (!el) return;
  // Phase 3 / DESIGN.md: turn-in is removed as a UI element everywhere on Dispatch.
  if (activeView === "dispatch") {
    el.classList.add("hidden");
    el.innerHTML = "";
    return;
  }
  const turnIns = (S?.quests || []).filter((q) => isReadyToTurnIn(q));
  if (!turnIns.length) {
    el.classList.add("hidden");
    el.innerHTML = "";
    return;
  }
  const sorted = [...turnIns].sort((a, b) => questDisplayName(a).localeCompare(questDisplayName(b)));
  el.classList.remove("hidden");
  el.innerHTML = `<div class="pre-raid-inner">
    <span class="pre-raid-label">Turn in before raid (<span class="num">${sorted.length}</span>)</span>
    <div class="pre-raid-items">${sorted.map((q) => {
      const trader = q.trader || "";
      const name = questDisplayName(q);
      const disabled = pendingKeys.has(q.key) ? "disabled" : "";
      return `<span class="turnin-chip">
        ${trader ? renderTraderBadge(trader) : ""}
        <span class="turnin-name">${esc(name)}</span>
        <span class="turnin-status">Ready to hand in</span>
        ${q.map ? `<span class="turnin-map">${esc(q.map)}</span>` : ""}
        <button type="button" class="turnin-done-btn" data-turnin-done="${esc(q.key)}" ${disabled} title="Mark completed">Turned in</button>
      </span>`;
    }).join("")}</div>
  </div>`;

  el.querySelectorAll("[data-turnin-done]").forEach((btn) => {
    btn.addEventListener("click", () => {
      patchManual(btn.dataset.turninDone, { done: true });
    });
  });
}

// v2.30.1: the navbar health chip ignores network-kind parse
// errors — structural noise from the game's network-connection
// logs (malformed headers, stray channels, empty messages),
// accumulated over every parsed raid. Settings diagnostics
// still shows the full count by kind; this scopes only what
// the pill counts. Falls back to the total when by-kind data
// is absent.
function pillParseErrorCount(h) {
  const total = Number(h?.parse_errors || 0);
  const byKind = h?.parse_errors_by_kind;
  if (!byKind || typeof byKind !== "object") return total;
  return Math.max(0, total - Number(byKind.network || 0));
}

function renderHealthChip() {
  const el = $("#health-chip");
  if (!el) return;
  const h = S?.health || {};
  const parseErrors = pillParseErrorCount(h);
  const unidCount = Array.isArray(h.unknown_template_ids)
    ? h.unknown_template_ids.length
    : unidentifiedQuests().length;
  const lastEv = h.last_event_utc ? fmtAgo(h.last_event_utc) : "";
  const dotCls = parseErrors > 0 ? "bad" : unidCount > 0 ? "warn" : "ok";
  const parts = [];
  // The pill's tooltip lists the same errors the pill counts:
  // network-kind details stay in Settings diagnostics only.
  const parseErrorDetails = (Array.isArray(h.parse_error_details) ? h.parse_error_details : [])
    .filter((d) => d.kind !== "network");
  const parseErrorTip = parseErrorDetails.length
    ? parseErrorDetails.map((d) => `${d.kind}: ${d.reason}${d.template ? ` — ${d.template}` : ""} (×${d.count})`).join("\n")
    : "";
  const parseErrorTitleAttr = parseErrorTip ? ` title="${esc(parseErrorTip)}"` : "";
  if (parseErrors > 0) {
    parts.push(`<span class="hc-item hc-bad"${parseErrorTitleAttr}><span class="num">${parseErrors}</span> ${parseErrors === 1 ? "error" : "errors"}</span>`);
  }
  if (unidCount > 0) {
    parts.push(`<span class="hc-item hc-warn"><span class="num">${unidCount}</span> unid</span>`);
  }
  if (lastEv) {
    parts.push(`<span class="hc-item hc-muted" title="${esc(fmtTs(h.last_event_utc))}">last <span class="num">${esc(lastEv)}</span></span>`);
  }
  const nextChipHtml = `<span class="hc-dot ${dotCls}" aria-hidden="true"></span>${parts.join('<span class="hc-sep" aria-hidden="true">·</span>')}`;
  if (nextChipHtml !== lastHealthChipHtml) {
    el.innerHTML = nextChipHtml;
    lastHealthChipHtml = nextChipHtml;
  }
}

function renderGlobalWatchFor() {
  const el = $("#watch-for-global");
  if (!el) return;
  // v2.5 WS5(a): Watch For moved into the Items tab. Keep the global sticky strip hidden.
  el.classList.add("hidden");
  el.innerHTML = "";
}

// Needed Now derivation: every entry carries a source — active quest
// (FiR) or a target's closest-route barter — so the player sees WHY
// an item is kept, not just that it is. FIR flags appear only where
// found-in-raid is actually required (quest FiR items; barter needs
// do not require FiR). v2.19–v2.22 rendered this as the Items page's
// top section; v2.23 keeps the derivation and makes it a loot filter
// (computeLootNeedSets below).
// v2.20A: hideout next-level needs no longer surface here.
// v2.21: hideout levels are manual-only now (Hideout view pickers;
// badge capture is gone), and this exclusion stands as scoped in
// v2.20A — hideout needs still feed item verdicts, just not this list.
function computeNeededNowItems() {
  const out = [];
  const firMap = new Map();
  for (const q of S?.quests || []) {
    if (q.state !== "active" || isUnidentifiedQuest(q)) continue;
    const qname = questDisplayName(q);
    for (const f of q.fir_items || []) {
      const id = f.item || f.name;
      if (!id) continue;
      if (!firMap.has(id)) {
        const iconUrl = f.icon || (S.item_icons && (S.item_icons[f.name] || S.item_icons[f.item])) || "";
        firMap.set(id, { name: f.name || f.item, count: 0, quests: new Set(), icon: iconUrl });
      }
      const entry = firMap.get(id);
      entry.count += Number(f.count) > 0 ? Number(f.count) : 1;
      if (!entry.icon && f.icon) entry.icon = f.icon;
      entry.quests.add(qname);
    }
  }
  for (const e of firMap.values()) {
    out.push({
      name: e.name,
      count: e.count,
      icon: e.icon,
      source: "quest",
      fir: true,
      detail: [...e.quests].sort().join(", "),
    });
  }
  for (const t of S?.targets || []) {
    const paths = Array.isArray(t.paths) ? t.paths : [];
    const p = paths[0]; // server ranks paths by proximity: [0] is closest
    if (!p || p.status === "available") continue;
    for (const r of p.requires_items || []) {
      const nm = r.name || r.item;
      if (!nm) continue;
      out.push({
        name: nm,
        count: Number(r.count) > 0 ? Math.ceil(Number(r.count)) : 1,
        icon: (S.item_icons && (S.item_icons[r.name] || S.item_icons[r.item])) || "",
        source: "target",
        fir: false,
        detail: t.title || "",
      });
    }
  }
  const order = { quest: 0, target: 1 };
  return out.sort((a, b) =>
    ((order[a.source] ?? 3) - (order[b.source] ?? 3)) || a.name.localeCompare(b.name));
}

// ---------- v2.23: need sets as loot filters ----------
// The Watch For section is gone; the two sets it rendered now filter
// the one loot list. Derivation is unchanged — Needed Now is
// computeNeededNowItems() above (active quest FiR + target barter),
// Coming Up is S.coming_up (future quests & keys) — only the
// presentation changed: toggles in the filter bar, and each set's
// per-item context (count, FiR, source) rendered on the rows/cards
// while a filter is active.
let lootNeedCacheFor = null;
let lootNeedCache = null;

function normItemName(s) {
  return String(s || "").trim().toLowerCase();
}

// Build { now, up } context maps. Keys are loot row ids resolved
// through the item index (name -> id); an item the index does not
// carry falls back to a "name:<normalized>" key so a row can still
// match it by name. Duplicate entries for one item merge: counts
// add, FiR sticks, sources accumulate.
function computeLootNeedSets() {
  const idByName = new Map();
  if (Array.isArray(S?.item_index)) {
    for (const raw of S.item_index) {
      const it = parseItemIndexEntry(raw);
      if (it && it.name) idByName.set(normItemName(it.name), it.id);
    }
  }
  const keyFor = (name) => idByName.get(normItemName(name)) || `name:${normItemName(name)}`;
  const merge = (map, name, ctx) => {
    if (!name) return null;
    const key = keyFor(name);
    const prev = map.get(key);
    if (!prev) {
      map.set(key, ctx);
      return ctx;
    }
    prev.count += ctx.count;
    prev.fir = prev.fir || ctx.fir;
    for (const s of ctx.sources) {
      if (s && !prev.sources.includes(s)) prev.sources.push(s);
    }
    return prev;
  };
  const now = new Map();
  for (const w of computeNeededNowItems()) {
    merge(now, w.name, {
      count: Number(w.count) > 0 ? Number(w.count) : 1,
      fir: !!w.fir,
      sources: [w.detail || (w.source === "target" ? "Target barter" : "Quest")],
      alwaysQty: true,
      dist: null,
      isKey: false,
    });
  }
  const up = new Map();
  for (const c of Array.isArray(S?.coming_up) ? S.coming_up : []) {
    const name = c?.name || c?.item;
    if (!name) continue;
    const dist = c?.distance != null && Number.isFinite(Number(c.distance)) ? Number(c.distance) : null;
    const merged = merge(up, name, {
      count: Number(c?.count) > 0 ? Number(c.count) : 1,
      fir: !!c?.fir,
      sources: [c?.quest || ""],
      alwaysQty: false,
      dist,
      isKey: c?.kind === "key",
    });
    if (merged) {
      if (dist != null && (merged.dist == null || dist < merged.dist)) merged.dist = dist;
      merged.isKey = merged.isKey || c?.kind === "key";
    }
  }
  return { now, up };
}

function lootNeedSetsCached() {
  if (lootNeedCacheFor === S && lootNeedCache) return lootNeedCache;
  lootNeedCache = computeLootNeedSets();
  lootNeedCacheFor = S;
  return lootNeedCache;
}

// The need context a loot row displays, or null when no need filter
// is active or the row sits in no active set. Needed Now wins over
// Coming Up when an item is in both (the more urgent claim); the
// Coming Up sources still append so nothing is hidden.
function lootNeedContextFor(row) {
  if (!lootNeedSets.size || !row) return null;
  const sets = lootNeedSetsCached();
  const keys = [row.item, `name:${normItemName(row.name || row.item)}`];
  const pick = (map) => {
    for (const k of keys) {
      if (k && map.has(k)) return map.get(k);
    }
    return null;
  };
  const nowCtx = lootNeedSets.has("now") ? pick(sets.now) : null;
  const upCtx = lootNeedSets.has("up") ? pick(sets.up) : null;
  if (nowCtx && upCtx) {
    const sources = [...nowCtx.sources];
    for (const s of upCtx.sources) {
      if (s && !sources.includes(s)) sources.push(s);
    }
    return { ...nowCtx, sources };
  }
  return nowCtx || upCtx;
}

function renderLootNeedCtxHtml(ctx) {
  if (!ctx) return "";
  const parts = [];
  if (ctx.alwaysQty || ctx.count > 1) parts.push(`<span class="num">×${ctx.count}</span>`);
  if (ctx.fir) parts.push(`<span class="loot-need-fir">FIR</span>`);
  if (ctx.isKey) parts.push("Key");
  if (ctx.dist != null) parts.push(ctx.dist <= 1 ? "next" : `+${ctx.dist}`);
  const src = (ctx.sources || []).filter(Boolean).join(", ");
  if (src) parts.push(esc(src));
  if (!parts.length) return "";
  return `<span class="loot-need-ctx">${parts.join(" · ")}</span>`;
}

function fmtLootPrice(price, currency) {
  const n = Number(price);
  if (!Number.isFinite(n)) return "—";
  const cur = String(currency || "RUB").toUpperCase();
  const sym = cur === "EUR" ? "€" : (cur === "USD" ? "$" : "₽");
  return `${sym}${Math.round(n).toLocaleString("en-US")}`;
}

function fmtBuildTime(seconds) {
  const s = Number(seconds);
  if (!Number.isFinite(s) || s <= 0) return "";
  const hrs = Math.floor(s / 3600);
  const mins = Math.floor((s % 3600) / 60);
  if (hrs > 0 && mins > 0) return `${hrs}h ${mins}m`;
  if (hrs > 0) return `${hrs}h`;
  if (mins > 0) return `${mins}m`;
  return `${Math.round(s)}s`;
}

function renderQuestBringLine(q) {
  const b = q?.bring && typeof q.bring === "object" ? q.bring : null;
  const keys = b && Array.isArray(b.keys) && b.keys.length
    ? b.keys.map((k) => String(k?.name || k?.item || "")).filter(Boolean)
    : (Array.isArray(q?.keys) ? q.keys.map(String).filter(Boolean) : []);
  const firs = b && Array.isArray(b.fir_items) && b.fir_items.length
    ? b.fir_items.map((f) => ({ name: String(f?.name || f?.item || ""), count: Number(f?.count) > 0 ? Number(f.count) : 1 })).filter((f) => f.name)
    : (Array.isArray(q?.fir_items) ? q.fir_items.map((f) => ({ name: String(f?.name || f?.item || ""), count: Number(f?.count) > 0 ? Number(f.count) : 1 })).filter((f) => f.name) : []);
  const questItems = b && Array.isArray(b.quest_items)
    ? b.quest_items.map((f) => ({ name: String(f?.name || f?.item || ""), count: Number(f?.count) > 0 ? Number(f.count) : 1 })).filter((f) => f.name)
    : [];
  // v2.20B: bring.items (non-FiR required items — Toolsets and other
  // plant/use items) and bring.kit (required weapons) were derived
  // server-side but never rendered, so both silently vanished from
  // every Bring line. They are first-class categories now.
  const items = b && Array.isArray(b.items)
    ? b.items.map((f) => ({ name: String(f?.name || f?.item || ""), count: Number(f?.count) > 0 ? Number(f.count) : 1 })).filter((f) => f.name)
    : [];
  const kit = b && Array.isArray(b.kit)
    ? b.kit.map((f) => ({ name: String(f?.name || f?.item || "") })).filter((f) => f.name)
    : [];
  // v2.25B addendum: markers from the server's bring.markers (real
  // markerItem requirements with counts); text detection only when
  // the snapshot predates the field.
  const markers = b && Array.isArray(b.markers)
    ? b.markers.map((f) => ({ name: String(f?.name || f?.item || ""), count: Number(f?.count) > 0 ? Number(f.count) : 1 })).filter((f) => f.name)
    : detectMarkers(q || {}).map((name) => ({ name, count: 1 }));
  // v2.25A: stash obligations (hand-ins, weapon builds) are NOT raid
  // bring — the derivation keeps them out of every pack bucket and
  // they surface here as one compact tag on the quest's own card.
  const stash = b && Array.isArray(b.stash)
    ? b.stash.map((f) => ({
        name: String(f?.name || f?.item || ""),
        count: Number(f?.count) > 0 ? Number(f.count) : 1,
        fir: !!f?.fir,
        kind: String(f?.kind || "giveItem"),
      })).filter((f) => f.name)
    : [];
  const stashTag = stash.length
    ? `<span class="bring-stash">[Stash: ${stash.map((f) => f.kind === "buildWeapon"
        ? `Build ${esc(f.name)}`
        : `${f.count}× ${esc(f.name)} hand-in${f.fir ? " (FiR)" : ""}`).join(", ")}]</span>`
    : "";
  if (!keys.length && !firs.length && !questItems.length && !items.length && !kit.length && !markers.length) {
    return stashTag ? `<div class="quest-bring-line">${stashTag}</div>` : "";
  }
  const parts = [];
  if (keys.length) {
    parts.push(`<span class="bring-key">Keys: ${keys.map(esc).join(", ")}</span>`);
  }
  if (items.length) {
    parts.push(`<span class="bring-item">Items: ${items.map((f) => `${esc(f.name)}${f.count > 1 ? ` ×<span class="num">${f.count}</span>` : ""}`).join(", ")}</span>`);
  }
  if (kit.length) {
    parts.push(`<span class="bring-kit">Kit: ${kit.map((f) => esc(f.name)).join(", ")}</span>`);
  }
  if (markers.length) {
    parts.push(`<span class="bring-marker">Markers: ${markers.map((f) => `${esc(f.name)}${f.count > 1 ? ` ×<span class="num">${f.count}</span>` : ""}`).join(", ")}</span>`);
  }
  if (firs.length) {
    parts.push(`<span class="bring-fir">FiR: ${firs.map((f) => `${esc(f.name)} ×<span class="num">${f.count}</span>`).join(", ")}</span>`);
  }
  if (questItems.length) {
    parts.push(`<span class="bring-fir">Quest item: ${questItems.map((f) => `${esc(f.name)}${f.count > 1 ? ` ×<span class="num">${f.count}</span>` : ""}`).join(", ")}</span>`);
  }
  if (stashTag) parts.push(stashTag);
  return `<div class="quest-bring-line"><span class="quest-bring-label">Bring</span>${parts.join("")}</div>`;
}

// ---------- v2.19 unified loot table ----------
// One row per item (server-merged trader + flea prices in loot.unified).
// The verdict joins the row against the item index: KEEP = needed now
// (active quest / hideout next level / target barter), HOLD = needed by
// a future quest, SELL = no known need.
function lootNeedsMap() {
  const map = new Map();
  if (!Array.isArray(S?.item_index)) return map;
  for (const raw of S.item_index) {
    const it = parseItemIndexEntry(raw);
    if (it) map.set(it.id, it);
  }
  return map;
}

function lootVerdictFor(row, needsMap) {
  const it = needsMap.get(row?.item);
  if (!it) return { cls: "sell", label: "SELL" };
  const { activeNeeds, hideoutNeeds, futureNeeds } = splitItemQuestNeeds(it);
  if (activeNeeds.length || hideoutNeeds.length) return { cls: "keep", label: "KEEP" };
  if (futureNeeds.length) return { cls: "hold", label: "HOLD" };
  return { cls: "sell", label: "SELL" };
}

function unifiedBestPps(r, fleaOn) {
  const t = r?.trader_pps != null ? Number(r.trader_pps) : null;
  const f = fleaOn && r?.flea_pps != null ? Number(r.flea_pps) : null;
  return Math.max(t ?? 0, f ?? 0);
}

function sortUnifiedRows(rows, fleaOn) {
  return [...rows].sort((a, b) => {
    const pa = unifiedBestPps(a, fleaOn);
    const pb = unifiedBestPps(b, fleaOn);
    if (pb !== pa) return pb - pa;
    const ta = Math.max(Number(a?.trader_price) || 0, fleaOn ? (Number(a?.flea_price) || 0) : 0);
    const tb = Math.max(Number(b?.trader_price) || 0, fleaOn ? (Number(b?.flea_price) || 0) : 0);
    if (tb !== ta) return tb - ta;
    return String(a?.name || "").localeCompare(String(b?.name || ""));
  });
}

function renderUnifiedTableHtml(rows, fleaOn) {
  if (!Array.isArray(rows) || !rows.length) {
    return `<div class="empty-msg" style="padding:8px 0">No loot entries match the current filter.</div>`;
  }
  const needsMap = lootNeedsMap();
  const showEst = !fleaOn && showPreFleaEst;
  const sorted = sortUnifiedRows(rows, fleaOn);
  const bodyHtml = sorted.map((r) => {
    const name = String(r?.name || r?.item || "");
    const slots = Number(r?.slots) > 0 ? Number(r.slots) : 1;
    const verdict = lootVerdictFor(r, needsMap);
    const tPps = r?.trader_pps != null ? Number(r.trader_pps) : null;
    const fPps = r?.flea_pps != null ? Number(r.flea_pps) : null;
    const fleaWins = fleaOn && fPps != null && (tPps == null || fPps > tPps);
    const bestPps = fleaWins ? fPps : tPps;
    const bestTotal = fleaWins ? r?.flea_price : r?.trader_price;
    const buyer = fleaWins ? "Flea Market" : (r?.sell_to || "—");
    const delta = fleaOn && tPps != null && fPps != null ? fPps - tPps : null;
    const offersNum = r?.offers != null && Number(r.offers) > 0 ? Number(r.offers) : null;
    const needCtxHtml = renderLootNeedCtxHtml(lootNeedContextFor(r));
    return `<tr>
      <td><span class="loot-item-cell">${renderItemIcon(r?.icon)}<span class="loot-item-main"><span class="loot-item-name">${esc(name)}</span>${needCtxHtml}</span></span></td>
      <td><span class="loot-verdict is-${verdict.cls}">${verdict.label}</span></td>
      <td class="num-col num faint">${slots}</td>
      <td class="num-col num loot-pps" title="Total ${esc(fmtLootPrice(bestTotal, r?.currency))}">${bestPps != null ? esc(fmtLootPrice(bestPps, r?.currency)) : "—"}</td>
      <td class="num-col num">${bestTotal != null ? esc(fmtLootPrice(bestTotal, r?.currency)) : "—"}</td>
      <td>${esc(buyer)}</td>
      ${fleaOn ? `<td class="num-col num">${fPps != null ? esc(fmtLootPrice(fPps, r?.currency)) : "—"}</td>
      <td class="num-col num ${delta != null && delta > 0 ? "loot-delta-up" : "faint"}">${delta != null ? `${delta > 0 ? "+" : ""}${esc(fmtLootPrice(delta, r?.currency))}` : "—"}</td>
      <td class="num-col num loot-offers"${offersNum === 1 ? ` title="Single listing — may be illiquid"` : ""}>${offersNum != null ? offersNum : "—"}</td>` : ""}
      ${showEst ? `<td class="num-col num loot-est">${fPps != null ? esc(fmtLootPrice(fPps, r?.currency)) : "—"}</td>` : ""}
    </tr>`;
  }).join("");
  return `<div class="loot-table-wrap"><table class="loot-table">
    <thead><tr><th>Item</th><th>Verdict</th><th class="num-col">Slots</th><th class="num-col">Per slot</th><th class="num-col">Total</th><th>${fleaOn ? "Best buyer" : "Trader"}</th>${fleaOn ? `<th class="num-col">Flea /slot</th><th class="num-col">Net Δ</th><th class="num-col">Offers</th>` : ""}${showEst ? `<th class="num-col">Pre-flea est.</th>` : ""}</tr></thead>
    <tbody>${bodyHtml}</tbody>
  </table></div>`;
}

function renderUnifiedGridHtml(rows, fleaOn) {
  if (!Array.isArray(rows) || !rows.length) {
    return `<div class="empty-msg" style="padding:8px 0">No loot entries match the current filter.</div>`;
  }
  const needsMap = lootNeedsMap();
  const sorted = sortUnifiedRows(rows, fleaOn);
  const n = sorted.length;
  let tiers;
  if (n === 1) {
    tiers = [["top", "Top tier", sorted]];
  } else if (n === 2) {
    tiers = [["top", "Top tier", [sorted[0]]], ["low", "Bottom tier", [sorted[1]]]];
  } else {
    const t1 = Math.ceil(n / 3);
    const t2 = Math.ceil((2 * n) / 3);
    tiers = [
      ["top", "Top third", sorted.slice(0, t1)],
      ["mid", "Middle third", sorted.slice(t1, t2)],
      ["low", "Bottom third", sorted.slice(t2)],
    ].filter(([, , list]) => list.length > 0);
  }
  return `<div class="loot-tier-wrap">${tiers.map(([key, label, list]) => {
    const cardsHtml = list.map((r) => {
      const name = String(r?.name || r?.item || "");
      const slots = Number(r?.slots) > 0 ? Number(r.slots) : 1;
      const verdict = lootVerdictFor(r, needsMap);
      const tPps = r?.trader_pps != null ? Number(r.trader_pps) : null;
      const fPps = r?.flea_pps != null ? Number(r.flea_pps) : null;
      const fleaWins = fleaOn && fPps != null && (tPps == null || fPps > tPps);
      const bestPps = fleaWins ? fPps : tPps;
      const bestTotal = fleaWins ? r?.flea_price : r?.trader_price;
      const buyer = fleaWins ? "Flea" : (r?.sell_to || "—");
      const safeIcon = safeUrl(r?.icon);
      const iconHtml = safeIcon
        ? `<img class="item-icon loot-card-icon" src="${esc(safeIcon)}" alt="" loading="lazy" decoding="async">`
        : `<span class="loot-card-icon-ph" aria-hidden="true"></span>`;
      const needCtxHtml = renderLootNeedCtxHtml(lootNeedContextFor(r));
      return `<div class="loot-card is-${key}" title="${esc(name)} · Total ${esc(fmtLootPrice(bestTotal, r?.currency))}">
        <div class="loot-card-head">
          ${iconHtml}
          <div class="loot-card-name">${esc(name)}</div>
          <span class="loot-verdict is-${verdict.cls}">${verdict.label}</span>
        </div>
        ${needCtxHtml ? `<div class="loot-card-need">${needCtxHtml}</div>` : ""}
        <div class="loot-card-pps num">${bestPps != null ? esc(fmtLootPrice(bestPps, r?.currency)) : "—"}<span class="loot-card-unit">/slot</span></div>
        <div class="loot-card-meta">
          <span class="loot-card-slots num">${slots}s</span>
          <span class="loot-card-right">${esc(buyer)}</span>
        </div>
      </div>`;
    }).join("");
    return `<div class="loot-tier-section is-${key}">
      <div class="loot-tier-head"><span>${esc(label)}</span><span class="num">${list.length}</span></div>
      <div class="loot-card-grid">${cardsHtml}</div>
    </div>`;
  }).join("")}</div>`;
}

function renderUnifiedLootHtml(rows, fleaOn) {
  return lootViewMode === "grid"
    ? renderUnifiedGridHtml(rows, fleaOn)
    : renderUnifiedTableHtml(rows, fleaOn);
}

function targetGateChip(g) {
  // v2.19: one readable convention everywhere — a gate is either met
  // (check) or states its gap in plain words. The old "Label · cur/req"
  // fraction ("Mechanic LL1 · 2/1") read inverted next to the
  // done/total step counts and is gone.
  if (g.met) {
    return `<span class="gate-chip met">✓ ${esc(g.label)}</span>`;
  }
  const req = Number(g.required);
  const cur = Number(g.current);
  let gap = "";
  if (Number.isFinite(req) && Number.isFinite(cur)) {
    const raw = req - cur;
    gap = g.kind === "rep"
      ? ` · ${raw.toFixed(2).replace(/\.?0+$/, "")} to go`
      : ` · ${Math.max(1, Math.round(raw))} to go`;
  }
  return `<span class="gate-chip">${esc(g.label)}${esc(gap)}</span>`;
}

function fmtReqCount(n) {
  // Counts are integers (normalized at the data source since v2.19);
  // ceil defensively so a stray fraction never renders as "x157.68".
  const num = Number(n);
  if (!Number.isFinite(num)) return String(n ?? 1);
  return String(Math.max(1, Math.ceil(num)));
}

// ---------- v2.19 Targets stepper ----------
// One route renders as: a slim collapsed "N completed" block, the
// frontier (first <=3 unfinished steps, fully expanded with objectives
// and wiki), then dense one-line downstream rows that expand on click.
function targetStepMetaParts(st) {
  const meta = [];
  if (st.trader) meta.push(esc(st.trader));
  if (Array.isArray(st.maps) && st.maps.length) meta.push(esc(st.maps.join(", ")));
  if (st.min_level) meta.push(`Lvl ${st.min_level}`);
  if (st.exp) meta.push(`${Number(st.exp).toLocaleString()} EXP`);
  return meta;
}

function targetStepBadgesHtml(st, extra = "") {
  const state = String(st.state || "");
  const pct = typeof st.pct === "number" && Number.isFinite(st.pct) ? Math.round(st.pct) : null;
  const badges = [
    st.either ? `<span class="step-badge">Either</span>` : "",
    st.optional ? `<span class="step-badge">Branch</span>` : "",
    st.missing ? `<span class="step-badge">Not in dataset</span>` : "",
    state === "completed" ? `<span class="step-state done">Done</span>`
      : state === "active" ? `<span class="step-state active">Active${pct != null && pct > 0 ? ` · ${pct}%` : ""}</span>`
      : state === "turnin" ? `<span class="step-state active">Turn in</span>`
      : state === "failed" ? `<span class="step-state failed">Failed</span>`
      : state === "available" ? `<span class="step-state avail">Available</span>`
      : state === "not_started" && st.blocked ? `<span class="step-state locked">Locked</span>`
      : state === "not_started" ? `<span class="step-state todo">Not started</span>` : "",
  ].join("");
  const wiki = safeUrl(st.wiki);
  const wikiHtml = wiki
    ? `<a class="step-wiki" href="${esc(wiki)}" target="_blank" rel="noopener" title="Open this quest on the Escape from Tarkov wiki">Wiki ↗</a>`
    : "";
  return `${badges}${extra}${wikiHtml}`;
}

// v2.30: branch (optional) steps carry no sequence number — the
// header count (which excludes them server-side) and the numbered
// rows now count the same steps. The Branch badge + spur styling
// carry the distinction instead.
function stepIdxHtml(st, i) {
  return st.optional ? "" : String(i + 1);
}

// v2.30: steps show the imagery the app already ships — the
// trader's portrait and, for single-map steps, the map thumbnail.
// Multi-map steps get no thumbnail: the override schema's single
// map field can't hold them all, and a guessed map is worse than
// none (their names stay in the meta text).
function stepImageryHtml(st) {
  const portrait = st.trader
    ? `<span class="step-portrait">${renderTraderPortrait(st.trader)}</span>`
    : "";
  const art = Array.isArray(st.maps) && st.maps.length === 1 ? MAP_ART[st.maps[0]] : null;
  const thumb = art
    ? `<img class="step-map-thumb" src="${esc(art.src)}" alt="" loading="lazy" title="${esc(st.maps[0])}">`
    : "";
  return { portrait, thumb };
}

function renderTargetStepFullHtml(st, i, toggleKey, opts = {}) {
  const state = String(st.state || "");
  const meta = targetStepMetaParts(st);
  const objs = Array.isArray(st.objectives)
    ? st.objectives.filter((o) => typeof o === "string" && o)
    : [];
  const objsHtml = objs.length
    ? `<ul class="step-objectives">${objs.map((o) => `<li>${esc(o)}</li>`).join("")}</ul>`
    : (st.objectives_documented === false
      ? `<div class="step-nodocs">Objectives not documented yet.</div>`
      : "");
  const nameAttrs = toggleKey ? ` data-step-toggle="${esc(toggleKey)}" role="button" tabindex="0" title="Collapse"` : "";
  const { portrait, thumb } = stepImageryHtml(st);
  return `<li class="target-step${state === "completed" ? " is-done" : ""}${opts.extraClass ? ` ${opts.extraClass}` : ""}">
    <span class="step-idx num">${stepIdxHtml(st, i)}</span>
    ${portrait}
    <span class="step-main"><span class="step-name"${nameAttrs}>${esc(st.name)}</span>
    ${meta.length ? `<span class="step-meta">${meta.join(" · ")}</span>` : ""}${objsHtml}</span>
    ${thumb}
    <span class="step-badges">${targetStepBadgesHtml(st, opts.extraBadges || "")}</span>
  </li>`;
}

function renderTargetStepLineHtml(st, i, toggleKey, opts = {}) {
  const state = String(st.state || "");
  const maps = Array.isArray(st.maps) && st.maps.length ? st.maps.join(", ") : "";
  const attrs = toggleKey ? ` data-step-toggle="${esc(toggleKey)}" role="button" tabindex="0" title="Expand step"` : "";
  const { portrait, thumb } = stepImageryHtml(st);
  return `<li class="target-step is-line${state === "completed" ? " is-done" : ""}${opts.extraClass ? ` ${opts.extraClass}` : ""}"${attrs}>
    <span class="step-idx num">${stepIdxHtml(st, i)}</span>
    ${portrait}
    <span class="step-line-name">${toggleKey ? "▸ " : ""}${esc(st.name)}</span>
    ${maps ? `<span class="step-line-map">${esc(maps)}</span>` : ""}
    ${thumb}
    <span class="step-badges">${targetStepBadgesHtml(st, opts.extraBadges || "")}</span>
  </li>`;
}

// v2.30 frontier: where the player actually stands in a step
// list. Active/turn-in steps are the frontier; "next" is the
// first not-started step AFTER the last completed/active one
// (never a claim about unlock order — a step the game already
// shows active outranks sequence). Branch (optional) steps are
// a spur, never the frontier. The old rule — first 3 unfinished
// in chain order — expanded three not-started quests while the
// player's one active step sat collapsed below them.
function stepFrontier(steps) {
  const main = steps.map((st, i) => [st, i]).filter(([st]) => !st.optional);
  const actives = main.filter(([st]) => st.state === "active" || st.state === "turnin");
  let lastProgress = -1;
  for (const [st, i] of main) {
    if (st.state === "completed" || st.state === "active" || st.state === "turnin") {
      lastProgress = Math.max(lastProgress, i);
    }
  }
  let next = null;
  for (const [st, i] of main) {
    if (i > lastProgress && (st.state === "not_started" || st.state === "available")) {
      next = i;
      break;
    }
  }
  if (next === null && !main.length) next = null;
  return {
    activeIdx: new Set(actives.map(([, i]) => i)),
    activeNames: actives.map(([st]) => st.name),
    nextIdx: next,
    nextName: next !== null ? steps[next].name : null,
  };
}

function renderTerminalNodeHtml(route, icon) {
  if (!route) return "";
  const terminalKinds = ["barter", "quest_barter", "trader_purchase", "craft", "quest_reward"];
  if (!terminalKinds.includes(String(route.kind || ""))) return "";
  return `<div class="target-terminal">
    ${icon ? renderItemIcon(icon) : ""}
    <span class="target-terminal-main"><strong>${esc(route.label || route.kind)}</strong>${route.price_label ? ` · <span class="num">${esc(route.price_label)}</span>` : ""}${route.status_summary ? ` — ${esc(route.status_summary)}` : ""}</span>
  </div>`;
}

function renderStepperHtml(steps, routeKey, route = null, icon = null) {
  if (!Array.isArray(steps) || !steps.length) return renderTerminalNodeHtml(route, icon);
  const indexed = steps.map((st, i) => [st, i]);
  const doneSteps = indexed.filter(([st]) => st.state === "completed");
  const openSteps = indexed.filter(([st]) => st.state !== "completed");
  // v2.30: the frontier is the player's position — active steps
  // and the next step render in full; everything else collapses
  // to a line (click to expand, as before).
  const fr = stepFrontier(steps);
  const isFrontier = (st, i) =>
    st.state === "active" || st.state === "turnin" || i === fr.nextIdx;
  const frontier = openSteps.filter(([st, i]) => isFrontier(st, i));
  const downstream = openSteps.filter(([st, i]) => !isFrontier(st, i));
  let html = "";
  if (doneSteps.length) {
    const doneKey = `${routeKey}|done`;
    const open = targetStepsOpen.has(doneKey);
    html += `<div class="step-done-block">
      <button type="button" class="step-done-toggle" data-done-toggle="${esc(doneKey)}">${open ? "▾" : "▸"} <span class="num">${doneSteps.length}</span> completed</button>
      ${open ? `<ol class="target-steps is-compact">${doneSteps.map(([st, i]) => renderTargetStepLineHtml(st, i, null)).join("")}</ol>` : ""}
    </div>`;
  }
  if (frontier.length) {
    html += `<ol class="target-steps">${frontier.map(([st, i]) => renderTargetStepFullHtml(st, i, null)).join("")}</ol>`;
  }
  if (downstream.length) {
    html += `<ol class="target-steps is-compact">${downstream.map(([st, i]) => {
      const key = `${routeKey}|${i}`;
      return targetStepsOpen.has(key)
        ? renderTargetStepFullHtml(st, i, key)
        : renderTargetStepLineHtml(st, i, key);
    }).join("")}</ol>`;
  }
  html += renderTerminalNodeHtml(route, icon);
  return html;
}

// v2.30: chain targets render as a PATH, not a list — a rail with
// state-drawn nodes, the completed run compressed into the rail,
// parallel groups drawn as a fork, branch steps as a spur, and
// the undocumented tail as a named segment of dashed no-intel
// nodes. Step states render exactly as the data reports them:
// the fork's join never draws a lock the game contradicts (Full
// Disclosure is already active while In and Out still runs).
function renderChainPathHtml(steps, routeKey, target) {
  if (!Array.isArray(steps) || !steps.length) return "";
  const indexed = steps.map((st, i) => [st, i]);
  // A completed fork member whose partner is still open renders
  // in the fork, not in the completed run — the rail must not
  // visually restart past the branch.
  const groupHasOpen = new Map();
  for (const st of steps) {
    if (st.group && st.state !== "completed") groupHasOpen.set(st.group, true);
  }
  const inLiveFork = (st) => Boolean(st.group && groupHasOpen.get(st.group));
  const doneSteps = indexed.filter(([st]) => st.state === "completed" && !inLiveFork(st));
  const flow = indexed.filter(([st]) => !(st.state === "completed" && !inLiveFork(st)));
  const mainFlow = flow.filter(([st]) => !st.optional);
  const spurFlow = flow.filter(([st]) => st.optional);
  const fr = stepFrontier(steps);
  const isNoIntel = (st) => st.objectives_documented === false && st.state === "not_started";
  const rowOpts = (st, i) => {
    const o = {};
    const cls = [];
    if (st.state === "active" || st.state === "turnin") cls.push("is-active");
    if (i === fr.nextIdx) {
      cls.push("is-next");
      o.extraBadges = `<span class="step-badge next">Next in line</span>`;
    }
    if (isNoIntel(st)) {
      cls.push("is-nodocs");
      o.extraBadges = `<span class="step-badge nodocs">No intel yet</span>`;
    }
    if (cls.length) o.extraClass = cls.join(" ");
    return o;
  };
  const renderRow = (st, i) => {
    const key = `${routeKey}|${i}`;
    const full =
      st.state === "active" || st.state === "turnin" || i === fr.nextIdx;
    if (full) return renderTargetStepFullHtml(st, i, null, rowOpts(st, i));
    return targetStepsOpen.has(key)
      ? renderTargetStepFullHtml(st, i, key, rowOpts(st, i))
      : renderTargetStepLineHtml(st, i, key, rowOpts(st, i));
  };
  let html = "";
  if (doneSteps.length) {
    const doneKey = `${routeKey}|done`;
    const open = targetStepsOpen.has(doneKey);
    const first = doneSteps[0][0];
    const last = doneSteps[doneSteps.length - 1][0];
    const range = doneSteps.length > 1
      ? ` — ${esc(first.name)} → ${esc(last.name)}`
      : ` — ${esc(first.name)}`;
    html += `<div class="step-done-block path-done">
      <button type="button" class="step-done-toggle" data-done-toggle="${esc(doneKey)}">${open ? "▾" : "▸"} ✓ <span class="num">${doneSteps.length}</span> completed${range}</button>
      ${open ? `<ol class="target-steps is-compact">${doneSteps.map(([st, i]) => renderTargetStepLineHtml(st, i, null)).join("")}</ol>` : ""}
    </div>`;
  }
  // Units: consecutive same-group steps fork; the UNTAR tail of
  // undocumented steps opens with a segment divider (UNTAR-only
  // copy — the wiki's coverage ending at Vanguard is a fact
  // about this chain, not a generic claim).
  let units = "";
  let dividerShown = false;
  for (let k = 0; k < mainFlow.length; k++) {
    const [st, i] = mainFlow[k];
    if (
      target.id === "untar-line" && !dividerShown && isNoIntel(st)
    ) {
      units += `<li class="path-divider"><span><strong>Beyond Vanguard</strong> — names and order are confirmed; objectives for these steps are not published anywhere yet. The official wiki's UNTAR coverage ends at Vanguard.</span></li>`;
      dividerShown = true;
    }
    if (st.group) {
      const members = [[st, i]];
      while (k + 1 < mainFlow.length && mainFlow[k + 1][0].group === st.group) {
        k++;
        members.push(mainFlow[k]);
      }
      const note = members[0][0].group_note;
      units += `<li class="path-fork"><ol class="target-steps is-fork-steps">${members
        .map(([mst, mi]) => renderRow(mst, mi))
        .join("")}</ol>${note ? `<div class="path-fork-caption">${esc(note)}</div>` : ""}</li>`;
      continue;
    }
    units += renderRow(st, i);
  }
  html += `<ol class="target-steps is-path">${units}</ol>`;
  if (spurFlow.length) {
    html += `<div class="path-spur"><div class="path-spur-label">Branches</div>
      <ol class="target-steps is-compact">${spurFlow.map(([st, i]) => renderRow(st, i)).join("")}</ol></div>`;
  }
  return html;
}

function renderRouteSummaryHtml(route) {
  const steps = Array.isArray(route.steps) ? route.steps : [];
  const done = Number(route.steps_done) || 0;
  const total = Number(route.steps_total) || steps.length;
  const pct = total ? Math.round((done / total) * 100) : 0;
  const xpLeft = steps
    .filter((s) => s.state !== "completed")
    .reduce((a, s) => a + (Number(s.exp) || 0), 0);
  const gates = Array.isArray(route.gates) ? route.gates : [];
  const unmet = gates.filter((g) => !g.met);
  const mapCounts = new Map();
  for (const s of steps) {
    for (const m of (Array.isArray(s.maps) ? s.maps : [])) {
      mapCounts.set(m, (mapCounts.get(m) || 0) + 1);
    }
  }
  const pills = [...mapCounts.entries()]
    .sort((a, b) => b[1] - a[1])
    .map(([m, n]) => `<span class="route-map-pill">${esc(m)} ×<span class="num">${n}</span></span>`)
    .join("");
  // v2.30: a route with no steps has no progress figure — the
  // old unconditional lead-in rendered "0/0 steps · 0%", a summary
  // of nothing that read as broken.
  const progressHtml = total > 0
    ? `<span class="route-sum-progress"><span class="num">${done}/${total}</span> steps · <span class="num">${pct}%</span></span>`
    : "";
  return `<div class="route-summary">
    ${progressHtml}
    ${xpLeft ? `<span class="route-sum-xp">≈<span class="num">${xpLeft.toLocaleString()}</span> XP left</span>` : ""}
    ${unmet.length
      ? `<span class="route-sum-gates">${unmet.map(targetGateChip).join("")}</span>`
      : gates.length
        ? `<span class="route-sum-gates"><span class="gate-chip met">✓ All gates met</span></span>`
        : ""}
    ${pills ? `<span class="route-sum-maps">${pills}</span>` : ""}
  </div>`;
}

// Crisp distance line for a route: how far away it is, in the player's
// terms — ready now, steps left, or the exact unmet gates.
function routeDistanceHtml(p) {
  const remaining = Number(p.steps_remaining);
  const parts = [];
  if (p.proximity === "ready") {
    parts.push(`<span class="route-dist-ready">Ready now</span>`);
  } else {
    if (Number.isFinite(remaining) && remaining > 0) {
      parts.push(`<span class="num">${remaining}</span> step${remaining === 1 ? "" : "s"} left`);
    }
    if (p.proximity === "active") parts.push("in progress");
  }
  const unmet = (Array.isArray(p.gates) ? p.gates : []).filter((g) => !g.met);
  if (unmet.length) {
    parts.push(unmet.slice(0, 2).map(targetGateChip).join(""));
  }
  return parts.join(" · ");
}

// v2.19 overview ordering: closest first. Achieved targets sink to the
// end of their band; the rest rank by their closest route's proximity
// class, then steps remaining.
function targetOverviewRank(t) {
  if (t.achieved) return 9;
  const paths = Array.isArray(t.paths) ? t.paths : [];
  if (paths.length) {
    const r = Number(paths[0].proximity_rank);
    return Number.isFinite(r) ? r : 3;
  }
  const steps = Array.isArray(t.steps) ? t.steps : [];
  if (steps.some((s) => s.state === "active" || s.state === "turnin")) return 1;
  return t.gates_met ? 2 : 3;
}

function targetOverviewRemaining(t) {
  const paths = Array.isArray(t.paths) ? t.paths : [];
  if (paths.length) {
    const r = Number(paths[0].steps_remaining);
    if (Number.isFinite(r)) return r;
  }
  return Math.max(0, (Number(t.steps_total) || 0) - (Number(t.steps_done) || 0));
}

// v2.30: glyph tiles for the icon-less chain targets — no target
// header is text-only again. Colors sit in the trader-dot palette
// family; the UNTAR tile is UNTAR blue.
const TARGET_GLYPHS = {
  "untar-line": { text: "UN", bg: "#2e5f8a" },
  "guiding-hand": { text: "GH", bg: "#6a5687" },
  "kappa": { text: "κ", bg: "#77612f" },
  "lightkeeper": { text: "LK", bg: "#44685a" },
};

function targetGlyphHtml(t, size = "") {
  const fallback = String(t.title || "?")
    .trim()
    .split(/\s+/)
    .map((w) => w[0])
    .slice(0, 2)
    .join("")
    .toUpperCase();
  const g = TARGET_GLYPHS[t.id] || { text: fallback || "?", bg: "#5f6672" };
  return `<span class="target-glyph${size ? ` is-${size}` : ""}" style="--glyph-bg:${g.bg}" aria-hidden="true">${esc(g.text)}</span>`;
}

// v2.30: the frontier line for a chain target, derived purely
// from step states — activity claims, never sequence claims.
function targetFrontierLine(steps) {
  const fr = stepFrontier(Array.isArray(steps) ? steps : []);
  const parts = [];
  if (fr.activeNames.length) parts.push(`Active: ${fr.activeNames.join(" · ")}`);
  if (fr.nextName) parts.push(`Next: ${fr.nextName}`);
  return parts.join(" — ");
}

// v2.30: the variant panel — the achieved case page's one job.
// The pairing is the explicit `variant_of` data link, never
// string matching; slot counts are data too.
function variantPanelHtml(sel, targets) {
  if (!sel.variant_of) return "";
  const v = targets.find((t) => t.id === sel.variant_of);
  if (!v) return "";
  const statusFor = (t) => {
    if (t.achieved) return `<span class="variant-have">You have this</span>`;
    const p = Array.isArray(t.paths) && t.paths.length ? t.paths[0] : null;
    const total = p ? Number(p.steps_total) || 0 : Number(t.steps_total) || 0;
    const done = p ? Number(p.steps_done) || 0 : Number(t.steps_done) || 0;
    const gate = (Array.isArray(t.gates) ? t.gates : []).find((g) => !g.met);
    const bits = [];
    if (total > 0) bits.push(`${done}/${total} chain steps`);
    if (gate) bits.push(String(gate.label));
    return `Not yet${bits.length ? ` — ${esc(bits.join(" · "))}` : ""}`;
  };
  const rowFor = (t) => `<div class="variant-row">
      <span class="variant-face">${t.icon ? renderItemIcon(t.icon) : targetGlyphHtml(t, "card")}</span>
      <span class="variant-name">${esc(t.title)}</span>
      <span class="variant-slots num">${t.slots ? `${Number(t.slots)} slots` : ""}</span>
      <span class="variant-status">${statusFor(t)}</span>
    </div>`;
  return `<div class="variant-panel">
    <div class="variant-panel-head">Variants — separate items, not interchangeable</div>
    ${rowFor(sel)}
    ${rowFor(v)}
    <button type="button" class="variant-open" data-target-open="${esc(v.id)}">Open the ${esc(v.title)} target</button>
  </div>`;
}

function targetCrumbHtml(sel) {
  return `<div class="target-crumb">
    <button type="button" class="target-crumb-back" id="target-back">‹ Targets</button>
    <span class="target-crumb-sep">/</span>
    <span class="target-crumb-cur">${esc(sel.title)}</span>
  </div>`;
}

// v2.30: one sticky header for every target detail — icon or
// glyph tile at 64px, state badge, and ONE derived next-action
// line, so every detail page answers "what do I do about this?"
// in the same place.
function targetHeadHtml(sel, actionLineHtml) {
  const isCase = Array.isArray(sel.paths) && sel.paths.length > 0;
  const badge = sel.achieved
    ? ` <span class="target-done-badge">${isCase ? "Owned" : "Achieved"}</span>`
    : "";
  return `<div class="target-detail-head">
    ${sel.icon ? renderItemIcon(sel.icon) : targetGlyphHtml(sel)}
    <div class="target-detail-title">
      <h2>${esc(sel.title)}${badge}</h2>
      ${actionLineHtml ? `<div class="target-detail-best">${actionLineHtml}</div>` : ""}
    </div>
  </div>`;
}

function renderTargets() {
  const root = $("#targets-body");
  if (!root) return;
  const targets = Array.isArray(S?.targets) ? S.targets : [];
  if (!targets.length) {
    root.innerHTML = `<div class="empty-msg">No targets defined in the hub data.</div>`;
    return;
  }
  const sel = targetSel ? targets.find((t) => t.id === targetSel) : null;
  if (!sel) {
    targetSel = null;
    const byProximity = (a, b) =>
      (targetOverviewRank(a) - targetOverviewRank(b))
      || (targetOverviewRemaining(a) - targetOverviewRemaining(b))
      || String(a.title || "").localeCompare(String(b.title || ""));
    // v2.30: the UNTAR line is the page's spine — a full-width
    // seasonal hero on top, its four cases as chips beneath it
    // (they leave the Cases band; no target appears twice), then
    // the regular Cases and Endgame & Story bands.
    const hero = targets.find((t) => t.id === "untar-line") || null;
    const chipTargets = targets.filter(
      (t) => t.item_id && /^untar-/.test(t.id) && t !== hero
    );
    const bands = [
      ["Cases", targets.filter((t) => t.item_id && !chipTargets.includes(t))],
      ["Endgame & Story", targets.filter((t) => !t.item_id && t !== hero)],
    ].filter(([, list]) => list.length > 0);
    const cardHtml = (t) => {
      const total = Number(t.steps_total) || 0;
      const done = Number(t.steps_done) || 0;
      const pct = total ? Math.round((done / total) * 100) : 0;
      const gates = Array.isArray(t.gates) ? t.gates : [];
      const unmet = gates.filter((g) => !g.met).length;
      const hasPaths = Array.isArray(t.paths) && t.paths.length > 0;
      const pathCount = hasPaths ? t.paths.length : (Number(t.paths_count) || 0);
      const pStatus = String(t.primary_status || "");
      const pSummary = String(t.primary_status_summary || "");
      // v2.30: an achieved case card is a signpost, not a dimmed
      // hunt — its meta names the one useful fact.
      const variant = t.variant_of ? targets.find((x) => x.id === t.variant_of) : null;
      const gateLine = t.achieved
        ? hasPaths
          ? variant && !variant.achieved
            ? `<span class="target-gates-ok">Owned — ${/^untar-/.test(variant.id) ? "UNTAR variant" : esc(variant.title)} still open</span>`
            : `<span class="target-gates-ok">Owned</span>`
          : ""
        : hasPaths && pSummary
          ? `<span class="${pStatus === "available" ? "target-gates-ok" : "target-gates-open"}">${esc(pSummary)}</span>`
          : !gates.length
            ? `<span class="faint">No gates</span>`
            : unmet === 0
              ? `<span class="target-gates-ok">All gates met</span>`
              : `<span class="target-gates-open">${unmet} gate${unmet === 1 ? "" : "s"} open</span>`;
      const remaining = targetOverviewRemaining(t);
      const metaPrefix = hasPaths
        ? `<span class="num">${pathCount}</span> path${pathCount === 1 ? "" : "s"}${!t.achieved && remaining > 0 ? ` · <span class="num">${remaining}</span> steps left on closest route` : ""} · `
        : total > 0
          ? `<span class="num">${done}/${total}</span> steps · `
          : "";
      return `<button type="button" class="target-card${t.achieved ? " is-achieved" : ""}" data-target="${esc(t.id)}">
        <span class="target-card-title">${t.icon ? renderItemIcon(t.icon) : targetGlyphHtml(t, "card")}<span>${esc(t.title)}</span>${t.achieved ? ` <span class="target-done-badge">Achieved</span>` : ""}</span>
        ${t.subtitle ? `<span class="target-card-sub">${esc(t.subtitle)}</span>` : ""}
        ${total > 0 ? `<span class="target-progress"><span class="target-progress-fill" style="width:${pct}%"></span></span>` : ""}
        <span class="target-card-meta">${metaPrefix}${gateLine}</span>
      </button>`;
    };
    const chipHtml = (t) => {
      const p = Array.isArray(t.paths) && t.paths.length ? t.paths[0] : null;
      const total = p ? Number(p.steps_total) || 0 : Number(t.steps_total) || 0;
      const done = p ? Number(p.steps_done) || 0 : Number(t.steps_done) || 0;
      const gate = (Array.isArray(t.gates) ? t.gates : []).find((g) => !g.met);
      const bits = [];
      if (t.achieved) bits.push("Owned");
      else if (total > 0 && done >= total) bits.push("chain done");
      else if (total > 0) bits.push(`${done}/${total}`);
      if (gate) bits.push(String(gate.label));
      return `<button type="button" class="target-chip" data-target="${esc(t.id)}">
        <span class="target-chip-name">${t.icon ? renderItemIcon(t.icon) : ""}<span>${esc(t.title)}</span></span>
        <span class="target-chip-meta">${esc(bits.join(" · "))}</span>
      </button>`;
    };
    let heroHtml = "";
    if (hero) {
      const hSteps = Array.isArray(hero.steps) ? hero.steps : [];
      const fr = stepFrontier(hSteps);
      const hTotal = Number(hero.steps_total) || 0;
      const hDone = Number(hero.steps_done) || 0;
      const hPct = hTotal ? Math.round((hDone / hTotal) * 100) : 0;
      const ticks = hSteps
        .map((st, i) => {
          if (st.optional) return "";
          const cls =
            st.state === "completed" ? "done"
            : st.state === "active" || st.state === "turnin" ? "active"
            : i === fr.nextIdx ? "next"
            : st.objectives_documented === false ? "nodocs"
            : "todo";
          return `<span class="tick ${cls}" title="${esc(st.name)}"></span>`;
        })
        .join("");
      const frontierLine = targetFrontierLine(hSteps);
      heroHtml = `<div class="target-band target-hero-band">
        <div class="target-band-head"><span>Seasonal</span></div>
        <button type="button" class="target-hero" data-target="${esc(hero.id)}">
          ${targetGlyphHtml(hero)}
          <span class="target-hero-main">
            <span class="target-hero-title">${esc(hero.title)} <span class="target-hero-prog num">${hDone}/${hTotal} · ${hPct}%</span></span>
            ${hero.subtitle ? `<span class="target-hero-sub">${esc(hero.subtitle)}</span>` : ""}
            <span class="target-progress"><span class="target-progress-fill" style="width:${hPct}%"></span></span>
            <span class="target-hero-path">${ticks}</span>
            ${frontierLine ? `<span class="target-hero-frontier">${esc(frontierLine)}</span>` : ""}
          </span>
        </button>
        ${chipTargets.length ? `<div class="target-hero-chips">${[...chipTargets].sort(byProximity).map(chipHtml).join("")}</div>` : ""}
      </div>`;
    }
    root.innerHTML = heroHtml + bands.map(([label, list]) => `
      <div class="target-band">
        <div class="target-band-head"><span>${esc(label)}</span><span class="num">${list.length}</span></div>
        <div class="target-grid">${[...list].sort(byProximity).map(cardHtml).join("")}</div>
      </div>`).join("");
    root.querySelectorAll("[data-target]").forEach((b) => {
      b.addEventListener("click", () => {
        targetSel = b.dataset.target;
        // v2.30: target-local navigation re-renders Targets only
        // (a full render() rebuilds all 8 views per click — the
        // heaviest frame the app produces, and the route-switch
        // ghosting suspect).
        renderTargets();
        syncStickyOffsets();
      });
    });
    return;
  }

  const paths = Array.isArray(sel.paths) ? sel.paths : [];
  if (paths.length > 0) {
    // v2.19 master-detail: the left picker lists routes ranked by live
    // proximity (server order); the right pane shows the SELECTED
    // route's stepper. Default selection is the closest route.
    const selPath = paths.find((p) => p.id === targetRouteSel[sel.id]) || paths[0];
    const pickerHtml = paths.map((p) => {
      const isSel = p.id === selPath.id;
      // v2.30: the Curated badge's tooltip names THIS path's own
      // gate (from its subtitle) — the old fixed title named the
      // UNTAR Ammo Case gate on every curated path, including
      // the Medicine/Plate/Magazine barters.
      const curatedTitle = p.subtitle
        ? `Curated route — ${p.subtitle}`
        : "Curated route (owner-confirmed pattern)";
      return `<button type="button" class="route-row${isSel ? " is-selected" : ""}" data-route="${esc(p.id)}" title="${esc(p.status_summary || "")}">
        <span class="route-row-main">${esc(p.label || p.kind)}${p.price_label ? ` · <span class="num">${esc(p.price_label)}</span>` : ""}${p.curated ? ` <span class="step-badge" title="${esc(curatedTitle)}">Curated</span>` : ""}</span>
        <span class="route-row-dist">${routeDistanceHtml(p)}</span>
      </button>`;
    }).join("");
    const pReqs = Array.isArray(selPath.requires_items) ? selPath.requires_items : [];
    const reqsHtml = pReqs.length
      ? `<div class="target-path-reqs"><span class="faint">Requires:</span> ${pReqs.map((r) => `<span class="target-req-chip">${esc(r.name || r.item)} <span class="num">×${esc(fmtReqCount(r.count))}</span></span>`).join("")}</div>`
      : "";
    const mdHtml = `<div class="target-md">
        <div class="target-routes">${pickerHtml}</div>
        <div class="target-route-detail">
          ${renderRouteSummaryHtml(selPath)}
          ${selPath.subtitle ? `<div class="target-path-sub">${esc(selPath.subtitle)}</div>` : ""}
          ${reqsHtml}
          ${renderStepperHtml(selPath.steps, `${sel.id}|${selPath.id}`, selPath, sel.icon)}
          ${selPath.boundary_missing ? `<div class="target-note target-boundary-warn">Chain boundary not found in the shipped chain data — showing the full chain. The target data needs a fix.</div>` : ""}
          ${selPath.note ? `<div class="target-note">${esc(selPath.note)}</div>` : ""}
        </div>
      </div>`;
    if (sel.achieved) {
      // v2.30: an achieved case's detail is a record page, not a
      // hunt — Owned header, the variant panel as its one job,
      // and the acquisition routes demoted to a closed
      // disclosure at the bottom.
      root.innerHTML = `${targetCrumbHtml(sel)}
      <div class="panel target-detail">
        ${targetHeadHtml(sel, "In your stash")}
        ${sel.note ? `<div class="target-note">${esc(sel.note)}</div>` : ""}
        ${variantPanelHtml(sel, targets)}
        <details class="target-routes-disclosure">
          <summary>Other ways this is obtained</summary>
          ${mdHtml}
        </details>
      </div>`;
      bindTargetDetailEvents(root, sel);
      return;
    }
    const best = paths[0];
    const actionLine = `Closest: ${esc(best.label || best.kind)}${best.price_label ? ` · ${esc(best.price_label)}` : ""} — ${routeDistanceHtml(best)}`;
    root.innerHTML = `${targetCrumbHtml(sel)}
    <div class="panel target-detail">
      ${targetHeadHtml(sel, actionLine)}
      ${sel.note ? `<div class="target-note">${esc(sel.note)}</div>` : ""}
      ${variantPanelHtml(sel, targets)}
      ${mdHtml}
    </div>`;
    bindTargetDetailEvents(root, sel);
    return;
  }

  const steps = Array.isArray(sel.steps) ? sel.steps : [];
  const frontierLine = targetFrontierLine(steps);
  const actionLine = frontierLine
    ? esc(frontierLine)
    : sel.achieved
      ? "Complete"
      : sel.subtitle
        ? esc(sel.subtitle)
        : "";
  root.innerHTML = `${targetCrumbHtml(sel)}
  <div class="panel target-detail">
    ${targetHeadHtml(sel, actionLine)}
    ${renderRouteSummaryHtml(sel)}
    ${renderChainPathHtml(steps, sel.id, sel)}
    ${sel.boundary_missing ? `<div class="target-note target-boundary-warn">Chain boundary not found in the shipped chain data — showing the full chain. The target data needs a fix.</div>` : ""}
    ${sel.note ? `<div class="target-note">${esc(sel.note)}</div>` : ""}
  </div>`;
  bindTargetDetailEvents(root, sel);
}

function bindTargetDetailEvents(root, sel) {
  // v2.30: every handler here re-renders the Targets view only —
  // the full-app render() on each route click / step toggle was
  // the heaviest frame in the app (see renderTargets).
  const rerender = () => {
    renderTargets();
    syncStickyOffsets();
  };
  const back = root.querySelector("#target-back");
  if (back) {
    back.addEventListener("click", () => {
      targetSel = null;
      rerender();
    });
  }
  root.querySelectorAll("[data-target-open]").forEach((b) => {
    b.addEventListener("click", () => {
      targetSel = b.dataset.targetOpen;
      rerender();
    });
  });
  root.querySelectorAll("[data-route]").forEach((b) => {
    b.addEventListener("click", () => {
      targetRouteSel[sel.id] = b.dataset.route;
      rerender();
    });
  });
  const toggle = (key) => {
    if (!key) return;
    if (targetStepsOpen.has(key)) targetStepsOpen.delete(key);
    else targetStepsOpen.add(key);
    rerender();
  };
  root.querySelectorAll("[data-step-toggle]").forEach((el) => {
    el.addEventListener("click", () => toggle(el.dataset.stepToggle));
  });
  root.querySelectorAll("[data-done-toggle]").forEach((el) => {
    el.addEventListener("click", () => toggle(el.dataset.doneToggle));
  });
}

function renderItems() {
  const root = $("#items-body");
  if (!root || !S) return;
  // v2.23 layout: the loot panel is the whole page. No Watch For
  // section — the need sets live in the filter bar as toggles
  // (Needed now / Coming up, counts from the same derivations the
  // old section rendered) and the list below is the page's only
  // scroll region. Row/card need context appears while a need
  // filter is active (see lootNeedContextFor).
  const neededNowCount = computeNeededNowItems().length;
  const comingUpCount = (Array.isArray(S?.coming_up) ? S.coming_up : []).length;

  const loot = S?.loot && typeof S.loot === "object" ? S.loot : null;
  const fleaOn = effectiveFlea(loot);
  const fleaLabel = (loot && typeof loot.flea_label === "string" && loot.flea_label.trim())
    ? loot.flea_label.trim()
    : (loot?.flea_open ? "LIVE MARKET DATA" : "PRE-OPENING MARKET DATA");
  const unifiedRows = filterLootRowsByName(loot?.unified);
  const groupCounts = (loot && typeof loot.group_counts === "object" && loot.group_counts) || {};
  const groupTotal = Object.values(groupCounts).reduce((a, b) => a + (Number(b) || 0), 0);
  const needChipsHtml = [
    ["now", "Needed now", neededNowCount, "Only items needed right now: FiR items for active quests and items for your closest target barters."],
    ["up", "Coming up", comingUpCount, "Only items needed by future quests and upcoming keys."],
  ].map(([key, label, n, tip]) => {
    const isOn = lootNeedSets.has(key);
    return `<button type="button" class="loot-chip need-chip${isOn ? " on" : ""}" data-need-set="${key}" aria-pressed="${isOn ? "true" : "false"}" title="${esc(tip)}">${esc(label)} <span class="num">${n}</span></button>`;
  }).join("");
  const chipsHtml = LOOT_GROUP_LABELS.map(([code, label]) => {
    const n = code === "all" ? groupTotal : (Number(groupCounts[code]) || 0);
    const count = n ? ` <span class="num">${n}</span>` : "";
    const isOn = code === "all" ? lootGroups.size === 0 : lootGroups.has(code);
    return `<button type="button" class="loot-chip${isOn ? " on" : ""}" data-loot-group="${code}" aria-pressed="${isOn ? "true" : "false"}">${esc(label)}${count}</button>`;
  }).join("");
  const overrideChip = loot?.flea_override === true
    ? `<button type="button" class="flea-toggle-btn" data-flea-override="auto" title="You marked the flea market open. Click to return to automatic detection.">Marked open · Auto</button>`
    : loot?.flea_override === false
      ? `<button type="button" class="flea-toggle-btn" data-flea-override="auto" title="You marked the flea market closed. Click to return to automatic detection.">Marked closed · Auto</button>`
      : "";

  root.innerHTML = `<div class="items-stack">
    <div class="panel items-panel items-loot-panel">
      <div class="items-panel-head">
        <h2>Loot — keep or sell</h2>
        <span class="loot-flea-badge${loot?.flea_open ? " is-live" : ""}" title="${esc(loot?.flea_reason || "")}">${esc(fleaLabel)}</span>
        ${overrideChip}
        <div class="eco-switch" role="group" aria-label="Economy mode">
          <button type="button" class="${!fleaOn ? "on" : ""}" data-eco="traders" aria-pressed="${!fleaOn ? "true" : "false"}">Traders Only</button>
          <button type="button" class="${fleaOn ? "on" : ""}" data-eco="both" aria-pressed="${fleaOn ? "true" : "false"}" title="${loot?.flea_open ? "Show flea columns inline" : "The hub only auto-opens flea on a real flea sale in your logs. Click to mark the market open."}">Traders + Flea</button>
        </div>
      </div>
      <div class="loot-filter-bar">
        <div class="loot-chips" role="group" aria-label="Loot categories">${needChipsHtml}${chipsHtml}</div>
        <div class="loot-bar-right">
          ${!fleaOn ? `<button type="button" class="loot-chip${showPreFleaEst ? " on" : ""}" data-est-toggle aria-pressed="${showPreFleaEst ? "true" : "false"}" title="Show a muted pre-opening flea estimate column. Off by default; never displaces live trader value.">Pre-flea est.</button>` : ""}
          <div class="loot-view-toggle" role="group" aria-label="Loot view mode">
            <button type="button" class="${lootViewMode === "table" ? "on" : ""}" data-loot-view="table" aria-pressed="${lootViewMode === "table" ? "true" : "false"}">Table</button>
            <button type="button" class="${lootViewMode === "grid" ? "on" : ""}" data-loot-view="grid" aria-pressed="${lootViewMode === "grid" ? "true" : "false"}">Grid</button>
          </div>
          <input id="loot-name-input" class="items-check-input loot-name-input" type="search" autocomplete="off" spellcheck="false"
            value="${esc(lootNameQuery)}" placeholder="Filter loot by name (e.g. tape, bolts)…">
        </div>
      </div>
      <div id="loot-unified-content">${renderUnifiedLootHtml(unifiedRows, fleaOn)}</div>
    </div>
  </div>`;

  root.querySelectorAll("[data-need-set]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const key = btn.dataset.needSet;
      if (lootNeedSets.has(key)) lootNeedSets.delete(key);
      else lootNeedSets.add(key);
      // Refetch either way: activating a set pulls the full priced
      // list (see lootApiUrl), deactivating the last one returns to
      // the standard top-200.
      try {
        await fetchFilteredLoot();
        showError("");
      } catch (err) {
        showError(`Loot filter failed: ${err.message}`);
      }
      render();
    });
  });
  root.querySelectorAll("[data-loot-group]").forEach((btn) => {
    btn.addEventListener("click", () => toggleLootGroup(btn.dataset.lootGroup));
  });
  root.querySelectorAll("[data-loot-view]").forEach((btn) => {
    btn.addEventListener("click", () => setLootViewMode(btn.dataset.lootView));
  });
  root.querySelectorAll("[data-eco]").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (btn.dataset.eco === "traders") {
        ecoView = "traders";
        render();
      } else if (loot?.flea_open) {
        ecoView = "both";
        render();
      } else {
        // Marking the market open is the existing manual override.
        patchFleaOverride(true);
      }
    });
  });
  const estBtn = root.querySelector("[data-est-toggle]");
  if (estBtn) {
    estBtn.addEventListener("click", () => {
      showPreFleaEst = !showPreFleaEst;
      render();
    });
  }
  const lootNameInp = root.querySelector("#loot-name-input");
  if (lootNameInp) {
    lootNameInp.addEventListener("input", () => {
      lootNameQuery = lootNameInp.value;
      updateLootLists();
    });
  }
  const fleaBtn = root.querySelector("[data-flea-override]");
  if (fleaBtn) {
    fleaBtn.addEventListener("click", () => {
      patchFleaOverride(null);
    });
  }
}

function renderUnidentifiedSection(idPrefix) {
  const unids = unidentifiedQuests();
  if (!unids.length) return "";
  const proposalCount = unids.filter((q) => q && q.proposal).length;
  if (!unidHasAutoOpened && proposalCount > 0) {
    unidOpen = true;
    unidHasAutoOpened = true;
  }
  const sorted = [...unids].sort((a, b) => {
    const ta = a.started_utc || "";
    const tb = b.started_utc || "";
    return tb.localeCompare(ta) || shortQuestId(a).localeCompare(shortQuestId(b));
  });
  const proposalBadge = proposalCount > 0
    ? ` <span class="unid-proposal-count">· <span class="num">${proposalCount}</span> ${proposalCount === 1 ? "proposal" : "proposals"}</span>`
    : "";
  const hintHtml = `<div class="unid-hint">Named once identified in-game — these light up automatically once mapped.</div>`;
  const rowsHtml = unidOpen
    ? `<div class="unid-body">${sorted.map((q) => {
        const sid = shortQuestId(q);
        const picked = q.started_utc ? `picked up ${fmtLocalDateTime(q.started_utc)}` : "pickup time unknown";
        let extraHtml = "";
        if (q.proposal) {
          const p = q.proposal;
          const pQuestId = String(p.quest_id || q.id || q.key || "");
          const pName = String(p.name || "");
          const pTrader = String(p.trader || q.trader || "");
          const pOcr = String(p.raw_ocr || "");
          const seenText = (p.seen_utc ? fmtLocalDateTime(p.seen_utc) : "") || p.seen_utc || "unknown time";
          const fromText = pTrader || "unknown trader";
          const isPending = pendingMappingKeys.has(pQuestId);
          const disabledAttr = isPending ? "disabled" : "";
          extraHtml = `<div class="unid-proposal">
            <div class="unid-proposal-msg">Looks like this is '<strong>${esc(pName)}</strong>' (from ${esc(fromText)}, seen ${esc(seenText)})</div>
            <div class="unid-proposal-ocr"><span class="unid-ocr-label">raw OCR:</span> <code>${esc(pOcr || "—")}</code></div>
            <div class="unid-proposal-actions">
              <button type="button" class="unid-btn-confirm" data-map-confirm data-quest-id="${esc(pQuestId)}" data-map-name="${esc(pName)}" data-map-trader="${esc(pTrader)}" data-map-ocr="${esc(pOcr)}" ${disabledAttr}>${isPending ? "Saving…" : "Confirm"}</button>
              <button type="button" class="unid-btn-reject" data-map-reject data-quest-id="${esc(pQuestId)}" data-map-name="${esc(pName)}" ${disabledAttr}>Reject</button>
            </div>
          </div>`;
        } else if (Array.isArray(q.candidates) && q.candidates.length > 0) {
          const candQuestId = String(q.id || q.key || "");
          const isPending = pendingMappingKeys.has(candQuestId);
          const disabledAttr = isPending ? "disabled" : "";
          const candRows = q.candidates.map((c, idx) => {
            const cName = String(c?.name || "");
            const cTrader = String(c?.trader || q.trader || "");
            const cOcr = String(c?.raw_ocr || "");
            const seenText = (c?.seen_utc ? fmtLocalDateTime(c.seen_utc) : "") || c?.seen_utc || "unknown time";
            const metaParts = [cTrader, `seen ${seenText}`].filter(Boolean).join(" · ");
            return `<div class="unid-cand-row">
              <div class="unid-cand-info">
                <div class="unid-cand-head">
                  <span class="unid-cand-name">${esc(cName)}</span>
                  <span class="unid-cand-meta">${esc(metaParts)}</span>
                </div>
                <div class="unid-proposal-ocr"><span class="unid-ocr-label">raw OCR:</span> <code>${esc(cOcr || "—")}</code></div>
              </div>
              <button type="button" class="unid-btn-pick" data-map-pick data-quest-id="${esc(candQuestId)}" data-cand-idx="${idx}" data-map-name="${esc(cName)}" data-map-trader="${esc(cTrader)}" data-map-ocr="${esc(cOcr)}" ${disabledAttr}>${isPending ? "Saving…" : "This is it"}</button>
            </div>`;
          }).join("");
          extraHtml = `<div class="unid-candidates">${candRows}</div>`;
        } else if (q.inferred_proposal) {
          const ip = q.inferred_proposal;
          const ipQuestId = String(ip.quest_id || q.id || q.key || "");
          const ipName = String(ip.name || "");
          const ipTrader = String(q.trader || "");
          const ipReason = String(ip.reason || "");
          const isPending = pendingMappingKeys.has(ipQuestId);
          const disabledAttr = isPending ? "disabled" : "";
          extraHtml = `<div class="unid-proposal">
            <div class="unid-proposal-msg">Chain inference: this looks like '<strong>${esc(ipName)}</strong>'</div>
            <div class="unid-proposal-ocr"><span class="unid-ocr-label">why:</span> <code>${esc(ipReason)}</code></div>
            <div class="unid-proposal-actions">
              <button type="button" class="unid-btn-confirm" data-map-confirm data-quest-id="${esc(ipQuestId)}" data-map-name="${esc(ipName)}" data-map-trader="${esc(ipTrader)}" data-map-ocr="" ${disabledAttr}>${isPending ? "Saving…" : "Confirm"}</button>
              <button type="button" class="unid-btn-reject" data-map-reject data-quest-id="${esc(ipQuestId)}" data-map-name="${esc(ipName)}" ${disabledAttr}>Reject</button>
            </div>
          </div>`;
        } else if (Array.isArray(q.inferred_candidates) && q.inferred_candidates.length > 0) {
          const icQuestId = String(q.id || q.key || "");
          const isPending = pendingMappingKeys.has(icQuestId);
          const disabledAttr = isPending ? "disabled" : "";
          const icRows = q.inferred_candidates.map((c, idx) => {
            const cName = String(c?.name || "");
            const cReason = String(c?.reason || "");
            return `<div class="unid-cand-row">
              <div class="unid-cand-info">
                <div class="unid-cand-head">
                  <span class="unid-cand-name">${esc(cName)}</span>
                  <span class="unid-cand-meta">chain inference</span>
                </div>
                <div class="unid-proposal-ocr"><span class="unid-ocr-label">why:</span> <code>${esc(cReason)}</code></div>
              </div>
              <button type="button" class="unid-btn-pick" data-map-pick-inferred data-quest-id="${esc(icQuestId)}" data-cand-idx="${idx}" data-map-name="${esc(cName)}" data-map-trader="${esc(q.trader || "")}" ${disabledAttr}>${isPending ? "Saving…" : "This is it"}</button>
            </div>`;
          }).join("");
          extraHtml = `<div class="unid-candidates">${icRows}</div>`;
        }
        return `<div class="unid-entry">
          <div class="unid-row">
            <span class="unid-trader">${q.trader ? renderTraderBadge(q.trader) : `<span class="faint">Unknown trader</span>`}</span>
            <span class="unid-picked">${esc(picked)}</span>
            <span class="unid-tags">
              <span class="unmapped-tag">Unmapped seasonal</span>
              <span class="unid-sid num">${esc(sid)}</span>
            </span>
          </div>
          ${extraHtml}
        </div>`;
      }).join("")}</div>`
    : "";
  return `<div class="panel band unid-band ${unidOpen ? "open" : ""}">
    <button type="button" class="bg-toggle" data-unid-toggle="${esc(idPrefix)}" aria-expanded="${unidOpen ? "true" : "false"}">
      <span>Unmapped seasonal — needs mapping (<span class="num">${sorted.length}</span>)${proposalBadge}</span>
      <span>${unidOpen ? "Hide ▾" : "Show ▸"}</span>
    </button>
    ${hintHtml}
    ${rowsHtml}
  </div>`;
}

function wireUnidentifiedEvents(container) {
  if (!container) return;
  container.querySelectorAll("[data-unid-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      unidOpen = !unidOpen;
      renderDispatch();
      renderTasks();
    });
  });

  container.querySelectorAll("[data-map-confirm]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const questId = btn.dataset.questId || "";
      const q = unidentifiedQuests().find((x) => String(x.proposal?.quest_id || x.id || x.key || "") === questId);
      const p = q?.proposal;
      confirmQuestMapping(
        questId,
        p ? p.name : (btn.dataset.mapName || ""),
        p ? (p.trader || q.trader || "") : (btn.dataset.mapTrader || ""),
        p ? (p.raw_ocr || "") : (btn.dataset.mapOcr || "")
      );
    });
  });

  container.querySelectorAll("[data-map-reject]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const questId = btn.dataset.questId || "";
      const q = unidentifiedQuests().find((x) => String(x.proposal?.quest_id || x.id || x.key || "") === questId);
      const p = q?.proposal;
      rejectQuestMapping(
        questId,
        p ? p.name : (btn.dataset.mapName || "")
      );
    });
  });

  container.querySelectorAll("[data-map-pick]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const questId = btn.dataset.questId || "";
      const idx = Number(btn.dataset.candIdx);
      const q = unidentifiedQuests().find((x) => String(x.id || x.key || "") === questId);
      const c = Number.isInteger(idx) && Array.isArray(q?.candidates) ? q.candidates[idx] : null;
      confirmQuestMapping(
        questId,
        c ? c.name : (btn.dataset.mapName || ""),
        c ? (c.trader || q.trader || "") : (btn.dataset.mapTrader || ""),
        c ? (c.raw_ocr || "") : (btn.dataset.mapOcr || "")
      );
    });
  });

  container.querySelectorAll("[data-map-pick-inferred]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const questId = btn.dataset.questId || "";
      const idx = Number(btn.dataset.candIdx);
      const q = unidentifiedQuests().find((x) => String(x.id || x.key || "") === questId);
      const c = Number.isInteger(idx) && Array.isArray(q?.inferred_candidates) ? q.inferred_candidates[idx] : null;
      confirmQuestMapping(
        questId,
        c ? c.name : (btn.dataset.mapName || ""),
        q ? (q.trader || "") : (btn.dataset.mapTrader || ""),
        ""
      );
    });
  });
}

function renderDailiesSection() {
  const dailies = S?.dailies || [];
  if (!dailies.length) return "";
  const allDone = dailies.every((d) => String(d.status || "").toLowerCase() === "completed");
  const rowsHtml = dailiesOpen
    ? (allDone
      ? `<div class="daily-all-done">All dailies done</div>`
      : `<div class="daily-body">${dailies.map((d) => {
        const trader = d.trader || "Unknown";
        const label = `Daily — ${trader}`;
        const labelHtml = trader !== "Unknown"
          ? `<span class="trader-badge">${renderTraderDot(trader)}<span>${esc(label)}</span></span>`
          : `<span class="faint">${esc(label)}</span>`;
        const timeParts = [];
        if (d.started_utc) timeParts.push(`Accepted ${fmtLocalDateTime(d.started_utc)}`);
        if (d.finished_utc) timeParts.push(`Finished ${fmtLocalDateTime(d.finished_utc)}`);
        const times = timeParts.length ? timeParts.join(" · ") : "—";
        const status = String(d.status || "active");
        const statusCls = status === "completed" ? "daily-done" : status === "failed" ? "daily-failed" : "daily-active";
        const rewards = Array.isArray(d.rewards) && d.rewards.length
          ? d.rewards.map(esc).join(", ")
          : `<span class="faint">No item rewards</span>`;
        const objectives = Array.isArray(d.objectives) && d.objectives.length
          ? `<div class="daily-objectives">${d.objectives.map((o) => `<div class="daily-objective">${esc(o)}</div>`).join("")}</div>`
          : "";
        return `<div class="daily-row-wrap"><div class="daily-row">
          <span class="daily-trader">${labelHtml}</span>
          <span class="daily-time num">${esc(times)}</span>
          <span class="daily-status ${statusCls}">${esc(status)}</span>
          <span class="daily-rewards">${rewards}</span>
        </div>${objectives}</div>`;
      }).join("")}</div>`)
    : (allDone ? `<div class="daily-all-done">All dailies done</div>` : "");
  return `<div class="panel band daily-band ${dailiesOpen ? "open" : ""}">
    <button type="button" class="bg-toggle" id="dailies-toggle" aria-expanded="${dailiesOpen ? "true" : "false"}">
      <span>Daily / Operational (<span class="num">${dailies.length}</span>)</span>
      <span>${dailiesOpen ? "Hide ▾" : "Show ▸"}</span>
    </button>
    ${rowsHtml}
  </div>`;
}

// v2.20A: the All / Kappa / Lightkeeper lens only affects the quest
// views; on Items / Session / Settings it was inert chrome.
const LENS_VIEWS = ["dispatch", "maps", "tasks", "targets"];

function renderTopBar() {
  const lensGroup = $("#lens-group");
  if (lensGroup) {
    lensGroup.classList.toggle("hidden", !LENS_VIEWS.includes(activeView));
  }
  // v2.22: Items and Maps pin the shell to the viewport and scroll
  // internally, so the working surface (loot, map) gets every pixel the
  // chrome doesn't need. Other views keep the normal page flow.
  document.body.classList.toggle("view-fill", activeView === "items" || activeView === "maps");
  document.querySelectorAll(".lens-group button").forEach((b) => {
    b.classList.toggle("on", b.dataset.lens === lens);
  });
  document.querySelectorAll(".tb-nav button").forEach((b) => {
    b.classList.toggle("on", b.dataset.view === activeView);
  });
  document.querySelectorAll("main .view").forEach((v) => {
    v.classList.toggle("on", v.id === `view-${activeView}`);
  });
}

function renderFooter() {
  const h = S.health || {};
  const runTotal = (S.quests || []).filter((q) => isRunnableQuest(q) && !isUnidentifiedQuest(q)).length;
  const blkTotal = (S.quests || []).filter((q) => isLiveQuest(q) && !isUnidentifiedQuest(q) && isBlockedQuest(q)).length;
  const left = [];
  // v2.20A: level + wallet live in exactly ONE place in the global
  // chrome — this footer. (The Dispatch rail's player card duplicated
  // both, plus parser health; it is gone.)
  if (S.level?.value > 0) left.push(`Level <span class="num">${esc(S.level.value)}</span>`);
  if (S.mode) left.push(esc(S.mode));
  const wallet = currentCapture().wallet;
  if (wallet && (wallet.rub != null || wallet.eur != null || wallet.usd != null)) {
    const wParts = [];
    if (wallet.rub != null) wParts.push(`₽<span class="num">${esc(fmtCurrencyInt(wallet.rub))}</span>`);
    if (wallet.eur != null) wParts.push(`€<span class="num">${esc(fmtCurrencyInt(wallet.eur))}</span>`);
    if (wallet.usd != null) wParts.push(`$<span class="num">${esc(fmtCurrencyInt(wallet.usd))}</span>`);
    const wTip = isValidTimestamp(wallet.captured_utc) ? ` title="Wallet captured ${esc(fmtWalletTime(wallet.captured_utc))}"` : "";
    if (wParts.length) left.push(`<span class="foot-wallet"${wTip}>${wParts.join(" · ")}</span>`);
  }
  left.push(`<span class="num">${runTotal}</span> ${runTotal === 1 ? "quest ready" : "quests ready"}`);
  if (blkTotal > 0) left.push(`<span class="num">${blkTotal}</span> blocked`);

  const right = [];
  if (S.generated_utc) right.push(`Updated <span class="num">${esc(fmtTs(S.generated_utc))}</span>`);
  if (h.game_version) right.push(`Game <span class="num">${esc(h.game_version)}</span>`);

  $("#foot").innerHTML = `<span>${left.join(" · ")}</span><span>${right.join(" · ")}</span>`;
}

function renderSegmentedState(q) {
  const cur = q.tstate || "";
  const disabled = pendingKeys.has(q.key) ? "disabled" : "";
  return `<span class="tstate" role="group" aria-label="Quest state">${TSTATES.map((ts) => {
    const isOn = cur === ts;
    return `<button type="button" data-ts="${ts}" data-key="${esc(q.key)}" class="${isOn ? "on" : ""}" ${disabled}>${TSTATE_LABELS[ts]}</button>`;
  }).join("")}</span>`;
}

function renderCompactStatePicker(q) {
  const cur = q.tstate || "";
  const isOpen = openStateKey === q.key;
  const label = cur ? TSTATE_LABELS[cur] : "Set state";
  const trigCls = ["state-trigger", cur ? "is-set" : "", cur === "blocked" ? "is-blocked" : ""].filter(Boolean).join(" ");
  const disabled = pendingKeys.has(q.key) ? "disabled" : "";
  const menuHtml = isOpen
    ? `<div class="state-menu" role="menu" aria-label="Choose quest state">${TSTATES.map((ts) => {
        const isOn = cur === ts;
        return `<button type="button" role="menuitem" data-ts="${ts}" data-key="${esc(q.key)}" class="${isOn ? "on" : ""}">${TSTATE_LABELS[ts]}</button>`;
      }).join("")}</div>`
    : "";
  return `<div class="state-picker" data-picker="${esc(q.key)}">
    <button type="button" class="${trigCls}" data-state-toggle="${esc(q.key)}" aria-expanded="${isOpen ? "true" : "false"}" ${disabled}>${esc(label)} ▾</button>
    ${menuHtml}
  </div>`;
}

// ---------- Logs folder picker & honest empty-state helpers ----------
const DEFAULT_LOGS_PATH_HINT = "C:\\Battlestate Games\\Escape from Tarkov\\Logs";

function logsInfo() {
  const l = S?.logs && typeof S.logs === "object" ? S.logs : null;
  return {
    configured: !!(l && l.configured),
    found: !!(l && l.found),
    path: l?.path ? String(l.path) : "",
    source: l?.source ? String(l.source) : "none",
    sessions: l?.sessions != null && Number.isFinite(Number(l.sessions)) ? Number(l.sessions) : 0,
    logs_through: l?.logs_through ? String(l.logs_through) : "",
    last_digest_utc: l?.last_digest_utc ? String(l.last_digest_utc) : "",
    raids_parsed: l?.raids_parsed != null && Number.isFinite(Number(l.raids_parsed))
      ? Number(l.raids_parsed)
      : (S?.health?.raids_parsed != null ? Number(S.health.raids_parsed) : (S?.raids || []).length),
  };
}

function logsFound() {
  return logsInfo().found;
}

function hasParsedLogData() {
  return (Array.isArray(S?.raids) && S.raids.length > 0)
    || (Array.isArray(S?.activity) && S.activity.length > 0);
}

function logsSourceBadge(source) {
  switch (String(source || "").toLowerCase()) {
    case "saved":
      return { label: "Saved", cls: "is-saved" };
    case "default":
      return { label: "Auto", cls: "is-auto" };
    case "localappdata":
      return { label: "LocalAppData", cls: "is-localappdata" };
    default:
      return null;
  }
}

function fmtLogsFoundMessage(data) {
  const raids = Number(data?.raids);
  const through = data?.logs_through ? String(data.logs_through) : "";
  const raidPart = Number.isFinite(raids) ? plural(raids, "raid") : "Logs updated";
  return through ? `Found ${raidPart}, logs through ${through}` : `Found ${raidPart}`;
}

function applyLogsSuccess(data) {
  if (data?.snapshot && typeof data.snapshot === "object") {
    S = data.snapshot;
    if (data.logs && !S.logs) S.logs = data.logs;
  } else if (S && data?.logs) {
    S.logs = data.logs;
  }
  if (S?.capture && typeof S.capture === "object") {
    captureStatus = S.capture;
  }
  logsPathFallbackOpen = false;
  logsPathInput = "";
  logsPickerErr = "";
  logsPickerMsg = data?.message ? String(data.message) : fmtLogsFoundMessage(data);
  mapsListLoaded = false;
  mapsListSig = "";
  mapsListStale = false;
  mapDataCache.clear();
  mapDataSigs.clear();
  mapDataStaleIds.clear();
  resetDispatchRenderSigs();
  resetMapsRenderSigs();
  showError("");
  render();
  if (activeView === "maps") {
    ensureMapsLoaded(true);
  }
  syncCapturePolling();
}

function renderLogsUi() {
  if (!S) return;
  renderDispatch();
  renderSession();
  renderSettings();
  syncStickyOffsets();
}

async function pickLogsFolder() {
  if (logsPickerPending) return;
  logsPickerPending = true;
  logsPickerErr = "";
  logsPickerMsg = "";
  renderLogsUi();
  try {
    const r = await fetch("/api/logs/pick", { method: "POST" });
    let data = null;
    try {
      data = await r.json();
    } catch {
      data = null;
    }
    if (data?.logs && S) S.logs = data.logs;

    if (r.status === 501 || data?.supported === false) {
      logsPathFallbackOpen = true;
      if (!logsPathInput) logsPathInput = logsInfo().path || "";
      logsPickerErr = data?.error || "Folder picker dialog is unavailable. Paste the path to your Logs folder below.";
      return;
    }
    if (r.ok && data?.cancelled) {
      return;
    }
    if (!r.ok || !data?.ok) {
      logsPickerErr = data?.error || `Could not use that folder (HTTP ${r.status}).`;
      return;
    }
    applyLogsSuccess(data);
  } catch (err) {
    logsPathFallbackOpen = true;
    if (!logsPathInput) logsPathInput = logsInfo().path || "";
    logsPickerErr = `Could not open folder picker: ${err.message}. You can enter the path below.`;
  } finally {
    logsPickerPending = false;
    renderLogsUi();
    if (logsPathFallbackOpen) {
      const inp = document.querySelector(`#view-${activeView} .logs-path-input`);
      if (inp) inp.focus();
    }
  }
}

async function submitLogsPath(rawPath) {
  if (logsPickerPending) return;
  const trimmed = String(rawPath ?? "").trim();
  logsPathInput = trimmed;
  if (!trimmed) {
    logsPathFallbackOpen = true;
    logsPickerErr = "Enter the path to your Escape from Tarkov Logs folder.";
    renderLogsUi();
    const inp = document.querySelector(`#view-${activeView} .logs-path-input`);
    if (inp) inp.focus();
    return;
  }
  logsPickerPending = true;
  logsPickerErr = "";
  logsPickerMsg = "";
  renderLogsUi();
  try {
    const r = await fetch("/api/logs", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ path: trimmed }),
    });
    let data = null;
    try {
      data = await r.json();
    } catch {
      data = null;
    }
    if (data?.logs && S) S.logs = data.logs;
    if (!r.ok || !data?.ok) {
      logsPathFallbackOpen = true;
      logsPickerErr = data?.error || `Invalid Logs folder (HTTP ${r.status}).`;
      return;
    }
    applyLogsSuccess(data);
  } catch (err) {
    logsPathFallbackOpen = true;
    logsPickerErr = `Failed to save Logs folder: ${err.message}`;
  } finally {
    logsPickerPending = false;
    renderLogsUi();
    if (logsPathFallbackOpen) {
      const inp = document.querySelector(`#view-${activeView} .logs-path-input`);
      if (inp) inp.focus();
    }
  }
}

function renderLogsFeedbackAndFallback(showInlineFallback = true) {
  const parts = [];
  if (logsPickerMsg) {
    parts.push(`<div class="logs-feedback is-ok">
      <span>${esc(logsPickerMsg)}</span>
      <span class="logs-feedback-actions">
        <button type="button" data-logs-msg-dismiss aria-label="Dismiss message">Dismiss</button>
      </span>
    </div>`);
  }
  if (logsPickerErr) {
    const typeBtn = !logsPathFallbackOpen && showInlineFallback
      ? `<button type="button" data-logs-fallback-open>Enter path</button>`
      : "";
    parts.push(`<div class="logs-feedback is-err" role="alert">
      <span>${esc(logsPickerErr)}</span>
      ${typeBtn ? `<span class="logs-feedback-actions">${typeBtn}</span>` : ""}
    </div>`);
  }
  if (showInlineFallback && logsPathFallbackOpen) {
    const disabled = logsPickerPending ? "disabled" : "";
    parts.push(`<form class="logs-path-form" data-logs-path-form>
      <input type="text" class="logs-path-input" name="path" value="${esc(logsPathInput)}" placeholder="${esc(DEFAULT_LOGS_PATH_HINT)}" spellcheck="false" autocomplete="off" ${disabled}>
      <button type="submit" class="tb-btn" ${disabled}>${logsPickerPending ? "Saving…" : "Save"}</button>
      <button type="button" class="logs-cancel-btn" data-logs-fallback-cancel ${disabled}>Cancel</button>
    </form>`);
  }
  return parts.join("");
}

function renderNoLogsCard(opts = {}) {
  const includeFeedback = opts.includeFeedback !== false;
  const heading = opts.heading || "No Escape from Tarkov logs found";
  const disabled = logsPickerPending ? "disabled" : "";
  const pickLabel = logsPickerPending ? "Opening…" : "Choose Logs folder";
  const enterPathBtn = includeFeedback && !logsPathFallbackOpen
    ? `<button type="button" class="logs-link-btn" data-logs-fallback-open ${disabled}>Enter path</button>`
    : "";
  return `<div class="logs-empty-card">
    <h2>${esc(heading)}</h2>
    <p>We checked your saved setting, <code>${esc(DEFAULT_LOGS_PATH_HINT)}</code>, and your LocalAppData folder, and didn't find any <code>log_*</code> folders.</p>
    <div class="logs-empty-actions">
      <button type="button" class="logs-primary-btn" data-logs-pick ${disabled}>${esc(pickLabel)}</button>
      ${enterPathBtn}
    </div>
    ${includeFeedback ? renderLogsFeedbackAndFallback(true) : ""}
  </div>`;
}

function wireLogsPickerEvents(container) {
  if (!container) return;
  container.querySelectorAll("[data-logs-pick]").forEach((btn) => {
    btn.addEventListener("click", () => pickLogsFolder());
  });
  container.querySelectorAll("[data-logs-fallback-open]").forEach((btn) => {
    btn.addEventListener("click", () => {
      logsPathFallbackOpen = true;
      if (!logsPathInput) logsPathInput = logsInfo().path || "";
      renderLogsUi();
      const inp = container.querySelector(".logs-path-input") || document.querySelector(`#view-${activeView} .logs-path-input`);
      if (inp) inp.focus();
    });
  });
  container.querySelectorAll("[data-logs-fallback-cancel]").forEach((btn) => {
    btn.addEventListener("click", () => {
      logsPathFallbackOpen = false;
      logsPickerErr = "";
      renderLogsUi();
    });
  });
  container.querySelectorAll("[data-logs-msg-dismiss]").forEach((btn) => {
    btn.addEventListener("click", () => {
      logsPickerMsg = "";
      renderLogsUi();
    });
  });
  container.querySelectorAll(".logs-path-input").forEach((inp) => {
    inp.addEventListener("input", () => {
      logsPathInput = inp.value;
    });
  });
  container.querySelectorAll("[data-logs-path-form]").forEach((form) => {
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const inp = form.querySelector(".logs-path-input");
      submitLogsPath(inp ? inp.value : "");
    });
  });
}

function renderDispatchLogsBanner(maps) {
  const el = $("#dispatch-logs-banner");
  if (!el) return;
  const found = logsFound();
  const fullEmptyState = !found && !hasParsedLogData() && maps.length === 0;
  if (fullEmptyState) {
    el.className = "logs-banner hidden";
    if (lastDispatchLogsBannerSig !== "") {
      el.innerHTML = "";
      lastDispatchLogsBannerSig = "";
    }
    return;
  }
  if (!found) {
    const disabled = logsPickerPending ? "disabled" : "";
    const pickLabel = logsPickerPending ? "Opening…" : "Choose Logs folder";
    const enterPathBtn = !logsPathFallbackOpen
      ? `<button type="button" class="logs-link-btn" data-logs-fallback-open ${disabled}>Enter path</button>`
      : "";
    const html = `<div class="logs-banner-row">
      <div class="logs-banner-copy">
        <span class="logs-banner-title">No Escape from Tarkov logs folder found</span>
        <span class="logs-banner-sub">Checked saved setting, ${esc(DEFAULT_LOGS_PATH_HINT)}, and LocalAppData — no log_* folders found.</span>
      </div>
      <div class="logs-banner-actions">
        ${enterPathBtn}
        <button type="button" class="logs-primary-btn" data-logs-pick ${disabled}>${esc(pickLabel)}</button>
      </div>
    </div>
    ${renderLogsFeedbackAndFallback(true)}`;
    el.className = "logs-banner";
    if (html !== lastDispatchLogsBannerSig) {
      el.innerHTML = html;
      lastDispatchLogsBannerSig = html;
      wireLogsPickerEvents(el);
    }
    return;
  }
  if (logsPickerMsg || logsPickerErr) {
    const cls = `logs-banner${logsPickerErr ? "" : " is-ok"}`;
    const html = renderLogsFeedbackAndFallback(true);
    const sig = `${cls}|${html}`;
    el.className = cls;
    if (sig !== lastDispatchLogsBannerSig) {
      el.innerHTML = html;
      lastDispatchLogsBannerSig = sig;
      wireLogsPickerEvents(el);
    }
    return;
  }
  el.className = "logs-banner hidden";
  if (lastDispatchLogsBannerSig !== "") {
    el.innerHTML = "";
    lastDispatchLogsBannerSig = "";
  }
}

// ---------- v2.25B: Account Pulse ----------
// One dense line atop the Dispatch right pane: the active-quest
// split by class, the three closest trader LL gates with their gaps,
// and lens progress. Counts respect the active lens. The Stash and
// Blocked segments are controls, not just numbers.
const TRADER_SHORT = {
  Prapor: "PR", Therapist: "TH", Skier: "SK", Peacekeeper: "PK",
  Mechanic: "ME", Ragman: "RG", Jaeger: "JA", Ref: "RF", Fence: "FE",
};

function pulsePartition() {
  const all = (S?.quests || []).filter((q) => !isUnidentifiedQuest(q));
  const liveAll = all.filter((q) => isLiveQuest(q) && !isBlockedQuest(q));
  const live = lens === "all" ? liveAll : liveAll.filter((q) => matchesLens(q));
  let stash = 0, raid = 0, anywhere = 0;
  for (const q of live) {
    if (isReadyToTurnIn(q)) { stash += 1; continue; }
    const c = questClass(q);
    if (c === "stash" || c === "undocumented") stash += 1;
    else if (c === "ridealong") anywhere += 1;
    else raid += 1;
  }
  const blockedAll = all.filter((q) => isBlockedQuest(q));
  const blocked = lens === "all" ? blockedAll.length : blockedAll.filter((q) => matchesLens(q)).length;
  return { total: live.length, stash, raid, anywhere, blocked };
}

function pulseGates() {
  const rows = (S?.rep_toggles || []).filter((t) => t
    && t.has_trader_state
    && t.next_ll != null
    && (t.binding_gap === "rep" || t.binding_gap === "level"));
  const repBound = rows
    .filter((t) => t.binding_gap === "rep")
    .sort((a, b) => (Number(a.rep_gap) || 0) - (Number(b.rep_gap) || 0));
  const lvlBound = rows
    .filter((t) => t.binding_gap === "level")
    .sort((a, b) => (Number(a.level_gap) || 0) - (Number(b.level_gap) || 0));
  return [...repBound, ...lvlBound].slice(0, 3).map((t) => {
    const code = TRADER_SHORT[t.trader] || t.trader;
    const gap = t.binding_gap === "rep"
      ? `−${Number(t.rep_gap).toFixed(2)} rep`
      : `−${t.level_gap} lvl`;
    return `${code} LL${t.next_ll} ${gap}`;
  });
}

function pulseLensSegment() {
  const targets = S?.targets || [];
  const byId = (id) => targets.find((t) => t.id === id);
  const fmt = (t) => `${esc(t.title || t.id)} <span class="num">${t.steps_done ?? 0}/${t.steps_total ?? 0}</span>`;
  if (lens === "kappa") {
    const t = byId("kappa");
    return t ? fmt(t) : "";
  }
  if (lens === "lightkeeper") {
    const t = byId("lightkeeper");
    return t ? fmt(t) : "";
  }
  const both = [byId("kappa"), byId("lightkeeper")].filter(Boolean);
  return both.map(fmt).join(" · ");
}

function renderPulse() {
  const el = $("#dispatch-pulse");
  if (!el) return;
  const p = pulsePartition();
  const gates = pulseGates();
  const lensSeg = pulseLensSegment();
  el.innerHTML = `<span class="pulse-total"><span class="num">${p.total}</span> active:</span>
    <button type="button" class="pulse-seg" data-pulse-stash title="Open the Stash / Menu slate"><span class="num">${p.stash}</span> Stash/Turn-in</button><span class="pulse-dot">·</span><span class="pulse-static"><span class="num">${p.raid}</span> Raid</span><span class="pulse-dot">·</span><span class="pulse-static"><span class="num">${p.anywhere}</span> Anywhere</span><span class="pulse-dot">·</span><button type="button" class="pulse-seg" data-pulse-blocked title="Expand the blocked band"><span class="num">${p.blocked}</span> Blocked</button>${gates.length ? `<span class="pulse-sep">|</span><span class="pulse-gates">Next gates: ${gates.map(esc).join(" · ")}</span>` : ""}${lensSeg ? `<span class="pulse-sep">|</span><span class="pulse-lens">${lensSeg}</span>` : ""}`;
  el.querySelector("[data-pulse-stash]")?.addEventListener("click", () => {
    selectedMap = STASH_SLATE;
    editingNoteKey = null;
    openStateKey = null;
    renderDispatch();
  });
  el.querySelector("[data-pulse-blocked]")?.addEventListener("click", () => {
    bgOpen = true;
    if (selectedMap === STASH_SLATE) {
      const maps = computeMaps();
      const withBlocked = maps.find((m) => m.blocked.length) || maps[0];
      if (withBlocked) selectedMap = withBlocked.map;
    }
    renderDispatch();
  });
}

// ---------- v2.25B: Stash / Menu slate ----------
// Everything actionable without entering a raid: ready turn-ins,
// stash-class quests (hand-ins, builds, menu actions), and the
// undocumented seasonals, tagged. No BRING, no Open on Map — there
// is no raid to pack for.
function stashSlateQuests() {
  const all = (S?.quests || []).filter((q) => isLiveQuest(q) && !isUnidentifiedQuest(q) && !isBlockedQuest(q));
  const turnins = all.filter((q) => isReadyToTurnIn(q)).sort(compareOpportunistic);
  const rest = all.filter((q) => !isReadyToTurnIn(q));
  const stash = rest.filter((q) => questClass(q) === "stash").sort(compareOpportunistic);
  const undoc = rest.filter((q) => questClass(q) === "undocumented").sort(compareOpportunistic);
  return { turnins, stash, undoc, total: turnins.length + stash.length + undoc.length };
}

function renderStashRow(q, opts = {}) {
  const isExp = expandedOppKeys.has(q.key);
  const digest = questDigest(q);
  const wikiUrl = safeUrl(q.wiki);
  return `<div class="opp-item stash-item ${isExp ? "expanded" : ""}">
    <div class="opp-row" data-opp-toggle="${esc(q.key)}" aria-expanded="${isExp ? "true" : "false"}">
      <div class="opp-left">
        ${q.trader ? renderTraderPortrait(q.trader) : ""}
        <div class="opp-body">
          <div class="opp-body-top">
            <span class="opp-name">${esc(questDisplayName(q))}</span>
            ${opts.undoc ? `<span class="undoc-tag">Undocumented</span>` : ""}
            ${opts.turnin ? `<span class="turnin-tag">Ready to hand in</span>` : ""}
            ${wikiUrl ? `<a class="hl-meta" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki ↗</a>` : ""}
          </div>
          ${digest ? `<div class="stack-digest">${esc(digest)}</div>` : ""}
        </div>
      </div>
      ${renderCompactStatePicker(q)}
    </div>
    ${isExp ? oppDetailHtml(q) : ""}
  </div>`;
}

function renderStashBrief() {
  // Phase 3 / DESIGN.md: turn-in is removed as a UI element everywhere on Dispatch.
  // Show only non-turn-in stash actions and undocumented quests here.
  const all = (S?.quests || []).filter((q) => isLiveQuest(q) && !isUnidentifiedQuest(q) && !isBlockedQuest(q) && !isReadyToTurnIn(q));
  const stash = all.filter((q) => questClass(q) === "stash").sort(compareOpportunistic);
  const undoc = all.filter((q) => questClass(q) === "undocumented").sort(compareOpportunistic);
  const total = stash.length + undoc.length;
  const section = (label, rows, opts) => rows.length
    ? `<div class="d-group">
        <div class="d-group-head"><span>${esc(label)}</span><span class="d-group-count num">${rows.length}</span></div>
        <div class="d-flat-list">${rows.map((q) => renderDispatchQuestRow(q, { ...opts, isStash: true })).join("")}</div>
      </div>`
    : "";
  const body = total
    ? `${section("Stash actions", stash, {})}${section("Undocumented", undoc, { undoc: true })}`
    : `<div class="d-empty">Nothing waiting on the stash or menus right now.</div>`;
  return `${body}${renderUnidentifiedSection("dispatch")}`;
}

function canonicalMapNameClient(m) {
  const t = String(m || "").trim();
  if (t === "Night Factory") return "Factory";
  if (t === "Ground Zero 21+") return "Ground Zero";
  return t;
}

function dispatchMapIdForName(mapName) {
  const canon = canonicalMapNameClient(mapName);
  const list = Array.isArray(mapsList?.maps) ? mapsList.maps : [];
  const found = list.find((m) => canonicalMapNameClient(m?.name || "") === canon);
  return found?.id ? String(found.id) : slugify(canon);
}

function dispatchMapDataForName(mapName) {
  if (!mapName || mapName === STASH_SLATE) return null;
  const mapId = dispatchMapIdForName(mapName);
  return mapDataCache.get(mapId) || null;
}

function dispatchMapKnownEntry(mapName) {
  const canon = canonicalMapNameClient(mapName);
  const list = Array.isArray(mapsList?.maps) ? mapsList.maps : [];
  return list.find((m) => m && m.available !== false && canonicalMapNameClient(m.name || "") === canon) || null;
}

async function ensureDispatchMapData(mapName, opts = {}) {
  if (!mapName || mapName === STASH_SLATE) return;
  const revalidate = !!opts.revalidate;
  // Guard against 404 console errors for maps with no maps-meta entry (e.g. The Labyrinth, The Lab).
  if (!mapsListLoaded || (revalidate && mapsListStale)) {
    if (mapsListLoading) return;
    mapsListLoading = true;
    try {
      const listData = await fetchSnapshot("/api/maps");
      const listSig = JSON.stringify(listData);
      if (listSig !== mapsListSig) {
        mapsList = listData;
        mapsListSig = listSig;
      }
      mapsListLoaded = true;
      mapsListStale = false;
    } catch {
      if (!mapsListLoaded) {
        mapsListLoaded = false;
        return;
      }
      mapsListStale = false;
    } finally {
      mapsListLoading = false;
    }
  }
  const known = dispatchMapKnownEntry(mapName);
  const mapId = known?.id ? String(known.id) : slugify(canonicalMapNameClient(mapName));
  if (!mapId || dispatchMapLoadingIds.has(mapId)) return;
  const hasCached = mapDataCache.has(mapId);
  const isStale = mapDataStaleIds.has(mapId);
  if (hasCached && !isStale && !revalidate) return;
  if (!hasCached && dispatchMapMissingIds.has(mapId)) return;
  if (!known) {
    dispatchMapMissingIds.add(mapId);
    if (!hasCached && activeView === "dispatch" && selectedMap === mapName) {
      renderDispatch();
    }
    return;
  }
  // Keep stale data warm during revalidation so Zones never collapses to empty/loading.
  if (!hasCached) dispatchMapLoadingIds.add(mapId);
  try {
    const r = await fetch(`/api/map?id=${encodeURIComponent(mapId)}`);
    if (!r.ok) {
      if (!hasCached) dispatchMapMissingIds.add(mapId);
      return;
    }
    const data = await r.json();
    const nextSig = JSON.stringify(data);
    const prevSig = mapDataSigs.get(mapId);
    mapDataStaleIds.delete(mapId);
    mapDataCache.set(mapId, data);
    mapDataSigs.set(mapId, nextSig);
    if (nextSig !== prevSig && activeView === "dispatch" && selectedMap === mapName) {
      renderDispatch();
    }
  } catch {
    if (!hasCached) dispatchMapMissingIds.add(mapId);
  } finally {
    if (!hasCached) dispatchMapLoadingIds.delete(mapId);
  }
}

function stepsForQuestOnMap(q, mapName, mapData) {
  const active = canonicalMapNameClient(mapName);
  const qid = q?.id ? String(q.id) : "";
  const serverSteps = qid && mapData?.quest_steps && Array.isArray(mapData.quest_steps[qid])
    ? mapData.quest_steps[qid]
    : null;
  if (serverSteps && serverSteps.length) return serverSteps;
  const raw = Array.isArray(q?.steps) ? q.steps : [];
  if (!raw.length) return [];
  if (!active) return raw;
  return raw.map((s) => {
    const maps = Array.isArray(s?.maps)
      ? [...new Set(s.maps.map(canonicalMapNameClient).filter(Boolean))]
      : [];
    const offMap = maps.length > 0 && !maps.includes(active);
    return {
      ...s,
      maps,
      off_map: offMap,
      map_tag: offMap ? maps.join(", ") : null,
    };
  });
}

const MEGA_ITEM_LIST_THRESHOLD = 8;

function megaItemSummaryText(obj) {
  if (!obj || typeof obj !== "object") return "";
  const count = Number(obj.count) > 0 ? Number(obj.count) : 1;
  const verb = obj.type === "giveItem" ? "Hand over" : (obj.type === "findItem" ? "Find" : "");
  const cat = typeof obj.item_category === "string" ? obj.item_category.trim() : "";
  const n = Array.isArray(obj.items) ? obj.items.length : 0;
  const body = cat ? `${count}× any ${cat}` : `${count}× any of ${n} items`;
  const fir = obj.fir ? " (FiR)" : "";
  return `${verb ? `${verb} ` : ""}${body}${fir}`;
}

function isMegaItemObj(obj) {
  return !!obj && (obj.type === "findItem" || obj.type === "giveItem")
    && Array.isArray(obj.items) && obj.items.length > MEGA_ITEM_LIST_THRESHOLD;
}

function renderMegaItemGroupHtml(obj, labelText) {
  const items = Array.isArray(obj?.items) ? obj.items : [];
  const heading = labelText || megaItemSummaryText(obj);
  const cat = typeof obj?.item_category === "string" ? obj.item_category.trim() : "";
  return `<div class="mega-item-group">
    <div class="mega-item-head">
      <span class="mega-item-title">${esc(heading)}</span>
      <span class="mega-item-count num">${items.length} ${cat ? "eligible" : "items"}</span>
    </div>
    <div class="mega-item-list">${items.map((nm) => `<span class="mega-item-chip">${esc(nm)}</span>`).join("")}</div>
  </div>`;
}

function renderObjectiveDetailItemsHtml(q, fallbackObjs) {
  const objs = Array.isArray(fallbackObjs) ? fallbackObjs : [];
  const structs = Array.isArray(q?.obj_struct) ? q.obj_struct : [];
  if (!objs.length && !structs.length) {
    return `<div class="empty-msg" style="padding:4px 0">No objective details listed.</div>`;
  }
  const count = Math.max(objs.length, structs.length);
  const items = [];
  for (let i = 0; i < count; i++) {
    const st = structs[i];
    if (isMegaItemObj(st)) {
      items.push(`<li class="is-mega-group">${renderMegaItemGroupHtml(st, megaItemSummaryText(st))}${st.optional ? ` <span class="d-row-obj-opt">(opt)</span>` : ""}</li>`);
    } else if (objs[i]) {
      items.push(`<li>${esc(objs[i])}</li>`);
    }
  }
  return items.length
    ? `<ul class="hl-objs">${items.join("")}</ul>`
    : `<div class="empty-msg" style="padding:4px 0">No objective details listed.</div>`;
}

function collapsedObjectivesForQuest(q) {
  if (Array.isArray(q?.collapsed_objectives) && q.collapsed_objectives.length) {
    return q.collapsed_objectives;
  }
  const fallback = (Array.isArray(q?.milestones) && q.milestones.length) ? q.milestones : (q?.objectives || []);
  return fallback.map((text) => ({
    verb: "",
    text: String(text || ""),
    count: 1,
    optional: false,
    maps: [],
  })).filter((o) => o.text);
}

function grabEntriesForQuest(q) {
  const b = q?.bring && typeof q.bring === "object" ? q.bring : null;
  if (b && Array.isArray(b.grab)) {
    return b.grab.filter((g) => g && (g.name || g.item || g.label));
  }
  // Legacy fallback if snapshot predates Phase 2 bring.grab
  const out = [];
  if (b) {
    for (const qi of b.quest_items || []) {
      const name = String(qi?.name || qi?.item || "").trim();
      if (name) out.push({ bucket: "quest_item", name, count: Number(qi?.count) > 0 ? Number(qi.count) : 1, label: `Grab: ${name}` });
    }
    for (const fi of b.fir_items || []) {
      const name = String(fi?.name || fi?.item || "").trim();
      if (name) out.push({ bucket: "fir", name, count: Number(fi?.count) > 0 ? Number(fi.count) : 1, label: `Grab: ${name}` });
    }
  }
  return out;
}

function packEntriesForQuest(q) {
  const b = q?.bring && typeof q.bring === "object" ? q.bring : null;
  if (b && Array.isArray(b.pack)) {
    return b.pack.filter((p) => p && (p.name || p.item));
  }
  const out = [];
  if (b) {
    for (const k of b.keys || []) out.push({ bucket: "key", name: k?.name || k?.item, count: 1, icon: k?.icon });
    for (const m of b.markers || []) out.push({ bucket: "marker", name: m?.name || m?.item, count: Number(m?.count) > 0 ? Number(m.count) : 1, icon: m?.icon });
    for (const it of b.items || []) out.push({ bucket: "item", name: it?.name || it?.item, count: Number(it?.count) > 0 ? Number(it.count) : 1, icon: it?.icon });
    for (const kt of b.kit || []) out.push({ bucket: "kit", name: kt?.name || kt?.item, count: 1, icon: kt?.icon });
  }
  return out;
}

function sourcedClustersForMap(mapData, pool) {
  const raw = Array.isArray(mapData?.clusters) ? mapData.clusters : [];
  if (!raw.length) return [];
  const poolById = new Map();
  for (const q of pool || []) {
    if (q.id) poolById.set(String(q.id), q);
    if (q.key) poolById.set(String(q.key), q);
  }
  const out = [];
  for (const cl of raw) {
    const name = typeof cl?.name === "string" ? cl.name.trim() : "";
    // Real sourced POI names only — never invent or emit "N quests here".
    if (!name || /\bquests?\s+here\b/i.test(name)) continue;
    const rawIds = Array.isArray(cl?.quest_ids) ? cl.quest_ids.map(String) : [];
    const matched = [];
    const seen = new Set();
    for (const id of rawIds) {
      const q = poolById.get(id);
      if (q && !seen.has(q.key)) {
        seen.add(q.key);
        matched.push(q);
      }
    }
    if (pool && pool.length && !matched.length) continue;
    const maxLev = matched.length
      ? matched.reduce((mx, q) => Math.max(mx, Number(q.leverage) || 0), 0)
      : (Number(cl?.max_leverage) || 0);
    out.push({
      id: String(cl?.id || name),
      name,
      label_source: cl?.label_source || null,
      quest_ids: rawIds,
      matchedQuests: matched,
      quest_count: matched.length || Number(cl?.quest_count || 0),
      max_leverage: maxLev,
    });
  }
  out.sort((a, b) => (b.max_leverage - a.max_leverage) || (b.quest_count - a.quest_count) || a.name.localeCompare(b.name));
  return out;
}

function dispatchActionGroupLabel(q) {
  const collapsed = collapsedObjectivesForQuest(q);
  const verb = String(collapsed[0]?.verb || "").toLowerCase();
  if (verb === "mark" || verb === "plant" || verb === "place" || verb === "install") return { key: "mark", label: "Mark / Plant", order: 1 };
  if (verb === "visit" || verb === "locate" || verb === "find") return { key: "visit", label: "Locate / Visit", order: 2 };
  if (verb === "pickup" || verb === "grab" || verb === "collect" || verb === "obtain") return { key: "grab", label: "Pick up / Grab", order: 3 };
  if (verb === "shoot" || verb === "eliminate" || verb === "kill") return { key: "shoot", label: "Eliminate", order: 4 };
  if (verb === "extract" || verb === "transit" || verb === "survive") return { key: "extract", label: "Extract / Transit", order: 5 };
  if (verb === "use" || verb === "build") return { key: "use", label: "Use / Build", order: 6 };
  const txt = String(collapsed[0]?.text || (q.objectives && q.objectives[0]) || "").toLowerCase();
  if (/\b(mark|plant|place|stash|install|beacon|jammer|camera)\b/.test(txt)) return { key: "mark", label: "Mark / Plant", order: 1 };
  if (/\b(locate|visit|inspect|reach|discover)\b/.test(txt)) return { key: "visit", label: "Locate / Visit", order: 2 };
  if (/\b(pick\s?up|obtain|retrieve|collect|find in raid)\b/.test(txt)) return { key: "grab", label: "Pick up / Grab", order: 3 };
  if (/\b(eliminate|kill|shoot|neutralize|headshot)\b/.test(txt)) return { key: "shoot", label: "Eliminate", order: 4 };
  if (/\b(extract|transit|survive)\b/.test(txt)) return { key: "extract", label: "Extract / Transit", order: 5 };
  return { key: "other", label: "Other objectives", order: 7 };
}

function dispatchPrepGroupLabel(q) {
  const pack = packEntriesForQuest(q);
  const hasKey = pack.some((p) => p.bucket === "key") || (Array.isArray(q.keys) && q.keys.length > 0);
  const hasMarker = pack.some((p) => p.bucket === "marker" || p.bucket === "item");
  const hasKit = pack.some((p) => p.bucket === "kit");
  if (hasKey) return { key: "key", label: "Key required", order: 1, tone: "crimson" };
  if (hasMarker) return { key: "gear", label: "Bring markers / gear", order: 2, tone: "crimson" };
  if (hasKit) return { key: "kit", label: "Kit required", order: 3, tone: "amber" };
  if (questRequiresNight(q)) return { key: "night", label: "Night only", order: 4, tone: "muted" };
  return { key: "none", label: "No gear needed", order: 5, tone: "emerald" };
}

function groupDispatchQuests(allPool, mapName, mapData) {
  if (dispatchLens === "zone") {
    const clusters = sourcedClustersForMap(mapData, allPool);
    if (!clusters.length) {
      const mapId = dispatchMapIdForName(mapName);
      const loading = dispatchMapLoadingIds.has(mapId);
      const missing = dispatchMapMissingIds.has(mapId);
      return [{
        key: "unzoned",
        label: loading
          ? "Loading zone clusters…"
          : (missing ? "All quests (no map data for this map yet)" : "All quests (no POI clusters for this map)"),
        quests: [...allPool].sort(compareLeverage),
        meta: "",
      }];
    }
    const assigned = new Set();
    const groups = [];
    for (const cl of clusters) {
      const qs = cl.matchedQuests.filter((q) => !assigned.has(q.key)).sort(compareLeverage);
      if (!qs.length) continue;
      for (const q of qs) assigned.add(q.key);
      groups.push({
        key: `cluster:${cl.id}`,
        clusterId: cl.id,
        label: cl.name,
        meta: `LEV ${cl.max_leverage.toFixed(1)}`,
        quests: qs,
      });
    }
    const rest = allPool.filter((q) => !assigned.has(q.key)).sort(compareLeverage);
    if (rest.length) {
      groups.push({
        key: "unzoned",
        label: "Unzoned / map-wide",
        meta: "",
        quests: rest,
      });
    }
    return groups;
  }
  if (dispatchLens === "action") {
    const buckets = new Map();
    for (const q of allPool) {
      const g = dispatchActionGroupLabel(q);
      if (!buckets.has(g.key)) buckets.set(g.key, { ...g, quests: [] });
      buckets.get(g.key).quests.push(q);
    }
    return [...buckets.values()]
      .sort((a, b) => a.order - b.order)
      .map((g) => ({ key: `action:${g.key}`, label: g.label, meta: "", quests: g.quests.sort(compareLeverage) }));
  }
  if (dispatchLens === "prep") {
    const buckets = new Map();
    for (const q of allPool) {
      const g = dispatchPrepGroupLabel(q);
      if (!buckets.has(g.key)) buckets.set(g.key, { ...g, quests: [] });
      buckets.get(g.key).quests.push(q);
    }
    return [...buckets.values()]
      .sort((a, b) => a.order - b.order)
      .map((g) => ({ key: `prep:${g.key}`, label: g.label, tone: g.tone, meta: "", quests: g.quests.sort(compareLeverage) }));
  }
  // Default: priority — one flat list ordered by leverage.
  return [{ key: "priority", label: "", meta: "", quests: [...allPool].sort(compareLeverage) }];
}

function renderDispatchMapStrip(maps, stashTotal) {
  const el = $("#dispatch-map-strip");
  if (!el) return;
  const maxImp = maps.reduce((mx, m) => Math.max(mx, Number(m.importance) || 0), 1);
  const pills = maps.map((m) => {
    const isOn = m.map === selectedMap;
    const imp = Number(m.importance) || 0;
    const pct = Math.max(4, Math.min(100, Math.round((imp / maxImp) * 100)));
    const cls = [
      "d-map-pill",
      isOn ? "on" : "",
      m.runnable.length === 0 ? "is-empty" : "",
    ].filter(Boolean).join(" ");
    const tip = `${m.map} · ${m.runnable.length} doable · LEV ${imp.toFixed(1)}${m.unlock_sum > 0 ? ` · +${m.unlock_sum} unlocks` : ""}${m.blocked.length ? ` · ${m.blocked.length} blocked` : ""}`;
    return `<button type="button" class="${cls}" style="${mapAccentStyle(m.map)}" data-map="${esc(m.map)}" aria-pressed="${isOn ? "true" : "false"}" title="${esc(tip)}">
      <span class="d-map-pill-top">
        <span class="d-map-pill-name">${esc(m.map)}</span>
        <span class="d-map-pill-count num">${m.runnable.length}</span>
        <span class="d-map-pill-lev num">${imp.toFixed(1)}</span>
      </span>
      <span class="d-map-pill-bar" aria-hidden="true"><span class="d-map-pill-bar-fill" style="width:${pct}%"></span></span>
    </button>`;
  }).join("");
  const stashCls = ["d-map-pill", "is-stash", selectedMap === STASH_SLATE ? "on" : ""].filter(Boolean).join(" ");
  const stashBtn = `<button type="button" class="${stashCls}" data-map="${esc(STASH_SLATE)}" aria-pressed="${selectedMap === STASH_SLATE ? "true" : "false"}" title="Stash / Menu actions (no raid needed)">
    <span class="d-map-pill-top">
      <span class="d-map-pill-name">Stash</span>
      <span class="d-map-pill-count num">${stashTotal}</span>
    </span>
    <span class="d-map-pill-bar" aria-hidden="true"><span class="d-map-pill-bar-fill" style="width:${stashTotal ? 28 : 0}%"></span></span>
  </button>`;
  const html = `<div class="d-map-strip-inner">${pills}${stashBtn}</div>`;
  if (html !== lastDispatchStripSig) {
    atomicReplaceHtml(el, html);
    lastDispatchStripSig = html;
    wireDispatchStripEvents(el);
  }
}

function renderWeightsPopoverHtml() {
  const toggles = Array.isArray(S?.rep_toggles) ? S.rep_toggles : [];
  const gates = pulseGates();
  const rows = toggles.map((t) => {
    const trader = String(t.trader || "");
    const isOn = !!t.need_rep;
    const isAuto = !!t.auto_default;
    const hasOverride = t.override !== null && t.override !== undefined;
    const isJaeger = trader === "Jaeger";
    const hasV2 = t.has_trader_state === true;
    const llParts = [];
    if (hasV2) {
      if (t.next_ll != null) llParts.push(`LL${t.next_ll}`);
      if (t.binding_gap === "rep" && t.rep_gap != null && Number.isFinite(Number(t.rep_gap)) && Number(t.rep_gap) > 0) {
        llParts.push(`${Number(t.rep_gap).toFixed(2)} rep to go`);
      } else if (t.binding_gap === "level" && t.next_level != null) {
        llParts.push(`LVL ${t.next_level}`);
      } else if (t.binding_gap === "met") {
        llParts.push("met");
      } else if (t.next_level != null) {
        llParts.push(`L${t.next_level}`);
      }
    } else {
      if (t.next_ll != null) llParts.push(`LL${t.next_ll}`);
      if (t.next_level != null) llParts.push(`L${t.next_level}`);
    }
    const hint = llParts.join(" · ");
    let repDetail = "";
    if (hasV2 && t.next_rep != null) {
      const curRepStr = t.current_rep != null && Number.isFinite(Number(t.current_rep)) ? Number(t.current_rep).toFixed(2) : "?";
      const nextRepStr = Number(t.next_rep).toFixed(2);
      repDetail = `Rep ${curRepStr}/${nextRepStr}`;
    }
    let lvlDetail = "";
    if (hasV2 && t.next_level != null) {
      const lvlGap = Number(t.level_gap);
      lvlDetail = Number.isFinite(lvlGap) ? (lvlGap <= 0 ? `LVL ${t.next_level} met` : `${lvlGap} lvl to L${t.next_level}`) : `L${t.next_level}`;
    }
    const tipParts = [`${trader}: ${isOn ? "Need Rep ON" : "Need Rep OFF"}`];
    if (lvlDetail) tipParts.push(lvlDetail);
    if (repDetail) tipParts.push(repDetail);
    const reasonMap = {
      jaeger: "Always ON by default (Jaeger)",
      level: "Auto ON (level within 3)",
      rep: "Auto ON (rep gap ≤ 0.50)",
      "level+rep": "Auto ON (level within 3, rep gap ≤ 0.50)",
      fallback: isAuto ? "Auto ON (fallback)" : "Auto OFF (fallback)",
    };
    if (hasV2) tipParts.push(reasonMap[t.auto_reason] || (isAuto ? "Auto ON" : "Auto OFF"));
    else tipParts.push(isJaeger ? "Always ON by default (Jaeger)" : isAuto ? "Auto ON (within 3 levels)" : "Auto OFF");
    if (hasOverride) tipParts.push("Manual override (Shift+click or ↺ to reset)");
    const disabled = pendingRepTraders.has(trader) ? "disabled" : "";
    const modeTag = hasOverride ? "manual" : "auto";
    const cls = ["w-trader-row", isOn ? "on" : "", isJaeger ? "is-jaeger" : "", hasOverride ? "is-override" : ""].filter(Boolean).join(" ");
    const resetHtml = hasOverride
      ? `<button type="button" class="w-reset" data-rep-reset="${esc(trader)}" title="Reset ${esc(trader)} to auto" aria-label="Reset ${esc(trader)} to auto" ${disabled}>↺</button>`
      : "";
    return `<div class="${cls}">
      <button type="button" class="w-trader-toggle" data-rep-trader="${esc(trader)}" aria-pressed="${isOn ? "true" : "false"}" title="${esc(tipParts.join(" — "))}" ${disabled}>
        <span class="w-check" aria-hidden="true">${isOn ? "✓" : ""}</span>
        ${renderTraderDot(trader)}
        <span class="w-trader-main">
          <span class="w-trader-top">
            <span class="w-trader-name">${esc(trader)}</span>
            ${hint ? `<span class="w-ll num">${esc(hint)}</span>` : ""}
          </span>
          ${(repDetail || lvlDetail) ? `<span class="w-trader-sub num">${esc([repDetail, lvlDetail].filter(Boolean).join(" · "))}</span>` : ""}
        </span>
        <span class="w-mode">${modeTag}</span>
      </button>
      ${resetHtml}
    </div>`;
  }).join("");
  return `<div class="weights-popover" id="weights-popover" role="dialog" aria-label="Trader rep weights">
    <div class="weights-pop-head">
      <span>Need Rep weights</span>
      <span class="weights-pop-sub">Re-ranks rep quests on Dispatch</span>
    </div>
    ${gates.length ? `<div class="weights-gates">Closest gates: ${gates.map((g) => `<span class="num">${esc(g)}</span>`).join(" · ")}</div>` : ""}
    <div class="weights-list">${rows || `<div class="d-empty">No trader state loaded.</div>`}</div>
    <p class="weights-explainer">Traders you're still pushing to their next loyalty level rank higher. Click to toggle; Shift+click or ↺ resets to auto.</p>
  </div>`;
}

function renderDispatchToolbar(mapEntry, split) {
  const el = $("#dispatch-toolbar");
  if (!el) return;
  const isStash = !mapEntry;
  const title = isStash ? "Stash / Menu" : mapEntry.map;
  const ago = !isStash && mapEntry.last_raid_utc ? fmtAgo(mapEntry.last_raid_utc) : "";
  const count = !isStash && split ? split.pool.length : 0;
  const lensSeg = pulseLensSegment();
  const toggles = Array.isArray(S?.rep_toggles) ? S.rep_toggles : [];
  const repOnCount = toggles.filter((t) => !!t.need_rep).length;
  const lensItems = [
    ["priority", "Priority"],
    ["zone", "By Zone"],
    ["action", "By Action"],
    ["prep", "By Prep"],
  ];
  const lensSwitcherHtml = isStash ? "" : `<div class="d-lens-switcher" role="group" aria-label="Dispatch view lens">
    ${lensItems.map(([id, label]) => `<button type="button" class="d-lens-btn${dispatchLens === id ? " on" : ""}" data-dispatch-lens="${id}" aria-pressed="${dispatchLens === id ? "true" : "false"}">${label}</button>`).join("")}
  </div>`;
  const weightsBtnHtml = `<div class="weights-anchor">
    <button type="button" id="weights-toggle" class="weights-btn${weightsOpen ? " on" : ""}" aria-expanded="${weightsOpen ? "true" : "false"}" aria-controls="weights-popover" title="Trader rep / LL state and Need Rep weights">
      <span>Weights</span>
      <span class="weights-count num">${repOnCount}</span>
    </button>
    ${weightsOpen ? renderWeightsPopoverHtml() : ""}
  </div>`;
  const openRunHtml = isStash ? "" : `<button type="button" class="d-open-run-btn" data-setup-run="${esc(mapEntry.map)}" title="Open this map's run in the Maps view — full sweep, leverage-ordered">Open run →</button>`;
  const agoText = ago ? ` · last ${ago}` : "";
  const buildToolbarHtml = (agoSlot) => `<div class="d-toolbar-left">
      <h1 class="d-toolbar-title">${esc(title)}</h1>
      ${!isStash ? `<span class="d-toolbar-meta num">${count} ${count === 1 ? "quest" : "quests"}<span class="d-toolbar-ago">${esc(agoSlot)}</span></span>` : `<span class="d-toolbar-meta">no raid needed</span>`}
      ${lensSeg ? `<span class="d-toolbar-target">${lensSeg}</span>` : ""}
    </div>
    <div class="d-toolbar-right">
      ${lensSwitcherHtml}
      ${weightsBtnHtml}
      ${openRunHtml}
    </div>`;
  // Gate toolbar DOM replacement on everything EXCEPT ticking freshness text.
  const sig = buildToolbarHtml("");
  if (sig !== lastDispatchToolbarSig) {
    atomicReplaceHtml(el, buildToolbarHtml(agoText));
    lastDispatchToolbarSig = sig;
    wireDispatchToolbarEvents(el);
  } else if (!isStash) {
    const agoEl = el.querySelector(".d-toolbar-ago");
    if (agoEl && agoEl.textContent !== agoText) {
      agoEl.textContent = agoText;
    }
  }
}

async function fetchQuestArt(force = false, opts = {}) {
  if (questArtLoaded && !force) return questArtMap;
  try {
    const r = await fetch("/api/quest-art", { cache: "no-store" });
    if (r.ok) {
      const data = await r.json();
      const nextMap = (data && typeof data.images === "object" && data.images) ? data.images : {};
      const nextSig = JSON.stringify(nextMap);
      const changed = nextSig !== lastQuestArtSig;
      questArtMap = nextMap;
      lastQuestArtSig = nextSig;
      questArtLoaded = true;
      if (changed && !opts.silent) {
        if (activeView === "dispatch" && S) {
          renderDispatch();
        }
        if (openQuestDetailKey) renderQuestDetailOverlay();
      }
    }
  } catch {
    // Disk-first art is optional; rows stay crisp with trader-initials tiles.
  }
  return questArtMap;
}

function questArtFileFor(q) {
  const qid = q?.id ? String(q.id) : "";
  if (!qid) return "";
  const entry = questArtMap[qid];
  const rel = typeof entry === "string" ? entry : (entry && typeof entry.file === "string" ? entry.file : "");
  if (!rel || !rel.startsWith("quest-art/") || rel.includes("..")) return "";
  return rel;
}

function traderInitialsFor(trader) {
  if (!trader) return "?";
  const t = TRADER_META[trader];
  return t ? t.init : String(trader).slice(0, 2).toUpperCase();
}

function renderQuestArtTile(q, kind = "thumb") {
  const file = questArtFileFor(q);
  const init = traderInitialsFor(q?.trader);
  const color = TRADER_META[q?.trader]?.color || "#3a3f4a";
  const isHero = kind === "hero";
  const wrapCls = isHero ? "qd-art" : "d-row-thumb";
  const imgCls = isHero ? "qd-art-img" : "d-row-thumb-img";
  const fbCls = isHero ? "qd-art-fallback" : "d-row-thumb-fallback";
  if (file) {
    return `<div class="${wrapCls} has-art" style="--thumb-accent:${color}" data-trader-init="${esc(init)}"><img class="${imgCls}" src="/data/${esc(file)}" alt="" loading="lazy" decoding="async"></div>`;
  }
  return `<div class="${wrapCls} is-fallback" style="--thumb-accent:${color}" data-trader-init="${esc(init)}"><span class="${fbCls}" aria-hidden="true">${esc(init)}</span></div>`;
}

function renderDispatchQuestRow(q, opts = {}) {
  dispatchRowCtx.set(q.key, {
    mapName: opts.mapName || null,
    conflict: opts.conflict || null,
    armed: !!opts.armed,
    skipped: !!opts.skipped,
    stale: !!opts.stale,
    undoc: !!opts.undoc,
    rideAlong: !!opts.rideAlong,
    isStash: !!opts.isStash,
  });
  const isOpen = openQuestDetailKey === q.key;
  const isMs = matchesLens(q);
  const msType = questMilestone(q);
  const hasLev = hasLeverageScore(q);
  const levVal = Number(q.leverage) || 0;
  const levPct = hasLev ? Math.max(4, Math.min(100, Math.round(levVal))) : 0;
  const levFillCls = isMs ? "is-amber" : "is-emerald";
  const displayName = questDisplayName(q);
  const wikiUrl = safeUrl(q.wiki);
  const collapsed = collapsedObjectivesForQuest(q);
  const reqObjs = collapsed.filter((o) => !o.optional);
  const optObjs = collapsed.filter((o) => o.optional);
  const objLineHtml = reqObjs.length || optObjs.length
    ? `<div class="d-row-objs">${reqObjs.map((o) => esc(o.text)).join(" · ")}${optObjs.length ? `${reqObjs.length ? " · " : ""}<span class="d-row-obj-opt">${optObjs.map((o) => `${esc(o.text)} (opt)`).join(" · ")}</span>` : ""}</div>`
    : "";

  const grabs = grabEntriesForQuest(q);
  const grabHtml = grabs.length
    ? `<span class="d-row-grab">Grab: ${grabs.map((g) => {
        const nm = String(g.name || g.item || String(g.label || "").replace(/^Grab:\s*/i, "")).trim();
        const cnt = Number(g.count) > 1 ? ` ×<span class="num">${Number(g.count)}</span>` : "";
        const fir = g.bucket === "fir" ? ` <span class="d-mini-tag">FiR</span>` : "";
        return `${esc(nm)}${cnt}${fir}`;
      }).join(", ")}</span>`
    : "";

  const pack = packEntriesForQuest(q);
  const keyCount = pack.filter((p) => p.bucket === "key").length;
  const markerCount = pack.filter((p) => p.bucket === "marker").length;
  const packCueParts = [];
  if (keyCount) packCueParts.push(`<span class="d-cue-crimson">Key${keyCount > 1 ? ` ×${keyCount}` : ""}</span>`);
  if (markerCount) packCueParts.push(`<span class="d-cue-crimson">Marker${markerCount > 1 ? ` ×${markerCount}` : ""}</span>`);

  const steps = opts.mapName ? stepsForQuestOnMap(q, opts.mapName, opts.mapData) : [];
  const offMapSteps = steps.filter((s) => s && s.off_map);
  const offMapInlineHtml = offMapSteps.length
    ? offMapSteps.map((s) => `<span class="d-offmap-inline"><span class="d-step-map-tag">${esc(s.map_tag || (s.maps || []).join(", "))}</span> ${esc(s.text || "")}</span>`).join("")
    : "";

  const tags = [];
  if (opts.undoc) tags.push(`<span class="d-tag d-tag-amber">Undocumented</span>`);
  if (msType) tags.push(`<span class="d-tag ${isMs ? "d-tag-amber" : "d-tag-muted"}">${msType === "kappa" ? "Kappa" : "Lightkeeper"}</span>`);
  if (q.time_gated === true) tags.push(`<span class="d-tag d-tag-amber">Timer</span>`);
  if (questRequiresNight(q)) tags.push(`<span class="d-tag d-tag-muted">Night only</span>`);
  if (opts.conflict) tags.push(`<span class="d-tag d-tag-crimson">${esc(opts.conflict)}</span>`);
  if (opts.armed) tags.push(`<span class="d-tag d-tag-emerald">Armed</span>`);
  if (opts.skipped) tags.push(`<span class="d-tag d-tag-skipped">Skipped</span>`);

  const rowCls = [
    "d-row",
    isOpen ? "is-selected" : "",
    isMs ? "is-milestone" : "",
    opts.skipped ? "is-skipped" : "",
    opts.rideAlong ? "is-ridealong" : "",
  ].filter(Boolean).join(" ");

  return `<article class="${rowCls}" data-d-row="${esc(q.key)}">
    <div class="d-row-hit" data-d-open="${esc(q.key)}" role="button" tabindex="0" aria-haspopup="dialog" aria-label="${esc(displayName)} — open quest details">
      ${renderQuestArtTile(q, "thumb")}
      <div class="d-lev-col" title="${hasLev ? `Leverage ${fmtLeverage(q)}` : "Unmapped seasonal"}">
        <span class="d-lev-num num">${hasLev ? esc(fmtLeverage(q)) : "—"}</span>
        <span class="d-lev-bar" aria-hidden="true">${hasLev ? `<span class="d-lev-bar-fill ${levFillCls}" style="width:${levPct}%"></span>` : ""}</span>
      </div>
      <div class="d-row-body">
        <div class="d-row-top">
          ${q.trader ? renderTraderDot(q.trader) : ""}
          <span class="d-row-name">${esc(displayName)}</span>
          ${tags.join("")}
          ${packCueParts.join("")}
          ${q.pct != null ? `<span class="d-row-pct num">${esc(q.pct)}%</span>` : ""}
          ${wikiUrl ? `<a class="d-row-wiki" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki ↗</a>` : ""}
        </div>
        ${objLineHtml}
        ${(grabHtml || offMapInlineHtml || opts.stale) ? `<div class="d-row-sub">${grabHtml}${offMapInlineHtml}${opts.stale ? `<span class="d-tag d-tag-amber">Now top quest</span>` : ""}</div>` : ""}
      </div>
    </div>
  </article>`;
}

function questForDetailKey(key) {
  if (!key) return null;
  if (Array.isArray(S?.quests)) {
    const found = S.quests.find((q) => q.key === key || (q.id && String(q.id) === String(key)));
    if (found) return found;
  }
  const se = openQuestDetailCtx?.searchEntry;
  if (se && (se.key === key || (se.id && String(se.id) === String(key)))) {
    return se;
  }
  return null;
}

function findActiveQuestForLink(link) {
  if (!link || !Array.isArray(S?.quests)) return null;
  const tid = link.id ? String(link.id) : "";
  const tname = link.name ? String(link.name).toLowerCase() : "";
  return S.quests.find((q) => {
    if (!isLiveQuest(q) || isUnidentifiedQuest(q)) return false;
    if (tid && q.id && String(q.id) === tid) return true;
    if (tname && q.name && String(q.name).toLowerCase() === tname) return true;
    return false;
  }) || null;
}

async function fetchQuestDetail(q) {
  if (!q) return null;
  const cacheKey = String(q.id || q.key || "");
  if (!cacheKey) return null;
  if (questDetailCache.has(cacheKey)) return questDetailCache.get(cacheKey);
  const params = new URLSearchParams();
  if (q.id) params.set("id", String(q.id));
  if (q.key) params.set("key", String(q.key));
  try {
    const r = await fetch(`/api/quest-detail?${params.toString()}`);
    if (!r.ok) return null;
    const data = await r.json();
    questDetailCache.set(cacheKey, data);
    return data;
  } catch {
    return null;
  }
}

function openQuestDetail(key, ctx = null) {
  const q = questForDetailKey(key);
  if (!q) return;
  openQuestDetailKey = q.key;
  if (ctx && typeof ctx === "object") {
    openQuestDetailCtx = { ...ctx };
  } else {
    const stored = dispatchRowCtx.get(q.key);
    openQuestDetailCtx = stored ? { ...stored } : {
      mapName: (selectedMap && selectedMap !== STASH_SLATE) ? selectedMap : null,
      rideAlong: questClass(q) === "ridealong",
      isStash: questClass(q) === "stash",
    };
  }
  const mySeq = ++openQuestDetailSeq;
  renderQuestDetailOverlay();
  document.querySelectorAll("#raid-brief .d-row.is-selected").forEach((el) => el.classList.remove("is-selected"));
  const activeRow = document.querySelector(`#raid-brief .d-row[data-d-row="${CSS.escape(q.key)}"]`);
  if (activeRow) activeRow.classList.add("is-selected");
  fetchQuestDetail(q).then(() => {
    if (mySeq !== openQuestDetailSeq || openQuestDetailKey !== q.key) return;
    renderQuestDetailOverlay();
  });
  // Ensure map data is loaded if this quest belongs to a map we haven't cached yet
  if (openQuestDetailCtx.mapName && openQuestDetailCtx.mapName !== STASH_SLATE && !dispatchMapDataForName(openQuestDetailCtx.mapName)) {
    ensureDispatchMapData(openQuestDetailCtx.mapName).then(() => {
      if (mySeq === openQuestDetailSeq && openQuestDetailKey === q.key) renderQuestDetailOverlay();
    });
  }
}

function closeQuestDetail() {
  if (!openQuestDetailKey) return;
  openQuestDetailKey = null;
  openQuestDetailCtx = null;
  openQuestDetailSeq += 1;
  const ov = $("#quest-detail-overlay");
  if (ov) {
    ov.classList.add("hidden");
    ov.innerHTML = "";
  }
  document.body.classList.remove("qd-open");
  document.querySelectorAll("#raid-brief .d-row.is-selected").forEach((el) => el.classList.remove("is-selected"));
}

function fmtXp(n) {
  const v = Number(n) || 0;
  return v > 0 ? `+${v.toLocaleString()} XP` : "";
}

function renderQuestRewardsStripHtml(detail) {
  if (!detail) return "";
  const xp = Number(detail.experience) || 0;
  const reps = Array.isArray(detail.rep_rewards) ? detail.rep_rewards.filter((r) => r && r.trader && Number(r.standing) !== 0) : [];
  const items = Array.isArray(detail.item_rewards) ? detail.item_rewards.filter((it) => it && it.name) : [];
  const offers = Array.isArray(detail.offer_unlocks) ? detail.offer_unlocks.filter((o) => o && o.name) : [];
  const crafts = Array.isArray(detail.craft_unlocks) ? detail.craft_unlocks.filter((c) => c && c.name) : [];
  if (!xp && !reps.length && !items.length && !offers.length && !crafts.length) return "";
  const chips = [];
  if (xp > 0) {
    chips.push(`<span class="qd-reward-chip is-xp num">${esc(fmtXp(xp))}</span>`);
  }
  for (const r of reps) {
    const st = Number(r.standing);
    const sign = st > 0 ? "+" : "";
    const cls = st > 0 ? "is-pos" : "is-neg";
    chips.push(`<span class="qd-reward-chip ${cls}"><span class="qd-rw-k">${esc(r.trader)}</span> <span class="num">${sign}${st.toFixed(2)}</span></span>`);
  }
  for (const it of items) {
    const cnt = Number(it.count) > 1 ? ` ×<span class="num">${Number(it.count)}</span>` : "";
    const icon = it.icon ? renderItemIcon(it.icon) : "";
    chips.push(`<span class="qd-reward-chip is-item">${icon}<span>${esc(it.name)}${cnt}</span></span>`);
  }
  for (const ou of offers) {
    const icon = ou.icon ? renderItemIcon(ou.icon) : "";
    const who = [ou.trader, ou.level != null ? `LL${ou.level}` : ""].filter(Boolean).join(" ");
    chips.push(`<span class="qd-reward-chip is-unlock">${icon}<span class="qd-rw-k">Offer${who ? ` · ${esc(who)}` : ""}:</span> <span>${esc(ou.name)}</span></span>`);
  }
  for (const cu of crafts) {
    const icon = cu.icon ? renderItemIcon(cu.icon) : "";
    const where = [cu.station, cu.level != null ? `Lv${cu.level}` : ""].filter(Boolean).join(" ");
    chips.push(`<span class="qd-reward-chip is-unlock">${icon}<span class="qd-rw-k">Craft${where ? ` · ${esc(where)}` : ""}:</span> <span>${esc(cu.name)}</span></span>`);
  }
  return `<section class="qd-section qd-rewards" aria-label="Rewards">
    <div class="qd-sec-label">Rewards</div>
    <div class="qd-reward-list">${chips.join("")}</div>
  </section>`;
}

function renderQuestChainSectionHtml(detail, currentMapName) {
  if (!detail) return "";
  const prev = Array.isArray(detail.prev) ? detail.prev : [];
  const next = Array.isArray(detail.next) ? detail.next : [];
  if (!prev.length && !next.length) return "";
  const chip = (link, dir) => {
    const activeQ = findActiveQuestForLink(link);
    const arrow = dir === "prev" ? "←" : "→";
    const label = String(link?.name || link?.id || "");
    if (activeQ) {
      const targetMap = (activeQ.maps && activeQ.maps[0]) || activeQ.map || currentMapName || null;
      return `<button type="button" class="qd-chain-chip is-active" data-qd-jump="${esc(activeQ.key)}" data-qd-jump-map="${esc(targetMap || "")}" title="Open ${esc(label)}"><span class="qd-chain-arrow" aria-hidden="true">${arrow}</span><span>${esc(label)}</span></button>`;
    }
    return `<span class="qd-chain-chip is-inactive" title="Not currently active"><span class="qd-chain-arrow" aria-hidden="true">${arrow}</span><span>${esc(label)}</span></span>`;
  };
  const rows = [];
  if (prev.length) {
    rows.push(`<div class="qd-chain-row"><span class="qd-chain-label">Previous</span><div class="qd-chain-chips">${prev.map((p) => chip(p, "prev")).join("")}</div></div>`);
  }
  if (next.length) {
    rows.push(`<div class="qd-chain-row"><span class="qd-chain-label">Leads to</span><div class="qd-chain-chips">${next.map((n) => chip(n, "next")).join("")}</div></div>`);
  }
  return `<section class="qd-section qd-chains" aria-label="Quest chain">
    <div class="qd-sec-label">Quest chain</div>
    ${rows.join("")}
  </section>`;
}

function renderQuestMiniMapHtml(q, mapName, mapData) {
  if (!mapName || mapName === STASH_SLATE || !mapData || !mapData.map?.image_url) return "";
  const qid = q?.id ? String(q.id) : "";
  const qkey = q?.key ? String(q.key) : "";
  const pins = (Array.isArray(mapData.pins) ? mapData.pins : []).filter((p) => {
    const pq = String(p?.quest_id || "");
    return pq && ((qid && pq === qid) || (qkey && pq === qkey));
  });
  if (!pins.length) return "";
  const imgUrl = safeAssetUrl(mapData.map.image_url);
  if (!imgUrl) return "";
  const pinHtml = pins.map((p, idx) => {
    const x = Number(p.x);
    const y = Number(p.y);
    if (!Number.isFinite(x) || !Number.isFinite(y)) return "";
    const possible = p.possible === true;
    const zCount = Number(p.zone_count) > 1 ? Number(p.zone_count) : 1;
    const zIdx = Number(p.zone_index) >= 1 ? Number(p.zone_index) : (idx + 1);
    const label = zCount > 1 ? String(zIdx) : String(p.legend_number || "•");
    const tip = [p.objective || "", p.zone_name || ""].filter(Boolean).join(" — ");
    return `<span class="qd-mm-pin${possible ? " is-possible" : ""}" style="left:${(x * 100).toFixed(3)}%;top:${(y * 100).toFixed(3)}%" title="${esc(tip)}" aria-hidden="true">${esc(label)}</span>`;
  }).join("");
  return `<section class="qd-minimap" aria-label="${esc(mapName)} mini-map">
    <div class="qd-mm-head">
      <span class="qd-sec-label">${esc(mapName)}</span>
      <span class="qd-mm-count num">${pins.length} ${pins.length === 1 ? "pin" : "pins"}</span>
    </div>
    <div class="qd-mm-frame">
      <div class="qd-mm-canvas">
        <img class="qd-mm-img" src="${esc(imgUrl)}" alt="${esc(mapName)} map" draggable="false">
        <div class="qd-mm-pins">${pinHtml}</div>
      </div>
    </div>
  </section>`;
}

function renderQuestDetailOverlay() {
  const ov = $("#quest-detail-overlay");
  if (!ov) return;
  const q = questForDetailKey(openQuestDetailKey);
  if (!q) {
    ov.classList.add("hidden");
    ov.innerHTML = "";
    document.body.classList.remove("qd-open");
    return;
  }
  const ctx = openQuestDetailCtx || {};
  const isNonActive = ctx.nonActive === true;
  const detail = questDetailCache.get(String(q.id || q.key || "")) || null;
  const mapName = ctx.rideAlong || ctx.isStash ? null : (ctx.mapName || null);
  const mapData = mapName ? dispatchMapDataForName(mapName) : null;

  const isMs = matchesLens(q);
  const msType = questMilestone(q);
  const hasLev = !isNonActive && hasLeverageScore(q);
  const levVal = Number(q.leverage) || 0;
  const levPct = hasLev ? Math.max(4, Math.min(100, Math.round(levVal))) : 0;
  const levFillCls = isMs ? "is-amber" : "is-emerald";
  const qTrader = q.trader || detail?.trader || "";
  const displayName = questDisplayName(q);
  const wikiUrl = safeUrl(q.wiki || detail?.wiki);

  const tags = [];
  if (isNonActive && ctx.statusLabel === "Done") tags.push(`<span class="d-tag d-tag-muted">Done</span>`);
  if (ctx.undoc) tags.push(`<span class="d-tag d-tag-amber">Undocumented</span>`);
  if (msType) tags.push(`<span class="d-tag ${isMs ? "d-tag-amber" : "d-tag-muted"}">${msType === "kappa" ? "Kappa" : "Lightkeeper"}</span>`);
  if (!isNonActive && q.time_gated === true) tags.push(`<span class="d-tag d-tag-amber">Timer</span>`);
  if (!isNonActive && questRequiresNight(q)) tags.push(`<span class="d-tag d-tag-muted">Night only</span>`);
  if (ctx.conflict) tags.push(`<span class="d-tag d-tag-crimson">${esc(ctx.conflict)}</span>`);
  if (ctx.armed) tags.push(`<span class="d-tag d-tag-emerald">Armed</span>`);
  if (ctx.skipped) tags.push(`<span class="d-tag d-tag-skipped">Skipped</span>`);
  if (ctx.rideAlong) tags.push(`<span class="d-tag d-tag-muted">Ride-along</span>`);
  if (ctx.isStash) tags.push(`<span class="d-tag d-tag-muted">Stash / Menu</span>`);

  const whyText = !isNonActive ? (q.why ? String(q.why) : (buildUnlockChain(q) || "")) : "";
  const steps = !isNonActive
    ? (mapName ? stepsForQuestOnMap(q, mapName, mapData) : stepsForQuestOnMap(q, "", null))
    : [];
  const structs = (Array.isArray(detail?.obj_struct) && detail.obj_struct.length)
    ? detail.obj_struct
    : (Array.isArray(q.obj_struct) ? q.obj_struct : []);
  const fallbackObjs = (Array.isArray(detail?.objectives) && detail.objectives.length)
    ? detail.objectives
    : (Array.isArray(q.objectives) ? q.objectives : []);

  let stepsHtml = "";
  if (steps.length) {
    stepsHtml = `<ul class="d-steps qd-steps">${steps.map((s) => {
      const stObj = Number.isInteger(s.index) ? structs[s.index] : null;
      const offPrefix = s.off_map && s.map_tag ? `<span class="d-step-map-tag">${esc(s.map_tag)}</span> ` : "";
      const optSuffix = s.optional ? ` <span class="d-row-obj-opt">(opt)</span>` : "";
      if (isMegaItemObj(stObj)) {
        return `<li class="is-mega-group${s.off_map ? " is-off-map" : ""}">${offPrefix}${renderMegaItemGroupHtml(stObj, s.text || megaItemSummaryText(stObj))}${optSuffix}</li>`;
      }
      return `<li class="${s.off_map ? "is-off-map" : ""}">${offPrefix}${esc(s.text || "")}${optSuffix}</li>`;
    }).join("")}</ul>`;
  } else if (fallbackObjs.length) {
    stepsHtml = renderObjectiveDetailItemsHtml({ obj_struct: structs }, fallbackObjs);
  }

  const pack = packEntriesForQuest(q);
  const packDetailHtml = pack.length
    ? `<div class="d-detail-pack"><span class="d-detail-label">Pack</span>${pack.map((p) => {
        const cnt = Number(p.count) > 1 ? ` ×<span class="num">${Number(p.count)}</span>` : "";
        const cls = p.bucket === "key" || p.bucket === "marker" ? "d-pack-crimson" : "d-pack-item";
        return `<span class="${cls}">${esc(p.name || p.item)}${cnt}</span>`;
      }).join(" · ")}</div>`
    : "";

  const grabs = grabEntriesForQuest(q);
  const grabDetailHtml = grabs.length
    ? `<div class="d-detail-pack qd-grab-detail"><span class="d-detail-label">Grab</span>${grabs.map((g) => {
        const nm = String(g.name || g.item || String(g.label || "").replace(/^Grab:\s*/i, "")).trim();
        const cnt = Number(g.count) > 1 ? ` ×<span class="num">${Number(g.count)}</span>` : "";
        const fir = g.bucket === "fir" ? ` <span class="d-mini-tag">FiR</span>` : "";
        return `<span class="d-pack-item">${esc(nm)}${cnt}${fir}</span>`;
      }).join(" · ")}</div>`
    : "";

  const stashArr = Array.isArray(q.bring?.stash) ? q.bring.stash : [];
  const stashHtml = stashArr.length
    ? `<div class="d-detail-meta"><span class="d-detail-label">Stash</span>${stashArr.map((f) => f.kind === "buildWeapon" ? `Build ${esc(f.name)}` : `${Number(f.count) > 0 ? Number(f.count) : 1}× ${esc(f.name)}${f.fir ? " (FiR)" : ""}`).join(", ")}</div>`
    : "";

  const noteText = q.note || detail?.note || "";
  const miniMapHtml = renderQuestMiniMapHtml(q, mapName, mapData);
  const rewardsHtml = renderQuestRewardsStripHtml(detail);
  const chainHtml = renderQuestChainSectionHtml(detail, mapName);
  const heroArtQ = { ...q, trader: qTrader };

  ov.innerHTML = `<div class="qd-backdrop" data-qd-close></div>
    <div class="qd-dialog" role="document">
      <div class="qd-header">
        <div class="qd-header-main">
          ${!isNonActive ? `<div class="d-lev-col qd-lev" title="${hasLev ? `Leverage ${fmtLeverage(q)}` : "Unmapped seasonal"}">
            <span class="d-lev-num num">${hasLev ? esc(fmtLeverage(q)) : "—"}</span>
            <span class="d-lev-bar" aria-hidden="true">${hasLev ? `<span class="d-lev-bar-fill ${levFillCls}" style="width:${levPct}%"></span>` : ""}</span>
          </div>` : ""}
          <div class="qd-title-wrap">
            <div class="qd-title-row">
              ${qTrader ? renderTraderDot(qTrader) : ""}
              <h2 id="qd-title" class="qd-title">${esc(displayName)}</h2>
              ${tags.join("")}
            </div>
            <div class="qd-sub-meta">
              ${qTrader ? `<span>${esc(qTrader)}</span>` : ""}
              ${isNonActive && mapName ? `<span>${esc(mapName)}</span>` : ""}
              ${!isNonActive && q.pct != null ? `<span class="num">${esc(q.pct)}%</span>` : ""}
              ${wikiUrl ? `<a class="qd-wiki" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki ↗</a>` : ""}
            </div>
          </div>
        </div>
        <button type="button" class="qd-close" data-qd-close aria-label="Close quest details">×</button>
      </div>
      <div class="qd-body">
        <div class="qd-media-col">
          ${renderQuestArtTile(heroArtQ, "hero")}
          ${miniMapHtml}
        </div>
        <div class="qd-info-col">
          ${whyText ? `<div class="d-detail-why qd-why">${esc(whyText)}</div>` : ""}
          ${ctx.stale ? `<div class="d-detail-stale">Now the top quest on this map</div>` : ""}
          ${rewardsHtml}
          ${stepsHtml ? `<section class="qd-section" aria-label="Objectives"><div class="qd-sec-label">Objectives</div>${stepsHtml}</section>` : ""}
          ${(packDetailHtml || grabDetailHtml || stashHtml) ? `<section class="qd-section qd-bring-sec" aria-label="Pack and grab">${packDetailHtml}${grabDetailHtml}${stashHtml}</section>` : ""}
          ${noteText ? `<div class="d-detail-note qd-note"><span class="d-detail-label">Note</span>${esc(noteText)}</div>` : ""}
          ${chainHtml}
        </div>
      </div>
    </div>`;

  ov.classList.remove("hidden");
  document.body.classList.add("qd-open");

  ov.querySelectorAll("[data-qd-close]").forEach((el) => {
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      closeQuestDetail();
    });
  });
  ov.querySelectorAll("[data-qd-jump]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const targetKey = btn.dataset.qdJump;
      const targetMap = btn.dataset.qdJumpMap || null;
      const targetQ = questForDetailKey(targetKey);
      if (!targetQ) return;
      const isRide = questClass(targetQ) === "ridealong";
      const isSt = questClass(targetQ) === "stash";
      openQuestDetail(targetQ.key, {
        mapName: (isRide || isSt) ? null : (targetMap || mapName || null),
        rideAlong: isRide,
        isStash: isSt,
        conflict: targetMap ? questConflict(targetQ, targetMap) : null,
      });
    });
  });
}

function renderDispatchBreakdown(split) {
  const pool = split?.pool || [];
  // True partition: every quest counted in EXACTLY ONE priority bucket.
  // Milestone status overlaps priority buckets, so it renders as a marker/label, never a bar slice.
  let high = 0, standard = 0, conditional = 0, skipped = 0, milestones = 0;
  for (const q of pool) {
    if (lens === "all" ? !!questMilestone(q) : matchesLens(q)) {
      milestones += 1;
    }
    if (isSkipped(split.mapName, q)) { skipped += 1; continue; }
    if (questConflict(q, split.mapName)) { conditional += 1; continue; }
    if ((Number(q.leverage) || 0) >= 50) { high += 1; continue; }
    standard += 1;
  }
  const total = pool.length;
  // Priority mix only — NO turn-in slice, NO overlapping milestone slice (DESIGN.md / Phase 4).
  const segs = [
    { key: "hi", label: "High", count: high, cls: "is-emerald" },
    { key: "std", label: "Standard", count: standard, cls: "is-std" },
    { key: "cond", label: "Conditional", count: conditional, cls: "is-crimson" },
    { key: "skip", label: "Skipped", count: skipped, cls: "is-skip" },
  ];
  const barHtml = total
    ? segs.filter((s) => s.count > 0).map((s) => {
        const pct = (s.count / total) * 100;
        return `<span class="d-brk-seg ${s.cls}" style="width:${pct.toFixed(2)}%" title="${esc(s.label)}: ${s.count}"></span>`;
      }).join("")
    : `<span class="d-brk-empty"></span>`;
  const legendHtml = segs.filter((s) => s.count > 0 || s.key === "hi" || s.key === "std").map((s) =>
    `<span class="d-brk-item"><span class="d-brk-dot ${s.cls}" aria-hidden="true"></span><span>${esc(s.label)}</span><span class="num d-brk-num">${s.count}</span></span>`
  ).join("");
  const msMarkerHtml = `<div class="d-brk-ms-marker" title="Milestone tag overlaps the priority buckets above — not counted as an extra slice">
      <span class="d-brk-diamond" aria-hidden="true">◆</span>
      <span>Milestone</span>
      <span class="num d-brk-num">${milestones}</span>
      <span class="d-brk-ms-note">${total ? `of ${total}` : ""}</span>
    </div>`;
  return `<section class="d-rail-sec" aria-label="Priority breakdown">
    <div class="d-rail-head">
      <span>Priority mix</span>
      <span class="num d-rail-head-num">${total}</span>
    </div>
    <div class="d-brk-bar" role="img" aria-label="${esc(segs.filter((s) => s.count > 0).map((s) => `${s.label} ${s.count}`).join(", "))}">${barHtml}</div>
    <div class="d-brk-legend">${legendHtml}</div>
    ${msMarkerHtml}
  </section>`;
}

function renderDispatchClusters(mapEntry, mapData, split) {
  const clusters = sourcedClustersForMap(mapData, split.pool);
  const mapId = dispatchMapIdForName(mapEntry.map);
  const isLoading = dispatchMapLoadingIds.has(mapId);
  const isMissing = dispatchMapMissingIds.has(mapId);
  if (!clusters.length) {
    return `<section class="d-rail-sec" aria-label="Zone clusters">
      <div class="d-rail-head"><span>Zones</span></div>
      <div class="d-rail-empty">${isLoading ? "Loading POI zones…" : (isMissing ? "No map data available for this map yet." : "No sourced POI clusters for this map.")}</div>
    </section>`;
  }
  const rows = clusters.map((cl) => {
    const isSel = dispatchLens === "zone" && dispatchClusterFilter === cl.id;
    return `<button type="button" class="d-cluster-row${isSel ? " on" : ""}" data-d-cluster="${esc(cl.id)}" title="Show ${esc(cl.name)} quests in By Zone lens">
      <span class="d-cluster-name">${esc(cl.name)}</span>
      <span class="d-cluster-meta num">${cl.quest_count} · ${cl.max_leverage.toFixed(1)}</span>
    </button>`;
  }).join("");
  return `<section class="d-rail-sec" aria-label="Zone clusters">
    <div class="d-rail-head">
      <span>Zones</span>
      <span class="num d-rail-head-num">${clusters.length}</span>
    </div>
    <div class="d-cluster-list">${rows}</div>
  </section>`;
}

function renderDispatchPackRail(mapEntry, split) {
  // Strictly PACK (bring.pack) — GRAB stays inline as "Grab:" text on quest rows.
  const groups = buildPackGroups(mapEntry, { quests: split.bringQuests, includeObtain: false });
  const total = groups.reduce((n, g) => n + g.entries.length, 0);
  const sections = groups.map((g) => {
    const kindCls = g.kind === "keys" ? "key" : g.kind === "markers" ? "marker" : g.kind;
    const heading = g.kind === "keys" ? "KEYS" : g.label.toUpperCase();
    const capKey = `dispatch:${g.kind}`;
    const expanded = expandedPackKinds.has(capKey);
    const shown = expanded ? g.entries : g.entries.slice(0, 12);
    const moreBtn = g.entries.length > shown.length
      ? `<button type="button" class="d-pack-more" data-pack-more="${esc(capKey)}">+<span class="num">${g.entries.length - shown.length}</span> more</button>`
      : "";
    const items = shown.map((e) => {
      const pid = `${mapEntry.map}|${kindCls}|${e.name}`;
      const checked = packedItems.has(pid);
      const qty = e.count > 1 ? `<span class="d-pack-qty num">×${e.count}</span>` : "";
      const cautions = [];
      if (g.kind === "keys" && e.quests.length > 1) cautions.push(`shared ×${e.quests.length}`);
      if (g.kind === "markers") cautions.push("consumed");
      if (e.opt) cautions.push("ride-along");
      const cautionHtml = cautions.length ? `<span class="d-pack-caution">${esc(cautions.join(" · "))}</span>` : "";
      return `<label class="d-pack-row kind-${kindCls}${checked ? " checked" : ""}" title="${esc(e.quests.join(", "))}">
        <input type="checkbox" data-pack="${esc(pid)}" ${checked ? "checked" : ""}>
        <span class="d-pack-name">${esc(e.name)}</span>
        ${qty}
        ${cautionHtml}
      </label>`;
    }).join("");
    return `<div class="d-pack-group">
      <div class="d-pack-group-head${g.kind === "keys" ? " is-keys" : ""}"><span>${heading}</span><span class="num">${g.entries.length}</span></div>
      ${items}${moreBtn}
    </div>`;
  }).join("");
  return `<section class="d-rail-sec" aria-label="Pack list">
    <div class="d-rail-head">
      <span class="${total ? "is-crimson" : ""}">Pack</span>
      <span class="num d-rail-head-num">${total}</span>
    </div>
    ${total ? sections : `<div class="d-rail-empty">Nothing to pack from stash.</div>`}
  </section>`;
}

function renderDispatchBlockedRail(mapEntry) {
  const hardBlocked = mapEntry.blocked.filter((q) => blockedKindOf(q) !== "soft").sort((a, b) => questDisplayName(a).localeCompare(questDisplayName(b)));
  const softBlocked = mapEntry.blocked.filter((q) => blockedKindOf(q) === "soft").sort((a, b) => questDisplayName(a).localeCompare(questDisplayName(b)));
  const all = [...softBlocked, ...hardBlocked];
  const rows = bgOpen && all.length
    ? all.map((q) => {
        const isSoft = blockedKindOf(q) === "soft";
        return `<div class="d-blocked-row">
          <div class="d-blocked-top">
            <span class="d-blocked-name">${esc(questDisplayName(q))}</span>
            <span class="d-tag ${isSoft ? "d-tag-crimson" : "d-tag-muted"}">${isSoft ? "Key" : "Hard"}</span>
          </div>
          <div class="d-blocked-reason">${esc(blockedReasonText(q))}</div>
        </div>`;
      }).join("")
    : "";
  return `<section class="d-rail-sec" aria-label="Blocked quests">
    <button type="button" class="d-rail-head d-rail-toggle" id="bg-toggle" aria-expanded="${bgOpen ? "true" : "false"}">
      <span class="${all.length ? "is-crimson" : ""}">Blocked</span>
      <span class="num d-rail-head-num">${all.length} ${bgOpen ? "▾" : "▸"}</span>
    </button>
    ${bgOpen ? (all.length ? `<div class="d-blocked-list">${rows}</div>` : `<div class="d-rail-empty">Nothing blocked on this map.</div>`) : ""}
  </section>`;
}

function syncDispatchPackCheckboxes(railEl) {
  if (!railEl) return;
  railEl.querySelectorAll("[data-pack]").forEach((cb) => {
    const checked = packedItems.has(cb.dataset.pack);
    if (cb.checked !== checked) cb.checked = checked;
    cb.closest(".d-pack-row")?.classList.toggle("checked", checked);
  });
}

function renderDispatch() {
  const maps = computeMaps();
  const stripEl = $("#dispatch-map-strip");
  const toolbarEl = $("#dispatch-toolbar");
  const briefEl = $("#raid-brief");
  const railEl = $("#dispatch-rail-col");
  if (!stripEl || !toolbarEl || !briefEl || !railEl) return;

  renderDispatchLogsBanner(maps);
  const nonTurnInStashTotal = (S?.quests || []).filter(
    (q) => isLiveQuest(q) && !isUnidentifiedQuest(q) && !isBlockedQuest(q) && !isReadyToTurnIn(q)
      && (questClass(q) === "stash" || questClass(q) === "undocumented")
  ).length;

  if (!maps.length && nonTurnInStashTotal === 0) {
    if (lastDispatchStripSig !== "") stripEl.innerHTML = "";
    if (lastDispatchToolbarSig !== "") toolbarEl.innerHTML = "";
    if (lastDispatchRailSig !== "") railEl.innerHTML = "";
    resetDispatchRenderSigs();
    const emptyHtml = (!logsFound() && !hasParsedLogData())
      ? renderNoLogsCard({ includeFeedback: true })
      : `<div class="d-empty">No active quests right now.</div>`;
    if (briefEl.innerHTML !== emptyHtml) {
      atomicReplaceHtml(briefEl, emptyHtml);
      if (!logsFound() && !hasParsedLogData()) wireLogsPickerEvents(briefEl);
    }
    syncStickyOffsets();
    return;
  }

  if (!selectedMap || (selectedMap !== STASH_SLATE && !maps.some((m) => m.map === selectedMap))) {
    selectedMap = maps.length ? maps[0].map : STASH_SLATE;
  }

  renderDispatchMapStrip(maps, nonTurnInStashTotal);

  let nextBriefHtml = "";
  let nextRailHtml = "";
  let nextRailSig = "";

  if (selectedMap === STASH_SLATE) {
    renderDispatchToolbar(null, null);
    nextBriefHtml = renderStashBrief();
    nextRailHtml = `<section class="d-rail-sec"><div class="d-rail-head"><span>Stash / Menu</span></div><div class="d-rail-empty">No raid gear required for stash actions.</div></section>`;
    nextRailSig = `stash|${nextRailHtml}`;
  } else {
    const cur = maps.find((m) => m.map === selectedMap) || maps[0];
    const mapData = dispatchMapDataForName(cur.map);
    if (activeView === "dispatch") ensureDispatchMapData(cur.map);
    const split = sweepSplit(cur);
    renderDispatchToolbar(cur, split);

    const groups = groupDispatchQuests(split.pool, cur.map, mapData);
    const listHtml = split.pool.length
      ? groups.map((g) => {
          const head = g.label
            ? `<div class="d-group-head${g.clusterId && dispatchClusterFilter === g.clusterId ? " is-focus" : ""}"${g.clusterId ? ` data-d-zone-head="${esc(g.clusterId)}"` : ""}><span>${esc(g.label)}</span><span class="d-group-meta num">${g.meta ? `${esc(g.meta)} · ` : ""}${g.quests.length}</span></div>`
            : "";
          const rows = g.quests.map((q) => {
            const conflict = questConflict(q, split.mapName);
            return renderDispatchQuestRow(q, {
              mapName: split.mapName,
              mapData,
              conflict,
              armed: !!conflict && isArmed(split.mapName, q),
              skipped: isSkipped(split.mapName, q),
              stale: split.staleSkipKeys.has(q.key) || (q.id && split.staleSkipKeys.has(String(q.id))),
            });
          }).join("");
          return `<div class="d-group">${head}<div class="d-flat-list">${rows}</div></div>`;
        }).join("")
      : `<div class="d-empty">No doable quests on this map.</div>`;

    const rides = globalRideAlongs();
    const rideBandHtml = rides.length
      ? `<section class="d-ride-band" aria-label="Any-map ride-alongs">
          <div class="d-group-head">
            <span>Any-map ride-alongs</span>
            <span class="d-group-meta num">${rides.length} · progress on any raid</span>
          </div>
          <div class="d-flat-list">${rides.map((q) => renderDispatchQuestRow(q, {
            rideAlong: true,
            conflict: questConflict(q, split.mapName),
          })).join("")}</div>
        </section>`
      : "";

    nextBriefHtml = `${listHtml}${rideBandHtml}`;

    const prepHtml = renderPrepStrip(cur);
    const breakdownHtml = renderDispatchBreakdown(split);
    const clustersHtml = renderDispatchClusters(cur, mapData, split);
    const packRailHtml = renderDispatchPackRail(cur, split);
    const blockedRailHtml = renderDispatchBlockedRail(cur);
    const unidRailHtml = renderUnidentifiedSection("dispatch");
    nextRailHtml = `${breakdownHtml}${prepHtml ? `<div class="d-rail-prep">${prepHtml}</div>` : ""}${clustersHtml}${packRailHtml}${blockedRailHtml}${unidRailHtml}`;
    // Exclude volatile checkbox state from the structural signature so checking
    // a pack row or polling unchanged data never triggers a full rail rebuild.
    const packSigHtml = packRailHtml.replace(/ checked(?=[\s">])/g, "");
    nextRailSig = `${cur.map}|${lens}|${breakdownHtml}|${prepHtml}|${clustersHtml}|${packSigHtml}|${blockedRailHtml}|${unidRailHtml}`;
  }

  const prevWinScroll = window.scrollY;
  let domChanged = false;

  if (nextBriefHtml !== lastDispatchBriefSig) {
    atomicReplaceHtml(briefEl, nextBriefHtml);
    lastDispatchBriefSig = nextBriefHtml;
    wireDispatchBriefEvents(briefEl);
    domChanged = true;
  }

  if (nextRailSig !== lastDispatchRailSig) {
    atomicReplaceHtml(railEl, nextRailHtml);
    lastDispatchRailSig = nextRailSig;
    wireDispatchRailEvents(railEl);
    domChanged = true;
  } else {
    syncDispatchPackCheckboxes(railEl);
  }

  if (domChanged && window.scrollY !== prevWinScroll) {
    window.scrollTo(0, prevWinScroll);
  }
  syncStickyOffsets();
}

// v2.20B: ONE pack derivation for the Maps BRING strip and the
// Dispatch run summary, fed by the server-side per-quest `bring`
// object (the same graph the quest cards use) — the two surfaces
// can never disagree. Groups: keys / items (non-FiR required:
// toolsets, plant & use items) / kit (required weapons) / markers /
// obtain (quest items + FiR finds owed in raid). Every entry carries
// the quests that need it: attribution is part of the data, not an
// afterthought.
// v2.29: opts.quests is the explicit quest set the carried buckets
// aggregate over (the sweep run, plus ride-alongs whose carried
// needs join through these same buckets). opts.obtainQuests is the
// set the OBTAIN section aggregates over — the run quests only:
// ride-along FiR obligations stay on their chips, not in every
// map's BRING. Count semantics split by bucket (Track E): CARRY
// buckets (keys, kit) take the max across quests — one Toolset, one
// key serves every quest that needs it; CONSUMED/PLACED buckets
// (items, markers) and obtain obligations SUM across quests — two
// quests placing 2 MS2000s each owe 4 markers in one run.
function buildPackGroups(mapEntry, opts = {}) {
  const buckets = { keys: new Map(), items: new Map(), kit: new Map(), markers: new Map(), obtain: new Map() };
  const icons = S?.item_icons || {};
  const add = (bucket, name, icon, count, q, mode = "max", extra = null) => {
    const label = String(name || "").trim();
    if (!label) return;
    let e = bucket.get(label);
    if (!e) {
      e = { name: label, icon: icon || "", count: 0, quests: [], questKeys: [] };
      bucket.set(label, e);
    }
    const n = Number(count) > 0 ? Number(count) : 1;
    e.count = mode === "sum" ? e.count + n : Math.max(e.count, n);
    if (!e.icon && icon) e.icon = icon;
    if (extra) Object.assign(e, extra);
    const qn = questDisplayName(q);
    if (!e.quests.includes(qn)) e.quests.push(qn);
    if (q?.key && !e.questKeys.includes(q.key)) e.questKeys.push(q.key);
    if (q?.id && !e.questKeys.includes(q.id)) e.questKeys.push(q.id);
  };
  const quests = Array.isArray(opts.quests) ? opts.quests : (mapEntry?.runnable || []);
  for (const q of quests) {
    const b = q.bring && typeof q.bring === "object" ? q.bring : null;
    if (b && Array.isArray(b.pack)) {
      // Phase 2: re-keyed onto strict `bring.pack` (key | marker | item | kit).
      for (const p of b.pack) {
        const bk = String(p?.bucket || "");
        const nm = p?.name || p?.item;
        const ic = p?.icon || icons[String(nm || "")];
        const cnt = Number(p?.count) > 0 ? Number(p.count) : 1;
        if (bk === "key") add(buckets.keys, nm, ic, 1, q, "max");
        else if (bk === "marker") add(buckets.markers, nm, ic, cnt, q, "sum");
        else if (bk === "item") add(buckets.items, nm, ic, cnt, q, "sum");
        else if (bk === "kit") add(buckets.kit, nm, ic, 1, q, "max");
      }
    } else {
      const bringKeys = b && Array.isArray(b.keys) ? b.keys : [];
      if (bringKeys.length) {
        for (const k of bringKeys) add(buckets.keys, k?.name || k?.item, k?.icon, 1, q);
      } else {
        for (const kn of q.keys || []) add(buckets.keys, kn, icons[String(kn)], 1, q);
      }
      if (b) {
        for (const it of b.items || []) add(buckets.items, it?.name || it?.item, it?.icon, it?.count, q, "sum");
        for (const kt of b.kit || []) add(buckets.kit, kt?.name || kt?.item, kt?.icon, 1, q);
      }
      if (b && Array.isArray(b.markers)) {
        for (const mk of b.markers) add(buckets.markers, mk?.name || mk?.item, mk?.icon, mk?.count, q, "sum");
      } else {
        for (const mk of detectMarkers(q)) add(buckets.markers, mk, icons[mk], 1, q, "sum");
      }
    }
  }
  // Phase 2 / Maps compatibility: obtain reads strict `bring.grab` when present.
  // Dispatch PACK passes `includeObtain: false` so PACK != GRAB strictly.
  if (opts.includeObtain !== false) {
    const obtainQuests = Array.isArray(opts.obtainQuests) ? opts.obtainQuests : quests;
    for (const q of obtainQuests) {
      const b = q.bring && typeof q.bring === "object" ? q.bring : null;
      if (b && Array.isArray(b.grab)) {
        for (const g of b.grab) {
          const bk = String(g?.bucket || "");
          const nm = g?.name || g?.item;
          const ic = g?.icon || icons[String(nm || "")];
          const cnt = Number(g?.count) > 0 ? Number(g.count) : 1;
          add(buckets.obtain, nm, ic, cnt, q, "sum", bk === "fir" ? { fir: true } : { questItem: true });
        }
      } else if (b) {
        for (const f of b.quest_items || []) add(buckets.obtain, f?.name || f?.item, f?.icon, f?.count, q, "sum", { questItem: true });
        for (const f of b.fir_items || []) add(buckets.obtain, f?.name || f?.item, f?.icon, f?.count, q, "sum", { fir: true });
      } else {
        for (const f of q.fir_items || []) add(buckets.obtain, f?.name || f?.item, icons[String(f?.name || f?.item || "")], f?.count, q, "sum", { fir: true });
      }
    }
  }
  if (opts.topKeys) {
    for (const bucket of Object.values(buckets)) {
      for (const e of bucket.values()) {
        e.opt = e.questKeys.length > 0 && !e.questKeys.some((k) => opts.topKeys.has(k));
      }
    }
  }
  const order = [
    ["keys", "Keys"],
    ["items", "Items"],
    ["kit", "Kit"],
    ["markers", "Markers"],
    ["obtain", "Obtain in raid"],
  ];
  return order
    .map(([kind, label]) => {
      const entries = [...buckets[kind].values()];
      // v2.29: keys sort by contributing-quest count (the key that
      // serves three quests is the efficient carry — seen first),
      // then name. Every other bucket stays alphabetical.
      entries.sort(kind === "keys"
        ? (a, b) => (b.quests.length - a.quests.length) || a.name.localeCompare(b.name)
        : (a, b) => a.name.localeCompare(b.name));
      return { kind, label, entries };
    })
    .filter((g) => g.entries.length);
}

function packQuestsLabel(e) {
  const names = e.quests || [];
  if (!names.length) return "";
  const shown = names.slice(0, 2).join(", ") + (names.length > 2 ? ` +${names.length - 2} more` : "");
  return `<span class="pack-quests" title="${esc(names.join(", "))}">${esc(shown)}</span>`;
}

// opts.variant "maps": chips are display-only except keys, which toggle
// pin highlighting for the quests that need them.
// v2.25B: opts.scopeLabel (Dispatch) states the BRING scope honestly —
// "Top 3" or "Top 3 + N stacked" — instead of the whole-map count.
function renderPackStrip(mapEntry, opts = {}) {
  const groups = buildPackGroups(mapEntry, opts);
  const isMaps = opts.variant === "maps";
  const total = groups.reduce((n, g) => n + g.entries.length, 0);
  let checkedTotal = 0;
  for (const g of groups) {
    const kindCls = g.kind === "keys" ? "key" : g.kind === "markers" ? "marker" : g.kind;
    for (const e of g.entries) {
      if (packedItems.has(`${mapEntry.map}|${kindCls}|${e.name}`)) checkedTotal += 1;
    }
  }
  const questCount = (mapEntry?.runnable || []).length;
  const scope = opts.scopeLabel
    ? esc(opts.scopeLabel)
    : (questCount
      ? (mapEntry.map === ANYWHERE_MAP
        ? `${questCount} not tied to a map`
        : `${questCount} ${questCount === 1 ? "quest" : "quests"}`)
      : "");
  const groupHtml = groups.map((g) => {
    const kindCls = g.kind === "keys" ? "key" : g.kind === "markers" ? "marker" : g.kind;
    // v2.29: 12-chip cap per bucket with the BRING expand pattern —
    // a key-heavy map late in the wipe stays scannable by
    // construction; the expander reveals the rest in place.
    const capKey = `${isMaps ? "maps" : "dispatch"}:${g.kind}`;
    const expanded = expandedPackKinds.has(capKey);
    const shownEntries = expanded ? g.entries : g.entries.slice(0, 12);
    const moreBtn = g.entries.length > shownEntries.length
      ? `<button type="button" class="pack-more-btn" data-pack-more="${esc(capKey)}">+<span class="num">${g.entries.length - shownEntries.length}</span> more</button>`
      : "";
    if (isMaps) {
      const itemsHtml = shownEntries.map((e) => {
        const pid = `${mapEntry.map}|${kindCls}|${e.name}`;
        const checked = packedItems.has(pid);
        const icon = renderItemIcon(e.icon);
        const qty = e.count > 1 ? `<span class="qty">×<span class="num">${e.count}</span></span>` : "";
        const quests = packQuestsLabel(e);
        const obtainTag = e.fir
          ? `<span class="pack-fir-tag" title="Must be found in raid">FiR</span>`
          : (e.questItem ? `<span class="pack-fir-tag" title="Quest item — obtained in raid, kept in the quest stash">Quest</span>` : "");
        const caution = g.kind === "keys" && e.quests.length > 1
          ? `<span class="pack-caution">shared ×${e.quests.length}</span>`
          : (g.kind === "markers" ? `<span class="pack-caution">consumed</span>` : "");
        if (g.kind === "keys") {
          const active = mapHighlightLabel === e.name && mapHighlightQuestKeys.size > 0;
          return `<div class="pack-check-row kind-key${checked ? " checked" : ""}${active ? " is-highlighting" : ""}">
            <input type="checkbox" data-pack="${esc(pid)}" ${checked ? "checked" : ""} aria-label="Mark ${esc(e.name)} packed">
            <button type="button" class="pack-key-btn${active ? " is-highlighting" : ""}" data-map-pack-key="${esc(e.name)}" data-quest-keys="${esc(e.questKeys.join("|"))}" title="Highlight the pins for ${esc(e.quests.join(", "))}">
              ${icon}<span class="pack-item-name">${esc(e.name)}</span>${caution}${quests}
            </button>
          </div>`;
        }
        return `<label class="pack-check-row kind-${kindCls}${checked ? " checked" : ""}" title="${esc(e.quests.join(", "))}">
          <input type="checkbox" data-pack="${esc(pid)}" ${checked ? "checked" : ""}>
          ${icon}<span class="pack-item-name">${esc(e.name)}</span>${qty}${obtainTag}${caution}${quests}
        </label>`;
      }).join("");
      const headCls = g.kind === "keys" ? " is-keys" : (g.kind === "markers" ? " is-markers" : "");
      return `<div class="pack-rail-group" data-pack-group="${esc(g.kind)}">
        <div class="pack-rail-group-head${headCls}"><span>${esc(g.label)}</span><span class="num">${g.entries.length}</span></div>
        <div class="pack-rail-items">${itemsHtml}${moreBtn}</div>
      </div>`;
    }
    const chips = shownEntries.map((e) => {
      const icon = renderItemIcon(e.icon);
      const qty = e.count > 1 ? `<span class="qty">×<span class="num">${e.count}</span></span>` : "";
      const quests = packQuestsLabel(e);
      const pid = `${mapEntry.map}|${kindCls}|${e.name}`;
      const checked = packedItems.has(pid);
      const optTag = e.opt ? `<span class="pack-opt-tag" title="From a stacked opportunistic quest, not the Top 3">Opt</span>` : "";
      return `<label class="pack-chip kind-${kindCls} ${checked ? "checked" : ""}">
        <input type="checkbox" data-pack="${esc(pid)}" ${checked ? "checked" : ""}>
        ${icon}<span>${esc(e.name)}</span>${qty}${optTag}${quests}
      </label>`;
    }).join("");
    return `<div class="pack-row">
      <div class="pack-group-label">${esc(g.label)}</div>
      <div class="pack-items">${chips}${moreBtn}</div>
    </div>`;
  }).join("");

  const checkedBadge = isMaps && total
    ? `<span class="pack-checked-badge num">${checkedTotal}/${total}</span>`
    : "";
  return `<div class="pack-strip${isMaps ? " is-rail-checklist" : " panel"}">
    <div class="pack-head">
      <button type="button" class="pack-head-toggle" ${isMaps ? `data-map-bring-toggle aria-expanded="true"` : ""}>
        <span class="pack-label ${total ? "alert" : ""}">${isMaps ? "Bring" : "Bring into raid"}</span>
        ${checkedBadge}
      </button>
      ${scope ? `<span class="pack-scope">${scope}</span>` : ""}
      ${isMaps && mapHighlightLabel ? `<button type="button" class="pack-clear-highlight" data-map-pack-clear="1">Lit: ${esc(mapHighlightLabel)} ×</button>` : ""}
      ${isMaps ? `<button type="button" class="pack-toggle-btn" data-map-bring-toggle aria-expanded="true" title="Collapse Bring checklist">▾</button>` : ""}
    </div>
    ${total ? `<div class="pack-rail-body">${groupHtml}</div>` : `<div class="pack-rail-empty">Nothing to bring</div>`}
  </div>`;
}

function renderHighLeverageRow(q, opts) {
  // v2.29.3: opts.bare renders the Dispatch one-list variant of the
  // card — identical anatomy (portrait, title, LEV, why, objectives,
  // bring line) but NO controls: no state picker, no note editor
  // (an existing note shows read-only). Skip/Arm live on Maps and
  // quest state lives in Tasks; the Dispatch list is for reading.
  // opts also carries the run-state badges the list shows in place:
  // conflict (conditional), armed, skipped, stale-skip.
  const cardOpts = opts || {};
  const bare = !!cardOpts.bare;
  const isMs = matchesLens(q);
  const msType = questMilestone(q);
  const wikiUrl = safeUrl(q.wiki);
  // v2.25A: the High-Leverage card renders collapsed milestone lines
  // when the meta supplied them; the full objective list stays on
  // the Opportunistic detail and Tasks surfaces.
  const objs = (Array.isArray(q.milestones) && q.milestones.length) ? q.milestones : (q.objectives || []);
  const keys = q.keys || [];
  const markers = detectMarkers(q);
  const firs = q.fir_items || [];
  const isEditing = !bare && editingNoteKey === q.key;
  const displayName = questDisplayName(q);
  const hasLev = hasLeverageScore(q);
  const u = unlockWeight(q);
  const whyText = q.why ? String(q.why) : (buildUnlockChain(q) || "");

  const prepParts = [];
  if (keys.length) prepParts.push(`<span class="prep-alert">Key needed: ${keys.map(esc).join(", ")}</span>`);
  if (markers.length) prepParts.push(`<span class="prep-alert">Markers: ${markers.map(esc).join(", ")}</span>`);
  if (firs.length) prepParts.push(`<span class="prep-muted">Found-in-raid: ${firs.map((f) => `${esc(f.name)} ×<span class="num">${Number(f.count) > 0 ? Number(f.count) : 1}</span>`).join(", ")}</span>`);

  const msLabel = msType ? `<span class="ms-tag ${isMs ? "" : "quiet"}">${msType === "kappa" ? "Kappa" : "Lightkeeper"}</span>` : "";
  const timerTag = q.time_gated === true ? `<span class="timer-tag">starts a timer</span>` : "";
  const levBadge = hasLev
    ? `<span class="hl-leverage" title="Leverage score"><span class="hl-lev-label">LEV</span><span class="hl-lev-val num">${esc(fmtLeverage(q))}</span></span>`
    : (isUnmappedSeasonal(q) ? `<span class="unmapped-tag">Unmapped seasonal</span>` : "");
  // v2.25A: no separate unlocks chip when the why-line already carries
  // the count (named-unlock fallback or the appended "· +N unlocks").
  const unlocksMeta = u > 0 && !/Opens \d+ quest/i.test(whyText) && !/^Unlocks /.test(whyText) && !/· \+\d+ unlocks/.test(whyText)
    ? `<span class="hl-unlocks-meta">unlocks <span class="num">+${u}</span> ${u === 1 ? "quest" : "quests"}</span>`
    : "";
  const nightTag = questRequiresNight(q) ? `<span class="night-tag" title="Objectives require nighttime">Night only</span>` : "";
  const conflictTag = cardOpts.conflict ? `<span class="conflict-tag">${esc(cardOpts.conflict)}</span>` : "";
  const armedTag = cardOpts.armed ? `<span class="cond-tag">Armed — in run</span>` : "";
  const skippedTag = cardOpts.skipped ? `<span class="skipped-tag">Skipped</span>` : "";

  const noteHtml = bare
    ? (q.note ? `<div class="hl-note-line"><span class="hl-note-label">Note</span><span class="hl-note-text">${esc(q.note)}</span></div>` : "")
    : isEditing
    ? `<form class="note-editor" data-note-form="${esc(q.key)}">
        <input type="text" name="note" value="${esc(q.note || "")}" maxlength="1000" placeholder="Add a note…" autofocus>
        <button type="submit">Save</button>
        <button type="button" data-note-cancel>Cancel</button>
      </form>`
    : q.note
      ? `<div class="hl-note-line"><span class="hl-note-label">Note</span><span class="hl-note-text">${esc(q.note)}</span><button type="button" class="note-edit-btn" data-note-edit="${esc(q.key)}">Edit</button></div>`
      : `<div class="hl-note-line empty-note"><button type="button" class="note-edit-btn" data-note-edit="${esc(q.key)}">+ Add note</button></div>`;

  return `<article class="hl-row ${isMs || hasLev ? "is-leverage" : ""} ${isMs ? "is-milestone" : ""}${cardOpts.skipped ? " is-skipped-card" : ""}${cardOpts.conflict ? " is-conditional-card" : ""}">
    <div class="hl-top">
      <div class="hl-title-wrap">
        ${q.trader ? renderTraderPortrait(q.trader) : ""}
        <div class="hl-title-text">
          <div class="hl-title-line">
            ${levBadge}
            <span class="hl-name">${esc(displayName)}</span>
            ${timerTag}
            ${msLabel}
            ${nightTag}
            ${conflictTag}
            ${armedTag}
            ${skippedTag}
            ${q.pct != null ? `<span class="hl-pct num">${esc(q.pct)}%</span>` : ""}
            ${unlocksMeta}
            ${wikiUrl ? `<a class="hl-meta" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki</a>` : ""}
          </div>
          ${q.trader ? `<div class="hl-trader-name">${esc(q.trader)}</div>` : ""}
        </div>
      </div>
      ${bare ? "" : renderSegmentedState(q)}
    </div>
    ${whyText ? `<div class="hl-why">${esc(whyText)}</div>` : ""}
    ${cardOpts.stale ? `<div class="hl-stale flag-amber">now the top quest on this map</div>` : ""}
    ${objs.length ? `<ul class="hl-objs">${objs.map((o) => `<li>${esc(o)}</li>`).join("")}</ul>` : ""}
    ${renderQuestBringLine(q)}
    ${prepParts.length ? `<div class="hl-prep">${prepParts.join("")}</div>` : ""}
    ${noteHtml}
  </article>`;
}

function oppDetailHtml(q) {
  const objs = q.objectives || [];
  const keys = q.keys || [];
  const markers = detectMarkers(q);
  const firs = q.fir_items || [];
  const wikiUrl = safeUrl(q.wiki);
  const whyText = q.why ? String(q.why) : (buildUnlockChain(q) || "");
  return `<div class="opp-detail">
        ${whyText ? `<div class="hl-why">${esc(whyText)}</div>` : ""}
        ${renderObjectiveDetailItemsHtml(q, objs)}
        ${renderQuestBringLine(q)}
        ${keys.length || markers.length || firs.length ? `<div class="hl-prep">
          ${keys.length ? `<span class="prep-alert">Key needed: ${keys.map(esc).join(", ")}</span>` : ""}
          ${markers.length ? `<span class="prep-alert">Markers: ${markers.map(esc).join(", ")}</span>` : ""}
          ${firs.length ? `<span class="prep-muted">Found-in-raid: ${firs.map((f) => `${esc(f.name)} ×<span class="num">${Number(f.count) > 0 ? Number(f.count) : 1}</span>`).join(", ")}</span>` : ""}
        </div>` : ""}
        ${q.note ? `<div class="hl-note-line"><span class="hl-note-label">Note</span><span class="hl-note-text">${esc(q.note)}</span></div>` : ""}
        <div class="opp-detail-meta">
          ${q.trader ? `<span>${esc(q.trader)}</span>` : ""}
          ${q.pct != null ? `<span class="num">${esc(q.pct)}%</span>` : ""}
          ${wikiUrl ? `<a href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki</a>` : ""}
        </div>
      </div>`;
}

function renderLevBar(q, compact) {
  const pct = Math.max(4, Math.min(100, Math.round(Number(q.leverage) || 0)));
  const bar = `<span class="lev-bar"><span class="lev-bar-fill" style="width:${pct}%"></span></span>`;
  if (compact) {
    return `<span class="lev-chip" title="Leverage ${esc(fmtLeverage(q))}">${bar}<span class="lev-num num">${esc(fmtLeverage(q))}</span></span>`;
  }
  return `<span class="lev-cell" title="Leverage score"><span class="lev-cell-top"><span class="lev-cell-label">LEV</span><span class="lev-num num">${esc(fmtLeverage(q))}</span></span>${bar}</span>`;
}

function renderBackgroundRow(q) {
  const displayName = questDisplayName(q);
  const kind = blockedKindOf(q) || "hard";
  const isSoft = kind === "soft";
  const reason = blockedReasonText(q);
  const badgeHtml = isSoft
    ? `<span class="blocked-soft-tag">Soft · Needs key</span>`
    : `<span class="flag-alert">Hard-blocked</span>`;
  return `<div class="bg-row ${isSoft ? "is-soft-blocked" : "is-blocked"}">
    <span class="bg-name">${esc(displayName)}</span>
    <span class="bg-reason">${esc(reason)}</span>
    <span class="opp-flags">${badgeHtml}</span>
    ${renderCompactStatePicker(q)}
  </div>`;
}

// ---------- v2.29: Skip / Arm state, prep strip, ride-along band ----------
// Skip and Arm are per-(map, quest) and durable, cloned from the
// v2.25B raid_stack trio they replace: an in-page Map seeded once
// from settings, written back through PATCH /api/settings.
function makePersistedQuestSet(store, settingsKey) {
  return {
    has(mapName, q) {
      const set = store.get(mapName);
      return !!set && set.has(q.key);
    },
    set(mapName, q, on) {
      let set = store.get(mapName);
      if (!set) {
        set = new Set();
        store.set(mapName, set);
      }
      if (on) set.add(q.key);
      else set.delete(q.key);
      if (!set.size) store.delete(mapName);
    },
    async persist() {
      try {
        const obj = {};
        for (const [m, set] of store) obj[m] = [...set];
        const data = await fetchSnapshot("/api/settings", {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ [settingsKey]: obj }),
        });
        if (data && typeof data === "object") {
          settingsData = { ...settingsData, ...data };
        }
      } catch {
        // Best-effort like the other prefs; the in-page state still
        // holds for this session.
      }
    },
  };
}

const raidSkipStore = makePersistedQuestSet(raidSkip, "raid_skip");
const raidArmedStore = makePersistedQuestSet(raidArmed, "raid_armed");

function isSkipped(mapName, q) {
  return raidSkipStore.has(mapName, q);
}

function setSkipped(mapName, q, on) {
  raidSkipStore.set(mapName, q, on);
}

function persistRaidSkip() {
  return raidSkipStore.persist();
}

function isArmed(mapName, q) {
  return raidArmedStore.has(mapName, q);
}

function setArmed(mapName, q, on) {
  raidArmedStore.set(mapName, q, on);
}

function persistRaidArmed() {
  return raidArmedStore.persist();
}

// NEXT-STEP PREP: one line under BRING — the FIR items and keys the
// 1-hop follow-ups of this map's quests will need, from the same
// coming_up derivation Items uses. Strictly 1 hop (distance === 1
// from an active quest that is a direct follow-up of one of this
// map's quests). Renders nothing when there is nothing to prep.
function renderPrepStrip(mapEntry) {
  const nextNames = new Set();
  for (const q of mapEntry?.runnable || []) {
    if (q.next_name) nextNames.add(String(q.next_name));
  }
  if (!nextNames.size) return "";
  const entries = (S?.coming_up || []).filter((e) => e && e.distance === 1 && nextNames.has(String(e.quest || "")));
  const firs = entries.filter((e) => e.kind === "item" && e.fir).slice(0, 3);
  const keys = entries.filter((e) => e.kind === "key").slice(0, 2);
  if (!firs.length && !keys.length) return "";
  const parts = [];
  if (firs.length) {
    parts.push(`Keep while looting: ${firs.map((e) => `<span class="num">${Number(e.count) > 0 ? Number(e.count) : 1}</span>× ${esc(e.name)} (next: ${esc(e.quest)})`).join(" · ")}`);
  }
  if (keys.length) {
    parts.push(keys.map((e) => `Hold ${esc(e.name)}`).join(" · "));
  }
  return `<div class="prep-strip"><span class="prep-strip-label">Prep · 1-hop</span><span class="prep-strip-body">${parts.join(" · ")}</span></div>`;
}

// Any-map ride-alongs: the mapless quests whose objectives progress
// inside any raid. The same set rides on every map's brief.
function globalRideAlongs() {
  return (S?.quests || [])
    .filter((q) => isLiveQuest(q) && !isUnidentifiedQuest(q) && !isBlockedQuest(q) && !isReadyToTurnIn(q) && questClass(q) === "ridealong")
    .sort(compareOpportunistic);
}

function renderRideAlongBand(mapEntry) {
  const rides = globalRideAlongs();
  if (!rides.length) return "";
  const plain = rides.filter((q) => !questConflict(q, mapEntry.map));
  const muted = rides.filter((q) => questConflict(q, mapEntry.map));
  const chip = (q, isMuted) => {
    const isExp = expandedOppKeys.has(q.key);
    const digest = questDigest(q);
    const conflict = isMuted ? questConflict(q, mapEntry.map) : null;
    const bar = hasLeverageScore(q) && q.leverage > 0 ? renderLevBar(q, true) : "";
    return `<div class="ride-chip ${isExp ? "expanded" : ""} ${isMuted ? "is-muted" : ""} ${matchesLens(q) ? "is-milestone" : ""}" data-opp-toggle="${esc(q.key)}" aria-expanded="${isExp ? "true" : "false"}">
      ${renderTraderDot(q.trader)}
      <span class="ride-chip-name">${esc(questDisplayName(q))}</span>
      ${digest ? `<span class="ride-chip-digest">${esc(digest)}</span>` : ""}
      ${conflict ? `<span class="ride-chip-conflict">${esc(conflict)}</span>` : ""}
      ${bar}
    </div>`;
  };
  const expanded = rides.filter((q) => expandedOppKeys.has(q.key));
  return `<div class="panel band ride-band">
    <div class="band-head">
      <span>Any-map ride-alongs (<span class="num">${rides.length}</span>)</span>
      <span class="band-sub">Progress on any raid — not tied to ${esc(mapEntry.map)}</span>
    </div>
    <div class="opp-chips">${plain.map((q) => chip(q, false)).join("")}${muted.map((q) => chip(q, true)).join("")}</div>
    ${expanded.map((q) => `<div class="opp-item expanded">${oppDetailHtml(q)}</div>`).join("")}
  </div>`;
}

// v2.29 (The Sweep): ONE split of a map's runnable quests into the
// run's parts — shared by the Dispatch brief (Headliners + the run
// summary) and the Maps run itself, so the two pages can never
// disagree about what the run is. Membership is a derivation, not
// an assembly: EVERY doable quest is in the run by default and
// leverage only orders and emphasizes.
//
// Doable (from data that exists, nothing invented): live ∧
// identified (computeMaps already excludes unidentified) ∧ not
// mapless (same) ∧ in this map's runnable set (≥1 objective here,
// not blocked — runnable already encodes it) ∧ not a turn-in.
// Named unmapped-seasonal quests ENTER the sweep (before v2.29 the
// split dropped them from every band — the "quests seem missing"
// failure); they can never be Lead (no LEV score).
//
// Partitions of the doable pool:
//   skipped     — owner opted out per (map, quest); never hidden,
//                 just out of pins/BRING until restored.
//   conditional — special-entry quests (questConflict: transit-in,
//                 night-only, kit). Listed and badged, but OUT of
//                 pins and BRING until armed: their doability is
//                 undecided until raid time, and silently carrying
//                 a transit quest's gear would pollute BRING.
//   lead        — top 3 non-passive, non-conditional by
//                 compareLeverage: a headline marker, not a gate.
//   rest        — the remaining non-passives, same leverage order
//                 (ONE comparator for the whole run list, so the
//                 Dispatch Headliners are literally its first 3).
//   ridesFree   — passive quests: in the run, contributing nothing
//                 to BRING by construction.
function questKeyIdSet(quests) {
  const s = new Set();
  for (const q of quests) {
    if (q.key) s.add(String(q.key));
    if (q.id) s.add(String(q.id));
  }
  return s;
}

function sweepSplit(mapEntry) {
  const mapName = mapEntry.map;
  const turnIns = mapEntry.runnable.filter((q) => isTurnInQuest(q));
  const pool = mapEntry.runnable.filter((q) => !isTurnInQuest(q));
  const skipped = pool.filter((q) => isSkipped(mapName, q));
  const livePool = pool.filter((q) => !isSkipped(mapName, q));
  const conditional = livePool.filter((q) => questConflict(q, mapName));
  const conditionalArmed = conditional.filter((q) => isArmed(mapName, q));
  const main = livePool.filter((q) => !questConflict(q, mapName));
  const ridesFree = main.filter((q) => isPassiveQuest(q));
  const nonPassive = main.filter((q) => !isPassiveQuest(q)).sort(compareLeverage);
  const lead = nonPassive.slice(0, 3);
  const rest = nonPassive.slice(3);
  // The run list in its single leverage order: lead, rest, then
  // passives (leverage order among themselves), then armed
  // conditionals (leverage order among themselves).
  const runQuests = [
    ...lead,
    ...rest,
    ...ridesFree.sort(compareLeverage),
    ...[...conditionalArmed].sort(compareLeverage),
  ];
  // BRING's carried buckets also read the any-map ride-alongs (a
  // ride-along that genuinely needs a carried key/kit joins through
  // the same buckets — see buildPackGroups); the obtain section
  // aggregates over the run quests only.
  const rides = globalRideAlongs();
  const bringQuests = [...runQuests, ...rides];
  // Stale-skip guard (data-derived): a skipped quest that is now
  // the map's highest-leverage doable quest gets flagged in the
  // skipped band, so a stale "not tonight" can never silently eat
  // the map's top quest.
  const topOfPool = pool.length ? [...pool].sort(compareLeverage)[0] : null;
  const staleSkipKeys = new Set();
  if (topOfPool && skipped.some((q) => q.key === topOfPool.key)) {
    staleSkipKeys.add(topOfPool.key);
    if (topOfPool.id) staleSkipKeys.add(String(topOfPool.id));
  }
  return {
    mapName,
    turnIns,
    pool,
    skipped,
    conditional,
    conditionalArmed,
    lead,
    rest,
    ridesFree,
    rides,
    runQuests,
    bringQuests,
    leadKeys: questKeyIdSet(lead),
    runKeys: questKeyIdSet(runQuests),
    staleSkipKeys,
  };
}

// v2.29: the run plan for a map — the full sweep minus skips, plus
// armed conditionals — resolved to the quest list and the key/id
// set the Maps pins carry (pin.quest_id matches either). Derived
// from the SAME split Dispatch renders, never a second derivation.
function mapRunPlan(mapName) {
  const entry = computeMaps().find((m) => m.map === mapName) || null;
  if (!entry) {
    return { entry: null, split: null, lead: [], quests: [], keys: new Set(), leadKeys: new Set() };
  }
  const split = sweepSplit(entry);
  return {
    entry,
    split,
    lead: split.lead,
    quests: split.runQuests,
    keys: split.runKeys,
    leadKeys: split.leadKeys,
  };
}

function renderRaidBrief(mapEntry) {
  const split = sweepSplit(mapEntry);
  const hardBlocked = mapEntry.blocked.filter((q) => blockedKindOf(q) !== "soft").sort((a, b) => questDisplayName(a).localeCompare(questDisplayName(b)));
  const softBlocked = mapEntry.blocked.filter((q) => blockedKindOf(q) === "soft").sort((a, b) => questDisplayName(a).localeCompare(questDisplayName(b)));
  const blocked = [...softBlocked, ...hardBlocked];
  const bgTotal = blocked.length;

  const ago = fmtAgo(mapEntry.last_raid_utc);
  const art = MAP_ART[mapEntry.map];
  const bannerStyle = art
    ? `${mapAccentStyle(mapEntry.map)};--map-banner-img:url('${esc(art.src)}')`
    : mapAccentStyle(mapEntry.map);
  const bannerCls = art
    ? `panel stage-head has-art${art.night ? " is-night" : ""}`
    : "panel stage-head stage-head-neutral";
  // v2.29.3: ONE header per map. The run counts ride in the
  // header's stats line (BRING's single home is still Maps — these
  // are the same buildPackGroups counts over the same quest sets,
  // so they cannot disagree), the turn-in line folds into the
  // header, and there is exactly ONE Open run button. The v2.29
  // "Run on Maps" summary strip that duplicated this header (with
  // a second button) is deleted — the owner called the duplication
  // out by name.
  const summaryGroups = buildPackGroups(mapEntry, { quests: split.bringQuests, obtainQuests: split.runQuests });
  const groupCount = (kind) => {
    const g = summaryGroups.find((x) => x.kind === kind);
    return g ? g.entries.length : 0;
  };
  const keyCount = groupCount("keys");
  const bringItemCount = groupCount("items") + groupCount("kit") + groupCount("markers");
  const obtainCount = groupCount("obtain");
  const headHtml = `<div class="${bannerCls}" style="${bannerStyle}">
    <div class="stage-head-content">
      <div class="stage-title">
        <h1>${esc(mapEntry.map)}</h1>
        ${ago ? `<span class="stage-ago">Last raid <span class="num">${esc(ago)}</span></span>` : ""}
      </div>
      <div class="stage-stats">
        <span><span class="num">${mapEntry.runnable.length}</span> ${mapEntry.runnable.length === 1 ? "quest ready" : "quests ready"}</span>
        ${mapEntry.unlock_sum > 0 ? `<span class="muted">unlocks <span class="num">+${mapEntry.unlock_sum}</span> ${mapEntry.unlock_sum === 1 ? "quest" : "quests"}</span>` : ""}
        <span class="muted"><span class="num">${keyCount}</span> ${keyCount === 1 ? "key" : "keys"}</span>
        <span class="muted"><span class="num">${bringItemCount}</span> bring ${bringItemCount === 1 ? "item" : "items"}</span>
        ${obtainCount ? `<span class="muted"><span class="num">${obtainCount}</span> to obtain</span>` : ""}
        ${softBlocked.length ? `<span class="alert"><span class="num">${softBlocked.length}</span> needs key</span>` : ""}
        ${hardBlocked.length ? `<span class="alert"><span class="num">${hardBlocked.length}</span> blocked</span>` : ""}
        ${mapEntry.map === ANYWHERE_MAP ? "" : `<button type="button" class="setup-run-btn" data-setup-run="${esc(mapEntry.map)}" title="Open this map's run in the Maps view — the full sweep, leverage-ordered">Open run →</button>`}
      </div>
      ${split.turnIns.length ? `<div class="turnin-line">+<span class="num">${split.turnIns.length}</span> ready to hand in — trader pass, not this raid</div>` : ""}
    </div>
  </div>`;

  const prepHtml = renderPrepStrip(mapEntry);

  // v2.29.3: ONE list per map (owner's final Dispatch model,
  // Dec 31): the Headliners section and the "Also on this map"
  // section are both gone. Every doable quest for the map — the
  // whole sweep pool: run quests, passives, conditionals (badged
  // in place, armed ones marked), and skipped (muted + tagged in
  // place, never hidden) — renders as a Headliner-style card in
  // ONE leverage order, most important first. No section heading,
  // no top-3 cutoff, no rank treatment, no controls (Skip/Arm
  // stay on Maps; quest state lives in Tasks). Ride-alongs are
  // not repeated here (the band below).
  const allPool = [...split.pool].sort(compareLeverage);
  const listHtml = `<div class="panel band quest-list-band">
    ${allPool.length ? `<div class="hl-list">${allPool.map((q) => {
      const conflict = questConflict(q, split.mapName);
      return renderHighLeverageRow(q, {
        bare: true,
        conflict,
        armed: !!conflict && isArmed(split.mapName, q),
        skipped: isSkipped(split.mapName, q),
        stale: split.staleSkipKeys.has(q.key) || (q.id && split.staleSkipKeys.has(String(q.id))),
      });
    }).join("")}</div>` : `<div class="empty-msg">No doable quests on this map.</div>`}
  </div>`;

  const rideBandHtml = renderRideAlongBand(mapEntry);

  // v2.29.3: the Dispatch skipped band is gone too — skipped
  // quests now render in the one list above (muted + tagged), and
  // the band only duplicated them behind a collapse with the
  // restore controls the one-list model banishes from Dispatch.
  // Restore/reset live on Maps' skipped band, unchanged.

  const bgSummary = [];
  if (softBlocked.length) bgSummary.push(`<span class="num">${softBlocked.length}</span> needs key`);
  if (hardBlocked.length) bgSummary.push(`<span class="num">${hardBlocked.length}</span> hard-blocked`);

  const bgHtml = `<div class="panel band bg-band ${bgOpen ? "open" : ""}">
    <button type="button" class="bg-toggle" id="bg-toggle" aria-expanded="${bgOpen ? "true" : "false"}">
      <span>Blocked${bgTotal ? ` (${bgSummary.join(" · ")})` : ""}</span>
      <span>${bgOpen ? "Hide ▾" : "Show ▸"}</span>
    </button>
    ${bgOpen ? (bgTotal
      ? `<div class="bg-body">
          ${softBlocked.map(renderBackgroundRow).join("")}
          ${hardBlocked.map(renderBackgroundRow).join("")}
        </div>`
      : `<div class="empty-msg">Nothing blocked</div>`) : ""}
  </div>`;

  return `${headHtml}${prepHtml}${listHtml}${rideBandHtml}${bgHtml}${renderUnidentifiedSection("dispatch")}`;
}

function preserveDispatchScroll(fn) {
  const sy = window.scrollY;
  const railEl = $("#dispatch-rail-col");
  const rsy = railEl ? railEl.scrollTop : 0;
  fn();
  if (railEl && railEl.scrollTop !== rsy) railEl.scrollTop = rsy;
  if (window.scrollY !== sy) window.scrollTo(0, sy);
}

function wireDispatchStripEvents(stripEl) {
  if (!stripEl) return;
  stripEl.querySelectorAll("[data-map]").forEach((el) => {
    el.addEventListener("click", () => {
      selectedMap = el.dataset.map;
      dispatchClusterFilter = null;
      editingNoteKey = null;
      openStateKey = null;
      renderDispatch();
    });
  });
}

function wireDispatchToolbarEvents(toolbarEl) {
  if (!toolbarEl) return;
  toolbarEl.querySelectorAll("[data-dispatch-lens]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const next = btn.dataset.dispatchLens;
      if (!next || next === dispatchLens) return;
      dispatchLens = next;
      dispatchClusterFilter = null;
      preserveDispatchScroll(() => renderDispatch());
    });
  });

  const weightsBtn = toolbarEl.querySelector("#weights-toggle");
  if (weightsBtn) {
    weightsBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      weightsOpen = !weightsOpen;
      preserveDispatchScroll(() => renderDispatch());
    });
  }

  toolbarEl.querySelectorAll("#weights-popover [data-rep-trader]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const trader = btn.dataset.repTrader;
      if (e.shiftKey) {
        patchNeedRep(trader, null);
        return;
      }
      const entry = (S?.rep_toggles || []).find((x) => x.trader === trader);
      patchNeedRep(trader, entry ? !entry.need_rep : true);
    });
  });

  toolbarEl.querySelectorAll("#weights-popover [data-rep-reset]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      patchNeedRep(btn.dataset.repReset, null);
    });
  });

  toolbarEl.querySelectorAll("[data-setup-run]").forEach((btn) => {
    btn.addEventListener("click", () => {
      setupRun(btn.dataset.setupRun);
    });
  });
}

function wireDispatchBriefEvents(briefEl) {
  if (!briefEl) return;
  briefEl.querySelectorAll("[data-d-open]").forEach((hit) => {
    const open = (e) => {
      if (e.target.closest("a")) return;
      const key = hit.dataset.dOpen;
      openQuestDetail(key);
    };
    hit.addEventListener("click", open);
    hit.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        open(e);
      }
    });
  });
  wireUnidentifiedEvents(briefEl);
}

function wireDispatchRailEvents(railEl) {
  if (!railEl) return;
  railEl.querySelectorAll("[data-d-cluster]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const cid = btn.dataset.dCluster;
      dispatchLens = "zone";
      dispatchClusterFilter = cid;
      renderDispatch();
      const head = document.querySelector(`[data-d-zone-head="${CSS.escape(cid)}"]`);
      if (head) head.scrollIntoView({ behavior: "auto", block: "start" });
    });
  });

  railEl.querySelectorAll("[data-pack]").forEach((cb) => {
    cb.addEventListener("change", () => {
      const id = cb.dataset.pack;
      if (cb.checked) packedItems.add(id);
      else packedItems.delete(id);
      cb.closest(".d-pack-row")?.classList.toggle("checked", cb.checked);
    });
  });

  railEl.querySelectorAll("[data-pack-more]").forEach((btn) => {
    btn.addEventListener("click", () => {
      expandedPackKinds.add(btn.dataset.packMore);
      preserveDispatchScroll(() => renderDispatch());
    });
  });

  const bgBtn = railEl.querySelector("#bg-toggle");
  if (bgBtn) {
    bgBtn.addEventListener("click", () => {
      bgOpen = !bgOpen;
      preserveDispatchScroll(() => renderDispatch());
    });
  }

  wireUnidentifiedEvents(railEl);
}

function wireDispatchEvents() {
  wireDispatchStripEvents($("#dispatch-map-strip"));
  wireDispatchToolbarEvents($("#dispatch-toolbar"));
  wireDispatchBriefEvents($("#raid-brief"));
  wireDispatchRailEvents($("#dispatch-rail-col"));
}

// ---------- Tasks view (v2.20A: dense trader/state ledger) ----------
// One job: the full quest ledger. No leverage cards (that is Dispatch's
// job) — one line per quest, click to expand. State language is the
// SAME pill model Dispatch uses (Ready / Almost / Blocked / Turn-in,
// plus Done); the old Set-state dropdown + Done checkbox are gone.
const LEDGER_STATES = [
  ["turnin", "Turn in"],
  ["ready", "Ready"],
  ["almost", "Almost"],
  ["active", "Active"],
  ["blocked", "Blocked"],
  ["failed", "Failed"],
  ["locked", "Locked"],
  ["done", "Done"],
];
const LEDGER_STATE_LABELS = Object.fromEntries(LEDGER_STATES);

function questLedgerState(q) {
  if (!q) return "locked";
  if (q.state === "completed") return "done";
  if (isReadyToTurnIn(q)) return "turnin";
  if (q.tstate === "ready") return "ready";
  if (q.tstate === "almost") return "almost";
  if (isBlockedQuest(q) || q.tstate === "blocked") return "blocked";
  if (q.state === "failed") return "failed";
  if (q.state === "active") return "active";
  return "locked";
}

function renderLedgerStatePill(q) {
  const st = questLedgerState(q);
  return `<span class="ledger-state is-${st}">${esc(LEDGER_STATE_LABELS[st] || st)}</span>`;
}

function renderTaskLedgerRow(q) {
  const wikiUrl = safeUrl(q.wiki);
  const displayName = questDisplayName(q);
  const isExp = tasksExpanded.has(q.key);
  const u = unlockWeight(q);
  const keys = q.keys || [];
  const firs = q.fir_items || [];
  const tagParts = [];
  if (q.time_gated === true) tagParts.push(`<span class="timer-tag">starts a timer</span>`);
  if (isPassiveQuest(q) && q.state !== "completed") tagParts.push(`<span class="passive-tag">Passive</span>`);
  if (keys.length) tagParts.push(`<span class="ledger-tag is-key" title="Key needed">${keys.length === 1 ? "Key" : `<span class="num">${keys.length}</span> keys`}</span>`);
  if (firs.length) tagParts.push(`<span class="ledger-tag is-fir" title="Found-in-raid items needed">FiR <span class="num">${firs.length}</span></span>`);
  const mapText = questMapNames(q).join(", ");
  const pct = q.pct == null ? null : q.pct;

  let detailHtml = "";
  if (isExp) {
    const objs = q.objectives || [];
    const disabled = pendingKeys.has(q.key) ? "disabled" : "";
    const doneBtn = q.state === "completed"
      ? `<button type="button" class="tb-btn" data-act="reopen" data-key="${esc(q.key)}" ${disabled}>Reopen</button>`
      : `<button type="button" class="tb-btn" data-act="done" data-key="${esc(q.key)}" ${disabled}>Mark done</button>`;
    const stepper = pct != null && q.state !== "completed"
      ? `<span class="stepper"><button type="button" data-act="d10" data-key="${esc(q.key)}">−10</button><button type="button" data-act="d1" data-key="${esc(q.key)}">−1</button><span class="pct num">${esc(pct)}%</span><button type="button" data-act="p1" data-key="${esc(q.key)}">+1</button><button type="button" data-act="p10" data-key="${esc(q.key)}">+10</button></span>`
      : "";
    detailHtml = `<div class="ledger-detail">
      ${q.why ? `<div class="task-why">${esc(q.why)}</div>` : ""}
      ${renderObjectiveDetailItemsHtml(q, objs)}
      ${q.state !== "completed" ? renderQuestBringLine(q) : ""}
      ${q.note ? `<div class="task-note">${esc(q.note)}</div>` : ""}
      <div class="ledger-detail-controls">
        ${q.state !== "completed" ? renderSegmentedState(q) : ""}
        ${stepper}
        ${doneBtn}
      </div>
    </div>`;
  }

  return `<div class="ledger-row${isExp ? " is-open" : ""}${q.state === "completed" ? " is-done" : ""}" data-ledger-row="${esc(q.key)}">
    <div class="ledger-main" data-ledger-toggle="${esc(q.key)}" role="button" tabindex="0" aria-expanded="${isExp ? "true" : "false"}">
      ${renderLedgerStatePill(q)}
      <span class="ledger-name">${esc(displayName)}${tagParts.length ? ` <span class="ledger-tags">${tagParts.join("")}</span>` : ""}</span>
      <span class="ledger-trader">${q.trader ? renderTraderBadge(q.trader) : ""}</span>
      <span class="ledger-map faint">${esc(mapText)}</span>
      <span class="ledger-lev num" title="Leverage">${q.state !== "completed" ? esc(fmtLeverage(q)) : "—"}</span>
      <span class="ledger-unlocks num">${u > 0 ? `+${u}` : ""}</span>
      <span class="ledger-wiki">${wikiUrl ? `<a href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer" data-ledger-link>Wiki ↗</a>` : ""}</span>
    </div>
    ${detailHtml}
  </div>`;
}

function ledgerFilteredQuests() {
  const all = (S.quests || []).filter((q) => !isUnidentifiedQuest(q));
  const text = tasksTextFilter.trim().toLowerCase();
  return all.filter((q) => {
    const st = questLedgerState(q);
    if (tasksStateFilter === "open" && st === "done") return false;
    if (tasksStateFilter !== "all" && tasksStateFilter !== "open" && st !== tasksStateFilter) return false;
    if (tasksTraderFilter !== "all" && (q.trader || "") !== tasksTraderFilter) return false;
    if (tasksMapFilter !== "all" && !questMapNames(q).includes(tasksMapFilter)) return false;
    if (text && !questDisplayName(q).toLowerCase().includes(text)) return false;
    return true;
  });
}

function renderTasksFilters() {
  const el = $("#tasks-filters");
  if (!el) return;
  const all = (S.quests || []).filter((q) => !isUnidentifiedQuest(q));
  const traderCounts = new Map();
  const stateCounts = new Map();
  const mapSet = new Set();
  for (const q of all) {
    if (q.trader) traderCounts.set(q.trader, (traderCounts.get(q.trader) || 0) + 1);
    const st = questLedgerState(q);
    stateCounts.set(st, (stateCounts.get(st) || 0) + 1);
    for (const m of questMapNames(q)) mapSet.add(m);
  }
  const openCount = all.length - (stateCounts.get("done") || 0);
  const traderPills = [`<button type="button" class="ledger-pill${tasksTraderFilter === "all" ? " on" : ""}" data-tasks-trader="all">All <span class="num">${all.length}</span></button>`]
    .concat([...traderCounts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([t, n]) =>
      `<button type="button" class="ledger-pill${tasksTraderFilter === t ? " on" : ""}" data-tasks-trader="${esc(t)}">${esc(t)} <span class="num">${n}</span></button>`))
    .join("");
  const stateDefs = [["open", "Open", openCount], ["all", "All", all.length]]
    .concat(LEDGER_STATES.map(([id, label]) => [id, label, stateCounts.get(id) || 0]));
  const statePills = stateDefs
    .filter(([id, , n]) => id === "open" || id === "all" || n > 0 || tasksStateFilter === id)
    .map(([id, label, n]) =>
      `<button type="button" class="ledger-pill${tasksStateFilter === id ? " on" : ""}" data-tasks-state="${id}">${esc(label)} <span class="num">${n}</span></button>`)
    .join("");
  const mapOptions = [`<option value="all"${tasksMapFilter === "all" ? " selected" : ""}>All maps</option>`]
    .concat([...mapSet].sort((a, b) => a.localeCompare(b)).map((m) =>
      `<option value="${esc(m)}"${tasksMapFilter === m ? " selected" : ""}>${esc(m)}</option>`))
    .join("");
  el.innerHTML = `
    <div class="ledger-filter-row"><span class="ledger-filter-label">Trader</span><div class="ledger-pills">${traderPills}</div></div>
    <div class="ledger-filter-row"><span class="ledger-filter-label">State</span><div class="ledger-pills">${statePills}</div>
      <select id="tasks-map-filter" class="ledger-map-select" aria-label="Filter by map">${mapOptions}</select>
      <input id="tasks-text-filter" class="ledger-text-input" type="search" autocomplete="off" spellcheck="false" placeholder="Filter quests by name…" value="${esc(tasksTextFilter)}">
    </div>`;
  el.querySelectorAll("[data-tasks-trader]").forEach((btn) => {
    btn.addEventListener("click", () => {
      tasksTraderFilter = btn.dataset.tasksTrader;
      renderTasks();
    });
  });
  el.querySelectorAll("[data-tasks-state]").forEach((btn) => {
    btn.addEventListener("click", () => {
      tasksStateFilter = btn.dataset.tasksState;
      renderTasks();
    });
  });
  const mapSel = el.querySelector("#tasks-map-filter");
  if (mapSel) {
    mapSel.addEventListener("change", () => {
      tasksMapFilter = mapSel.value;
      renderTasks();
    });
  }
  const textInp = el.querySelector("#tasks-text-filter");
  if (textInp) {
    textInp.addEventListener("input", () => {
      tasksTextFilter = textInp.value;
      renderTaskLedger();
    });
  }
}

function renderTaskLedger() {
  const listEl = $("#task-list");
  if (!listEl) return;
  const rows = ledgerFilteredQuests()
    .sort((a, b) => compareLeverage(a, b) || (a.trader || "").localeCompare(b.trader || "") || questDisplayName(a).localeCompare(questDisplayName(b)));
  const head = `<div class="ledger-head" aria-hidden="true">
    <span>State</span><span>Quest</span><span>Trader</span><span>Map</span><span class="num-col">LEV</span><span class="num-col">Unlocks</span><span></span>
  </div>`;
  listEl.innerHTML = head + (rows.length
    ? rows.map(renderTaskLedgerRow).join("")
    : `<div class="empty-msg">No quests match the current filters.</div>`);

  listEl.querySelectorAll("[data-ledger-toggle]").forEach((rowEl) => {
    rowEl.addEventListener("click", (e) => {
      if (e.target.closest("a, button, input, select, .tstate")) return;
      const key = rowEl.dataset.ledgerToggle;
      if (tasksExpanded.has(key)) tasksExpanded.delete(key);
      else tasksExpanded.add(key);
      renderTaskLedger();
    });
    rowEl.addEventListener("keydown", (e) => {
      if (e.key !== "Enter" && e.key !== " ") return;
      if (e.target !== rowEl) return;
      e.preventDefault();
      rowEl.click();
    });
  });
  listEl.querySelectorAll("[data-ts]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      setQuestTstate(btn.dataset.key, btn.dataset.ts);
    });
  });
  listEl.querySelectorAll("[data-act]").forEach((el) => {
    const act = el.dataset.act;
    const key = el.dataset.key;
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      if (act === "done") patchManual(key, { done: true });
      else if (act === "reopen") patchManual(key, { done: false });
      else patchManual(key, { delta: { d10: -10, d1: -1, p1: 1, p10: 10 }[act] });
    });
  });
}

function renderTasks() {
  const allQs = S.quests || [];
  const qs = allQs.filter((q) => !isUnidentifiedQuest(q));
  const activeQs = qs.filter((q) => q.state !== "completed");
  const completedQs = qs.filter((q) => q.state === "completed");
  const unids = allQs.filter(isUnidentifiedQuest);
  const metaEl = $("#tasks-meta");
  if (metaEl) {
    const unidSuffix = unids.length ? ` · <span class="num">${unids.length}</span> unidentified` : "";
    metaEl.innerHTML = `<span class="num">${activeQs.length}</span> active · <span class="num">${completedQs.length}</span> completed${unidSuffix}`;
  }

  // Mirror the naming flow's auto-open: a fresh capture proposal opens
  // the triage section on its own (once per session).
  if (unids.length && !unidHasAutoOpened && unids.some((q) => q && q.proposal)) {
    unidOpen = true;
    unidHasAutoOpened = true;
  }

  // Triage banner: pinned whenever unidentified seasonal quests exist,
  // naming flow inline below it; hides cleanly at zero.
  const triageEl = $("#tasks-triage");
  if (triageEl) {
    triageEl.innerHTML = unids.length
      ? `<button type="button" class="triage-banner" id="tasks-triage-btn" aria-expanded="${unidOpen ? "true" : "false"}">
          <span class="triage-banner-text"><span class="num">${unids.length}</span> unidentified Season 2 ${unids.length === 1 ? "quest" : "quests"} — click to name</span>
          <span aria-hidden="true">${unidOpen ? "▾" : "▸"}</span>
        </button>`
      : "";
    const triageBtn = $("#tasks-triage-btn");
    if (triageBtn) {
      triageBtn.addEventListener("click", () => {
        unidOpen = !unidOpen;
        renderTasks();
      });
    }
  }
  const unidWrap = $("#tasks-unidentified");
  if (unidWrap) {
    unidWrap.innerHTML = unids.length && unidOpen ? renderUnidentifiedSection("tasks") : "";
    if (unidWrap.innerHTML) wireUnidentifiedEvents(unidWrap);
  }

  renderTasksFilters();
  renderTaskLedger();

  const dailyWrap = $("#tasks-dailies");
  if (dailyWrap) {
    dailyWrap.innerHTML = renderDailiesSection();
    const dailyBtn = $("#dailies-toggle");
    if (dailyBtn) {
      dailyBtn.addEventListener("click", () => {
        dailiesOpen = !dailiesOpen;
        renderTasks();
      });
    }
  }
}

// ---------- Session view ----------
function buildCaptureStatusHtml() {
  const cap = currentCapture();
  const stateLabel = cap.enabled ? "on" : "off";
  const standingsText = fmtCaptureTime(cap.last_standings_utc);
  const wallet = cap.wallet;
  const rubText = wallet && wallet.rub != null ? `₽${fmtCurrencyInt(wallet.rub)}` : "—";
  const hasWalletValues = !!(wallet && (wallet.rub != null || wallet.eur != null || wallet.usd != null));
  const hasWalletTs = !!(wallet && isValidTimestamp(wallet.captured_utc));
  const walletTimeText = fmtWalletTime(wallet?.captured_utc);
  const walletTimeHtml = (hasWalletValues || hasWalletTs)
    ? ` <span class="muted">(${hasWalletTs ? "captured " : ""}${esc(walletTimeText)})</span>`
    : "";

  const walletTipParts = [];
  if (wallet) {
    if (wallet.rub != null) walletTipParts.push(`₽${fmtCurrencyInt(wallet.rub)}`);
    if (wallet.eur != null) walletTipParts.push(`€${fmtCurrencyInt(wallet.eur)}`);
    if (wallet.usd != null) walletTipParts.push(`$${fmtCurrencyInt(wallet.usd)}`);
    if (hasWalletTs) {
      const walletAgo = fmtAgo(wallet.captured_utc);
      walletTipParts.push(`captured ${fmtTs(wallet.captured_utc)}${walletAgo ? ` (${walletAgo})` : ""}`);
    } else if (hasWalletValues) {
      walletTipParts.push("capture time unknown");
    }
  }
  const walletTip = walletTipParts.length ? walletTipParts.join(" · ") : "No wallet capture yet";

  const capturedUtc = hasWalletTs ? wallet.captured_utc : (isValidTimestamp(cap.last_read_utc) ? cap.last_read_utc : null);
  const captureTimeHtml = hasWalletTs
    ? ""
    : (capturedUtc
        ? ` · captured <span class="num">${esc(fmtWalletTime(capturedUtc))}</span>`
        : ` · <span class="faint">not captured yet</span>`);

  const windowStateText = cap.eft_foreground
    ? "window foreground"
    : (cap.eft_window_found ? "window found (background)" : "window not found");
  const windowStateCls = cap.eft_foreground
    ? ""
    : (cap.eft_window_found ? "faint" : "health-warn");
  const raidStateHtml = cap.raid_suspended
    ? ` · <span class="health-warn">suspended (raid active)</span>`
    : "";

  const metaTipParts = [];
  if (cap.last_screen) metaTipParts.push(`Last screen: ${cap.last_screen}`);
  if (cap.last_read_utc) metaTipParts.push(`Read: ${fmtTs(cap.last_read_utc)}`);
  if (hasWalletTs) {
    metaTipParts.push(`Wallet: ${fmtTs(wallet.captured_utc)}`);
  } else if (hasWalletValues) {
    metaTipParts.push("Wallet: time unknown");
  }
  if (cap.last_standings_utc) metaTipParts.push(`Standings: ${fmtTs(cap.last_standings_utc)}`);
  if (cap.ocr_backend) metaTipParts.push(`OCR: ${cap.ocr_backend}`);
  if (cap.enabled) {
    metaTipParts.push(cap.eft_foreground ? "EFT foreground" : (cap.eft_window_found ? "EFT in background" : "EFT window not found"));
    if (cap.raid_suspended) metaTipParts.push("Suspended: raid active");
  }
  const readoutTip = metaTipParts.join(" · ");

  const toggleLabel = capturePending ? "Saving…" : (cap.enabled ? "Capture on" : "Capture off");
  const toggleTitle = cap.enabled
    ? "Disable automatic foreground screen capture"
    : "Enable automatic foreground screen capture (OFF by default)";

  const errHtml = cap.last_error
    ? `<div class="health-line health-bad">Capture error: ${esc(cap.last_error)}</div>`
    : "";
  const noteHtml = cap.last_note
    ? `<div class="health-line health-ok">Last capture note: ${esc(cap.last_note)}</div>`
    : "";
  const windowHtml = cap.enabled
    ? ` · <span class="${windowStateCls}">${esc(windowStateText)}</span>${raidStateHtml}`
    : "";

  return `<div class="capture-row">
    <button type="button" id="capture-toggle" class="capture-toggle${cap.enabled ? " on" : ""}" aria-pressed="${cap.enabled ? "true" : "false"}" title="${esc(toggleTitle)}" ${capturePending ? "disabled" : ""}>
      <span class="capture-toggle-dot" aria-hidden="true"></span>
      <span>${esc(toggleLabel)}</span>
    </button>
    <span class="capture-status" title="${esc(readoutTip)}">Capture ${esc(stateLabel)}${windowHtml}${captureTimeHtml} · <span class="capture-wallet" title="${esc(walletTip)}">wallet <span class="num">${esc(rubText)}</span>${walletTimeHtml}</span> · standings <span class="num">${esc(standingsText)}</span></span>
  </div>${errHtml}${noteHtml}`;
}

function wireCaptureEvents() {
  const btn = $("#capture-toggle");
  if (btn) {
    btn.addEventListener("click", () => {
      toggleCapture();
    });
  }
}

// v2.20A: the capture status area lives in Settings → Capture & Logs.
// Update it in place — a full Settings re-render on every poll tick
// would clobber the logs-path input while the user types.
function renderCaptureSection() {
  const el = $("#capture-status-area");
  if (el) {
    el.innerHTML = buildCaptureStatusHtml();
    wireCaptureEvents();
  }
}

function localDayKey(d) {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

function fmtLocalDayHeading(d, key, todayKey, yesterdayKey) {
  if (!d) return "Unknown date";
  if (key === todayKey) {
    const md = d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
    return `Today · ${md}`;
  }
  if (key === yesterdayKey) {
    const md = d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
    return `Yesterday · ${md}`;
  }
  return d.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
}

function fmtLocalHHMM(iso) {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "—";
  // Same 12h local style as fmtLocalDateTime/fmtTs (v2.20A: no 24h mix).
  return d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
}

function computeActivitySummary(activity) {
  const s = S?.activity_summary;
  if (s && typeof s === "object") {
    return {
      raids: Number(s.raids) || 0,
      quests_completed: Number(s.quests_completed) || 0,
      dailies_done: Number(s.dailies_done) || 0,
      level_ups: Number(s.level_ups) || 0,
    };
  }
  let raids = Array.isArray(S?.raids) ? S.raids.length : 0;
  let questsCompleted = 0;
  let dailiesDone = 0;
  let levelUps = 0;
  for (const ev of activity) {
    if (ev?.type === "quest.finished") questsCompleted += 1;
    else if (ev?.type === "daily.finished") dailiesDone += 1;
    else if (ev?.type === "level.up") levelUps += 1;
  }
  if (!raids && activity.length) {
    raids = activity.filter((ev) => ev?.type === "raid.ended").length;
  }
  return {
    raids,
    quests_completed: questsCompleted,
    dailies_done: dailiesDone,
    level_ups: levelUps,
  };
}

function describeActivityEvent(ev) {
  const type = String(ev?.type || "");
  const trader = ev?.trader ? String(ev.trader) : "";
  const mapName = ev?.map ? String(ev.map) : "Unknown";
  const questName = ev?.unidentified
    ? "Unidentified seasonal task"
    : (ev?.quest ? String(ev.quest) : "Unknown quest");
  const unidBadge = ev?.unidentified
    ? `<span class="unmapped-tag">Unidentified</span>`
    : "";

  switch (type) {
    case "raid.started":
      return {
        cls: "is-raid",
        pill: "Raid",
        body: `<span class="activity-verb">Raid started</span><span class="activity-meta">·</span><span class="activity-subject">${esc(mapName)}</span>`,
      };
    case "raid.ended": {
      const hasDur = ev?.duration_s != null && Number.isFinite(Number(ev.duration_s)) && Number(ev.duration_s) >= 0;
      const durPart = hasDur
        ? `<span class="activity-meta">· <span class="num">${esc(fmtDur(ev.duration_s))}</span></span>`
        : "";
      return {
        cls: "is-raid",
        pill: "Raid",
        body: `<span class="activity-verb">Raid ended</span><span class="activity-meta">·</span><span class="activity-subject">${esc(mapName)}</span>${durPart}`,
      };
    }
    case "quest.started":
      return {
        cls: "is-accepted",
        pill: "Accepted",
        body: `<span class="activity-verb">Quest accepted</span><span class="activity-meta">·</span><span class="activity-subject">${esc(questName)}</span>${trader ? `<span class="activity-meta">(${esc(trader)})</span>` : ""}${unidBadge}`,
      };
    case "quest.finished":
      return {
        cls: "is-completed",
        pill: "Completed",
        body: `<span class="activity-verb">Quest completed</span><span class="activity-meta">·</span><span class="activity-subject">${esc(questName)}</span>${trader ? `<span class="activity-meta">(${esc(trader)})</span>` : ""}${unidBadge}`,
      };
    case "quest.failed":
      return {
        cls: "is-failed",
        pill: "Failed",
        body: `<span class="activity-verb">Quest failed</span><span class="activity-meta">·</span><span class="activity-subject">${esc(questName)}</span>${trader ? `<span class="activity-meta">(${esc(trader)})</span>` : ""}${unidBadge}`,
      };
    case "daily.finished":
      return {
        cls: "is-daily",
        pill: "Daily",
        body: `<span class="activity-verb">Daily objective completed</span>${trader ? `<span class="activity-meta">·</span><span class="activity-subject">${esc(trader)}</span>` : ""}`,
      };
    case "level.up": {
      const lv = ev?.level != null ? ev.level : "?";
      const prevPart = ev?.prev_level != null
        ? `<span class="activity-meta">(from Lv. <span class="num">${esc(ev.prev_level)}</span>)</span>`
        : "";
      return {
        cls: "is-level",
        pill: "Level",
        body: `<span class="activity-verb">Reached level <span class="num">${esc(lv)}</span></span>${prevPart}`,
      };
    }
    default:
      return {
        cls: "is-raid",
        pill: "Event",
        body: `<span class="activity-subject">${esc(type || "Event")}</span>`,
      };
  }
}

function renderActivityFeed(activity) {
  if (!Array.isArray(activity) || !activity.length) {
    return `<div class="panel session-section">
      <div class="activity-section-head">
        <h2>What the logs added</h2>
      </div>
      <div class="empty-msg" style="padding:2px 0">No raid, quest, daily, or level events found in these logs yet.</div>
    </div>`;
  }

  const now = new Date();
  const todayKey = localDayKey(now);
  const yday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  const yesterdayKey = localDayKey(yday);

  const groups = new Map();
  for (const ev of activity) {
    const rawTs = ev?.ts_utc || "";
    const parsed = rawTs ? new Date(rawTs) : null;
    const valid = parsed && !Number.isNaN(parsed.getTime());
    const key = valid ? localDayKey(parsed) : "unknown";
    if (!groups.has(key)) {
      groups.set(key, {
        key,
        label: fmtLocalDayHeading(valid ? parsed : null, key, todayKey, yesterdayKey),
        events: [],
      });
    }
    groups.get(key).events.push(ev);
  }

  const sortedGroups = [...groups.values()].sort((a, b) => {
    if (a.key === "unknown") return 1;
    if (b.key === "unknown") return -1;
    return b.key.localeCompare(a.key);
  });

  const groupsHtml = sortedGroups.map((g) => {
    const isOpen = activityDayExpanded.has(g.key)
      ? activityDayExpanded.get(g.key)
      : g.key === todayKey;
    const limit = activityDayVisibleCount.get(g.key) || ACTIVITY_PAGE_SIZE;
    const visibleEvents = isOpen ? g.events.slice(0, limit) : [];
    const remaining = isOpen ? Math.max(0, g.events.length - visibleEvents.length) : 0;

    const rowsHtml = isOpen
      ? visibleEvents.map((ev) => {
          const desc = describeActivityEvent(ev);
          const timeStr = fmtLocalHHMM(ev?.ts_utc);
          const timeTitle = ev?.ts_utc ? fmtTs(ev.ts_utc) : "";
          return `<div class="activity-row ${desc.cls}">
            <span class="activity-time num"${timeTitle ? ` title="${esc(timeTitle)}"` : ""}>${esc(timeStr)}</span>
            <span class="activity-pill"><span class="activity-dot" aria-hidden="true"></span>${esc(desc.pill)}</span>
            <span class="activity-desc">${desc.body}</span>
          </div>`;
        }).join("")
      : "";

    const showMoreHtml = remaining > 0
      ? `<div class="activity-day-more">
          <button type="button" class="activity-more-btn" data-activity-day-more="${esc(g.key)}">Show more (${esc(remaining)} remaining)</button>
        </div>`
      : "";

    return `<div class="activity-day-group${isOpen ? " is-open" : ""}">
      <button type="button" class="activity-day-head" data-activity-day-toggle="${esc(g.key)}" aria-expanded="${isOpen ? "true" : "false"}">
        <span class="activity-day-title">
          <span class="activity-day-chev" aria-hidden="true">${isOpen ? "▾" : "▸"}</span>
          <span>${esc(g.label)}</span>
        </span>
        <span class="activity-day-count">${esc(plural(g.events.length, "event"))}</span>
      </button>
      ${isOpen ? `<div class="activity-feed-list">${rowsHtml}</div>${showMoreHtml}` : ""}
    </div>`;
  }).join("");

  return `<div class="panel session-section">
    <div class="activity-section-head">
      <h2>What the logs added</h2>
      <span class="activity-section-sub">${esc(plural(activity.length, "event"))}</span>
    </div>
    ${groupsHtml}
  </div>`;
}

function wireActivityFeedEvents(container) {
  if (!container) return;
  const now = new Date();
  const todayKey = localDayKey(now);
  container.querySelectorAll("[data-activity-day-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.dataset.activityDayToggle;
      if (!key) return;
      const cur = activityDayExpanded.has(key) ? activityDayExpanded.get(key) : key === todayKey;
      activityDayExpanded.set(key, !cur);
      renderSession();
    });
  });
  container.querySelectorAll("[data-activity-day-more]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.dataset.activityDayMore;
      if (!key) return;
      const cur = activityDayVisibleCount.get(key) || ACTIVITY_PAGE_SIZE;
      activityDayVisibleCount.set(key, cur + ACTIVITY_PAGE_SIZE);
      renderSession();
    });
  });
}

// ---------- Parser diagnostics (v2.20A: lives in Settings) ----------
// Moved out of Session: last event, raids parsed, unidentified count,
// expandable parse-error details. The navbar health chip lands here.
function buildDiagnosticsHtml() {
  const h = S.health || {};
  const unidCount = Array.isArray(h.unknown_template_ids)
    ? h.unknown_template_ids.length
    : unidentifiedQuests().length;
  const parseErrors = Number(h.parse_errors || 0);
  const raidsParsed = h.raids_parsed != null ? Number(h.raids_parsed) : (S.raids || []).length;
  const parseErrorDetails = Array.isArray(h.parse_error_details) ? h.parse_error_details : [];
  let parseErrorDetailsHtml = "";
  if (parseErrorDetails.length > 0) {
    const rows = parseErrorDetails.map((d) => {
      const loc = Number(d.line) > 0
        ? `${d.log_file}:L${d.line}`
        : `${d.log_file}@${d.offset}`;
      const tmpl = d.template ? ` — “${esc(d.template)}”` : "";
      const ver = d.client_version ? ` <span class="faint">v${esc(d.client_version)}</span>` : "";
      return `<div class="health-detail-row"><span class="health-detail-tag">${esc(d.kind)}</span> <code>${esc(d.reason)}</code>${tmpl} <span class="num">×${esc(d.count)}</span><div class="health-detail-loc">${esc(loc)}${ver}</div></div>`;
    }).join("");
    parseErrorDetailsHtml = `<div class="health-collapse">
      <button type="button" class="health-collapse-toggle is-bad" id="health-errors-toggle" aria-expanded="${healthErrorsOpen ? "true" : "false"}">
        <span class="health-collapse-left">
          <span class="task-group-chev" aria-hidden="true">${healthErrorsOpen ? "▾" : "▸"}</span>
          <span>Parse error details (<span class="num">${parseErrorDetails.length}</span>)</span>
        </span>
        <span class="task-group-chev">${healthErrorsOpen ? "Hide" : "Show"}</span>
      </button>
      ${healthErrorsOpen ? `<div class="health-collapse-body">${rows}</div>` : ""}
    </div>`;
  } else if (parseErrors > 0) {
    parseErrorDetailsHtml = `<div class="health-line faint">Recorded before parse-error detail tracking was enabled; new errors will appear here.</div>`;
  }

  const unrecognizedLines = Number(h.unrecognized_lines || 0);
  const unrecognizedDetails = Array.isArray(h.unrecognized_line_details) ? h.unrecognized_line_details : [];
  let unrecognizedHtml = "";
  if (unrecognizedLines > 0 || unrecognizedDetails.length > 0) {
    const infoRows = unrecognizedDetails.map((d) => {
      const loc = Number(d.line) > 0
        ? `${d.log_file}:L${d.line}`
        : `${d.log_file}@${d.offset}`;
      const tmpl = d.template ? ` — “${esc(d.template)}”` : "";
      return `<div class="health-info-row"><code>${esc(d.reason || "unrecognized_network_line")}</code>${tmpl} <span class="num">×${esc(d.count)}</span><div class="health-detail-loc">${esc(loc)}</div></div>`;
    }).join("") || `<div class="health-info-row"><span class="num">${esc(unrecognizedLines)}</span> informational unrecognized network ${unrecognizedLines === 1 ? "line" : "lines"}.</div>`;
    unrecognizedHtml = `<div class="health-collapse">
      <button type="button" class="health-collapse-toggle" id="health-unrec-toggle" aria-expanded="${healthUnrecognizedOpen ? "true" : "false"}">
        <span class="health-collapse-left">
          <span class="task-group-chev" aria-hidden="true">${healthUnrecognizedOpen ? "▾" : "▸"}</span>
          <span>Unrecognized network lines (<span class="num">${esc(unrecognizedLines)}</span>) · informational</span>
        </span>
        <span class="task-group-chev">${healthUnrecognizedOpen ? "Hide" : "Show"}</span>
      </button>
      ${healthUnrecognizedOpen ? `<div class="health-collapse-body">${infoRows}</div>` : ""}
    </div>`;
  }

  return `<div id="parser-health-panel">
    ${h.last_event_utc ? `<div class="health-line">Last event: <b class="num">${esc(fmtLocalDateTime(h.last_event_utc))}</b></div>` : `<div class="health-line">Last event: <b class="num">—</b></div>`}
    <div class="health-line">Raids parsed: <b class="num">${esc(raidsParsed)}</b></div>
    <div class="health-line ${unidCount > 0 ? "health-warn" : ""}">Unidentified quests: <b class="num">${unidCount}</b></div>
    ${parseErrors > 0 ? `<div class="health-line health-bad">Parse errors: <b class="num">${esc(parseErrors)}</b></div>` : `<div class="health-line health-ok">Parser healthy</div>`}
    ${parseErrorDetailsHtml}
    ${unrecognizedHtml}
  </div>`;
}

function wireDiagnosticsEvents(root) {
  if (!root) return;
  const healthErrBtn = root.querySelector("#health-errors-toggle");
  if (healthErrBtn) {
    healthErrBtn.addEventListener("click", () => {
      healthErrorsOpen = !healthErrorsOpen;
      renderSettings();
    });
  }
  const healthUnrecBtn = root.querySelector("#health-unrec-toggle");
  if (healthUnrecBtn) {
    healthUnrecBtn.addEventListener("click", () => {
      healthUnrecognizedOpen = !healthUnrecognizedOpen;
      renderSettings();
    });
  }
}

// ---------- Session view (v2.20A: raid-centric timeline) ----------
// One row per raid; quest completions/acceptances logged in the
// post-raid stash window nest under their raid. Diagnostics and
// configuration live in Settings now — this page is raid history only.
const POST_RAID_WINDOW_MS = 30 * 60 * 1000;

function buildRaidTimeline(activity) {
  const events = (Array.isArray(activity) ? activity : [])
    .filter((ev) => ev && ev.ts_utc && !Number.isNaN(Date.parse(ev.ts_utc)))
    .slice()
    .sort((a, b) => Date.parse(a.ts_utc) - Date.parse(b.ts_utc));
  // v2.31: plan-vs-outcome records ride on the snapshot's raid
  // records; the timeline's raids are rebuilt from activity, so the
  // two are joined on (map, start instant) — both derive from the
  // same raid.started events, so the join is exact. A timeline raid
  // with no matching plan (predates the feature, or its start
  // scrolled out of the snapshot's raid window) renders as before:
  // outcome only, no fabricated plan.
  const planByRaid = new Map();
  for (const r of Array.isArray(S?.raids) ? S.raids : []) {
    if (r && r.plan && r.start_utc) {
      planByRaid.set(`${r.map}|${Date.parse(r.start_utc)}`, r.plan);
    }
  }
  const raids = [];
  const loose = [];
  let cur = null;
  const flushLoose = (ev) => loose.push(ev);
  for (const ev of events) {
    const ts = Date.parse(ev.ts_utc);
    if (ev.type === "raid.started") {
      cur = { startTs: ts, startUtc: ev.ts_utc, endTs: null, endUtc: null, map: ev.map || "Unknown", durationS: null, nested: [], plan: planByRaid.get(`${ev.map || "Unknown"}|${ts}`) || null };
      raids.push(cur);
      continue;
    }
    if (ev.type === "raid.ended") {
      if (cur && !cur.endTs && (ev.map || "Unknown") === cur.map) {
        cur.endTs = ts;
        cur.endUtc = ev.ts_utc;
        cur.durationS = ev.duration_s != null ? Number(ev.duration_s) : Math.max(0, Math.round((ts - cur.startTs) / 1000));
      } else {
        // Unmatched end (start scrolled out of the activity window):
        // synthesize a raid from the end event alone.
        const dur = ev.duration_s != null && Number.isFinite(Number(ev.duration_s)) ? Number(ev.duration_s) : null;
        const synthStartTs = dur != null ? ts - dur * 1000 : ts;
        raids.push({
          startTs: synthStartTs,
          startUtc: dur != null ? new Date(synthStartTs).toISOString() : ev.ts_utc,
          endTs: ts,
          endUtc: ev.ts_utc,
          map: ev.map || "Unknown",
          durationS: dur,
          nested: [],
          plan: planByRaid.get(`${ev.map || "Unknown"}|${synthStartTs}`) || null,
        });
        cur = raids[raids.length - 1];
      }
      continue;
    }
    // Quest / daily / level events: nest under the most recent raid
    // whose post-raid window contains them; otherwise they stay loose.
    let host = null;
    for (let i = raids.length - 1; i >= 0; i--) {
      const r = raids[i];
      const winStart = r.startTs;
      const winEnd = (r.endTs != null ? r.endTs : r.startTs) + POST_RAID_WINDOW_MS;
      if (ts >= winStart && ts <= winEnd) { host = r; break; }
      if (winEnd < ts && r.endTs != null) break;
    }
    if (host) host.nested.push(ev);
    else flushLoose(ev);
  }
  return { raids, loose };
}

function describeNestedEvent(ev) {
  const trader = ev?.trader ? String(ev.trader) : "";
  const questName = ev?.unidentified ? "Unidentified seasonal task" : (ev?.quest ? String(ev.quest) : "");
  switch (String(ev?.type || "")) {
    case "quest.finished":
      return `<span class="timeline-nested-item is-done">✓ ${esc(questName)}${trader ? ` <span class="faint">(${esc(trader)})</span>` : ""}</span>`;
    case "quest.started":
      return `<span class="timeline-nested-item is-accepted">+ accepted ${esc(questName)}${trader ? ` <span class="faint">(${esc(trader)})</span>` : ""}</span>`;
    case "quest.failed":
      return `<span class="timeline-nested-item is-failed">✗ failed ${esc(questName)}${trader ? ` <span class="faint">(${esc(trader)})</span>` : ""}</span>`;
    case "daily.finished":
      return `<span class="timeline-nested-item is-done">✓ Daily${trader ? ` — ${esc(trader)}` : ""}</span>`;
    case "level.up":
      return `<span class="timeline-nested-item is-level">Level <span class="num">${esc(ev?.level ?? "?")}</span></span>`;
    default:
      return "";
  }
}

// v2.31: plan-vs-outcome block under a timeline raid. The plan is
// the persisted snapshot of the run in force when the raid began
// (server-side, data/raid_plans.json); outcomes are per-QUEST state
// changes inside the raid's window — finished / failed / started —
// or no recorded change. Nothing here is inferred: a quest with no
// event in the window reads "no progress", and the raid's end is
// the signal the logs carry (match over / disconnect), never an
// extracted/died guess.
function renderPlanBlock(plan) {
  if (!plan || !Array.isArray(plan.run)) return "";
  const run = plan.run;
  const done = run.filter((q) => q.outcome === "finished").length;
  const acted = run.filter((q) => q.outcome).length;
  const endTxt = plan.end
    ? (plan.end.signal === "match_over" ? "ended: match over" : "ended: disconnect")
    : "end not recorded";
  const head = `<div class="plan-head">Plan vs outcome — <span class="num">${esc(run.length)}</span> ${run.length === 1 ? "quest" : "quests"} planned · <span class="num">${esc(done)}</span> completed · <span class="num">${esc(acted - done)}</span> other progress · <span class="num">${esc(run.length - acted)}</span> no progress · ${esc(endTxt)}</div>`;
  const rows = run.map((q) => {
    const armed = q.armed ? ` <span class="plan-armed">Armed</span>` : "";
    switch (q.outcome) {
      case "finished":
        return `<span class="timeline-nested-item is-done">✓ ${esc(q.name)}${armed}</span>`;
      case "failed":
        return `<span class="timeline-nested-item is-failed">✗ ${esc(q.name)}${armed}</span>`;
      case "started":
        return `<span class="timeline-nested-item is-accepted">+ ${esc(q.name)}${armed}</span>`;
      default:
        return `<span class="timeline-nested-item plan-none">— ${esc(q.name)}${armed}</span>`;
    }
  }).join("");
  const held = [];
  if (Array.isArray(plan.skipped) && plan.skipped.length) {
    held.push(`<div class="plan-heldout">Held out (skipped): ${plan.skipped.map((q) => esc(q.name)).join(", ")}</div>`);
  }
  if (Array.isArray(plan.conditional_out) && plan.conditional_out.length) {
    held.push(`<div class="plan-heldout">Held out (not armed): ${plan.conditional_out.map((q) => esc(q.name)).join(", ")}</div>`);
  }
  return `<div class="plan-block">${head}<div class="timeline-nested plan-rows">${rows}</div>${held.join("")}</div>`;
}

function computeTodayStats(activity) {
  const todayKey = localDayKey(new Date());
  const { raids } = buildRaidTimeline(activity);
  let raidCount = 0;
  let timeInRaidS = 0;
  for (const r of raids) {
    if (localDayKey(new Date(r.startTs)) !== todayKey) continue;
    raidCount += 1;
    if (r.durationS != null && Number.isFinite(r.durationS)) timeInRaidS += r.durationS;
  }
  let questsDone = 0;
  let accepted = 0;
  for (const ev of Array.isArray(activity) ? activity : []) {
    if (!ev?.ts_utc) continue;
    if (localDayKey(new Date(ev.ts_utc)) !== todayKey) continue;
    if (ev.type === "quest.finished" || ev.type === "daily.finished") questsDone += 1;
    else if (ev.type === "quest.started") accepted += 1;
  }
  return { raids: raidCount, timeInRaidS, questsDone, accepted };
}

function renderRaidTimeline(activity) {
  const { raids, loose } = buildRaidTimeline(activity);
  if (!raids.length && !loose.length) {
    return `<div class="panel session-section">
      <div class="activity-section-head"><h2>Raid timeline</h2></div>
      <div class="empty-msg" style="padding:2px 0">No raids found in these logs yet.</div>
    </div>`;
  }
  const now = new Date();
  const todayKey = localDayKey(now);
  const yday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  const yesterdayKey = localDayKey(yday);

  // Entries: one per raid (positioned at its end, or start if still
  // open) plus loose events at their own time; grouped by local day.
  const entries = [];
  for (const r of raids) {
    entries.push({ sortTs: r.endTs != null ? r.endTs : r.startTs, dayTs: r.startTs, raid: r });
  }
  for (const ev of loose) {
    entries.push({ sortTs: Date.parse(ev.ts_utc), dayTs: Date.parse(ev.ts_utc), ev });
  }
  entries.sort((a, b) => b.sortTs - a.sortTs);

  const groups = new Map();
  for (const en of entries) {
    const d = new Date(en.dayTs);
    const key = localDayKey(d);
    if (!groups.has(key)) {
      groups.set(key, { key, label: fmtLocalDayHeading(d, key, todayKey, yesterdayKey), entries: [] });
    }
    groups.get(key).entries.push(en);
  }
  const sortedGroups = [...groups.values()].sort((a, b) => b.key.localeCompare(a.key));

  const groupsHtml = sortedGroups.map((g) => {
    const rows = g.entries.map((en) => {
      if (en.raid) {
        const r = en.raid;
        const range = r.endUtc
          ? `${fmtLocalHHMM(r.startUtc)}–${fmtLocalHHMM(r.endUtc)}`
          : `${fmtLocalHHMM(r.startUtc)}–…`;
        const dur = r.durationS != null ? fmtDur(r.durationS) : "—";
        const nestedHtml = r.nested.length
          ? `<div class="timeline-nested">${r.nested.map(describeNestedEvent).filter(Boolean).join("")}</div>`
          : "";
        const planHtml = r.plan ? renderPlanBlock(r.plan) : "";
        return `<div class="timeline-raid">
          <span class="timeline-range num">${esc(range)}</span>
          <span class="timeline-map">${esc(r.map)}</span>
          <span class="timeline-dur num">${esc(dur)}</span>
          ${nestedHtml}
          ${planHtml}
        </div>`;
      }
      const desc = describeActivityEvent(en.ev);
      return `<div class="timeline-loose">
        <span class="timeline-range num">${esc(fmtLocalHHMM(en.ev.ts_utc))}</span>
        <span class="activity-desc">${desc.body}</span>
      </div>`;
    }).join("");
    return `<div class="activity-day-group is-open">
      <div class="activity-day-head timeline-day-head">
        <span class="activity-day-title"><span>${esc(g.label)}</span></span>
        <span class="activity-day-count">${esc(plural(g.entries.filter((x) => x.raid).length, "raid"))}</span>
      </div>
      <div class="timeline-list">${rows}</div>
    </div>`;
  }).join("");

  return `<div class="panel session-section">
    <div class="activity-section-head">
      <h2>Raid timeline</h2>
      <span class="activity-section-sub">${esc(plural(raids.length, "raid"))}</span>
    </div>
    ${groupsHtml}
  </div>`;
}

function renderSession() {
  const logs = logsInfo();
  const sessionBody = $("#session-body");
  if (!sessionBody) return;
  if (!logs.found) {
    sessionBody.innerHTML = `<div class="session-stack">
      <div class="panel session-section">
        <h2>No logs found</h2>
        <div class="empty-msg" style="padding:2px 0">No Escape from Tarkov Logs folder was found, so there is no raid history to show. Set the logs folder in Settings → Capture &amp; Logs.</div>
        <div style="margin-top:10px"><button type="button" class="tb-btn" id="session-goto-settings">Open Settings</button></div>
      </div>
    </div>`;
    const gotoBtn = $("#session-goto-settings");
    if (gotoBtn) gotoBtn.addEventListener("click", () => setView("settings"));
    return;
  }

  const activity = Array.isArray(S.activity) ? S.activity : [];
  const today = computeTodayStats(activity);
  const season = computeActivitySummary(activity);
  const todayStrip = `<div class="session-summary-block">
    <div class="session-dual-strip">
      <span class="session-today-line"><span class="session-strip-label">Today</span> <span class="num">${esc(today.raids)}</span> ${today.raids === 1 ? "raid" : "raids"} · <span class="num">${esc(fmtDur(today.timeInRaidS))}</span> in raid · <span class="num">${esc(today.questsDone)}</span> quests done · <span class="num">${esc(today.accepted)}</span> accepted</span>
      <span class="session-season-line muted">Season: <span class="num">${esc(season.raids)}</span> raids · <span class="num">${esc(season.quests_completed)}</span> quests · <span class="num">${esc(season.dailies_done)}</span> dailies · <span class="num">${esc(season.level_ups)}</span> level-ups</span>
    </div>
  </div>`;

  const rawSigs = Array.isArray(S.signals) ? S.signals : [];
  const sigsHtml = rawSigs.length
    ? `<div class="panel session-section">
        <h2>Flea and insurance signals</h2>
        ${rawSigs.map((s) => `<div class="${s.type === "insurance.failed" ? "sig-failed" : "sig-ok"}">${esc(s.type)}${s.item ? " — " + esc(s.item) : ""} <span class="faint num">${esc(fmtLocalDateTime(s.ts_utc))}</span></div>`).join("")}
      </div>`
    : "";

  const bodyHtml = sessionRawOpen
    ? renderActivityFeed(activity)
    : renderRaidTimeline(activity);

  sessionBody.innerHTML = `<div class="session-stack">
    ${todayStrip}
    ${bodyHtml}
    <div class="session-raw-toggle-row">
      <button type="button" class="logs-link-btn" id="session-raw-toggle" aria-expanded="${sessionRawOpen ? "true" : "false"}">${sessionRawOpen ? "Show raid timeline" : "Raw event log"}</button>
    </div>
    ${sigsHtml}
  </div>`;
  const rawBtn = $("#session-raw-toggle");
  if (rawBtn) {
    rawBtn.addEventListener("click", () => {
      sessionRawOpen = !sessionRawOpen;
      renderSession();
    });
  }
  if (sessionRawOpen) wireActivityFeedEvents(sessionBody);
}

// ---------- Settings view ----------
// v2.20A: the Maps extracts-layer-default setting is gone from the
// client — Maps will persist its own toggle in v2.20B. The server-side
// config field stays dormant; the client no longer reads or writes it.
function applySettingsFromSnapshot(snap) {
  if (!snap?.settings || typeof snap.settings !== "object") return;
  settingsData = { ...snap.settings };
  settingsLoaded = true;
  // v2.20B: the Maps layer toggles own their persisted state now (the
  // Settings-page extracts toggle was removed in v2.20A). Apply the
  // stored values once per page load; after that the Maps toggles are
  // the source of truth and write back through persistMapLayerPrefs().
  if (!mapsLayerPrefsApplied) {
    mapsLayerPrefsApplied = true;
    if (typeof snap.settings.maps_quests_default === "boolean") {
      mapShowQuests = snap.settings.maps_quests_default;
    }
    if (typeof snap.settings.maps_extracts_default === "boolean") {
      mapShowExtracts = snap.settings.maps_extracts_default;
    }
    if (typeof snap.settings.maps_transits_default === "boolean") {
      mapShowTransits = snap.settings.maps_transits_default;
    }
  }
  // v2.22: same apply-once discipline for the BRING collapse pref.
  if (!collapsePrefsApplied) {
    collapsePrefsApplied = true;
    if (typeof snap.settings.maps_bring_open === "boolean") {
      mapsBringOpen = snap.settings.maps_bring_open;
    }
  }
  // v2.29: same apply-once discipline for the Skip state. (The
  // v2.25B raid_stack and v2.26 maps_show_all stores are retired
  // client-side — raid_stack contents are ignored, not converted,
  // and there is no scope choice left to seed.)
  if (!raidSkipApplied) {
    raidSkipApplied = true;
    const rs = snap.settings.raid_skip;
    if (rs && typeof rs === "object" && !Array.isArray(rs)) {
      for (const [m, arr] of Object.entries(rs)) {
        if (Array.isArray(arr)) {
          raidSkip.set(m, new Set(arr.filter((x) => typeof x === "string")));
        }
      }
    }
  }
  // v2.29: same apply-once discipline for the armed Conditionals.
  if (!raidArmedApplied) {
    raidArmedApplied = true;
    const ra = snap.settings.raid_armed;
    if (ra && typeof ra === "object" && !Array.isArray(ra)) {
      for (const [m, arr] of Object.entries(ra)) {
        if (Array.isArray(arr)) {
          raidArmed.set(m, new Set(arr.filter((x) => typeof x === "string")));
        }
      }
    }
  }
}

async function persistCollapsePrefs() {
  try {
    const data = await fetchSnapshot("/api/settings", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        maps_bring_open: mapsBringOpen,
      }),
    });
    if (data && typeof data === "object") {
      settingsData = { ...settingsData, ...data };
    }
  } catch {
    // Best-effort like the layer prefs; the in-page state still holds
    // for this session.
  }
}

async function persistMapLayerPrefs() {
  try {
    const data = await fetchSnapshot("/api/settings", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        maps_quests_default: mapShowQuests,
        maps_extracts_default: mapShowExtracts,
        maps_transits_default: mapShowTransits,
      }),
    });
    if (data && typeof data === "object") {
      settingsData = { ...settingsData, ...data };
    }
  } catch {
    // Persistence is best-effort; the in-page toggle state still holds
    // for this session.
  }
}

function currentSettings() {
  const base = settingsData && typeof settingsData === "object"
    ? settingsData
    : (S?.settings && typeof S.settings === "object" ? S.settings : null);
  return {
    start_with_windows: !!(base && base.start_with_windows),
    capture_enabled: currentCapture().enabled,
    port: base && Number.isFinite(Number(base.port)) ? Number(base.port) : null,
  };
}

async function fetchSettings() {
  try {
    const data = await fetchSnapshot("/api/settings");
    if (!data || typeof data !== "object") return;
    settingsData = { ...data };
    settingsLoaded = true;
    if (S) S.settings = { ...data };
    if (activeView === "settings") renderSettings();
  } catch (err) {
    if (activeView === "settings") showError(`Failed to load settings: ${err.message}`);
  }
}

async function patchSetting(field, value) {
  if (settingsPending.has(field)) return;
  const prev = currentSettings();
  const prevVal = prev[field];
  settingsPending.add(field);
  settingsData = { ...prev, [field]: value };
  if (S) S.settings = { ...settingsData };
  renderSettings();
  try {
    const data = await fetchSnapshot("/api/settings", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ [field]: value }),
    });
    if (data && typeof data === "object") {
      settingsData = { ...data };
      settingsLoaded = true;
      if (S) S.settings = { ...data };
    }
    showError("");
  } catch (err) {
    settingsData = { ...prev, [field]: prevVal };
    if (S) S.settings = { ...settingsData };
    showError(`Setting save failed: ${err.message}`);
  } finally {
    settingsPending.delete(field);
    renderSettings();
  }
}

async function checkForUpdates() {
  if (updateCheckPending) return;
  updateCheckPending = true;
  updateCheckResult = null;
  updateApplyState = null;
  renderSettings();
  try {
    const r = await fetch("/api/update/check", { method: "POST" });
    let data = null;
    try {
      data = await r.json();
    } catch {
      data = null;
    }
    if (!r.ok) {
      updateCheckResult = {
        ok: false,
        update_available: false,
        message: data?.message || data?.error || `Update check failed (HTTP ${r.status}).`,
      };
    } else if (data && typeof data === "object") {
      updateCheckResult = data;
    } else {
      updateCheckResult = { ok: false, update_available: false, message: "Unexpected response from updater." };
    }
  } catch (err) {
    updateCheckResult = {
      ok: false,
      update_available: false,
      message: `Update check failed: ${err.message}`,
    };
  } finally {
    updateCheckPending = false;
    renderSettings();
  }
}

async function applyUpdate() {
  if (updateApplyState === "pending" || updateApplyState === "requested") return;
  updateApplyState = "pending";
  renderSettings();
  try {
    const r = await fetch("/api/update/apply", { method: "POST" });
    let data = null;
    try {
      data = await r.json();
    } catch {
      data = null;
    }
    if (r.ok && data && data.requested) {
      updateApplyState = "requested";
      if (data.message) updateCheckResult = data;
    } else if (r.ok && data && data.update_available === false) {
      updateCheckResult = data;
      updateApplyState = null;
    } else {
      updateApplyState = (data && (data.message || data.error)) || `Update request failed (HTTP ${r.status}).`;
    }
  } catch (err) {
    updateApplyState = `Update request failed: ${err.message}`;
  } finally {
    renderSettings();
  }
}

function buildUpdateResultHtml() {
  if (updateCheckPending) {
    return `<div class="settings-update-result is-pending">Checking for updates…</div>`;
  }
  const res = updateCheckResult;
  if (!res) return "";
  let cls = "is-ok";
  if (!res.ok) cls = "is-err";
  else if (res.update_available) cls = "is-avail";
  const parts = [];
  if (res.message) parts.push(esc(res.message));
  else if (res.error) parts.push(esc(res.error));
  const metaBits = [];
  if (res.current) metaBits.push(`current <span class="num">${esc(res.current)}</span>`);
  if (res.latest) metaBits.push(`latest <span class="num">${esc(res.latest)}</span>`);
  if (res.subject) metaBits.push(esc(res.subject));
  const metaHtml = metaBits.length
    ? `<div class="settings-update-meta">${metaBits.join(' <span class="faint">·</span> ')}</div>`
    : "";
  let applyHtml = "";
  if (res.ok && res.update_available) {
    if (updateApplyState === "requested") {
      applyHtml = `<div class="settings-update-meta">Update requested — the tray will apply it and EFT HQ will restart.</div>`;
    } else if (updateApplyState === "pending") {
      applyHtml = `<div class="settings-update-meta"><button type="button" class="tb-btn" disabled>Requesting…</button></div>`;
    } else {
      const errHtml = updateApplyState
        ? `<div class="settings-update-meta">${esc(updateApplyState)}</div>`
        : "";
      applyHtml = `${errHtml}<div class="settings-update-meta"><button type="button" id="setting-update-apply" class="tb-btn">Update &amp; restart</button></div>`;
    }
  }
  return `<div class="settings-update-result ${cls}" role="status" aria-live="polite">
    <div>${parts.join(" ") || (res.ok ? "Up to date." : "Update check unavailable.")}</div>
    ${metaHtml}
    ${applyHtml}
  </div>`;
}

function renderSettingsToggle(id, checked, disabled, label, dataAttr) {
  return `<button type="button" id="${esc(id)}" class="settings-toggle${checked ? " on" : ""}" role="switch" aria-checked="${checked ? "true" : "false"}" aria-label="${esc(label)}" ${dataAttr} ${disabled ? "disabled" : ""}>
    <span class="settings-toggle-track" aria-hidden="true"><span class="settings-toggle-thumb"></span></span>
    <span class="settings-toggle-text">${checked ? "On" : "Off"}</span>
  </button>`;
}

function renderSettings() {
  const root = $("#settings-body");
  if (!root) return;
  const st = currentSettings();
  const logs = logsInfo();
  const found = logs.found;
  const badge = logsSourceBadge(logs.source);
  const pathText = found && logs.path ? logs.path : "Not found";
  const pathTitle = logs.path || "No Escape from Tarkov Logs folder found";
  const throughText = logs.logs_through || "—";
  const digestText = logs.last_digest_utc ? fmtCaptureTime(logs.last_digest_utc) : "never";
  const logsDisabled = logsPickerPending ? "disabled" : "";
  const logsActionLabel = logsPickerPending ? "Opening…" : (found ? "Change" : "Choose Logs folder");
  const logsActionCls = found ? "tb-btn" : "logs-primary-btn";
  const enterPathBtn = !logsPathFallbackOpen
    ? `<button type="button" class="logs-link-btn" data-logs-fallback-open ${logsDisabled}>Enter path</button>`
    : "";

  const startPending = settingsPending.has("start_with_windows");
  const portText = st.port != null ? String(st.port) : "—";

  // v2.20A: Settings has exactly three sections — Capture & Logs (sole
  // owner of the logs folder and the capture switch), Parser
  // Diagnostics (absorbed from Session; the navbar health chip lands
  // here), Updates & Server (unchanged).
  root.innerHTML = `<div class="settings-stack">
    <div class="panel session-section">
      <h2>Capture &amp; Logs</h2>
      <div class="settings-list">
        <div class="settings-row settings-row-stack">
          <div class="settings-row-top">
            <div class="settings-row-info">
              <div class="settings-row-label">Logs folder</div>
              <div class="settings-row-desc">
                <span class="session-logs-path${found ? "" : " is-missing"}" title="${esc(pathTitle)}">${esc(pathText)}</span>
                ${badge ? ` <span class="logs-source-badge ${badge.cls}">${esc(badge.label)}</span>` : ""}
              </div>
              <div class="settings-row-desc muted">Logs through <span class="num">${esc(throughText)}</span> · Last digest <span class="num">${esc(digestText)}</span></div>
            </div>
            <div class="settings-row-ctrl settings-logs-actions">
              ${enterPathBtn}
              <button type="button" class="${logsActionCls}" data-logs-pick ${logsDisabled}>${esc(logsActionLabel)}</button>
            </div>
          </div>
          ${renderLogsFeedbackAndFallback(true)}
        </div>
        <div class="settings-row settings-row-stack">
          <div class="settings-row-info">
            <div class="settings-row-label">Screen capture</div>
            <div class="settings-row-desc">Same switch as the system tray. Read-only OCR of EFT menus, off by default.</div>
          </div>
          <div id="capture-status-area" class="capture-area">${buildCaptureStatusHtml()}</div>
        </div>
        <div class="settings-row">
          <div class="settings-row-info">
            <div class="settings-row-label">Start with Windows</div>
            <div class="settings-row-desc">Launch EFT HQ hidden to the system tray when you sign in.</div>
          </div>
          <div class="settings-row-ctrl">
            ${renderSettingsToggle("setting-autostart", st.start_with_windows, startPending, "Start with Windows", `data-setting-toggle="start_with_windows"`)}
          </div>
        </div>
      </div>
    </div>

    <div class="panel session-section">
      <h2>Parser Diagnostics</h2>
      ${buildDiagnosticsHtml()}
    </div>

    <div class="panel session-section">
      <h2>Updates &amp; Server</h2>
      <div class="settings-list">
        <div class="settings-row settings-row-stack">
          <div class="settings-row-top">
            <div class="settings-row-info">
              <div class="settings-row-label">Updates</div>
              <div class="settings-row-desc">Check the latest release; applying an update restarts EFT HQ, same as the tray menu.</div>
            </div>
            <div class="settings-row-ctrl">
              <button type="button" id="setting-update-check" class="tb-btn" ${updateCheckPending ? "disabled" : ""}>${updateCheckPending ? "Checking…" : "Check for updates"}</button>
            </div>
          </div>
          ${buildUpdateResultHtml()}
        </div>
        <div class="settings-row">
          <div class="settings-row-info">
            <div class="settings-row-label">Listen port</div>
            <div class="settings-row-desc">Localhost HTTP port (<span class="num">127.0.0.1</span>). Display only — changing it requires a restart.</div>
          </div>
          <div class="settings-row-ctrl">
            <span class="settings-port-pill num" title="Read-only; edit config.json and restart to change">${esc(portText)}</span>
          </div>
        </div>
      </div>
    </div>
  </div>`;

  root.querySelectorAll("[data-setting-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const field = btn.dataset.settingToggle;
      if (!field) return;
      const cur = currentSettings()[field];
      patchSetting(field, !cur);
    });
  });
  wireCaptureEvents();
  wireDiagnosticsEvents(root);
  const updateBtn = $("#setting-update-check");
  if (updateBtn) {
    updateBtn.addEventListener("click", () => checkForUpdates());
  }
  const applyBtn = $("#setting-update-apply");
  if (applyBtn) {
    applyBtn.addEventListener("click", () => applyUpdate());
  }
  wireLogsPickerEvents(root);
}

// ---------- Maps view (lazy-loaded, zero cost when inactive) ----------
function invalidateMapsCache() {
  mapsListLoaded = false;
  mapsListSig = "";
  mapsListStale = false;
  mapDataCache.clear();
  mapDataSigs.clear();
  mapDataStaleIds.clear();
  resetMapsRenderSigs();
  if (activeView === "maps") {
    ensureMapsLoaded(true);
  }
}

function mapPinKey(pin) {
  return String(pin?.legend_number ?? "");
}

function currentMapData() {
  return mapDataCache.get(mapSelectedId) || null;
}

// v2.29: there is ONE Maps scope — the run (the sweep minus skips,
// plus armed conditionals). Its key set filters pins and rail rows.
// When the rail's Skipped band is expanded for this map, skipped
// quests' pins join too, rendered muted (see renderMapMarkers) —
// the canvas never silently disagrees with the rail.
function mapScopePlan(data) {
  const name = String(data?.map?.name || "");
  if (!name) return null;
  return mapRunPlan(name);
}

function mapSkippedVisible(mapName) {
  return mapSkippedOpen.has(mapName);
}

function visibleMapPins(data) {
  if (!data || !mapShowQuests) return [];
  let pins = Array.isArray(data.pins) ? data.pins : [];
  const plan = mapScopePlan(data);
  if (plan) {
    const allow = new Set(plan.keys);
    if (mapSkippedVisible(plan.entry.map)) {
      for (const q of plan.split.skipped) {
        if (q.key) allow.add(String(q.key));
        if (q.id) allow.add(String(q.id));
      }
    }
    pins = pins.filter((p) => allow.has(String(p.quest_id || "")));
  }
  if (mapTraderFilter === "all") return pins;
  return pins.filter((p) => String(p.trader || "") === mapTraderFilter);
}

function visibleMapUnpinned(data) {
  if (!data) return [];
  let list = Array.isArray(data.unpinned) ? data.unpinned : [];
  const plan = mapScopePlan(data);
  if (plan) list = list.filter((u) => plan.keys.has(String(u.quest_id || "")));
  if (mapTraderFilter === "all") return list;
  return list.filter((u) => String(u.trader || "") === mapTraderFilter);
}

function visibleMapExtracts(data) {
  if (!data || !mapShowExtracts) return [];
  return Array.isArray(data.extracts) ? data.extracts : [];
}

function visibleMapTransits(data) {
  if (!data || !mapShowTransits) return [];
  return Array.isArray(data.transits) ? data.transits : [];
}

function transitLabel(tr) {
  const dest = String(tr?.destination_name || tr?.name || "").trim();
  return dest ? `Transit → ${dest}` : "Transit";
}

function transitDetailNote(tr) {
  const name = String(tr?.name || "").trim();
  const dest = String(tr?.destination_name || "").trim();
  if (!name || !dest) return "";
  const canonical = `Transit to ${dest}`;
  if (name.toLowerCase() === canonical.toLowerCase()) return "";
  return name;
}

// v2.28: Season 2 extract classes, curated in season_overrides.json
// (extract_classes) and joined server-side onto each map view. The
// client only ever displays what that curation carries.
const EXTRACT_TYPES = {
  pmc: { label: "PMC", note: "PMC only" },
  scav: { label: "Scav", note: "Scav only" },
  shared: { label: "Shared", note: "Usable by PMC and Scav independently" },
  "co-op": { label: "Co-op", note: "Requires one PMC and one Scav together" },
  untar: { label: "UNTAR", note: "UNTAR (UN) extract — Season 2 class" },
};
const EXTRACT_TYPE_ORDER = ["pmc", "scav", "shared", "co-op", "untar"];

function extractTypeOf(ext) {
  const t = String(ext?.type || ext?.faction || "").toLowerCase();
  return Object.prototype.hasOwnProperty.call(EXTRACT_TYPES, t) ? t : "shared";
}

// The owner's Friend's Extract modifier is a CLASS-level fact: one
// Scav extract per map is usable in a PMC raid, and no allowed source
// says which one — so the note rides on the Scav class as a whole,
// never on a specific extract.
const FRIENDS_EXTRACT_NOTE =
  "Friend's Extract (Season 2 modifier): one Scav extract on this map is also usable in a PMC raid — which one is not published.";

// v2.28: Factory's shipped SVG carries four floor groups and Reserve's
// a Bunkers group, all drawn superimposed. These controls only toggle
// the mounted clone's group visibility — nothing is re-projected and
// pins are not floor-filtered.
const FACTORY_FLOOR_GROUPS = [
  ["Basement", "Basement"],
  ["Ground_Floor", "Ground"],
  ["Second_Floor", "Floor 2"],
  ["Third_Floor", "Floor 3"],
];

function applyMapArtworkGroups() {
  const svg = mapActiveSvg;
  if (!svg) return;
  if (mapSelectedId === "factory") {
    for (const [id] of FACTORY_FLOOR_GROUPS) {
      const g = svg.querySelector(`#${CSS.escape(id)}`);
      if (g) g.style.display = id === mapFactoryFloor ? "" : "none";
    }
  } else if (mapSelectedId === "reserve") {
    const g = svg.querySelector("#Bunkers");
    if (g) g.style.display = mapReserveBunkers ? "" : "none";
  }
}

function snapshotQuestFor(qid) {
  if (!qid) return null;
  const want = String(qid);
  return (S?.quests || []).find((x) => String(x.key) === want || String(x.id) === want) || null;
}

function mapClamp(val, min, max) {
  return Math.max(min, Math.min(max, val));
}

function cancelMapAnimation() {
  if (mapAnimFrame != null) {
    cancelAnimationFrame(mapAnimFrame);
    mapAnimFrame = null;
  }
}

function parseSvgViewBox(svgEl) {
  const raw = svgEl.getAttribute("viewBox");
  if (raw) {
    const parts = raw.trim().split(/[\s,]+/).map(Number);
    if (parts.length === 4 && parts.every(Number.isFinite) && parts[2] > 0 && parts[3] > 0) {
      return { x: parts[0], y: parts[1], w: parts[2], h: parts[3] };
    }
  }
  const wAttr = Number.parseFloat(svgEl.getAttribute("width") || "");
  const hAttr = Number.parseFloat(svgEl.getAttribute("height") || "");
  if (Number.isFinite(wAttr) && wAttr > 0 && Number.isFinite(hAttr) && hAttr > 0) {
    return { x: 0, y: 0, w: wAttr, h: hAttr };
  }
  return null;
}

function sanitizeSvgNode(svgEl) {
  svgEl.querySelectorAll("script, foreignObject").forEach((el) => el.remove());
  const all = [svgEl, ...svgEl.querySelectorAll("*")];
  for (const el of all) {
    for (const attr of [...el.attributes]) {
      const name = attr.name.toLowerCase();
      const val = String(attr.value || "").trim();
      if (name.startsWith("on")) {
        el.removeAttribute(attr.name);
      } else if ((name === "href" || name === "xlink:href") && /^javascript:/i.test(val)) {
        el.removeAttribute(attr.name);
      }
    }
  }
}

function ensureMapSvgHost() {
  const stage = $("#map-stage");
  if (!stage) return null;
  let host = $("#map-svg-host");
  if (!host) {
    host = document.createElement("div");
    host.id = "map-svg-host";
    host.className = "map-svg-host hidden";
    host.setAttribute("aria-hidden", "true");
    stage.insertBefore(host, stage.firstChild);
  }
  if (!host.shadowRoot) {
    host.attachShadow({ mode: "open" });
  }
  mapActiveSvgHost = host;
  return host;
}

function hideInlineMapSvg() {
  if (mapActiveSvgHost) mapActiveSvgHost.classList.add("hidden");
  mapActiveSvg = null;
  mapActiveSvgViewBox = null;
}

function mountInlineMapSvg(entry, imgEl, emptyEl) {
  const host = ensureMapSvgHost();
  if (!host || !host.shadowRoot || !entry?.svgEl || !entry?.viewBox) return false;
  const clone = entry.svgEl.cloneNode(true);
  clone.removeAttribute("width");
  clone.removeAttribute("height");
  clone.setAttribute("preserveAspectRatio", "none");
  clone.setAttribute("viewBox", `${entry.viewBox.x} ${entry.viewBox.y} ${entry.viewBox.w} ${entry.viewBox.h}`);
  clone.style.display = "block";
  clone.style.width = "100%";
  clone.style.height = "100%";

  const root = host.shadowRoot;
  root.replaceChildren();
  const style = document.createElement("style");
  style.textContent = ":host{display:block;width:100%;height:100%;pointer-events:none;}svg{display:block;width:100%;height:100%;pointer-events:none;}";
  root.appendChild(style);
  root.appendChild(clone);

  host.classList.remove("hidden");
  mapActiveSvg = clone;
  mapActiveSvgViewBox = entry.viewBox;
  mapUseImgFallback = false;
  if (imgEl) imgEl.classList.add("hidden");
  if (emptyEl) emptyEl.classList.add("hidden");
  applyMapTransform(false);
  applyMapArtworkGroups();
  return true;
}

async function loadMapSvgAsset(imgUrl, mapName, imgEl, emptyEl) {
  mapSvgWantedUrl = imgUrl;
  const cached = mapSvgCache.get(imgUrl);
  if (cached) {
    mountInlineMapSvg(cached, imgEl, emptyEl);
    return;
  }
  try {
    const resp = await fetch(imgUrl);
    if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
    const text = await resp.text();
    if (mapSvgWantedUrl !== imgUrl) return;
    const doc = new DOMParser().parseFromString(text, "image/svg+xml");
    const svgEl = doc.documentElement;
    if (!svgEl || svgEl.tagName.toLowerCase() !== "svg" || doc.querySelector("parsererror")) {
      throw new Error("Invalid SVG document");
    }
    const viewBox = parseSvgViewBox(svgEl);
    if (!viewBox) throw new Error("SVG missing viewBox and dimensions");
    sanitizeSvgNode(svgEl);
    const entry = { svgEl, viewBox };
    mapSvgCache.set(imgUrl, entry);
    if (mapSvgWantedUrl !== imgUrl) return;
    mountInlineMapSvg(entry, imgEl, emptyEl);
  } catch {
    if (mapSvgWantedUrl !== imgUrl) return;
    // Fallback to resized <img> (still without stage transform: scale()).
    hideInlineMapSvg();
    mapUseImgFallback = true;
    if (imgEl) {
      imgEl.alt = `${mapName} top-down map`;
      imgEl.classList.remove("hidden");
      if (mapLoadedImageUrl !== imgUrl) {
        mapLoadedImageUrl = imgUrl;
        imgEl.src = imgUrl;
      }
      applyMapTransform(false);
    }
    if (emptyEl) emptyEl.classList.add("hidden");
  }
}

function animateMapView(targetTx, targetTy, targetScale, durationMs = 200) {
  cancelMapAnimation();
  const startTx = mapViewState.tx;
  const startTy = mapViewState.ty;
  const startScale = mapViewState.scale;
  const t0 = performance.now();
  const step = (now) => {
    const raw = Math.min(1, (now - t0) / durationMs);
    const eased = 1 - Math.pow(1 - raw, 3);
    mapViewState.tx = startTx + (targetTx - startTx) * eased;
    mapViewState.ty = startTy + (targetTy - startTy) * eased;
    mapViewState.scale = startScale + (targetScale - startScale) * eased;
    applyMapTransform(false);
    if (raw < 1) {
      mapAnimFrame = requestAnimationFrame(step);
    } else {
      mapAnimFrame = null;
    }
  };
  mapAnimFrame = requestAnimationFrame(step);
}

function applyMapTransform(animate = false) {
  if (animate) {
    // Immediate snap when called directly without target deltas; smooth paths use animateMapView().
    cancelMapAnimation();
  }
  const viewport = $("#map-viewport");
  const imgEl = $("#map-base-img");
  const readout = $("#map-zoom-readout");
  const scale = mapViewState.scale;
  const tx = mapViewState.tx;
  const ty = mapViewState.ty;
  const scaledW = mapViewState.baseW * scale;
  const scaledH = mapViewState.baseH * scale;

  // Keep inline vector SVG sized strictly to the viewport and pan/zoom via its viewBox
  // so every path re-rasterizes at full native resolution with zero compositor upscaling.
  if (mapActiveSvg && mapActiveSvgViewBox && viewport) {
    const vw = viewport.clientWidth;
    const vh = viewport.clientHeight;
    if (vw > 0 && vh > 0 && scaledW > 0 && scaledH > 0) {
      const vb = mapActiveSvgViewBox;
      const vx = vb.x + (-tx / scaledW) * vb.w;
      const vy = vb.y + (-ty / scaledH) * vb.h;
      const vwBox = (vw / scaledW) * vb.w;
      const vhBox = (vh / scaledH) * vb.h;
      mapActiveSvg.setAttribute(
        "viewBox",
        `${vx.toFixed(4)} ${vy.toFixed(4)} ${vwBox.toFixed(4)} ${vhBox.toFixed(4)}`
      );
    }
  } else if (mapUseImgFallback && imgEl && !imgEl.classList.contains("hidden")) {
    imgEl.style.width = `${scaledW.toFixed(2)}px`;
    imgEl.style.height = `${scaledH.toFixed(2)}px`;
    imgEl.style.transform = `translate3d(${tx.toFixed(2)}px, ${ty.toFixed(2)}px, 0)`;
  }

  // Position labels, pins, and extracts directly in viewport pixels so they stay crisp at 1:1.
  document.querySelectorAll("#map-labels-layer [data-nx], #map-markers-layer [data-nx]").forEach((el) => {
    const nx = Number(el.dataset.nx);
    const ny = Number(el.dataset.ny);
    if (!Number.isFinite(nx) || !Number.isFinite(ny)) return;
    el.style.left = `${(tx + nx * scaledW).toFixed(2)}px`;
    el.style.top = `${(ty + ny * scaledH).toFixed(2)}px`;
  });

  // v2.29: pin-cluster declutter visibility. A clustered pin's
  // left/top above always carries its TRUE coordinates — the fan is
  // a CSS translate layered on top, never a position change. At
  // fit-ish zoom a clustered pin is represented by its cluster
  // badge; the open cluster's members fan out around the badge
  // point; zooming well past fit (where the pins separate on their
  // own) dissolves clusters entirely.
  const markersLayer = document.querySelector("#map-markers-layer");
  if (markersLayer) {
    const dissolved = mapFitScale > 0 && scale > mapFitScale * 1.75;
    markersLayer.querySelectorAll(".map-pin[data-cluster]").forEach((el) => {
      const cid = el.dataset.cluster;
      if (dissolved) {
        el.style.display = "";
        el.style.translate = "";
        el.classList.remove("is-fanned");
      } else if (mapOpenCluster === cid) {
        el.style.display = "";
        let fx = Number(el.dataset.fanX || 0);
        let fy = Number(el.dataset.fanY || 0);
        // Keep fanned pins clear of viewport edges and floating top-left filters.
        const nx = Number(el.dataset.nx);
        const ny = Number(el.dataset.ny);
        if (viewport && Number.isFinite(nx) && Number.isFinite(ny)) {
          const vw = viewport.clientWidth;
          const vh = viewport.clientHeight;
          const px = tx + nx * scaledW + fx;
          const py = ty + ny * scaledH + fy;
          const pad = 18;
          if (px < pad) fx += pad - px;
          else if (px > vw - pad) fx -= px - (vw - pad);
          if (py < pad) fy += pad - py;
          else if (py > vh - pad) fy -= py - (vh - pad);
          const flt = document.querySelector("#maps-filters");
          if (flt && flt.offsetHeight > 0 && flt.offsetWidth > 0) {
            const vRect = viewport.getBoundingClientRect();
            const fRect = flt.getBoundingClientRect();
            const fRight = fRect.right - vRect.left + 16;
            const fBottom = fRect.bottom - vRect.top + 18;
            if (tx + nx * scaledW + fx < fRight && ty + ny * scaledH + fy < fBottom) {
              fy += fBottom - (ty + ny * scaledH + fy);
            }
          }
        }
        el.style.translate = `${Math.round(fx)}px ${Math.round(fy)}px`;
        el.classList.add("is-fanned");
      } else {
        el.style.display = "none";
        el.style.translate = "";
        el.classList.remove("is-fanned");
      }
    });
    markersLayer.querySelectorAll(".map-cluster-badge").forEach((el) => {
      const cid = el.dataset.clusterBadge;
      el.style.display = (!dissolved && mapOpenCluster !== cid) ? "" : "none";
    });
  }

  if (readout) readout.textContent = `${Math.round(scale * 100)}%`;
}

function fitMapToViewport(animate = false) {
  const viewport = $("#map-viewport");
  if (!viewport) return;
  const vw = viewport.clientWidth;
  const vh = viewport.clientHeight;
  if (vw <= 0 || vh <= 0) return;
  const pad = 20;
  let padTop = pad;
  const flt = document.querySelector("#maps-filters");
  if (flt && flt.offsetHeight > 0) {
    const vpRect = viewport.getBoundingClientRect();
    const fltRect = flt.getBoundingClientRect();
    padTop = Math.max(pad, Math.ceil(fltRect.bottom - vpRect.top) + 18);
  }
  const padBottom = 26;
  const availW = Math.max(100, vw - pad * 2);
  const availH = Math.max(100, vh - padTop - padBottom);
  const fit = Math.min(availW / mapViewState.baseW, availH / mapViewState.baseH);
  mapViewState.minScale = Math.max(0.2, Math.min(0.5, fit * 0.85));
  const nextScale = mapClamp(fit, mapViewState.minScale, mapViewState.maxScale);
  const nextTx = (vw - mapViewState.baseW * nextScale) / 2;
  const nextTy = padTop + (availH - mapViewState.baseH * nextScale) / 2;
  mapViewState.fitted = true;
  // v2.29: the declutter cluster math is anchored to this fitted
  // scale (see computePinClusters / applyMapTransform).
  mapFitScale = nextScale;
  if (animate) {
    animateMapView(nextTx, nextTy, nextScale);
  } else {
    cancelMapAnimation();
    mapViewState.scale = nextScale;
    mapViewState.tx = nextTx;
    mapViewState.ty = nextTy;
    applyMapTransform(false);
  }
}

function zoomMapAt(clientX, clientY, factor) {
  const viewport = $("#map-viewport");
  if (!viewport) return;
  cancelMapAnimation();
  const rect = viewport.getBoundingClientRect();
  const mx = clientX - rect.left;
  const my = clientY - rect.top;
  const prev = mapViewState.scale;
  const next = mapClamp(prev * factor, mapViewState.minScale, mapViewState.maxScale);
  if (Math.abs(next - prev) < 0.0001) return;
  const ratio = next / prev;
  mapViewState.tx = mx - (mx - mapViewState.tx) * ratio;
  mapViewState.ty = my - (my - mapViewState.ty) * ratio;
  mapViewState.scale = next;
  applyMapTransform(false);
}

function zoomMapByCenter(factor) {
  const viewport = $("#map-viewport");
  if (!viewport) return;
  const rect = viewport.getBoundingClientRect();
  zoomMapAt(rect.left + rect.width / 2, rect.top + rect.height / 2, factor);
}

function centerMapOn(nx, ny) {
  const viewport = $("#map-viewport");
  if (!viewport || !Number.isFinite(nx) || !Number.isFinite(ny)) return;
  const vw = viewport.clientWidth;
  const vh = viewport.clientHeight;
  if (vw <= 0 || vh <= 0) return;
  const px = nx * mapViewState.baseW;
  const py = ny * mapViewState.baseH;
  const nextTx = vw / 2 - px * mapViewState.scale;
  const nextTy = vh / 2 - py * mapViewState.scale;
  animateMapView(nextTx, nextTy, mapViewState.scale);
}

function hideMapTooltip() {
  const tip = $("#map-tooltip");
  if (tip) tip.classList.add("hidden");
}

function showMapTooltip(anchorEl, title, sub, kind) {
  const viewport = $("#map-viewport");
  const tip = $("#map-tooltip");
  if (!viewport || !tip || !anchorEl) return;
  const kindCls = kind === "extract" ? " kind-extract" : (kind === "transit" ? " kind-transit" : "");
  tip.className = `map-tooltip${kindCls}`;
  tip.innerHTML = `<div class="map-tooltip-title">${esc(title)}</div>${sub ? `<div class="map-tooltip-sub">${esc(sub)}</div>` : ""}`;
  const vRect = viewport.getBoundingClientRect();
  const aRect = anchorEl.getBoundingClientRect();
  const tipW = tip.offsetWidth || 180;
  const tipH = tip.offsetHeight || 44;
  let left = aRect.left - vRect.left + aRect.width / 2 + 12;
  let top = aRect.top - vRect.top - tipH - 8;
  if (left + tipW > vRect.width - 8) {
    left = aRect.left - vRect.left - tipW - 10;
  }
  if (left < 8) left = 8;
  if (top < 8) {
    top = aRect.bottom - vRect.top + 10;
  }
  if (top + tipH > vRect.height - 8) {
    top = Math.max(8, vRect.height - tipH - 8);
  }
  tip.style.left = `${Math.round(left)}px`;
  tip.style.top = `${Math.round(top)}px`;
}

function updateMapSelectionStyles() {
  document.querySelectorAll("#map-markers-layer .map-pin").forEach((el) => {
    el.classList.toggle("is-selected", el.dataset.pinKey === mapSelectedPinKey);
  });
  document.querySelectorAll("#map-markers-layer .map-extract").forEach((el) => {
    el.classList.toggle("is-selected", el.dataset.extractId === mapSelectedExtractId);
  });
  document.querySelectorAll("#map-markers-layer .map-transit").forEach((el) => {
    el.classList.toggle("is-selected", el.dataset.transitId === mapSelectedTransitId);
  });
  document.querySelectorAll("#maps-legend-panel .legend-target-row").forEach((el) => {
    const keys = (el.dataset.pinKeys || "").split(",");
    el.classList.toggle("is-selected", !!mapSelectedPinKey && keys.includes(mapSelectedPinKey));
  });
  document.querySelectorAll("#maps-legend-panel .legend-pin-chip").forEach((el) => {
    el.classList.toggle("is-selected", !!mapSelectedPinKey && el.dataset.pinChip === mapSelectedPinKey);
  });
  document.querySelectorAll("#maps-legend-panel .legend-extract-row").forEach((el) => {
    el.classList.toggle("is-selected", el.dataset.extractId === mapSelectedExtractId);
  });
  document.querySelectorAll("#maps-legend-panel .legend-transit-row").forEach((el) => {
    el.classList.toggle("is-selected", el.dataset.transitId === mapSelectedTransitId);
  });
}

function groupMapPinsByLegend(pins) {
  const groups = [];
  const byKey = new Map();
  for (const pin of pins) {
    const key = mapPinKey(pin);
    if (!byKey.has(key)) {
      const group = { key, pin, pins: [] };
      byKey.set(key, group);
      groups.push(group);
    }
    byKey.get(key).pins.push(pin);
  }
  return groups;
}

function selectMapPin(key, opts = {}) {
  const samePin = mapSelectedPinKey === key;
  const next = samePin && opts.toggle ? null : key;
  mapSelectedPinKey = next;
  mapSelectedExtractId = null;
  mapSelectedTransitId = null;
  const data = currentMapData();
  const groupPins = next ? visibleMapPins(data).filter((p) => mapPinKey(p) === next) : [];
  if (!next || !groupPins.length) {
    mapSelectedZoneIdx = 0;
    updateMapSelectionStyles();
    return;
  }
  if (opts.zoneIndex != null && Number.isFinite(Number(opts.zoneIndex))) {
    mapSelectedZoneIdx = ((Number(opts.zoneIndex) % groupPins.length) + groupPins.length) % groupPins.length;
  } else if (opts.cycleZone && samePin && groupPins.length > 1) {
    mapSelectedZoneIdx = (mapSelectedZoneIdx + 1) % groupPins.length;
  } else if (!samePin) {
    mapSelectedZoneIdx = 0;
  } else if (mapSelectedZoneIdx >= groupPins.length) {
    mapSelectedZoneIdx = 0;
  }
  updateMapSelectionStyles();
  const pin = groupPins[mapSelectedZoneIdx] || groupPins[0];
  // v2.29: if the targeted pin is hidden inside a closed cluster (e.g.
  // selected from the right rail), open that exact cluster. Never hijack
  // an open cluster when the user clicked a pin directly on the map.
  if (!opts.fromMapPin) {
    const allVis = visibleMapPins(data);
    const targetIdx = allVis.indexOf(pin);
    const pinEl = [...document.querySelectorAll("#map-markers-layer .map-pin")]
      .find((el) => el.dataset.pinKey === next && el.dataset.cluster && el.style.display === "none" && (targetIdx < 0 || Number(el.dataset.pinIdx) === targetIdx))
      || [...document.querySelectorAll("#map-markers-layer .map-pin")]
        .find((el) => el.dataset.pinKey === next && el.dataset.cluster && el.style.display === "none");
    if (pinEl) {
      mapOpenCluster = pinEl.dataset.cluster;
      applyMapTransform(false);
    }
  }
  if (opts.scrollLegend) {
    // Expand the quest or cluster if collapsed so the selected rail row is always visible.
    const qid = String(pin.quest_id || pin.quest_name || "");
    const qCollapseKey = `${mapSelectedId}:${qid}`;
    let needRailRender = false;
    if (mapCollapsedQuests.delete(qCollapseKey)) needRailRender = true;
    const clBtn = [...document.querySelectorAll("#maps-legend-panel [data-cluster-collapse]")]
      .find((b) => {
        const sec = b.closest(".legend-cluster-group");
        return sec && [...sec.querySelectorAll("[data-pin-chip]")].some((c) => c.dataset.pinChip === next);
      });
    if (clBtn && mapCollapsedClusters.delete(clBtn.dataset.clusterCollapse)) needRailRender = true;
    if (needRailRender) renderMapsLegend(data);

    const row = [...document.querySelectorAll("#maps-legend-panel .legend-target-row")]
      .find((el) => (el.dataset.pinKeys || "").split(",").includes(next))
      || [...document.querySelectorAll("#maps-legend-panel .legend-pin-chip")]
        .find((el) => el.dataset.pinChip === next);
    if (row) row.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }
  if (opts.centerMap) {
    centerMapOn(Number(pin.x), Number(pin.y));
  }
}

function selectMapExtract(id, opts = {}) {
  const next = mapSelectedExtractId === id && opts.toggle ? null : id;
  mapSelectedExtractId = next;
  mapSelectedPinKey = null;
  mapSelectedTransitId = null;
  updateMapSelectionStyles();
  if (!next) return;
  const data = currentMapData();
  const ext = visibleMapExtracts(data).find((e) => String(e.id || "") === next);
  if (!ext) return;
  if (opts.scrollLegend) {
    const row = document.querySelector(`#maps-legend-panel .legend-extract-row[data-extract-id="${CSS.escape(next)}"]`);
    if (row) row.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }
  if (opts.centerMap) {
    centerMapOn(Number(ext.x), Number(ext.y));
  }
}

function selectMapTransit(id, opts = {}) {
  const next = mapSelectedTransitId === id && opts.toggle ? null : id;
  mapSelectedTransitId = next;
  mapSelectedPinKey = null;
  mapSelectedExtractId = null;
  updateMapSelectionStyles();
  if (!next) return;
  const data = currentMapData();
  const tr = visibleMapTransits(data).find((t) => String(t.id || "") === next);
  if (!tr) return;
  if (opts.scrollLegend) {
    let needRailRender = false;
    if (!mapTransitsOpen) {
      mapTransitsOpen = true;
      needRailRender = true;
    }
    if (needRailRender) renderMapsLegend(data);
    const row = document.querySelector(`#maps-legend-panel .legend-transit-row[data-transit-id="${CSS.escape(next)}"]`);
    if (row) row.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }
  if (opts.centerMap) {
    centerMapOn(Number(tr.x), Number(tr.y));
  }
}

function clearMapSelection() {
  if (!mapSelectedPinKey && !mapSelectedExtractId && !mapSelectedTransitId) return;
  mapSelectedPinKey = null;
  mapSelectedZoneIdx = 0;
  mapSelectedExtractId = null;
  mapSelectedTransitId = null;
  updateMapSelectionStyles();
}

function wireMapViewportOnce() {
  if (mapWired) return;
  const viewport = $("#map-viewport");
  if (!viewport) return;
  mapWired = true;

  $("#map-zoom-in")?.addEventListener("click", () => zoomMapByCenter(1.25));
  $("#map-zoom-out")?.addEventListener("click", () => zoomMapByCenter(1 / 1.25));
  $("#map-zoom-reset")?.addEventListener("click", () => fitMapToViewport(true));

  viewport.addEventListener("wheel", (e) => {
    e.preventDefault();
    const factor = e.deltaY < 0 ? 1.16 : 1 / 1.16;
    zoomMapAt(e.clientX, e.clientY, factor);
  }, { passive: false });

  // Controls that own their own pointer/click lifecycle inside #map-viewport.
  // Never call setPointerCapture on pointerdown for these, because ancestor
  // pointer capture retargets pointerup/click away from the child button.
  const MAP_INTERACTIVE_SELECTOR =
    ".map-pin, .map-extract, .map-transit, .map-cluster-badge, .map-float-filters, .map-zoom-float, .map-artwork-controls, .map-attribution, button, a, input, select, label";

  viewport.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    if (e.target.closest(MAP_INTERACTIVE_SELECTOR)) return;
    // v2.29: a press on empty canvas closes an open pin cluster.
    if (mapOpenCluster) {
      mapOpenCluster = null;
      applyMapTransform(false);
    }
    cancelMapAnimation();
    hideMapTooltip();
    mapDragState = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      startTx: mapViewState.tx,
      startTy: mapViewState.ty,
      moved: false,
      captured: false,
    };
  });

  viewport.addEventListener("pointermove", (e) => {
    if (!mapDragState || mapDragState.pointerId !== e.pointerId) return;
    const dx = e.clientX - mapDragState.startX;
    const dy = e.clientY - mapDragState.startY;
    if (!mapDragState.moved && Math.hypot(dx, dy) > 3) {
      mapDragState.moved = true;
      viewport.classList.add("is-dragging");
      if (!mapDragState.captured) {
        try {
          viewport.setPointerCapture(e.pointerId);
          mapDragState.captured = true;
        } catch {
          // ignore if pointer is no longer active
        }
      }
    }
    if (mapDragState.moved) {
      mapViewState.tx = mapDragState.startTx + dx;
      mapViewState.ty = mapDragState.startTy + dy;
      applyMapTransform(false);
    }
  });

  const endDrag = (e) => {
    if (!mapDragState || mapDragState.pointerId !== e.pointerId) return;
    const wasDrag = mapDragState.moved;
    const wasCaptured = mapDragState.captured;
    mapDragState = null;
    viewport.classList.remove("is-dragging");
    if (wasCaptured) {
      try {
        viewport.releasePointerCapture(e.pointerId);
      } catch {
        // ignore if already released
      }
    }
    if (!wasDrag && !e.target.closest(MAP_INTERACTIVE_SELECTOR)) {
      clearMapSelection();
    }
  };
  viewport.addEventListener("pointerup", endDrag);
  viewport.addEventListener("pointercancel", endDrag);

  viewport.addEventListener("pointerleave", () => {
    hideMapTooltip();
  });

  if (typeof ResizeObserver === "function" && !mapResizeObs) {
    mapResizeObs = new ResizeObserver(() => {
      if (activeView === "maps" && mapViewState.fitted && currentMapData()) {
        // Keep current zoom if user already interacted; refit only when viewport was zero-sized before.
        if (mapViewState.scale <= mapViewState.minScale + 0.001) {
          fitMapToViewport(false);
        } else {
          applyMapTransform(false);
        }
      }
    });
    mapResizeObs.observe(viewport);
  }
}

async function ensureMapsLoaded(force = false, opts = {}) {
  const revalidate = !!opts.revalidate;
  wireMapViewportOnce();
  if (!mapsListLoaded || force) {
    if (mapsListLoading) return;
    mapsListLoading = true;
    mapsListError = "";
    const hadList = mapsListLoaded;
    if (!(revalidate && hadList)) renderMaps();
    try {
      const data = await fetchSnapshot("/api/maps");
      const nextListSig = JSON.stringify(data);
      const listChanged = nextListSig !== mapsListSig;
      mapsList = data;
      mapsListSig = nextListSig;
      mapsListLoaded = true;
      mapsListStale = false;
      const list = Array.isArray(data?.maps) ? data.maps : [];
      // v2.20B: resolve a pending Dispatch deep link first.
      if (pendingMapName) {
        const target = list.find((m) => m.available !== false
          && String(m.name || "").toLowerCase() === pendingMapName.toLowerCase());
        pendingMapName = "";
        if (target) {
          mapSelectedId = target.id;
          mapSelectedPinKey = null;
          mapSelectedZoneIdx = 0;
          mapSelectedExtractId = null;
          mapSelectedTransitId = null;
          mapViewState.fitted = false;
          clearMapHighlight();
        }
      }
      const wantedExists = list.some((m) => m.id === mapSelectedId && m.available !== false);
      if (!wantedExists) {
        mapSelectedId = data?.default_map || list.find((m) => m.available !== false)?.id || "woods";
      }
      if (revalidate && hadList && listChanged) renderMaps();
    } catch (err) {
      if (!hadList) mapsListError = `Failed to load maps list: ${err.message}`;
    } finally {
      mapsListLoading = false;
    }
  }
  if (mapsListError) {
    renderMaps();
    return;
  }
  await ensureMapDataLoaded(mapSelectedId, force, opts);
}

async function ensureMapDataLoaded(mapId, force = false, opts = {}) {
  if (!mapId) return;
  const revalidate = !!opts.revalidate;
  const hasCached = mapDataCache.has(mapId);
  const isStale = mapDataStaleIds.has(mapId);
  if (!force && hasCached && !isStale) {
    mapError = "";
    renderMaps();
    return;
  }
  if (mapLoadingId === mapId) return;
  mapLoadingId = mapId;
  mapError = "";
  const silentRevalidate = revalidate && hasCached;
  if (!silentRevalidate) renderMaps();
  let changed = true;
  try {
    const data = await fetchSnapshot(`/api/map?id=${encodeURIComponent(mapId)}`);
    const nextSig = JSON.stringify(data);
    changed = nextSig !== mapDataSigs.get(mapId);
    mapDataCache.set(mapId, data);
    mapDataSigs.set(mapId, nextSig);
    mapDataStaleIds.delete(mapId);
    if (changed) {
      // Reset trader filter if the previously chosen trader doesn't appear on this map.
      const traders = Array.isArray(data?.traders) ? data.traders : [];
      if (mapTraderFilter !== "all" && !traders.includes(mapTraderFilter)) {
        mapTraderFilter = "all";
      }
      if (!silentRevalidate) {
        mapSelectedPinKey = null;
        mapSelectedZoneIdx = 0;
        mapSelectedExtractId = null;
        mapSelectedTransitId = null;
        mapOpenCluster = null;
        mapViewState.fitted = false;
      }
    }
  } catch (err) {
    if (!silentRevalidate) mapError = `Failed to load map "${mapId}": ${err.message}`;
    changed = !silentRevalidate;
  } finally {
    mapLoadingId = null;
    if (!silentRevalidate || changed) renderMaps();
  }
}

function selectMap(id) {
  if (!id || id === mapSelectedId) return;
  mapSelectedId = id;
  mapSelectedPinKey = null;
  mapSelectedZoneIdx = 0;
  mapSelectedExtractId = null;
  mapSelectedTransitId = null;
  mapOpenCluster = null;
  mapViewState.fitted = false;
  clearMapHighlight();
  ensureMapDataLoaded(id);
}

// v2.20B: Dispatch deep link — land on Maps with the map preselected.
function openMapByName(name) {
  pendingMapName = normalizeQuestMapName(String(name || ""));
  setView("maps");
  ensureMapsLoaded();
}

// v2.29: Open run — the Dispatch → Maps handoff. What crosses is
// the map name only: the run is a derivation (the sweep), not an
// object Dispatch assembles, so there is no scope to apply.
// v2.29.3: there IS view state to reset, though — see the audit
// note inside. (Pre-v2.29 this also forced the map back to
// run-plan scope; the scope toggle it served is deleted.)
function setupRun(mapName) {
  const name = normalizeQuestMapName(String(mapName || ""));
  if (!name) return;
  // v2.29.3 handoff audit: the derivation was never the problem —
  // from a clean state the Maps rail + pins already cover the full
  // sweep pool set-for-set (verified Factory 12/12, Streets 13/13).
  // What broke the owner's "Open run shows everything doable" was
  // leftover Maps view state surviving the handoff: a trader
  // filter set on Maps earlier silently kept filtering the run
  // (reproduced: filter=Jaeger → Customs showed 3 of 11 quests,
  // 1 canvas pin), and collapsed rail groups / a pin highlight
  // from earlier browsing stayed in force. The handoff now lands
  // Maps in a deterministic state: no trader filter, nothing
  // collapsed, nothing highlighted. (The quests-layer toggle is a
  // deliberate display pref with its own "layer is off" rail
  // message — not the handoff's to override.)
  mapTraderFilter = "all";
  mapCollapsedQuests.clear();
  mapCollapsedClusters.clear();
  clearMapHighlight();
  pendingMapName = name;
  setView("maps");
  ensureMapsLoaded();
  // When the maps list is already loaded, ensureMapsLoaded skips the
  // block that consumes pendingMapName — resolve the target here.
  const list = Array.isArray(mapsList?.maps) ? mapsList.maps : [];
  if (mapsListLoaded && list.length) {
    const target = list.find((m) => m.available !== false
      && String(m.name || "").toLowerCase() === name.toLowerCase());
    pendingMapName = "";
    if (target && target.id !== mapSelectedId) selectMap(target.id);
    else renderMaps();
  }
}

function clearMapHighlight() {
  mapHighlightQuestKeys.clear();
  mapHighlightLabel = "";
}

function shortMapName(name) {
  const s = String(name || "");
  if (s === "Streets of Tarkov") return "Streets";
  if (s === "Ground Zero") return "G. Zero";
  if (s === "The Labyrinth") return "Labyrinth";
  return s;
}

// Phase 4: ONE abbreviated row of pills in the 38px context bar — every map
// directly reachable, no scrolling switcher, no dropdown. Name + ready count;
// LEV detail stays in Dispatch.
function renderMapsSwitcher() {
  const el = $("#maps-switcher");
  if (!el) return;
  if (mapsListLoading && !mapsList) {
    el.innerHTML = `<span class="legend-empty">Loading maps…</span>`;
    return;
  }
  if (mapsListError) {
    el.innerHTML = `<span class="legend-empty">${esc(mapsListError)}</span>`;
    return;
  }
  const list = Array.isArray(mapsList?.maps) ? mapsList.maps : [];
  if (!list.length) {
    el.innerHTML = `<span class="legend-empty">No maps configured.</span>`;
    return;
  }
  const byName = new Map(list.map((m) => [String(m.name || m.id), m]));
  const seen = new Set();
  const pills = [];
  for (const e of computeMaps()) {
    const m = byName.get(e.map);
    if (!m || m.available === false || seen.has(m.id)) continue;
    seen.add(m.id);
    const tip = `${e.map} · ${e.runnable.length} ready · LEV ${Number(e.importance || 0).toFixed(1)} · +${Number(e.unlock_sum || 0)} unlocks`;
    pills.push({ m, count: e.runnable.length, tip });
  }
  const rest = list
    .filter((m) => m.available !== false && !seen.has(m.id))
    .sort((a, b) => String(a.name || a.id).localeCompare(String(b.name || b.id)));
  for (const m of rest) {
    const cnt = Number(m.active_quest_count || 0);
    pills.push({ m, count: cnt, tip: `${m.name || m.id} · ${cnt} active` });
  }
  const soon = list.filter((m) => m.available === false);
  const pillHtml = pills.map(({ m, count, tip }) => {
    const id = String(m.id || "");
    const name = String(m.name || id);
    const isSel = id === mapSelectedId;
    return `<button type="button" class="map-pill${isSel ? " on" : ""}" style="${mapAccentStyle(name)}" data-select-map="${esc(id)}" aria-pressed="${isSel ? "true" : "false"}" title="${esc(tip)}">
      <span class="map-pill-name">${esc(shortMapName(name))}</span>
      <span class="map-pill-count num">${count}</span>
    </button>`;
  }).join("");
  const soonHtml = soon.map((m) => {
    const name = String(m.name || m.id);
    return `<span class="map-pill is-unavailable" title="${esc(name)} — coming soon"><span class="map-pill-name">${esc(shortMapName(name))}</span><span class="map-soon-tag">Soon</span></span>`;
  }).join("");
  const switcherHtml = pillHtml + soonHtml;
  if (switcherHtml === lastMapsSwitcherSig) return;
  atomicReplaceHtml(el, switcherHtml);
  lastMapsSwitcherSig = switcherHtml;

  el.querySelectorAll("[data-select-map]").forEach((btn) => {
    btn.addEventListener("click", () => selectMap(btn.dataset.selectMap));
  });
}

// Phase 4: BRING summary pinned at top of the right rail — compact header
// with category counts and checked progress; expands into the Read-Do checklist.
function renderMapsPackSummary(entry, plan) {
  const groups = buildPackGroups(entry, { quests: plan.split.bringQuests, obtainQuests: plan.split.runQuests });
  let total = 0;
  let checkedTotal = 0;
  for (const g of groups) {
    const kindCls = g.kind === "keys" ? "key" : g.kind === "markers" ? "marker" : g.kind;
    for (const e of g.entries) {
      total += 1;
      if (packedItems.has(`${entry.map}|${kindCls}|${e.name}`)) checkedTotal += 1;
    }
  }
  const parts = groups.map((g) => `<span class="num">${g.entries.length}</span> ${esc(g.kind === "obtain" ? "obtain" : g.label.toLowerCase())}`);
  const summary = parts.length ? parts.join(" · ") : "Nothing to bring";
  const checkedBadge = total ? `<span class="pack-checked-badge num">${checkedTotal}/${total}</span>` : "";
  return `<div class="pack-strip is-summary is-rail-checklist">
    <div class="pack-summary-row">
      <button type="button" class="pack-summary-main" data-map-bring-toggle aria-expanded="false" title="Expand Bring Read-Do checklist">
        <span class="pack-label ${groups.length ? "alert" : ""}">Bring</span>
        ${checkedBadge}
        <span class="pack-summary-text">${summary}</span>
        <span class="pack-toggle-caret">▸</span>
      </button>
      ${mapHighlightLabel ? `<button type="button" class="pack-clear-highlight" data-map-pack-clear="1">Lit: ${esc(mapHighlightLabel)} ×</button>` : ""}
    </div>
  </div>`;
}

// v2.20B: the Maps pack strip — the shared buildPackGroups
// derivation, BRING's single home since v2.29.
// v2.22: shut by default — the summary above takes its place until
// the player expands it; the choice persists (see persistCollapsePrefs).
function renderMapsPack() {
  const el = $("#maps-pack");
  if (!el) return;
  const data = currentMapData();
  const name = String(data?.map?.name || "");
  const entry = name ? computeMaps().find((m) => m.map === name) : null;
  if (!entry || !entry.runnable.length) {
    if (lastMapsPackSig !== "") {
      el.innerHTML = "";
      lastMapsPackSig = "";
    }
    return;
  }
  // v2.29: BRING derives from the run — one scope, always.
  const plan = mapRunPlan(name);
  const packHtml = !mapsBringOpen
    ? renderMapsPackSummary(entry, plan)
    : renderPackStrip(entry, {
        variant: "maps",
        quests: plan.split.bringQuests,
        obtainQuests: plan.split.runQuests,
        scopeLabel: `Full sweep · ${plan.split.runQuests.length} ${plan.split.runQuests.length === 1 ? "quest" : "quests"}${plan.split.skipped.length ? ` · ${plan.split.skipped.length} skipped` : ""}`,
      });
  if (packHtml === lastMapsPackSig) return;
  atomicReplaceHtml(el, packHtml);
  lastMapsPackSig = packHtml;
  if (mapsBringOpen) {
    el.querySelectorAll("[data-map-pack-key]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const label = btn.dataset.mapPackKey;
        if (mapHighlightLabel === label) {
          clearMapHighlight();
        } else {
          mapHighlightLabel = label;
          mapHighlightQuestKeys.clear();
          for (const k of String(btn.dataset.questKeys || "").split("|")) {
            if (k) mapHighlightQuestKeys.add(k);
          }
        }
        renderMaps();
      });
    });
    el.querySelectorAll("[data-pack]").forEach((cb) => {
      cb.addEventListener("change", () => {
        const pid = cb.dataset.pack;
        if (cb.checked) packedItems.add(pid);
        else packedItems.delete(pid);
        renderMapsPack();
      });
    });
    el.querySelectorAll("[data-pack-more]").forEach((btn) => {
      btn.addEventListener("click", () => {
        expandedPackKinds.add(btn.dataset.packMore);
        renderMapsPack();
      });
    });
  }
  el.querySelectorAll("[data-map-bring-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      mapsBringOpen = !mapsBringOpen;
      persistCollapsePrefs();
      renderMapsPack();
    });
  });
  const clearBtn = el.querySelector("[data-map-pack-clear]");
  if (clearBtn) {
    clearBtn.addEventListener("click", () => {
      clearMapHighlight();
      renderMaps();
    });
  }
}

function renderMapsFilters(data) {
  const el = $("#maps-filters");
  if (!el) return;
  const traders = Array.isArray(data?.traders) ? data.traders : [];
  const pinCount = Array.isArray(data?.pins) ? data.pins.length : 0;
  const extractCount = Array.isArray(data?.extracts) ? data.extracts.length : 0;
  const transitCount = Array.isArray(data?.transits) ? data.transits.length : 0;
  // v2.29: the v2.26 scope toggle is deleted — there is one scope
  // (the sweep). In its place the filters bar carries the run line:
  // how many quests the run holds and how many are skipped, so the
  // scope is stated, not chosen.
  const scopeName = String(data?.map?.name || "");
  const scopePlan = scopeName ? mapRunPlan(scopeName) : null;
  const scopeGroupHtml = scopePlan ? `<div class="maps-filter-group">
      <div class="maps-filter-label">Run</div>
      <div class="maps-scope-note">Sweep · <span class="num">${scopePlan.split.runQuests.length}</span> ${scopePlan.split.runQuests.length === 1 ? "quest" : "quests"}${scopePlan.split.skipped.length ? ` · <span class="num">${scopePlan.split.skipped.length}</span> skipped` : ""}</div>
    </div>` : "";

  const traderChipsHtml = traders.length
    ? `<button type="button" class="maps-trader-chip all-chip${mapTraderFilter === "all" ? " on" : ""}" data-map-trader="all">All</button>` +
      traders.map((t) => {
        const active = mapTraderFilter === t;
        return `<button type="button" class="maps-trader-chip${active ? " on" : ""}" data-map-trader="${esc(t)}" aria-pressed="${active ? "true" : "false"}">${renderTraderDot(t)}<span>${esc(t)}</span></button>`;
      }).join("")
    : `<span class="faint" style="font-size:11.5px">No active quests on map</span>`;

  el.innerHTML = `<div class="maps-filter-group">
      <div class="maps-filter-label">Layers</div>
      <div class="maps-layer-toggles">
        <button type="button" class="maps-layer-btn${mapShowQuests ? " on" : ""}" data-map-layer="quests" aria-pressed="${mapShowQuests ? "true" : "false"}">
          <span class="maps-layer-left"><span class="maps-swatch maps-swatch-quest" aria-hidden="true"></span><span>Quests (<span class="num">${pinCount}</span>)</span></span>
          <span class="maps-layer-state">${mapShowQuests ? "On" : "Off"}</span>
        </button>
        <button type="button" class="maps-layer-btn${mapShowExtracts ? " on" : ""}" data-map-layer="extracts" aria-pressed="${mapShowExtracts ? "true" : "false"}">
          <span class="maps-layer-left"><span class="maps-swatch maps-swatch-extract" aria-hidden="true"></span><span>Extracts (<span class="num">${extractCount}</span>)</span></span>
          <span class="maps-layer-state">${mapShowExtracts ? "On" : "Off"}</span>
        </button>
        <button type="button" class="maps-layer-btn${mapShowTransits ? " on" : ""}" data-map-layer="transits" aria-pressed="${mapShowTransits ? "true" : "false"}">
          <span class="maps-layer-left"><span class="maps-swatch maps-swatch-transit" aria-hidden="true"></span><span>Transits (<span class="num">${transitCount}</span>)</span></span>
          <span class="maps-layer-state">${mapShowTransits ? "On" : "Off"}</span>
        </button>
      </div>
    </div>
    ${scopeGroupHtml}
    <div class="maps-filter-group">
      <div class="maps-filter-label">Trader</div>
      <div class="maps-trader-chips">${traderChipsHtml}</div>
    </div>`;

  el.querySelectorAll("[data-map-layer]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const layer = btn.dataset.mapLayer;
      if (layer === "quests") {
        mapShowQuests = !mapShowQuests;
        if (!mapShowQuests) mapSelectedPinKey = null;
      } else if (layer === "extracts") {
        mapShowExtracts = !mapShowExtracts;
        if (!mapShowExtracts) mapSelectedExtractId = null;
      } else if (layer === "transits") {
        mapShowTransits = !mapShowTransits;
        if (!mapShowTransits) mapSelectedTransitId = null;
      }
      // v2.20B: the toggles persist their own state from here.
      persistMapLayerPrefs();
      renderMapsContent(currentMapData());
    });
  });

  el.querySelectorAll("[data-map-trader]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const t = btn.dataset.mapTrader || "all";
      mapTraderFilter = mapTraderFilter === t && t !== "all" ? "all" : t;
      mapSelectedPinKey = null;
      renderMapsContent(currentMapData());
    });
  });

}

// v2.28: artwork-group controls — Factory's floor selector (one floor
// at a time, Ground by default) and Reserve's Bunkers toggle (shown by
// default). They live as an overlay in the map viewport's corner, NOT
// in the filters bar: a bar group made the toolbar wrap and cost the
// canvas ~70px of height on Factory (DOM-measured), which the v2.28
// footprint constraint forbids. Rendered only on maps whose shipped
// artwork carries the groups.
function renderMapArtworkControls() {
  const el = $("#map-artwork-controls");
  if (!el) return;
  if (mapSelectedId === "factory") {
    el.classList.remove("hidden");
    el.innerHTML = `<span class="map-artwork-label">Floor</span>` +
      FACTORY_FLOOR_GROUPS.map(([id, label]) =>
        `<button type="button" class="map-artwork-btn${mapFactoryFloor === id ? " on" : ""}" data-map-floor="${esc(id)}" aria-pressed="${mapFactoryFloor === id ? "true" : "false"}">${esc(label)}</button>`).join("");
  } else if (mapSelectedId === "reserve") {
    el.classList.remove("hidden");
    el.innerHTML = `<button type="button" class="map-artwork-btn${mapReserveBunkers ? " on" : ""}" data-map-bunkers aria-pressed="${mapReserveBunkers ? "true" : "false"}" title="Show or hide the bunker interiors drawn under the Reserve base map">Bunkers ${mapReserveBunkers ? "shown" : "hidden"}</button>`;
  } else {
    el.classList.add("hidden");
    el.innerHTML = "";
    return;
  }
  el.querySelectorAll("[data-map-floor]").forEach((btn) => {
    btn.addEventListener("click", () => {
      mapFactoryFloor = btn.dataset.mapFloor || "Ground_Floor";
      applyMapArtworkGroups();
      renderMapArtworkControls();
    });
  });
  el.querySelectorAll("[data-map-bunkers]").forEach((btn) => {
    btn.addEventListener("click", () => {
      mapReserveBunkers = !mapReserveBunkers;
      applyMapArtworkGroups();
      renderMapArtworkControls();
    });
  });
}

function collectGroupObjectives(groupPins) {
  const seen = new Set();
  const out = [];
  for (const p of groupPins) {
    const objs = Array.isArray(p.objectives) ? p.objectives : [];
    for (const o of objs) {
      const okey = o?.id ? `id:${o.id}` : `text:${o?.text || ""}`;
      if (seen.has(okey)) continue;
      seen.add(okey);
      out.push(o);
    }
  }
  return out;
}

function buildLegendHonestyTags(groupPins, leadPin) {
  const tags = [];
  const seenLabels = new Set();
  const addTag = (label, cls, title = "") => {
    const k = `${cls}:${label}`;
    if (seenLabels.has(k)) return;
    seenLabels.add(k);
    const titleAttr = title ? ` title="${esc(title)}"` : "";
    tags.push(`<span class="${cls}"${titleAttr}>${esc(label)}</span>`);
  };

  const objs = collectGroupObjectives(groupPins);
  const allPossible = groupPins.every((p) => p.possible === true);
  const anyMixed = groupPins.some((p) => p.location_kind === "mixed");
  const anyPossible = groupPins.some((p) => p.has_possible === true);

  if (anyMixed) {
    addTag("exact + possible", "legend-mixed-tag", "Exact visit zone + possible item spawn at same spot");
  }

  let hasSpecificCountTag = false;
  for (const o of objs) {
    const pCnt = Number(o?.possible_count || 0);
    const eCnt = Number(o?.exact_count || 0);
    const reqCnt = Number(o?.count) > 0 ? Number(o.count) : 0;
    if (pCnt > 1) {
      hasSpecificCountTag = true;
      if (reqCnt > 0 && reqCnt < pCnt) {
        addTag(`${reqCnt} of ${pCnt} possible`, "legend-possible-tag", `Possible locations — only ${reqCnt} active per raid`);
      } else {
        addTag(`${pCnt} possible`, "legend-possible-tag", "Possible spawn locations — only 1 is active per raid");
      }
    } else if (pCnt === 1 && eCnt === 0 && !anyMixed) {
      hasSpecificCountTag = true;
      addTag("possible spawn", "legend-possible-tag", "Single possible spawn point from tarkov.dev");
    } else if (eCnt > 1 && reqCnt === 1) {
      hasSpecificCountTag = true;
      addTag(`any 1 of ${eCnt} zones`, "legend-zone-tag", "Complete any 1 of these zones");
    } else if (reqCnt > 1 && eCnt > 0 && eCnt < reqCnt) {
      hasSpecificCountTag = true;
      addTag(`${eCnt} ${eCnt === 1 ? "zone" : "zones"} for ${reqCnt} required`, "legend-warn-tag", "tarkov.dev lists fewer zone pins than the objective count");
    }
  }

  if (!hasSpecificCountTag && groupPins.length > 1) {
    if (allPossible) {
      addTag(`1 of ${groupPins.length} possible`, "legend-possible-tag", "Possible spawn locations — only 1 is active per raid");
    } else {
      addTag(`${groupPins.length} zones`, "legend-zone-tag", "Click row repeatedly to cycle zones");
    }
  } else if (!hasSpecificCountTag && anyPossible && !anyMixed) {
    addTag("possible spawn", "legend-possible-tag", "Single possible spawn point from tarkov.dev");
  }

  if (objs.length > 1 && groupPins.length === 1) {
    addTag(`${objs.length} objectives`, "legend-multi-tag", "Co-located objectives share this pin");
  }
  if (leadPin.multi_map) {
    addTag("Multi-map", "legend-multi-tag");
  }
  return tags;
}

function buildPinTooltipSub(pin) {
  const parts = [];
  if (pin.trader) parts.push(pin.trader);
  if (pin.objective_text) parts.push(pin.objective_text);
  let sub = parts.join(" — ");
  const objs = Array.isArray(pin.objectives) ? pin.objectives : [];
  let extra = "";
  if (pin.location_kind === "mixed") {
    extra = "Exact zone + possible spawn";
  } else if (pin.possible === true) {
    const possObj = objs.find((o) => Number(o?.possible_count || 0) > 0);
    const pCnt = Number(possObj?.possible_count || 0);
    const reqCnt = Number(possObj?.count) > 0 ? Number(possObj.count) : 0;
    if (pCnt > 1) {
      extra = reqCnt > 0 && reqCnt < pCnt
        ? `Possible spawn — ${reqCnt} of ${pCnt} candidates`
        : `Possible spawn — ${pCnt} candidates`;
    } else {
      extra = "Possible spawn";
    }
  } else {
    const anyObj = objs.find((o) => Number(o?.exact_count || 0) > 1 && Number(o?.count) === 1);
    if (anyObj) {
      extra = `any 1 of ${Number(anyObj.exact_count)} zones`;
    }
  }
  if (extra) {
    sub = sub ? `${sub} · ${extra}` : extra;
  }
  return sub;
}

// v2.29: the map's Lead quests come from the sweep split itself
// (split.leadKeys — the top-3 non-passive, non-conditional quests
// by the run's one leverage comparator). Pins for these render
// amber; everything else is muted slate. There is exactly ONE
// derivation of the Lead set now: sweepSplit.

// v2.28: the Maps rail speaks Dispatch's language — one structured
// digest per quest (the same server-built q.digest Dispatch shows),
// never the full objective prose list. Fallback mirrors questDigest:
// the shortened first objective, labeled as nothing more than it is.
function mapQuestDigest(qg, q) {
  if (q) {
    const d = questDigest(q);
    if (d) return d;
  }
  for (const g of qg?.groups || []) {
    const objs = collectGroupObjectives(g.pins || []);
    const first = objs.find((o) => String(o?.text || "").trim());
    if (first) {
      const t = String(first.text).trim();
      return t.length > 90 ? `${t.slice(0, 90).trimEnd()}…` : t;
    }
  }
  return "";
}

// v2.29: pin declutter (Track C). At fit zoom, pins whose centres
// land within a pin width of each other stack invisibly — the top
// pin hides the rest, and a hidden pin's quest reads as one stop
// when it is two. The fix is render-only: pins NEVER move off their
// true coordinates. Overlapping pins form a cluster that renders
// as one count badge at the member centroid; clicking the badge
// fans the member pins out around it (a CSS translate in
// applyMapTransform); zooming in dissolves clusters. The cluster
// math is anchored to the fitted transform — the view the run is
// planned from.
function mapFitTransform() {
  const viewport = $("#map-viewport");
  const baseW = mapViewState.baseW || 1000;
  const baseH = mapViewState.baseH || 1000;
  const vw = viewport?.clientWidth || 0;
  const vh = viewport?.clientHeight || 0;
  if (vw <= 0 || vh <= 0) return { scale: 1, tx: 0, ty: 0, baseW, baseH };
  const pad = 20;
  const availW = Math.max(100, vw - pad * 2);
  const availH = Math.max(100, vh - pad * 2);
  const fit = Math.min(availW / baseW, availH / baseH);
  const minScale = Math.max(0.2, Math.min(0.5, fit * 0.85));
  const scale = mapClamp(fit, minScale, mapViewState.maxScale || 6);
  return { scale, tx: (vw - baseW * scale) / 2, ty: (vh - baseH * scale) / 2, baseW, baseH };
}

// Returns a Map from pin object -> { id, cx, cy, fanX, fanY } for
// pins in a multi-group cluster (singletons are absent). Pins of
// one legend group never cluster with each other — they already
// share a number and cycle.
function computePinClusters(pins) {
  const ft = mapFitTransform();
  const pts = [];
  for (const p of pins) {
    const x = ft.tx + Number(p.x) * ft.baseW * ft.scale;
    const y = ft.ty + Number(p.y) * ft.baseH * ft.scale;
    if (Number.isFinite(x) && Number.isFinite(y)) {
      pts.push({ pin: p, key: mapPinKey(p), x, y });
    }
  }
  const parent = pts.map((_, i) => i);
  const find = (i) => {
    while (parent[i] !== i) {
      parent[i] = parent[parent[i]];
      i = parent[i];
    }
    return i;
  };
  for (let i = 0; i < pts.length; i++) {
    for (let j = i + 1; j < pts.length; j++) {
      if (pts[i].key === pts[j].key) continue;
      const dx = pts[i].x - pts[j].x;
      const dy = pts[i].y - pts[j].y;
      if (dx * dx + dy * dy < 24 * 24) {
        const ra = find(i);
        const rb = find(j);
        if (ra !== rb) parent[ra] = rb;
      }
    }
  }
  const byRoot = new Map();
  pts.forEach((pt, i) => {
    const r = find(i);
    if (!byRoot.has(r)) byRoot.set(r, []);
    byRoot.get(r).push(pt);
  });
  const out = new Map();
  for (const members of byRoot.values()) {
    if (members.length < 2) continue;
    if (new Set(members.map((m) => m.key)).size < 2) continue;
    const id = members.map((m) => `${m.key}:${m.pin.zone_index || 1}`).sort().join("|");
    const cx = members.reduce((s, m) => s + Number(m.pin.x), 0) / members.length;
    const cy = members.reduce((s, m) => s + Number(m.pin.y), 0) / members.length;
    // Arrange fanned members with >=34px spacing so even a selected pin
    // (24px * 1.24 = ~30px) never overlaps a neighbor's click target.
    const spacing = 34;
    const offsets = [];
    if (members.length <= 8) {
      const r = Math.max(34, Math.ceil((members.length * spacing) / (2 * Math.PI)));
      for (let i = 0; i < members.length; i++) {
        const ang = (i / members.length) * Math.PI * 2 - Math.PI / 2;
        offsets.push([Math.round(Math.cos(ang) * r), Math.round(Math.sin(ang) * r)]);
      }
    } else {
      let rem = members.length;
      let ringIdx = 0;
      while (rem > 0) {
        const r = 42 + ringIdx * spacing;
        const cap = Math.max(6, Math.floor((2 * Math.PI * r) / spacing));
        const take = Math.min(rem, cap);
        for (let i = 0; i < take; i++) {
          const ang = (i / take) * Math.PI * 2 - Math.PI / 2 + (ringIdx % 2) * (Math.PI / take);
          offsets.push([Math.round(Math.cos(ang) * r), Math.round(Math.sin(ang) * r)]);
        }
        rem -= take;
        ringIdx++;
      }
    }
    members.forEach((m, idx) => {
      const [fanX, fanY] = offsets[idx];
      // Offset relative to each member's TRUE left/top so fanned pins
      // form a uniform non-overlapping ring around the cluster centroid.
      const basePxX = ft.tx + Number(m.pin.x) * ft.baseW * ft.scale;
      const basePxY = ft.ty + Number(m.pin.y) * ft.baseH * ft.scale;
      const centPxX = ft.tx + cx * ft.baseW * ft.scale;
      const centPxY = ft.ty + cy * ft.baseH * ft.scale;
      out.set(m.pin, {
        id,
        cx,
        cy,
        count: members.length,
        fanX: Math.round(centPxX + fanX - basePxX),
        fanY: Math.round(centPxY + fanY - basePxY),
      });
    });
  }
  return out;
}

function renderMapMarkersAndLabels(data) {
  const labelsEl = $("#map-labels-layer");
  const markersEl = $("#map-markers-layer");
  if (!markersEl) return;
  hideMapTooltip();

  // Render subtle landmark labels from the map API (the vector SVG has no baked-in text).
  if (labelsEl) {
    const labels = Array.isArray(data?.labels) ? data.labels : [];
    labelsEl.innerHTML = labels.map((lbl) => {
      const x = Number(lbl?.x);
      const y = Number(lbl?.y);
      const text = String(lbl?.text || "").trim();
      if (!text || !Number.isFinite(x) || !Number.isFinite(y)) return "";
      return `<span class="map-landmark-label" data-nx="${x}" data-ny="${y}">${esc(text)}</span>`;
    }).join("");
  }

  const pins = visibleMapPins(data);
  const extracts = visibleMapExtracts(data);
  const transits = visibleMapTransits(data);

  const extractHtml = extracts.map((ext) => {
    const x = Number(ext.x);
    const y = Number(ext.y);
    if (!Number.isFinite(x) || !Number.isFinite(y)) return "";
    const id = String(ext.id || ext.name || "");
    // v2.28: pins are colored by the curated Season 2 class, not the
    // raw dataset faction.
    const type = extractTypeOf(ext);
    const sel = id === mapSelectedExtractId ? " is-selected" : "";
    const name = String(ext.name || "Extract");
    return `<button type="button" class="map-extract ext-${esc(type)}${sel}" data-extract-id="${esc(id)}" data-nx="${x}" data-ny="${y}" aria-label="${esc(name)} extract (${esc(EXTRACT_TYPES[type].label)})"></button>`;
  }).join("");

  const transitHtml = transits.map((tr) => {
    const x = Number(tr.x);
    const y = Number(tr.y);
    if (!Number.isFinite(x) || !Number.isFinite(y)) return "";
    const id = String(tr.id || tr.destination_map || tr.name || "");
    const sel = id === mapSelectedTransitId ? " is-selected" : "";
    const fullLabel = transitLabel(tr);
    return `<button type="button" class="map-transit${sel}" data-transit-id="${esc(id)}" data-nx="${x}" data-ny="${y}" aria-label="${esc(fullLabel)}"><span class="map-transit-glyph" aria-hidden="true">⇄</span><span class="map-transit-label">${esc(fullLabel)}</span></button>`;
  }).join("");

  // v2.20B: pins are state-colored (amber = Lead quest, slate =
  // the rest of the sweep), not trader-colored — trader identity
  // lives in the rail. A pack-strip key highlight lights its
  // quests' pins and dims the rest.
  const plan = mapScopePlan(data);
  const hlSet = plan?.leadKeys || new Set();
  const hlActive = mapHighlightQuestKeys.size > 0;
  // v2.29: skipped quests' pins (visible only while the rail's
  // Skipped band is expanded) render muted, and overlapping pins
  // declutter into cluster badges — render-only; the coordinates
  // in data-nx/data-ny are never altered.
  const skippedPinSet = plan ? questKeyIdSet(plan.split.skipped) : new Set();
  const clusterByPin = computePinClusters(pins);
  const seenClusters = new Set();
  const badgeHtml = [];
  const pinHtml = pins.map((pin, idx) => {
    const x = Number(pin.x);
    const y = Number(pin.y);
    if (!Number.isFinite(x) || !Number.isFinite(y)) return "";
    const key = mapPinKey(pin);
    const num = pin.legend_number;
    const sel = key === mapSelectedPinKey ? " is-selected" : "";
    const kindCls = pin.possible === true
      ? " is-possible"
      : (pin.location_kind === "mixed" ? " has-possible" : "");
    const isHl = hlSet.has(String(pin.quest_id || ""));
    const stateCls = isHl ? " is-hl" : " is-opp";
    const color = isHl ? "var(--amber)" : "#77808d";
    let hlCls = "";
    if (hlActive) {
      hlCls = mapHighlightQuestKeys.has(String(pin.quest_id || "")) ? " is-highlighted" : " is-dimmed";
    }
    const skippedCls = skippedPinSet.has(String(pin.quest_id || "")) ? " is-skipped" : "";
    const cl = clusterByPin.get(pin);
    const clusterAttrs = cl
      ? ` data-cluster="${esc(cl.id)}" data-fan-x="${cl.fanX}" data-fan-y="${cl.fanY}"`
      : "";
    if (cl && !seenClusters.has(cl.id)) {
      seenClusters.add(cl.id);
      badgeHtml.push(`<button type="button" class="map-cluster-badge" data-nx="${cl.cx}" data-ny="${cl.cy}" data-cluster-badge="${esc(cl.id)}" aria-label="${cl.count} overlapping pins — click to fan out">${cl.count}</button>`);
    }
    const zCount = Number(pin.zone_count) > 1 ? Number(pin.zone_count) : 1;
    const zIdx = Number(pin.zone_index) >= 1 ? Number(pin.zone_index) : 1;
    const zoneSuffix = zCount > 1 ? ` (${zIdx}/${zCount})` : "";
    const kindSuffix = pin.location_kind === "mixed"
      ? " (exact + possible spawn)"
      : (pin.possible === true ? " (possible spawn)" : "");
    const label = `#${num} ${pin.quest_name || "Quest"}${zoneSuffix}${kindSuffix}`;
    return `<button type="button" class="map-pin${kindCls}${stateCls}${hlCls}${sel}${skippedCls}" data-pin-key="${esc(key)}" data-pin-idx="${idx}" data-nx="${x}" data-ny="${y}"${clusterAttrs} style="--pin-bg:${color}" aria-label="${esc(label)}">${esc(num)}</button>`;
  }).join("");

  markersEl.innerHTML = extractHtml + transitHtml + pinHtml + badgeHtml.join("");

  markersEl.querySelectorAll(".map-cluster-badge").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const cid = btn.dataset.clusterBadge;
      mapOpenCluster = mapOpenCluster === cid ? null : cid;
      applyMapTransform(false);
    });
  });

  markersEl.querySelectorAll(".map-pin").forEach((btn) => {
    const key = btn.dataset.pinKey;
    const idx = Number(btn.dataset.pinIdx);
    const pin = Number.isInteger(idx) && idx >= 0 && idx < pins.length
      ? pins[idx]
      : pins.find((p) => mapPinKey(p) === key);
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const groupPins = pins.filter((p) => mapPinKey(p) === key);
      const zoneIndex = Math.max(0, groupPins.indexOf(pin));
      selectMapPin(key, { scrollLegend: true, centerMap: false, toggle: false, zoneIndex, fromMapPin: true });
    });
    btn.addEventListener("pointerenter", () => {
      if (!pin || mapDragState) return;
      const zCount = Number(pin.zone_count) > 1 ? Number(pin.zone_count) : 1;
      const zIdx = Number(pin.zone_index) >= 1 ? Number(pin.zone_index) : 1;
      const zoneSuffix = zCount > 1 ? ` (${zIdx}/${zCount})` : "";
      const title = `#${pin.legend_number} ${pin.quest_name || ""}${zoneSuffix}`;
      const sub = buildPinTooltipSub(pin);
      showMapTooltip(btn, title, sub, "pin");
    });
    btn.addEventListener("pointerleave", hideMapTooltip);
  });

  markersEl.querySelectorAll(".map-extract").forEach((btn) => {
    const id = btn.dataset.extractId;
    const ext = extracts.find((x) => String(x.id || x.name || "") === id);
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      selectMapExtract(id, { scrollLegend: true, centerMap: false, toggle: false });
    });
    btn.addEventListener("pointerenter", () => {
      if (!ext || mapDragState) return;
      // v2.28: tooltip leads with the curated class and carries only
      // what the curation records — conditions plus requirement
      // details verbatim. The Friend's Extract line is class-level
      // (Scav class as a whole), never a claim about this extract.
      const type = extractTypeOf(ext);
      const parts = [EXTRACT_TYPES[type].note];
      if (Array.isArray(ext.conditions) && ext.conditions.length) {
        parts.push(ext.conditions.join(" · "));
      }
      if (Array.isArray(ext.requirements)) {
        for (const r of ext.requirements) {
          if (r?.detail) parts.push(String(r.detail));
        }
      }
      if (type === "scav") parts.push(FRIENDS_EXTRACT_NOTE);
      showMapTooltip(btn, ext.name || "Extract", parts.join(" · "), "extract");
    });
    btn.addEventListener("pointerleave", hideMapTooltip);
  });

  markersEl.querySelectorAll(".map-transit").forEach((btn) => {
    const id = btn.dataset.transitId;
    const tr = transits.find((x) => String(x.id || x.destination_map || x.name || "") === id);
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      selectMapTransit(id, { scrollLegend: true, centerMap: false, toggle: false });
    });
    btn.addEventListener("pointerenter", () => {
      if (!tr || mapDragState) return;
      const title = transitLabel(tr);
      const note = transitDetailNote(tr);
      const sub = note ? `Map transit · ${note}` : "Map transit";
      showMapTooltip(btn, title, sub, "transit");
    });
    btn.addEventListener("pointerleave", hideMapTooltip);
  });
}

function renderMapsLegend(data) {
  const el = $("#maps-legend-panel");
  if (!el) return;
  if (!data) {
    const emptyHtml = `<div class="legend-empty">${mapError ? esc(mapError) : "Loading legend…"}</div>`;
    if (lastMapsLegendSig !== emptyHtml) {
      el.innerHTML = emptyHtml;
      lastMapsLegendSig = emptyHtml;
    }
    return;
  }

  // v2.29: the rail IS the run. Everything below derives from the
  // one sweep split — Lead tags, Skip buttons, Conditional arming,
  // the skipped band, the ride-along band — so the rail, the pins,
  // and BRING can never disagree.
  const legendMapName = String(data?.map?.name || "");
  const plan = legendMapName ? mapRunPlan(legendMapName) : null;
  const split = plan?.split || null;
  const hlSet = plan?.leadKeys || new Set();
  const entry = plan?.entry || null;

  const questByQid = (qid) => (S?.quests || []).find((x) => String(x.key) === qid || String(x.id) === qid);
  const isConditionalQid = (qid) => !!split && split.conditional.some((c) => String(c.key) === qid || String(c.id) === qid);
  // The per-quest run control: Lead is a marker (no control);
  // Conditionals arm/disarm; everything else can be skipped.
  const runControlFor = (qid) => {
    if (!split || !qid) return "";
    if (split.leadKeys.has(qid)) {
      return `<span class="lead-tag" title="Lead — top of this map's leverage order">Lead</span>`;
    }
    const q = questByQid(qid);
    if (isConditionalQid(qid)) {
      const armed = q ? isArmed(legendMapName, q) : false;
      return `<button type="button" class="cond-toggle ${armed ? "on" : ""}" data-cond-toggle="${esc(qid)}" aria-pressed="${armed ? "true" : "false"}" title="${armed ? "Armed into the run — click to stand down" : "Arm this conditional quest into the run (adds its pins and BRING entries)"}">${armed ? "✓ Armed" : "Arm"}</button>`;
    }
    if (q) {
      return `<button type="button" class="skip-toggle" data-quest-skip="${esc(qid)}" title="Skip this quest for this map — it leaves the run until restored">Skip</button>`;
    }
    return "";
  };

  const pins = visibleMapPins(data);
  const runPins = plan ? pins.filter((p) => plan.keys.has(String(p.quest_id || ""))) : pins;
  const pinGroups = groupMapPinsByLegend(runPins);
  const unpinned = visibleMapUnpinned(data);
  const extracts = visibleMapExtracts(data);
  const transits = visibleMapTransits(data);

  // The rail groups pins BY QUEST (leverage order), each quest
  // header carrying its pin numbers together (v2.20B anatomy).
  const questBuckets = new Map();
  for (const g of pinGroups) {
    const qid = String(g.pin.quest_id || g.pin.quest_name || "");
    if (!questBuckets.has(qid)) {
      questBuckets.set(qid, {
        qid,
        quest_name: g.pin.quest_name || "",
        trader: g.pin.trader || "",
        leverage: typeof g.pin.leverage === "number" ? g.pin.leverage : null,
        groups: [],
      });
    }
    questBuckets.get(qid).groups.push(g);
  }
  const questGroups = [...questBuckets.values()].sort((a, b) => {
    const la = a.leverage ?? 0;
    const lb = b.leverage ?? 0;
    if (lb !== la) return lb - la;
    return a.quest_name.localeCompare(b.quest_name);
  });

  const renderQuestGroup = (qg) => {
    const isHl = hlSet.has(qg.qid);
    const collapseKey = `${mapSelectedId}:${qg.qid}`;
    const collapsed = mapCollapsedQuests.has(collapseKey);
    const chips = qg.groups.map(({ key, pin }) => {
      const sel = key === mapSelectedPinKey ? " is-selected" : "";
      return `<button type="button" class="legend-pin-chip${isHl ? " is-hl" : " is-opp"}${sel}" data-pin-chip="${esc(key)}" title="Show pin ${esc(pin.legend_number)} on the map — ${esc(qg.quest_name)}">${esc(pin.legend_number)}</button>`;
    }).join("");
    const levChip = qg.leverage != null
      ? `<span class="legend-lev-chip${isHl ? " is-hl" : ""}" title="Leverage">LEV <span class="num">${qg.leverage.toFixed(1)}</span></span>`
      : "";
    // v2.28: one digest row per quest. The row is the
    // click-to-target surface: clicking it selects (and re-clicking
    // cycles) the quest's pins; the number chips target single pins.
    const q = snapshotQuestFor(qg.qid);
    const wikiUrl = q ? safeUrl(q.wiki) : "";
    const digest = mapQuestDigest(qg, q);
    const seenTags = new Set();
    const mergedTags = [];
    for (const g of qg.groups) {
      for (const t of buildLegendHonestyTags(g.pins, g.pin)) {
        if (!seenTags.has(t)) {
          seenTags.add(t);
          mergedTags.push(t);
        }
      }
    }
    const questSel = qg.groups.some(({ key }) => key === mapSelectedPinKey) ? " is-selected" : "";
    const firstKey = qg.groups.length ? qg.groups[0].key : "";
    const body = collapsed ? "" : `<button type="button" class="legend-target-row${questSel}" data-pin-key="${esc(firstKey)}" data-pin-keys="${esc(qg.groups.map((g) => g.key).join(","))}" title="Show this quest's pins on the map">
        <span class="legend-target-body">
          ${digest ? `<span class="legend-digest">${esc(digest)}</span>` : ""}
          ${mergedTags.length ? `<span class="legend-tag-row">${mergedTags.join("")}</span>` : ""}
        </span>
        <span class="legend-target-hint" aria-hidden="true">◎ pins</span>
      </button>`;
    return `<div class="legend-quest-group${isHl ? " is-hl" : ""}">
      <div class="legend-quest-head">
        <button type="button" class="legend-quest-toggle" data-quest-collapse="${esc(collapseKey)}" aria-expanded="${collapsed ? "false" : "true"}">
          <span class="legend-quest-chevron">${collapsed ? "▸" : "▾"}</span>
          <span class="legend-quest-name">${esc(qg.quest_name)}</span>
        </button>
        <span class="legend-quest-meta">
          ${levChip}
          <span class="legend-trader">${esc(qg.trader)}</span>
          ${wikiUrl ? `<a class="hl-meta" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki ↗</a>` : ""}
          ${runControlFor(qg.qid)}
        </span>
      </div>
      <div class="legend-pin-chips">${chips}</div>
      ${body}
    </div>`;
  };

  // Phase 4: sourced, disambiguated server clusters (from Phase 2/3).
  // Never invent callouts or emit "N quests here".
  const runPool = plan ? plan.quests : [];
  const sourced = sourcedClustersForMap(data, runPool);
  const groupByQid = new Map(questGroups.map((qg) => [String(qg.qid || ""), qg]));
  const assignedQids = new Set();
  const sections = [];
  for (const cl of sourced) {
    const members = [];
    for (const id of cl.quest_ids) {
      const qg = groupByQid.get(id);
      if (qg && !assignedQids.has(qg.qid)) {
        assignedQids.add(qg.qid);
        members.push(qg);
      }
    }
    if (!members.length) continue;
    members.sort((a, b) => ((b.leverage ?? 0) - (a.leverage ?? 0)) || a.quest_name.localeCompare(b.quest_name));
    const maxLev = Math.max(...members.map((m) => m.leverage ?? 0));
    sections.push({
      key: `${mapSelectedId}:cluster:${cl.id}`,
      name: cl.name,
      members,
      maxLev,
      sourced: true,
    });
  }
  const unclustered = questGroups.filter((qg) => !assignedQids.has(qg.qid));

  let pinsBody = "";
  if (!mapShowQuests) {
    pinsBody = `<div class="legend-empty">Quests layer is off.</div>`;
  } else if (!pinGroups.length) {
    pinsBody = `<div class="legend-empty">${mapTraderFilter === "all" ? "No pinned quest objectives on this map." : `No pinned quests for ${esc(mapTraderFilter)}.`}</div>`;
  } else if (sections.length) {
    const clusterHtml = sections.map((sec) => {
      const collapsed = mapCollapsedClusters.has(sec.key);
      const head = `<button type="button" class="legend-cluster-head" data-cluster-collapse="${esc(sec.key)}" aria-expanded="${collapsed ? "false" : "true"}">
        <span class="legend-cluster-name">${esc(sec.name)}</span>
        <span class="legend-cluster-count num">${sec.members.length} · ${sec.maxLev.toFixed(1)} ${collapsed ? "▸" : "▾"}</span>
      </button>`;
      return `<div class="legend-cluster">${head}${collapsed ? "" : sec.members.map(renderQuestGroup).join("")}</div>`;
    }).join("");
    const restKey = `${mapSelectedId}:cluster:unzoned`;
    const restCollapsed = mapCollapsedClusters.has(restKey);
    const restHtml = unclustered.length
      ? `<div class="legend-cluster">
          <button type="button" class="legend-cluster-head is-unzoned" data-cluster-collapse="${esc(restKey)}" aria-expanded="${restCollapsed ? "false" : "true"}">
            <span class="legend-cluster-name">Unzoned / map-wide</span>
            <span class="legend-cluster-count num">${unclustered.length} ${restCollapsed ? "▸" : "▾"}</span>
          </button>
          ${restCollapsed ? "" : unclustered.map(renderQuestGroup).join("")}
        </div>`
      : "";
    pinsBody = clusterHtml + restHtml;
  } else {
    pinsBody = questGroups.map(renderQuestGroup).join("");
  }

  const unpinnedBody = unpinned.length
    ? unpinned.map((u) => {
        // v2.28: text-only rows get the same digest treatment as
        // pinned ones — the structured digest when the snapshot
        // quest is known, else the shortened first objective.
        const uq = snapshotQuestFor(String(u.quest_id || ""));
        let digest = uq ? questDigest(uq) : "";
        if (!digest && Array.isArray(u.objectives)) {
          const first = u.objectives.find((t) => String(t || "").trim());
          if (first) {
            const t = String(first).trim();
            digest = t.length > 90 ? `${t.slice(0, 90).trimEnd()}…` : t;
          }
        }
        const wikiUrl = uq ? safeUrl(uq.wiki) : "";
        const noteHtml = u.note ? `<div class="legend-note">${esc(u.note)}</div>` : "";
        const multiTag = u.multi_map ? `<span class="legend-multi-tag">Multi-map</span>` : "";
        const condTag = isConditionalQid(String(u.quest_id || "")) ? `<span class="cond-tag">Conditional</span>` : "";
        const levChip = typeof u.leverage === "number"
          ? `<span class="legend-lev-chip" title="Leverage">LEV <span class="num">${u.leverage.toFixed(1)}</span></span>`
          : "";
        return `<div class="legend-unpinned-row">
          <span class="legend-pin-top">
            <span class="legend-quest-name">${esc(u.quest_name || "")}</span>
            <span class="legend-quest-meta">${levChip}<span class="legend-trader">${esc(u.trader || "")}</span>${wikiUrl ? `<a class="hl-meta" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki ↗</a>` : ""}${runControlFor(String(u.quest_id || ""))}</span>
          </span>
          <span class="legend-tag-row">
            <span class="legend-reason-tag">${esc(u.reason_label || "No zone position data")}</span>
            ${multiTag}
            ${condTag}
          </span>
          ${digest ? `<div class="legend-digest">${esc(digest)}</div>` : ""}
          ${noteHtml}
        </div>`;
      }).join("")
    : `<div class="legend-empty">${mapTraderFilter === "all" ? "All active quests on this map have zone pins." : `No text-only quests for ${esc(mapTraderFilter)}.`}</div>`;

  // v2.29: unarmed Conditionals — listed with their condition
  // badged, OUT of pins and BRING until armed. (Armed ones render
  // inside the run above, tagged Conditional, with the same toggle
  // to stand down.)
  const unarmedConditional = split
    ? split.conditional.filter((q) => !isArmed(legendMapName, q))
    : [];
  const conditionalSection = unarmedConditional.length ? `<section class="legend-section">
      <div class="legend-head is-conditional">
        <span>Conditional — not in this run yet</span>
        <span class="num">${unarmedConditional.length}</span>
      </div>
      <div class="legend-hint">Special entry or kit conflict — arm one to add its pins and BRING entries.</div>
      ${unarmedConditional.map((q) => {
        const conflict = questConflict(q, legendMapName);
        const digest = questDigest(q);
        const levChip = hasLeverageScore(q)
          ? `<span class="legend-lev-chip" title="Leverage">LEV <span class="num">${esc(fmtLeverage(q))}</span></span>`
          : "";
        const wikiUrl = safeUrl(q.wiki);
        return `<div class="legend-unpinned-row is-conditional-row">
          <span class="legend-pin-top">
            <span class="legend-quest-name">${esc(questDisplayName(q))}</span>
            <span class="legend-quest-meta">${levChip}<span class="legend-trader">${esc(q.trader || "")}</span>${wikiUrl ? `<a class="hl-meta" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">Wiki ↗</a>` : ""}${runControlFor(q.key)}</span>
          </span>
          ${conflict ? `<span class="legend-tag-row"><span class="conflict-tag">${esc(conflict)}</span></span>` : ""}
          ${digest ? `<div class="legend-digest">${esc(digest)}</div>` : ""}
        </div>`;
      }).join("")}
    </section>` : "";

  // v2.29: the Skipped band — skipped quests are never hidden, just
  // out of the run. Expanded, their pins render on the canvas muted.
  const skippedList = split ? split.skipped : [];
  const skippedExpanded = mapSkippedOpen.has(legendMapName);
  const skippedSection = skippedList.length ? `<section class="legend-section">
      <button type="button" class="legend-head legend-band-toggle" data-skipped-band-toggle aria-expanded="${skippedExpanded ? "true" : "false"}">
        <span>Skipped for this map</span>
        <span><span class="num">${skippedList.length}</span> ${skippedExpanded ? "▾" : "▸"}</span>
      </button>
      ${skippedExpanded ? skippedList.map((q) => {
        const stale = split.staleSkipKeys.has(q.key) || (q.id && split.staleSkipKeys.has(String(q.id)));
        const digest = questDigest(q);
        const levChip = hasLeverageScore(q)
          ? `<span class="legend-lev-chip" title="Leverage">LEV <span class="num">${esc(fmtLeverage(q))}</span></span>`
          : "";
        return `<div class="legend-unpinned-row is-skipped-row">
          <span class="legend-pin-top">
            <span class="legend-quest-name">${esc(questDisplayName(q))}</span>
            <span class="legend-quest-meta">${levChip}<button type="button" class="skip-toggle is-run" data-quest-run-map="${esc(q.key)}" title="Put this quest back into the run">Run</button></span>
          </span>
          ${stale ? `<div class="legend-digest flag-amber">now the top quest on this map</div>` : (digest ? `<div class="legend-digest">${esc(digest)}</div>` : "")}
        </div>`;
      }).join("") + `<div class="skipped-actions"><button type="button" class="skip-reset-btn" data-skip-reset-map="1">Reset skips for this map</button></div>` : ""}
    </section>` : "";

  // v2.29: not-runnable quests — names only, one line. The reasons
  // live on Dispatch; the rail just keeps them visible.
  const blockedList = entry ? entry.blocked : [];
  const blockedLine = blockedList.length
    ? `<div class="legend-blocked-line">Not runnable (<span class="num">${blockedList.length}</span>): ${blockedList.map((q) => esc(questDisplayName(q))).join(" · ")}</div>`
    : "";

  // v2.29: ride-alongs (any-map quests) as a chip band — name chips
  // collapsed, digests on expand. They progress on this raid too.
  const rides = split ? split.rides : [];
  const rideSection = rides.length ? `<section class="legend-section">
      <button type="button" class="legend-head legend-band-toggle" data-ride-band-toggle aria-expanded="${mapRideBandOpen ? "true" : "false"}">
        <span>Rides along — any map</span>
        <span><span class="num">${rides.length}</span> ${mapRideBandOpen ? "▾" : "▸"}</span>
      </button>
      ${mapRideBandOpen
        ? rides.map((q) => {
            const digest = questDigest(q);
            return `<div class="legend-unpinned-row">
              <span class="legend-pin-top"><span class="legend-quest-name">${esc(questDisplayName(q))}</span></span>
              ${digest ? `<div class="legend-digest">${esc(digest)}</div>` : ""}
            </div>`;
          }).join("")
        : `<div class="opp-chips">${rides.map((q) => `<span class="opp-chip">${esc(questDisplayName(q))}</span>`).join("")}</div>`}
    </section>` : "";

  let extractsSection = "";
  if (mapShowExtracts) {
    // v2.28: extracts are presented by their curated Season 2
    // class — a type legend with per-type counts. v2.29: the rows
    // themselves sit behind a toggle (the run's rail is long; the
    // header counts and type legend stay visible).
    const typeCounts = new Map();
    for (const ext of extracts) {
      const t = extractTypeOf(ext);
      typeCounts.set(t, (typeCounts.get(t) || 0) + 1);
    }
    const typeLegend = EXTRACT_TYPE_ORDER.filter((t) => typeCounts.has(t))
      .map((t) => `<span class="legend-type-pill ext-${t}" title="${esc(EXTRACT_TYPES[t].note)}">${esc(EXTRACT_TYPES[t].label)} <span class="num">${typeCounts.get(t)}</span></span>`)
      .join("");
    const extRows = !mapExtractsOpen ? "" : (extracts.length
      ? extracts.map((ext) => {
          const id = String(ext.id || ext.name || "");
          const sel = id === mapSelectedExtractId ? " is-selected" : "";
          const type = extractTypeOf(ext);
          const conds = Array.isArray(ext.conditions) && ext.conditions.length
            ? `<div class="legend-extract-conds">${esc(ext.conditions.join(" · "))}</div>`
            : "";
          const reqTags = Array.isArray(ext.requirements) && ext.requirements.length
            ? `<span class="legend-req-tags">${ext.requirements.map((r) => {
                const inferred = String(r?.confidence || "") === "category-inference";
                const title = `${String(r?.detail || "")}${r?.source ? ` — ${String(r.source)}` : ""}`;
                return `<span class="legend-req-tag${inferred ? " is-inferred" : ""}" title="${esc(title)}">${esc(String(r?.detail || ""))}</span>`;
              }).join("")}</span>`
            : "";
          return `<button type="button" class="legend-extract-row${sel}" data-extract-id="${esc(id)}">
            <span class="legend-extract-diamond ext-${esc(type)}" aria-hidden="true"></span>
            <span class="legend-extract-body">
              <div class="legend-extract-name">${esc(ext.name || "Extract")}</div>
              ${conds}
              ${reqTags}
            </span>
            <span class="legend-type-pill ext-${esc(type)}" title="${esc(EXTRACT_TYPES[type].note)}">${esc(EXTRACT_TYPES[type].label)}</span>
          </button>`;
        }).join("")
      : `<div class="legend-empty">No extracts available for this map.</div>`);
    const seasonalNote = data?.metadata?.seasonal_rules_note
      ? `<div class="legend-extract-note">${esc(String(data.metadata.seasonal_rules_note))}</div>`
      : "";
    const friendsNote = typeCounts.has("scav")
      ? `<div class="legend-extract-note">${esc(FRIENDS_EXTRACT_NOTE)}</div>`
      : "";
    extractsSection = `<section class="legend-section">
      <button type="button" class="legend-head is-extract legend-band-toggle" data-extracts-toggle aria-expanded="${mapExtractsOpen ? "true" : "false"}">
        <span>Extracts</span>
        <span><span class="num">${extracts.length}</span> ${mapExtractsOpen ? "▾" : "▸"}</span>
      </button>
      ${typeLegend ? `<div class="legend-type-legend">${typeLegend}</div>` : ""}
      ${seasonalNote}
      ${friendsNote}
      ${extRows}
    </section>`;
  }

  let transitsSection = "";
  if (mapShowTransits) {
    const trRows = !mapTransitsOpen ? "" : (transits.length
      ? transits.map((tr) => {
          const id = String(tr.id || tr.destination_map || tr.name || "");
          const sel = id === mapSelectedTransitId ? " is-selected" : "";
          const note = transitDetailNote(tr);
          return `<button type="button" class="legend-transit-row${sel}" data-transit-id="${esc(id)}">
            <span class="legend-transit-icon" aria-hidden="true">⇄</span>
            <span class="legend-transit-body">
              <div class="legend-transit-name">${esc(transitLabel(tr))}</div>
              ${note ? `<div class="legend-transit-note">${esc(note)}</div>` : ""}
            </span>
            <span class="legend-transit-pill">Transit</span>
          </button>`;
        }).join("")
      : `<div class="legend-empty">No transits available for this map.</div>`);
    transitsSection = `<section class="legend-section">
      <button type="button" class="legend-head is-transit legend-band-toggle" data-transits-toggle aria-expanded="${mapTransitsOpen ? "true" : "false"}">
        <span>Transits</span>
        <span><span class="num">${transits.length}</span> ${mapTransitsOpen ? "▾" : "▸"}</span>
      </button>
      ${trRows}
    </section>`;
  }

  const meta = data.metadata || {};
  const metaParts = [];
  if (meta.source) metaParts.push(meta.source);
  if (meta.fetched_utc) metaParts.push(`fetched ${fmtAgo(meta.fetched_utc) || fmtTs(meta.fetched_utc)}`);

  const hasAnyPossible = mapShowQuests && runPins.some((p) => p.has_possible === true);
  const possibleKeyHtml = hasAnyPossible
    ? `<div class="legend-key-note"><span class="legend-key-swatch" aria-hidden="true"></span><span>Dashed pin = possible spawn — check candidate spots</span></div>`
    : "";

  const runCount = split ? split.runQuests.length : 0;
  const metaFootText = metaParts.join(" · ");
  const buildLegendHtml = (footText) => `<section class="legend-section">
      <div class="legend-head">
        <span>Run · <span class="num">${runCount}</span> ${runCount === 1 ? "quest" : "quests"}${skippedList.length ? ` · <span class="num">${skippedList.length}</span> skipped` : ""}</span>
        <span class="num">${mapShowQuests ? questGroups.length : 0}</span>
      </div>
      ${possibleKeyHtml}
      ${mapShowQuests && pinGroups.length ? `<div class="legend-hint">Select a quest — or its pin numbers — to highlight its pins on the map.</div>` : ""}
      ${pinsBody}
    </section>
    <section class="legend-section">
      <div class="legend-head is-unpinned">
        <span>Unpinned / Text-only</span>
        <span class="num">${unpinned.length}</span>
      </div>
      <div class="legend-hint">Missing zone position data — shown here instead of guessing a pin.</div>
      ${unpinnedBody}
    </section>
    ${conditionalSection}
    ${skippedSection}
    ${blockedLine}
    ${rideSection}
    ${extractsSection}
    ${transitsSection}
    ${metaParts.length ? `<div class="legend-meta-foot">${esc(footText)}</div>` : ""}`;
  // Gate legend DOM replacement on content, excluding ticking "fetched Xm ago" text.
  const legendSig = buildLegendHtml("");
  if (legendSig === lastMapsLegendSig) {
    if (metaParts.length) {
      const footEl = el.querySelector(".legend-meta-foot");
      if (footEl && footEl.textContent !== metaFootText) {
        footEl.textContent = metaFootText;
      }
    }
    return;
  }
  atomicReplaceHtml(el, buildLegendHtml(metaFootText));
  lastMapsLegendSig = legendSig;

  el.querySelectorAll(".legend-target-row").forEach((btn) => {
    btn.addEventListener("click", () => {
      selectMapPin(btn.dataset.pinKey, { scrollLegend: false, centerMap: true, toggle: false, cycleZone: true });
    });
  });
  el.querySelectorAll("[data-pin-chip]").forEach((btn) => {
    btn.addEventListener("click", () => {
      selectMapPin(btn.dataset.pinChip, { scrollLegend: false, centerMap: true, toggle: false, cycleZone: true });
    });
  });
  el.querySelectorAll("[data-quest-collapse]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.dataset.questCollapse;
      if (mapCollapsedQuests.has(key)) mapCollapsedQuests.delete(key);
      else mapCollapsedQuests.add(key);
      renderMapsLegend(currentMapData());
    });
  });
  el.querySelectorAll("[data-cluster-collapse]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.dataset.clusterCollapse;
      if (mapCollapsedClusters.has(key)) mapCollapsedClusters.delete(key);
      else mapCollapsedClusters.add(key);
      renderMapsLegend(currentMapData());
    });
  });
  el.querySelectorAll(".legend-extract-row").forEach((btn) => {
    btn.addEventListener("click", () => {
      selectMapExtract(btn.dataset.extractId, { scrollLegend: false, centerMap: true, toggle: false });
    });
  });
  el.querySelectorAll(".legend-transit-row").forEach((btn) => {
    btn.addEventListener("click", () => {
      selectMapTransit(btn.dataset.transitId, { scrollLegend: false, centerMap: true, toggle: false });
    });
  });
  // v2.29: run controls — Skip / restore / reset, Conditional
  // arm/disarm. Each writes its settings key, then a full Maps
  // re-render so pins, rail, and BRING reflect the run at once.
  el.querySelectorAll("[data-quest-skip]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const q = questByQid(btn.dataset.questSkip);
      if (!q || !legendMapName) return;
      setSkipped(legendMapName, q, true);
      persistRaidSkip();
      renderMaps();
    });
  });
  el.querySelectorAll("[data-quest-run-map]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const q = questByQid(btn.dataset.questRunMap);
      if (!q || !legendMapName) return;
      setSkipped(legendMapName, q, false);
      persistRaidSkip();
      renderMaps();
    });
  });
  el.querySelectorAll("[data-skip-reset-map]").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (!split || !legendMapName) return;
      for (const q of split.skipped) setSkipped(legendMapName, q, false);
      persistRaidSkip();
      renderMaps();
    });
  });
  el.querySelectorAll("[data-cond-toggle]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const q = questByQid(btn.dataset.condToggle);
      if (!q || !legendMapName) return;
      setArmed(legendMapName, q, !isArmed(legendMapName, q));
      persistRaidArmed();
      renderMaps();
    });
  });
  el.querySelectorAll("[data-skipped-band-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (mapSkippedOpen.has(legendMapName)) mapSkippedOpen.delete(legendMapName);
      else mapSkippedOpen.add(legendMapName);
      renderMaps();
    });
  });
  el.querySelectorAll("[data-ride-band-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      mapRideBandOpen = !mapRideBandOpen;
      renderMapsLegend(currentMapData());
    });
  });
  el.querySelectorAll("[data-extracts-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      mapExtractsOpen = !mapExtractsOpen;
      renderMapsLegend(currentMapData());
    });
  });
  el.querySelectorAll("[data-transits-toggle]").forEach((btn) => {
    btn.addEventListener("click", () => {
      mapTransitsOpen = !mapTransitsOpen;
      renderMapsLegend(currentMapData());
    });
  });
}

function renderMapsContent(data) {
  renderMapsFilters(data);
  const headEl = $("#maps-stage-head");
  const titleEl = $("#maps-title");
  const metaEl = $("#maps-meta");
  const imgEl = $("#map-base-img");
  const emptyEl = $("#map-empty-state");

  if (!data) {
    if (titleEl) titleEl.textContent = mapSelectedId ? mapSelectedId.replace(/-/g, " ") : "Maps";
    if (metaEl) metaEl.textContent = "";
    $("#map-attribution")?.classList.add("hidden");
    $("#map-artwork-controls")?.classList.add("hidden");
    mapSvgWantedUrl = "";
    hideInlineMapSvg();
    mapUseImgFallback = false;
    if (imgEl) imgEl.classList.add("hidden");
    if (emptyEl) {
      emptyEl.classList.remove("hidden");
      emptyEl.textContent = mapError || (mapLoadingId ? "Loading map data…" : "Select a map to view.");
    }
    const markersEl = $("#map-markers-layer");
    if (markersEl) markersEl.innerHTML = "";
    const labelsEl = $("#map-labels-layer");
    if (labelsEl) labelsEl.innerHTML = "";
    renderMapsLegend(null);
    return;
  }

  const info = data.map || {};
  const mapName = String(info.name || mapSelectedId || "Map");
  if (headEl) headEl.setAttribute("style", mapAccentStyle(mapName));
  if (titleEl) titleEl.textContent = mapName;
  // v2.28: CC BY-NC-SA 4.0 attribution for the map artwork — visible
  // whenever a map is on screen, tucked in the viewport corner.
  $("#map-attribution")?.classList.remove("hidden");
  renderMapArtworkControls();

  const visPins = visibleMapPins(data);
  const visGroups = groupMapPinsByLegend(visPins);
  const visUnpinned = visibleMapUnpinned(data);
  const metaParts = [];
  // v2.20B: the ready count shown here is the switcher pill's number —
  // both come from the same computeMaps entry, so they always agree.
  const dispatchEntry = computeMaps().find((m) => m.map === mapName);
  if (dispatchEntry) {
    metaParts.push(`${dispatchEntry.runnable.length} ${dispatchEntry.runnable.length === 1 ? "quest" : "quests"} ready`);
  }
  if (mapShowQuests) {
    if (visGroups.length !== visPins.length) {
      metaParts.push(`${visGroups.length} ${visGroups.length === 1 ? "obj" : "objs"} · ${visPins.length} pins`);
    } else {
      metaParts.push(`${visPins.length} ${visPins.length === 1 ? "pin" : "pins"}`);
    }
  } else metaParts.push("quests hidden");
  if (visUnpinned.length) metaParts.push(`${visUnpinned.length} text-only`);
  if (mapShowExtracts) metaParts.push(`${visibleMapExtracts(data).length} extracts`);
  if (mapShowTransits) metaParts.push(`${visibleMapTransits(data).length} transits`);
  if (mapTraderFilter !== "all") metaParts.push(mapTraderFilter);
  if (metaEl) metaEl.textContent = metaParts.join(" · ");

  const aspect = Number(info.aspect_ratio) > 0
    ? Number(info.aspect_ratio)
    : (Number(info.width) > 0 && Number(info.height) > 0 ? Number(info.width) / Number(info.height) : 1.03674);
  const baseW = 1000;
  const baseH = Math.round(baseW / aspect);
  const sizeChanged = mapViewState.baseW !== baseW || mapViewState.baseH !== baseH;
  mapViewState.baseW = baseW;
  mapViewState.baseH = baseH;

  const imgUrl = safeAssetUrl(info.image_url);
  if (imgUrl && /\.svg(?:[?#]|$)/i.test(imgUrl)) {
    if (imgEl) imgEl.classList.add("hidden");
    if (emptyEl) emptyEl.classList.add("hidden");
    const cached = mapSvgCache.get(imgUrl);
    if (cached && mapActiveSvg && mapSvgWantedUrl === imgUrl) {
      // Already mounted for this map.
      mapUseImgFallback = false;
    } else if (cached) {
      mapSvgWantedUrl = imgUrl;
      mountInlineMapSvg(cached, imgEl, emptyEl);
    } else {
      loadMapSvgAsset(imgUrl, mapName, imgEl, emptyEl);
    }
  } else if (imgEl && imgUrl) {
    mapSvgWantedUrl = "";
    hideInlineMapSvg();
    mapUseImgFallback = true;
    imgEl.alt = `${mapName} top-down map`;
    imgEl.classList.remove("hidden");
    if (mapLoadedImageUrl !== imgUrl) {
      mapLoadedImageUrl = imgUrl;
      imgEl.src = imgUrl;
    }
    if (emptyEl) emptyEl.classList.add("hidden");
  } else {
    mapSvgWantedUrl = "";
    hideInlineMapSvg();
    mapUseImgFallback = false;
    if (imgEl) imgEl.classList.add("hidden");
    if (emptyEl) {
      emptyEl.classList.remove("hidden");
      emptyEl.textContent = "Base map image unavailable.";
    }
  }

  renderMapMarkersAndLabels(data);
  renderMapsLegend(data);

  if (!mapViewState.fitted || sizeChanged) {
    requestAnimationFrame(() => fitMapToViewport(false));
  } else {
    applyMapTransform(false);
  }
}

function renderMaps() {
  wireMapViewportOnce();
  renderMapsSwitcher();
  renderMapsContent(currentMapData());
  renderMapsPack();
}

// ---------- Global wiring ----------
document.addEventListener("click", (e) => {
  if (openStateKey && !e.target.closest(".state-picker")) {
    openStateKey = null;
    if (activeView === "dispatch") renderDispatch();
    else if (activeView === "tasks") renderTasks();
  }
  if (searchOpen && !e.target.closest(".tb-search-wrap")) {
    closeItemResults();
  }
  if (weightsOpen && !e.target.closest(".weights-anchor")) {
    weightsOpen = false;
    if (activeView === "dispatch") renderDispatch();
  }
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    if (searchOpen) {
      closeItemResults();
    }
    if (weightsOpen) {
      weightsOpen = false;
      if (activeView === "dispatch") renderDispatch();
    }
    if (openStateKey) {
      openStateKey = null;
      if (activeView === "dispatch") renderDispatch();
      else if (activeView === "tasks") renderTasks();
    }
  }
});

function setView(view) {
  if (!view) return;
  activeView = view;
  openStateKey = null;
  weightsOpen = false;
  renderTopBar();
  renderPreRaidStrip();
  if (activeView === "dispatch") {
    renderDispatch();
  } else if (activeView === "session") {
    fetchCaptureStatus();
  } else if (activeView === "maps") {
    ensureMapsLoaded();
  } else if (activeView === "items") {
    renderItems();
  } else if (activeView === "settings") {
    renderSettings();
    fetchSettings();
    fetchCaptureStatus();
  }
  syncStickyOffsets();
  syncCapturePolling();
}

document.querySelectorAll(".tb-nav button").forEach((b) => {
  b.addEventListener("click", () => {
    setView(b.dataset.view);
  });
});

// v2.20A: parser diagnostics live in Settings now — the navbar health
// chip lands on Settings → Parser Diagnostics.
function openParserHealth() {
  setView("settings");
  requestAnimationFrame(() => {
    const target = $("#parser-health-panel");
    if (target) target.scrollIntoView({ behavior: "smooth", block: "start" });
  });
}

const healthChipEl = $("#health-chip");
if (healthChipEl) {
  healthChipEl.addEventListener("click", openParserHealth);
  healthChipEl.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      openParserHealth();
    }
  });
}

document.querySelectorAll(".lens-group button").forEach((b) => {
  b.addEventListener("click", () => {
    lens = b.dataset.lens;
    if (S) {
      renderTopBar();
      renderDispatch();
    }
  });
});

const itemCheckEl = $("#item-check");
itemCheckEl.addEventListener("input", () => {
  searchActiveIdx = -1;
  renderItemVerdict({ open: itemCheckEl.value.trim().length > 0 });
});
itemCheckEl.addEventListener("focus", () => {
  if (itemCheckEl.value.trim().length > 0 && S) {
    renderItemVerdict({ open: true });
  }
});
itemCheckEl.addEventListener("keydown", (e) => {
  if (e.key === "Escape") {
    closeItemResults();
    return;
  }
  if (!searchOpen || !searchNavEntries.length) return;
  if (e.key === "ArrowDown") {
    e.preventDefault();
    searchActiveIdx = (searchActiveIdx + 1) % searchNavEntries.length;
    renderItemVerdict({ open: true });
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    searchActiveIdx = (searchActiveIdx - 1 + searchNavEntries.length) % searchNavEntries.length;
    renderItemVerdict({ open: true });
  } else if (e.key === "Enter" && searchActiveIdx >= 0) {
    e.preventDefault();
    const picked = searchNavEntries[searchActiveIdx];
    if (picked?.kind === "item") {
      itemCheckEl.value = picked.item.name;
      searchActiveIdx = -1;
      renderItemVerdict({ open: false });
    } else if (picked?.kind === "quest") {
      openQuestFromSearch(picked.quest);
    }
  }
});

$("#refresh").addEventListener("click", async () => {
  const btn = $("#refresh");
  btn.disabled = true;
  btn.textContent = "Refreshing…";
  try {
    S = await fetchSnapshot("/api/refresh", { method: "POST" });
    questDetailCache.clear();
    await fetchQuestArt(true, { silent: true });
    await fetchQuestIndex(true);
    if (S?.capture && typeof S.capture === "object") {
      captureStatus = S.capture;
    }
    applySettingsFromSnapshot(S);
    if (lootGroups.size > 0 || lootNeedSets.size > 0) {
      try { await fetchFilteredLoot(); } catch { /* keep snapshot loot */ }
    }
    showError("");
    render();
    markMapsCacheStaleAndRevalidate();
    syncCapturePolling();
  } catch (err) {
    showError(`Refresh failed: ${err.message}`);
  } finally {
    btn.disabled = false;
    btn.textContent = "Refresh";
  }
});

// Hide broken item icons cleanly; fall back to medallion if a trader portrait fails.
document.addEventListener("error", (e) => {
  const img = e.target;
  if (!(img instanceof HTMLImageElement)) return;
  if (img.classList.contains("item-icon")) {
    img.remove();
  } else if (img.classList.contains("item-result-img")) {
    img.remove();
    const fb = e.target.parentElement?.querySelector(".item-result-fallback");
    if (fb) fb.classList.remove("hidden");
  } else if (img.classList.contains("hl-portrait")) {
    img.remove();
    const fb = e.target.parentElement?.querySelector(".hl-portrait-fallback");
    if (fb) fb.classList.remove("hidden");
  } else if (img.classList.contains("d-row-thumb-img") || img.classList.contains("qd-art-img")) {
    const wrap = img.parentElement;
    const isHero = img.classList.contains("qd-art-img");
    const init = wrap?.dataset?.traderInit || "?";
    img.remove();
    if (wrap) {
      wrap.classList.remove("has-art");
      wrap.classList.add("is-fallback");
      const fb = document.createElement("span");
      fb.className = isHero ? "qd-art-fallback" : "d-row-thumb-fallback";
      fb.setAttribute("aria-hidden", "true");
      fb.textContent = init;
      wrap.appendChild(fb);
    }
  }
}, true);

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && openQuestDetailKey) {
    e.preventDefault();
    closeQuestDetail();
  }
});

window.addEventListener("resize", syncStickyOffsets);
if (typeof ResizeObserver === "function") {
  const stickyRo = new ResizeObserver(syncStickyOffsets);
  const topbarEl = document.querySelector("header.topbar");
  const watchEl = $("#watch-for-global");
  if (topbarEl) stickyRo.observe(topbarEl);
  if (watchEl) stickyRo.observe(watchEl);
}
syncStickyOffsets();

load();
