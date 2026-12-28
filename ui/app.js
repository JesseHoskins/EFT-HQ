"use strict";

/* EFT HQ — Dispatch v1 client
 * Snapshot schema contract: GET /api/snapshot, POST /api/refresh, PATCH /api/manual.
 * All dynamic text/attributes escaped via esc(); URLs validated via safeUrl().
 */

// Exact milestone slug sets (matched via slugify(quest.name)).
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
  ready: "ready",
  almost: "almost",
  blocked: "blocked",
  turnin: "turnin",
};

// Conservative free-text patterns for deployable/marker items (no structured field in meta/fixture).
const MARKER_PATTERNS = [
  { re: /\bms\s?-?2000(?:\s+marker)?\b/i, label: "MS2000 Marker" },
  { re: /\bwi-?fi\s+camera\b/i, label: "Wi-Fi Camera" },
  { re: /\bsignal\s+jammer\b/i, label: "Signal Jammer" },
  { re: /\bleatherman\s+multitool\b|\bmultitool\b/i, label: "Multitool" },
  { re: /\bradio\s+transmitter\b|\bsacred\s+amulet\b/i, label: "Transmitter / Amulet" },
];
const GENERIC_MARKER_RE = /\b(marker|beacon|jammer|wi-?fi\s+camera)\b/i;

// Conservative passive kill/loot heuristic (documented in UI tooltip).
const ACTIVE_OBJ_RE = /\b(mark|marker|ms\s?-?2000|stash|plant|place|install|camera|jammer|beacon|locate|document|folder|package|drive|keycard|pick\s?up|visit|survive\s+and\s+extract|survive|extract\s+with|extract\s+from|find\s+the|inspect|reach|unlock|open)\b/i;
const PASSIVE_OBJ_RE = /\b(eliminate|kill|neutralize|headshot|shoot|hand\s+over|deliver|collect|obtain|find\s+in\s+raid|turn\s+in)\b/i;

let S = null;                   // latest snapshot
let activeView = "dispatch";    // "dispatch" | "tasks" | "session"
let selectedMap = null;         // current map name
let lens = "all";               // "all" | "kappa" | "lightkeeper"
let bgOpen = false;             // Background & Blocked collapsed by default
let editingNoteKey = null;      // key currently open for inline note edit
let errorTimer = null;
const packedItems = new Set();  // ephemeral pack checkboxes (not persisted)
const pendingKeys = new Set();  // quest keys with in-flight PATCH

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

function slugify(name) {
  return String(name ?? "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

function fmtDur(s) {
  if (s == null || Number.isNaN(Number(s))) return "—";
  const sec = Math.max(0, Math.round(Number(s)));
  return `${Math.floor(sec / 60)}m ${String(sec % 60).padStart(2, "0")}s`;
}

function fmtTs(s) {
  return s ? String(s).replace("T", " ").replace("Z", " UTC") : "—";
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
  return q.tstate === "blocked";
}

function isRunnableQuest(q) {
  return isLiveQuest(q) && !isBlockedQuest(q);
}

function questMapName(q) {
  return q.map || "Any / Unknown";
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

/**
 * Conservative passive kill/loot heuristic:
 * - Only applies when quest is runnable, NOT almost/turnin, NO note, unlocks === 0,
 *   does NOT match active milestone lens, has NO keys, NO detected markers.
 * - Requires at least 1 objective (trimmed/missing objectives stay in Opportunistic).
 * - Every objective must match passive kill/loot/hand-in terms and NOT match
 *   map-specific active terms (mark, stash, plant, camera, document, locate, etc.).
 */
function isPassiveQuest(q) {
  if (!isRunnableQuest(q)) return false;
  if (q.tstate === "almost" || q.tstate === "turnin") return false;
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
  if (ts === "turnin") return 0;
  if (ts === "almost") return 1;
  return 2;
}

/**
 * Deterministic High-Leverage ordering rule (documented in Band b tooltip):
 * 1. When Kappa or Lightkeeper lens is active, milestone-chain quests first.
 * 2. High-signal quests first (unlocks > 0, almost/turnin state, or non-empty note).
 * 3. unlockWeight desc.
 * 4. Tactical state priority (turnin > almost > ready/unset).
 * 5. Non-empty note first.
 * 6. Quest name asc.
 */
function compareLeverage(a, b) {
  const ma = matchesLens(a) ? 0 : 1;
  const mb = matchesLens(b) ? 0 : 1;
  if (ma !== mb) return ma - mb;

  const sig = (q) => (unlockWeight(q) > 0 || q.tstate === "almost" || q.tstate === "turnin" || !!(q.note && q.note.trim())) ? 0 : 1;
  const sa = sig(a), sb = sig(b);
  if (sa !== sb) return sa - sb;

  const ua = unlockWeight(a), ub = unlockWeight(b);
  if (ua !== ub) return ub - ua;

  const ta = tstatePriority(a.tstate), tb = tstatePriority(b.tstate);
  if (ta !== tb) return ta - tb;

  const na = a.note && a.note.trim() ? 0 : 1;
  const nb = b.note && b.note.trim() ? 0 : 1;
  if (na !== nb) return na - nb;

  return String(a.name || "").localeCompare(String(b.name || ""));
}

function compareOpportunistic(a, b) {
  const ma = matchesLens(a) ? 0 : 1;
  const mb = matchesLens(b) ? 0 : 1;
  if (ma !== mb) return ma - mb;
  const ua = unlockWeight(a), ub = unlockWeight(b);
  if (ua !== ub) return ub - ua;
  const ta = tstatePriority(a.tstate), tb = tstatePriority(b.tstate);
  if (ta !== tb) return ta - tb;
  return String(a.name || "").localeCompare(String(b.name || ""));
}

function buildUnlockChain(q) {
  const u = unlockWeight(q);
  if (!q.next_name && u === 0) return "";
  const parts = [q.name];
  const seen = new Set([String(q.name || "").toLowerCase()]);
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
    const rem = u - hops;
    return `${chainStr} (+${rem} downstream)`;
  }
  return chainStr;
}

function lastRaidByMap() {
  const out = new Map();
  for (const m of S?.maps || []) {
    if (m.last_raid_utc) out.set(m.map, m.last_raid_utc);
  }
  for (const r of S?.raids || []) {
    const m = r.map || "Any / Unknown";
    if (!r.start_utc) continue;
    const prev = out.get(m);
    if (!prev || r.start_utc > prev) out.set(m, r.start_utc);
  }
  return out;
}

/**
 * Compute ranked map summaries from S.quests (live, so optimistic tstate
 * updates immediately re-rank and update runnable counts everywhere).
 * Sort: runnable desc, unlock_sum desc, map asc.
 * Blocked quests never inflate a map's rank.
 */
function computeMaps() {
  const recency = lastRaidByMap();
  const byMap = new Map();
  for (const q of S?.quests || []) {
    if (!isLiveQuest(q)) continue;
    const m = questMapName(q);
    if (!byMap.has(m)) {
      byMap.set(m, {
        map: m,
        runnable: [],
        blocked: [],
        unlock_sum: 0,
        unlock_max: 0,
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
      entry.keyCount += (q.keys || []).length;
      entry.firCount += (q.fir_items || []).length;
      entry.markerCount += detectMarkers(q).length;
      if (matchesLens(q)) entry.milestoneCount += 1;
    }
  }
  return [...byMap.values()].sort((a, b) => {
    if (b.runnable.length !== a.runnable.length) return b.runnable.length - a.runnable.length;
    if (b.unlock_sum !== a.unlock_sum) return b.unlock_sum - a.unlock_sum;
    return a.map.localeCompare(b.map);
  });
}

// ---------- Item check (client-side only) ----------
function collectItemCheckRows() {
  const rows = [];
  const seen = new Set();
  for (const r of S?.radar || []) {
    const key = `${r.item || r.name}|${r.quest}`;
    if (seen.has(key)) continue;
    seen.add(key);
    rows.push({
      item: r.item || "",
      name: r.name || r.item || "",
      count: Number(r.count) > 0 ? Number(r.count) : 1,
      quest: r.quest || "",
      ahead: !!r.ahead,
      craft: r.craft || null,
    });
  }
  // Supplement with fir_items from active/failed quests (e.g. failed or manual-added quests).
  for (const q of S?.quests || []) {
    if (!isLiveQuest(q)) continue;
    for (const f of q.fir_items || []) {
      const key = `${f.item || f.name}|${q.name}`;
      if (seen.has(key)) continue;
      seen.add(key);
      rows.push({
        item: f.item || "",
        name: f.name || f.item || "",
        count: Number(f.count) > 0 ? Number(f.count) : 1,
        quest: q.name || "",
        ahead: false,
        blocked: isBlockedQuest(q),
        craft: null,
      });
    }
  }
  return rows;
}

function renderItemVerdict() {
  const input = $("#item-check");
  const out = $("#item-verdict");
  if (!input || !out) return;
  const query = input.value.trim().toLowerCase();
  if (!query || !S) {
    out.textContent = "";
    out.className = "verdict";
    out.removeAttribute("title");
    return;
  }
  const matches = collectItemCheckRows().filter(
    (r) => r.name.toLowerCase().includes(query) || String(r.item).toLowerCase().includes(query)
  );
  if (!matches.length) {
    out.textContent = "SAFE TO SELL";
    out.className = "verdict sell";
    const hasAhead = (S.radar || []).some((r) => r.ahead);
    out.title = hasAhead
      ? "No match in snapshot.radar (active + 1-step-ahead) or active quest fir_items."
      : "No match in active quest fir_items (snapshot.radar has no 1-step-ahead entries — check requires metadata).";
    return;
  }
  const total = matches.reduce((acc, r) => acc + r.count, 0);
  const quests = [...new Set(matches.map((r) => r.quest).filter(Boolean))];
  const shown = quests.length > 3 ? `${quests.slice(0, 3).join(", ")} (+${quests.length - 3})` : quests.join(", ");
  out.textContent = `KEEP ${total} — ${shown}`;
  out.className = "verdict keep";
  out.title = matches
    .map((m) => `${m.name} ×${m.count} — ${m.quest}${m.ahead ? " [1-step ahead]" : ""}${m.blocked ? " [blocked]" : ""}${m.craft ? ` (craft: ${m.craft.station || "Hideout"} L${m.craft.level ?? "?"})` : ""}`)
    .join("\n");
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
    const errMsg = data?.error || `HTTP ${r.status}`;
    throw new Error(errMsg);
  }
  if (data?.error) {
    throw new Error(data.error);
  }
  return data;
}

async function load(url = "/api/snapshot", opts) {
  try {
    S = await fetchSnapshot(url, opts);
    showError("");
    render();
  } catch (err) {
    showError(`Failed to load snapshot: ${err.message}`);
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
    showError("");
    render();
  } catch (err) {
    if (revertFn) revertFn();
    showError(`Save failed for "${key}": ${err.message}`);
    render();
  } finally {
    pendingKeys.delete(key);
  }
}

function setQuestTstate(key, nextState) {
  const q = (S?.quests || []).find((x) => x.key === key);
  if (!q) return;
  const prevState = Object.prototype.hasOwnProperty.call(q, "tstate") ? q.tstate : undefined;
  // Clicking the currently active tstate clears it; otherwise sets it.
  const target = prevState === nextState ? null : nextState;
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

// ---------- Rendering ----------
function render() {
  if (!S) return;
  renderTopBar();
  renderItemVerdict();
  renderDispatch();
  renderTasks();
  renderSession();
  renderFooter();
}

function renderTopBar() {
  const h = S.health || {};
  const healthEl = $("#h-health");
  healthEl.classList.toggle("bad", (h.parse_errors || 0) > 0);
  healthEl.title = `Level ${S.level?.value ?? "—"} · ${S.mode || "mode?"} · v${h.game_version || "?"} · parse errors ${h.parse_errors || 0} · unknown quests ${(h.unknown_template_ids || []).length} · last event ${fmtTs(h.last_event_utc)}`;

  const lastRaidEl = $("#h-last-raid");
  const latest = (S.raids || [])[0];
  if (latest) {
    const ago = fmtAgo(latest.start_utc);
    const dur = latest.duration_s != null ? ` ${fmtDur(latest.duration_s)}` : "";
    lastRaidEl.textContent = `Last: ${latest.map || "Unknown"}${dur}${ago ? ` · ${ago}` : ""}`;
    lastRaidEl.title = `${latest.map || "Unknown"} (${latest.side || "?"}) · ${fmtTs(latest.start_utc)} · duration ${fmtDur(latest.duration_s)}`;
    lastRaidEl.classList.remove("hidden");
  } else {
    lastRaidEl.textContent = "";
    lastRaidEl.classList.add("hidden");
  }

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
  const runTotal = (S.quests || []).filter(isRunnableQuest).length;
  const blkTotal = (S.quests || []).filter((q) => isLiveQuest(q) && isBlockedQuest(q)).length;
  $("#foot").innerHTML = `<span>Lv <span class="num">${esc(S.level?.value ?? "—")}</span> · ${esc(S.mode || "—")} · <span class="num">${runTotal}</span> runnable · <span class="num">${blkTotal}</span> blocked</span><span>Snapshot ${esc(fmtTs(S.generated_utc))} · game ${esc(h.game_version || "?")}</span>`;
}

function renderTstateControl(q) {
  const cur = q.tstate || "";
  const disabled = pendingKeys.has(q.key) ? "disabled" : "";
  return `<span class="tstate" role="group" aria-label="Quest state">${TSTATES.map((ts) => {
    const isOn = cur === ts;
    const title = isOn ? `Click to clear ${ts}` : `Set state: ${ts}`;
    return `<button type="button" data-ts="${ts}" data-key="${esc(q.key)}" class="${isOn ? "on" : ""}" title="${esc(title)}" ${disabled}>${TSTATE_LABELS[ts]}</button>`;
  }).join("")}</span>`;
}

function renderDispatch() {
  const maps = computeMaps();
  const mapListEl = $("#map-list");
  const briefEl = $("#raid-brief");

  if (!maps.length) {
    mapListEl.innerHTML = `<div class="empty-msg">No active quests in snapshot.</div>`;
    briefEl.innerHTML = `<div class="empty-msg">Run a digest or add quests to see a Raid Brief.</div>`;
    return;
  }

  if (!selectedMap || !maps.some((m) => m.map === selectedMap)) {
    selectedMap = maps[0].map;
  }

  mapListEl.innerHTML = maps.map((m) => {
    const isOn = m.map === selectedMap;
    const ago = fmtAgo(m.last_raid_utc);
    const frict = [];
    if (m.milestoneCount > 0 && lens !== "all") {
      frict.push(`<span class="frict-amber" title="${m.milestoneCount} ${esc(lens)} milestone quest(s)">${lens === "kappa" ? "K" : "LK"}:${m.milestoneCount}</span>`);
    }
    if (m.keyCount > 0) {
      frict.push(`<span class="frict-alert" title="${m.keyCount} key(s) required across runnable quests">KEY:${m.keyCount}</span>`);
    }
    if (m.markerCount > 0) {
      frict.push(`<span class="frict-alert" title="${m.markerCount} deployable/marker item(s) detected in objective text">MRK:${m.markerCount}</span>`);
    }
    if (m.firCount > 0) {
      frict.push(`<span title="${m.firCount} FiR item requirement(s) across runnable quests">FiR:${m.firCount}</span>`);
    }
    if (m.blocked.length > 0) {
      frict.push(`<span class="faint" title="${m.blocked.length} blocked quest(s) excluded from rank">blk:${m.blocked.length}</span>`);
    }
    const cls = ["map-row", isOn ? "on" : "", m.runnable.length === 0 ? "empty" : "", m.milestoneCount > 0 && lens !== "all" ? "has-milestone" : ""].filter(Boolean).join(" ");
    const unlkCls = m.unlock_sum > 0 ? "map-unlk hi" : "map-unlk";
    return `<button type="button" class="${cls}" data-map="${esc(m.map)}" title="${esc(m.map)}: ${m.runnable.length} runnable, ${m.unlock_sum} sum downstream unlocks (max ${m.unlock_max})${m.last_raid_utc ? ` · last raid ${fmtTs(m.last_raid_utc)}` : ""}">
      <div class="map-line1">
        <span class="map-name">${esc(m.map)}</span>
        <span class="map-counts">
          <span class="map-run">${m.runnable.length}</span>
          <span class="${unlkCls}">+${m.unlock_sum}</span>
        </span>
      </div>
      <div class="map-line2">
        <span class="map-frict">${frict.join("") || `<span class="faint">—</span>`}</span>
        <span class="map-recency">${esc(ago)}</span>
      </div>
    </button>`;
  }).join("");

  const cur = maps.find((m) => m.map === selectedMap) || maps[0];
  briefEl.innerHTML = renderRaidBrief(cur);
  wireDispatchEvents();
}

function renderPackStrip(mapEntry) {
  const qs = mapEntry.runnable;
  const keyMap = new Map();     // keyLabel -> questNames[]
  const markerMap = new Map();  // markerLabel -> questNames[]
  const firMap = new Map();     // itemKey -> { name, count, quests: [] }

  for (const q of qs) {
    for (const k of q.keys || []) {
      const label = String(k);
      if (!keyMap.has(label)) keyMap.set(label, []);
      const list = keyMap.get(label);
      if (!list.includes(q.name)) list.push(q.name);
    }
    for (const mk of detectMarkers(q)) {
      if (!markerMap.has(mk)) markerMap.set(mk, []);
      const list = markerMap.get(mk);
      if (!list.includes(q.name)) list.push(q.name);
    }
    for (const f of q.fir_items || []) {
      const id = f.item || f.name;
      if (!firMap.has(id)) {
        firMap.set(id, { name: f.name || f.item, count: 0, quests: [] });
      }
      const entry = firMap.get(id);
      entry.count += Number(f.count) > 0 ? Number(f.count) : 1;
      if (!entry.quests.includes(q.name)) entry.quests.push(q.name);
    }
  }

  const packChips = [];
  for (const [k, qnames] of [...keyMap.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
    const pid = `${mapEntry.map}|key|${k}`;
    const checked = packedItems.has(pid);
    packChips.push(`<label class="pack-chip kind-key ${checked ? "checked" : ""}" title="Key for: ${esc(qnames.join(", "))} (ephemeral checklist — not persisted)">
      <input type="checkbox" data-pack="${esc(pid)}" ${checked ? "checked" : ""}>
      <span>${esc(k)}</span>
    </label>`);
  }
  for (const [mk, qnames] of [...markerMap.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
    const pid = `${mapEntry.map}|marker|${mk}`;
    const checked = packedItems.has(pid);
    packChips.push(`<label class="pack-chip kind-marker ${checked ? "checked" : ""}" title="Parsed from objective text for: ${esc(qnames.join(", "))} (no structured marker field in meta; ephemeral checklist)">
      <input type="checkbox" data-pack="${esc(pid)}" ${checked ? "checked" : ""}>
      <span>${esc(mk)}</span>
    </label>`);
  }
  const watchItems = [...firMap.values()].sort((a, b) => a.name.localeCompare(b.name));
  for (const w of watchItems) {
    const pid = `${mapEntry.map}|fir|${w.name}`;
    const checked = packedItems.has(pid);
    packChips.push(`<label class="pack-chip kind-fir ${checked ? "checked" : ""}" title="FiR item for: ${esc(w.quests.join(", "))} (bring/hand-in or keep if found; ephemeral checklist)">
      <input type="checkbox" data-pack="${esc(pid)}" ${checked ? "checked" : ""}>
      <span>${esc(w.name)}</span><span class="qty">×${w.count}</span>
    </label>`);
  }

  const hasPack = packChips.length > 0;
  const hasWatch = watchItems.length > 0;
  const packHtml = hasPack
    ? packChips.join("")
    : `<span class="faint">No keys, markers, or FiR items required for runnable quests on this map.</span>`;

  const watchRow = hasWatch
    ? `<div class="pack-row">
        <div class="pack-label" title="FiR items needed by runnable quests on this map (blocked quests excluded)">Watch For</div>
        <div class="watch-list">${watchItems.map((w) => `<span class="watch-item" title="For: ${esc(w.quests.join(", "))}">${esc(w.name)} <span class="qty">×${w.count}</span></span>`).join("")}</div>
      </div>`
    : "";

  return `<div class="pack-strip">
    <div class="pack-row">
      <div class="pack-label ${keyMap.size || markerMap.size ? "alert" : ""}" title="Aggregated keys, markers (parsed from objective text), and FiR items for runnable quests. Checkboxes are ephemeral.">Pack Strip</div>
      <div class="pack-items">${packHtml}</div>
    </div>
    ${watchRow}
  </div>`;
}

function renderHighLeverageRow(q) {
  const isMs = matchesLens(q);
  const msType = questMilestone(q);
  const chain = buildUnlockChain(q);
  const wikiUrl = safeUrl(q.wiki);
  const objs = q.objectives || [];
  const keys = q.keys || [];
  const markers = detectMarkers(q);
  const firs = q.fir_items || [];
  const isEditing = editingNoteKey === q.key;

  const prepParts = [];
  if (keys.length) prepParts.push(`<span class="prep-alert">KEY: ${keys.map(esc).join(", ")}</span>`);
  if (markers.length) prepParts.push(`<span class="prep-alert" title="Parsed from objective text">BRING: ${markers.map(esc).join(", ")}</span>`);
  if (firs.length) prepParts.push(`<span class="prep-muted">FiR: ${firs.map((f) => `${esc(f.name)} ×${Number(f.count) > 0 ? Number(f.count) : 1}`).join(", ")}</span>`);

  const msLabel = msType ? `<span class="ms-tag ${isMs ? "" : "quiet"}">${msType === "kappa" ? "KAPPA" : "LK"}</span>` : "";

  const noteHtml = isEditing
    ? `<form class="note-editor" data-note-form="${esc(q.key)}">
        <input type="text" name="note" value="${esc(q.note || "")}" maxlength="1000" placeholder="Add tactical note…" autofocus>
        <button type="submit">Save</button>
        <button type="button" data-note-cancel>Cancel</button>
      </form>`
    : q.note
      ? `<div class="hl-note-line"><span class="faint">NOTE</span><span class="hl-note-text">${esc(q.note)}</span><button type="button" class="note-edit-btn" data-note-edit="${esc(q.key)}">edit</button></div>`
      : `<div class="hl-note-line"><button type="button" class="note-edit-btn" data-note-edit="${esc(q.key)}">+ note</button></div>`;

  return `<article class="hl-row ${isMs ? "is-milestone" : ""}">
    <div class="hl-top">
      <div class="hl-title-wrap">
        <span class="hl-name">${esc(q.name)}</span>
        ${msLabel}
        ${q.trader ? `<span class="hl-meta">${esc(q.trader)}</span>` : ""}
        ${q.pct != null ? `<span class="hl-pct" title="Manual completion %">${esc(q.pct)}%</span>` : ""}
        ${wikiUrl ? `<a class="hl-meta" href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">wiki</a>` : ""}
      </div>
      ${renderTstateControl(q)}
    </div>
    ${chain ? `<div class="hl-chain" title="Transitive downstream unlocks: ${unlockWeight(q)}">${esc(chain)}</div>` : ""}
    ${objs.length ? `<ul class="hl-objs">${objs.map((o) => `<li>${esc(o)}</li>`).join("")}</ul>` : ""}
    ${prepParts.length ? `<div class="hl-prep">${prepParts.join("")}</div>` : ""}
    ${noteHtml}
  </article>`;
}

function renderOpportunisticRow(q) {
  const isMs = matchesLens(q);
  const shortObj = q.objectives?.[0] || "";
  const u = unlockWeight(q);
  const keys = q.keys || [];
  const markers = detectMarkers(q);
  const flags = [];
  if (isMs) flags.push(`<span class="flag-amber">${lens === "kappa" ? "K" : "LK"}</span>`);
  if (u > 0) flags.push(`<span class="flag-amber" title="${u} downstream unlock(s)${q.next_name ? ` → ${esc(q.next_name)}` : ""}">+${u}</span>`);
  if (keys.length) flags.push(`<span class="flag-alert" title="Keys: ${esc(keys.join(", "))}">K:${keys.length}</span>`);
  if (markers.length) flags.push(`<span class="flag-alert" title="Parsed markers: ${esc(markers.join(", "))}">M:${markers.length}</span>`);
  if (q.note) flags.push(`<span class="flag-muted" title="Note: ${esc(q.note)}">note</span>`);

  const tip = [q.trader || "", shortObj, q.note ? `Note: ${q.note}` : "", q.next_name ? `Unlocks: ${q.next_name}` : ""].filter(Boolean).join(" · ");
  return `<div class="opp-row ${isMs ? "is-milestone" : ""}" title="${esc(tip)}">
    <span class="opp-name">${esc(q.name)}</span>
    <span class="opp-obj">${shortObj ? esc(shortObj) : `<span class="faint">—</span>`}</span>
    <span class="opp-flags">${flags.join("")}</span>
    ${renderTstateControl(q)}
  </div>`;
}

function renderBackgroundRow(q, kind) {
  const reason = kind === "blocked"
    ? (q.note ? `blocked · ${q.note}` : "blocked")
    : `passive · ${q.objectives?.[0] || ""}`;
  return `<div class="bg-row ${kind === "blocked" ? "is-blocked" : ""}" title="${esc(q.objectives?.join(" / ") || "")}">
    <span class="bg-name">${esc(q.name)}</span>
    <span class="bg-reason">${esc(reason)}</span>
    <span class="opp-flags">${kind === "blocked" ? `<span class="flag-alert">blk</span>` : `<span class="flag-muted">passive</span>`}</span>
    ${renderTstateControl(q)}
  </div>`;
}

function renderRaidBrief(mapEntry) {
  const activeRun = mapEntry.runnable.filter((q) => !isPassiveQuest(q));
  const passiveRun = mapEntry.runnable.filter((q) => isPassiveQuest(q));
  const sortedActive = [...activeRun].sort(compareLeverage);
  const leverage = sortedActive.slice(0, 3);
  const leverageKeys = new Set(leverage.map((q) => q.key));
  const opportunistic = activeRun.filter((q) => !leverageKeys.has(q.key)).sort(compareOpportunistic);
  const blocked = [...mapEntry.blocked].sort((a, b) => String(a.name || "").localeCompare(String(b.name || "")));
  const bgTotal = blocked.length + passiveRun.length;

  const ago = fmtAgo(mapEntry.last_raid_utc);
  const headHtml = `<div class="stage-head">
    <div class="stage-title">
      <h1>${esc(mapEntry.map)}</h1>
      ${ago ? `<span class="faint mono">${esc(ago)}</span>` : ""}
    </div>
    <div class="stage-stats">
      <span>${mapEntry.runnable.length} runnable</span>
      <span class="${mapEntry.unlock_sum > 0 ? "amber" : ""}" title="Sum of transitive downstream unlocks across runnable quests">+${mapEntry.unlock_sum} unlocks</span>
      ${blocked.length ? `<span class="alert">${blocked.length} blocked</span>` : ""}
    </div>
  </div>`;

  const packHtml = renderPackStrip(mapEntry);

  const hlHtml = `<div class="band">
    <div class="band-head">
      <span>High-Leverage Targets (${leverage.length})</span>
      <span class="band-note" title="Top 1–3 non-passive runnable quests: active milestone lens first, then high-signal (unlocks > 0, almost/turnin, or note), then unlocks desc, then turnin > almost > ready, then note, then name.">lens → signal → unlocks → state</span>
    </div>
    ${leverage.length ? leverage.map(renderHighLeverageRow).join("") : `<div class="empty-msg">No high-leverage targets on this map.${passiveRun.length ? " Passive kill/loot quests are under Background below." : ""}</div>`}
  </div>`;

  const oppHtml = opportunistic.length
    ? `<div class="band">
        <div class="band-head">
          <span>Opportunistic (${opportunistic.length})</span>
          <span class="band-note">secondary runnable quests</span>
        </div>
        ${opportunistic.map(renderOpportunisticRow).join("")}
      </div>`
    : "";

  const bgHtml = bgTotal
    ? `<div class="band bg-band ${bgOpen ? "open" : ""}">
        <button type="button" class="bg-toggle" id="bg-toggle" aria-expanded="${bgOpen ? "true" : "false"}"
          title="Blocked quests + passive kill/loot quests (no unlocks, no keys/markers/active placement terms, not almost/turnin, no note, not matching active lens).">
          <span>Background &amp; Blocked (${bgTotal}) — ${blocked.length} blocked · ${passiveRun.length} passive</span>
          <span class="num">${bgOpen ? "▾ hide" : "▸ show"}</span>
        </button>
        ${bgOpen ? `<div class="bg-body">
          ${blocked.map((q) => renderBackgroundRow(q, "blocked")).join("")}
          ${passiveRun.map((q) => renderBackgroundRow(q, "passive")).join("")}
        </div>` : ""}
      </div>`
    : "";

  return `${headHtml}${packHtml}${hlHtml}${oppHtml}${bgHtml}`;
}

function wireDispatchEvents() {
  document.querySelectorAll("#map-list .map-row").forEach((el) => {
    el.addEventListener("click", () => {
      selectedMap = el.dataset.map;
      editingNoteKey = null;
      renderDispatch();
    });
  });

  document.querySelectorAll("#raid-brief [data-pack]").forEach((cb) => {
    cb.addEventListener("change", () => {
      const id = cb.dataset.pack;
      if (cb.checked) packedItems.add(id);
      else packedItems.delete(id);
      cb.closest(".pack-chip")?.classList.toggle("checked", cb.checked);
    });
  });

  document.querySelectorAll("#raid-brief [data-ts]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      setQuestTstate(btn.dataset.key, btn.dataset.ts);
    });
  });

  document.querySelectorAll("#raid-brief [data-note-edit]").forEach((btn) => {
    btn.addEventListener("click", () => {
      editingNoteKey = btn.dataset.noteEdit;
      renderDispatch();
      const input = document.querySelector(`[data-note-form="${CSS.escape(editingNoteKey)}"] input[name="note"]`);
      if (input) input.focus();
    });
  });

  document.querySelectorAll("#raid-brief [data-note-cancel]").forEach((btn) => {
    btn.addEventListener("click", () => {
      editingNoteKey = null;
      renderDispatch();
    });
  });

  document.querySelectorAll("#raid-brief [data-note-form]").forEach((form) => {
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const key = form.dataset.noteForm;
      const val = form.querySelector('input[name="note"]').value.trim();
      const q = (S?.quests || []).find((x) => x.key === key);
      const prev = q ? q.note : undefined;
      editingNoteKey = null;
      patchManual(
        key,
        { note: val },
        () => {
          if (q) {
            if (val) q.note = val;
            else delete q.note;
          }
        },
        () => {
          if (q) {
            if (prev === undefined) delete q.note;
            else q.note = prev;
          }
        }
      );
    });
  });

  const bgBtn = $("#bg-toggle");
  if (bgBtn) {
    bgBtn.addEventListener("click", () => {
      bgOpen = !bgOpen;
      renderDispatch();
    });
  }
}

// ---------- Legacy Task Cards ----------
function renderTasks() {
  const qs = S.quests || [];
  const metaEl = $("#tasks-meta");
  if (metaEl) {
    const doneCount = qs.filter((q) => q.state === "completed").length;
    metaEl.textContent = `${qs.length} total · ${doneCount} completed`;
  }
  $("#task-list").innerHTML = qs.map((q) => {
    const pct = q.pct == null ? null : q.pct;
    const wikiUrl = safeUrl(q.wiki);
    const cls = ["task-row", q.state === "completed" ? "done" : "", q.tstate === "blocked" ? "is-blocked" : ""].filter(Boolean).join(" ");
    return `<div class="${cls}">
      <div class="task-top">
        <span class="task-title">
          <span class="task-name">${esc(q.name)}</span>
          ${q.trader ? `<span class="faint">${esc(q.trader)}</span>` : ""}
          ${q.map ? `<span class="faint">${esc(q.map)}</span>` : ""}
          <span class="faint mono">${esc(q.source)}</span>
        </span>
        <span class="task-controls">
          ${q.state !== "completed" ? renderTstateControl(q) : ""}
          ${pct != null ? `<span class="stepper"><button type="button" data-act="d10" data-key="${esc(q.key)}">−10</button><button type="button" data-act="d1" data-key="${esc(q.key)}">−1</button><span class="pct">${esc(pct)}%</span><button type="button" data-act="p1" data-key="${esc(q.key)}">+1</button><button type="button" data-act="p10" data-key="${esc(q.key)}">+10</button></span>` : `<span class="faint num">${q.state === "completed" ? "100%" : ""}</span>`}
          <label class="faint" title="Mark done"><input type="checkbox" data-act="done" data-key="${esc(q.key)}" ${q.state === "completed" ? "checked" : ""}> done</label>
          ${wikiUrl ? `<a href="${esc(wikiUrl)}" target="_blank" rel="noopener noreferrer">wiki</a>` : ""}
        </span>
      </div>
      ${q.objectives?.[0] ? `<div class="task-obj">${esc(q.objectives[0])}</div>` : ""}
      ${q.note ? `<div class="task-note">${esc(q.note)}</div>` : ""}
    </div>`;
  }).join("") || `<div class="empty-msg">No quests yet — run a digest.</div>`;

  document.querySelectorAll("#task-list [data-ts]").forEach((btn) => {
    btn.addEventListener("click", () => setQuestTstate(btn.dataset.key, btn.dataset.ts));
  });
  document.querySelectorAll("#task-list [data-act]").forEach((el) => {
    const act = el.dataset.act;
    const key = el.dataset.key;
    if (act === "done") {
      el.addEventListener("change", () => patchManual(key, { done: el.checked }));
    } else {
      el.addEventListener("click", () => patchManual(key, { delta: { d10: -10, d1: -1, p1: 1, p10: 10 }[act] }));
    }
  });
}

// ---------- Legacy Session view ----------
function renderSession() {
  const h = S.health || {};
  const runnable = (S.quests || []).filter(isRunnableQuest).length;
  const blocked = (S.quests || []).filter((q) => isLiveQuest(q) && isBlockedQuest(q)).length;
  const completed = (S.quests || []).filter((q) => q.state === "completed").length;

  const raids = (S.raids || []).map((r) => `<tr>
    <td>${esc(r.map)}</td>
    <td>${esc(r.side)}</td>
    <td class="num">${esc(fmtTs(r.start_utc))}</td>
    <td class="num">${esc(fmtDur(r.duration_s))}</td>
    <td>${r.outcome ? esc(r.outcome) : `<span class="faint">unknown</span>`}</td>
  </tr>`).join("");

  const sigs = (S.signals || []).map((s) => `<div class="${s.type === "insurance.failed" ? "sig-failed" : "sig-ok"}">· ${esc(s.type)}${s.item ? " — " + esc(s.item) : ""} <span class="faint num">${esc(fmtTs(s.ts_utc))}</span></div>`).join("");

  const unknown = h.unknown_template_ids || [];
  $("#session-body").innerHTML = `
    <div class="session-strip">
      <span><span class="k">Level</span>${esc(S.level?.value ?? "—")}</span>
      <span><span class="k">Mode</span>${esc(S.mode || "—")}</span>
      <span><span class="k">Runnable</span>${runnable}</span>
      <span><span class="k">Blocked</span>${blocked}</span>
      <span><span class="k">Completed</span>${completed}</span>
    </div>
    <div class="session-section">
      <h2>Recent raids</h2>
      ${raids ? `<table><thead><tr><th>Map</th><th>Side</th><th>Start</th><th>Duration</th><th>Outcome</th></tr></thead><tbody>${raids}</tbody></table>` : `<span class="faint">No raids parsed yet.</span>`}
    </div>
    <div class="session-section">
      <h2>Flea / insurance signals</h2>
      ${sigs || `<span class="faint">None yet.</span>`}
    </div>
    <div class="session-section">
      <h2>Parser health</h2>
      <div class="health-line">Game version: <b>${esc(h.game_version || "?")}</b></div>
      <div class="health-line">Parse errors: <b>${esc(h.parse_errors || 0)}</b></div>
      <div class="health-line">Last event: <b>${esc(fmtTs(h.last_event_utc))}</b></div>
      <div class="health-line">Unknown quest ids (dataset lag): <b>${unknown.length}</b></div>
      ${unknown.length ? `<div class="faint mono" style="word-break:break-all;margin-top:4px">${unknown.map(esc).join(", ")}</div>` : ""}
    </div>`;
}

// ---------- Top bar wiring ----------
document.querySelectorAll(".tb-nav button").forEach((b) => {
  b.addEventListener("click", () => {
    activeView = b.dataset.view;
    renderTopBar();
  });
});

document.querySelectorAll(".lens-group button").forEach((b) => {
  b.addEventListener("click", () => {
    lens = b.dataset.lens;
    if (S) {
      renderTopBar();
      renderDispatch();
    }
  });
});

$("#item-check").addEventListener("input", renderItemVerdict);

$("#refresh").addEventListener("click", async () => {
  const btn = $("#refresh");
  btn.disabled = true;
  btn.textContent = "…";
  try {
    S = await fetchSnapshot("/api/refresh", { method: "POST" });
    showError("");
    render();
  } catch (err) {
    showError(`Refresh failed: ${err.message}`);
  } finally {
    btn.disabled = false;
    btn.textContent = "Refresh";
  }
});

load();
