"use strict";
let S = null; // snapshot

const $ = (s) => document.querySelector(s);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const fmtDur = (s) => (s == null ? "—" : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`);
const fmtTs = (s) => (s ? s.replace("T", " ").replace("Z", " UTC") : "—");

async function load(url = "/api/snapshot", opts) {
  const r = await fetch(url, opts);
  S = await r.json();
  if (S.error) { $("#foot").textContent = "Error: " + S.error; return; }
  render();
}

async function patch(key, body) {
  await load("/api/manual", {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ key, ...body }),
  });
}

function activeQuests() {
  return (S.quests || []).filter((q) => q.state === "active" || q.state === "failed");
}

function render() {
  $("#h-level").textContent = "Level " + (S.level?.value ?? "—") + (S.level?.source === "log" ? " (logs)" : "");
  $("#h-mode").textContent = S.mode || "";
  const h = S.health || {};
  const healthEl = $("#h-health");
  healthEl.textContent = "●";
  healthEl.classList.toggle("bad", (h.parse_errors || 0) > 0);
  healthEl.title = `v${h.game_version || "?"} · parse errors ${h.parse_errors || 0} · unknown quests ${(h.unknown_template_ids || []).length} · last event ${fmtTs(h.last_event_utc)}`;
  $("#foot").textContent = `Snapshot ${fmtTs(S.generated_utc)} · last log event ${fmtTs(h.last_event_utc)} · game ${h.game_version || "?"}`;
  renderNext();
  renderTasks();
  renderRadar();
  renderSession();
}

// ---------- Next Raid ----------
function renderNext() {
  const byMap = new Map();
  for (const q of activeQuests()) {
    const m = q.map || "Any / Unknown";
    if (!byMap.has(m)) byMap.set(m, []);
    byMap.get(m).push(q);
  }
  const rows = [...byMap.entries()].sort((a, b) => b[1].length - a[1].length);
  $("#map-list").innerHTML = rows
    .map(([m, qs]) => `<div class="maprow" data-map="${esc(m)}"><span class="mname">${esc(m)}</span><span class="badge">${qs.length} quest${qs.length === 1 ? "" : "s"}</span></div>`)
    .join("") || `<div class="panel">No active quests.</div>`;
  document.querySelectorAll(".maprow").forEach((el) =>
    el.addEventListener("click", () => showLoadout(el.dataset.map, byMap.get(el.dataset.map) || []))
  );
}

function showLoadout(map, qs) {
  const keys = [...new Set(qs.flatMap((q) => q.keys || []))];
  const fir = qs.flatMap((q) => (q.fir_items || []).map((f) => ({ ...f, quest: q.name })));
  const el = $("#loadout");
  el.classList.remove("hidden");
  el.innerHTML = `
    <h3 style="margin:2px 0 8px">${esc(map)} — loadout strip</h3>
    ${keys.length ? `<div><b>Keys:</b> ${keys.map(esc).join(", ")}</div>` : ""}
    ${fir.length ? `<div style="margin-top:6px"><b>Keep FiR:</b> ${fir.map((f) => `${esc(f.name)} ×${f.count}`).join(", ")}</div>` : ""}
    <div style="margin-top:8px">${qs.map((q) => `<div>· <b>${esc(q.name)}</b>${q.objectives?.[0] ? ` — <span class="dim">${esc(q.objectives[0])}</span>` : ""}${q.note ? `<div class="note" style="color:var(--warn)">${esc(q.note)}</div>` : ""}</div>`).join("")}</div>`;
  el.scrollIntoView({ behavior: "smooth", block: "nearest" });
}

// ---------- Task Cards ----------
function renderTasks() {
  const qs = S.quests || [];
  $("#task-list").innerHTML = qs
    .map((q) => {
      const pct = q.pct == null ? null : q.pct;
      return `<div class="card ${q.state === "completed" ? "done" : ""}">
      <div class="top">
        <span class="qname">${esc(q.name)} ${q.trader ? `<span class="tag">${esc(q.trader)}</span>` : ""} ${q.map ? `<span class="tag">${esc(q.map)}</span>` : ""} <span class="tag">${esc(q.source)}</span></span>
        <span class="stepper">
          ${pct != null ? `<button data-act="d10" data-key="${esc(q.key)}">−10</button><button data-act="d1" data-key="${esc(q.key)}">−1</button><span class="pct">${pct}%</span><button data-act="p1" data-key="${esc(q.key)}">+1</button><button data-act="p10" data-key="${esc(q.key)}">+10</button>` : `<span class="pct">${q.state === "completed" ? "100%" : ""}</span>`}
          <label title="Mark done"><input type="checkbox" data-act="done" data-key="${esc(q.key)}" ${q.state === "completed" ? "checked" : ""}></label>
          ${q.wiki ? `<a href="${esc(q.wiki)}" target="_blank" rel="noopener">wiki</a>` : ""}
        </span>
      </div>
      ${q.objectives?.[0] ? `<div class="obj">${esc(q.objectives[0])}</div>` : ""}
      ${q.note ? `<div class="note">${esc(q.note)}</div>` : ""}
      ${pct != null ? `<div class="bar"><div style="width:${pct}%"></div></div>` : ""}
    </div>`;
    })
    .join("") || `<div class="panel">No quests yet — run a digest.</div>`;
  document.querySelectorAll("#task-list [data-act]").forEach((el) => {
    const act = el.dataset.act, key = el.dataset.key;
    if (act === "done") {
      el.addEventListener("change", () => patch(key, { done: el.checked }));
    } else {
      el.addEventListener("click", () => patch(key, { delta: { d10: -10, d1: -1, p1: 1, p10: 10 }[act] }));
    }
  });
}

// ---------- Keep Radar ----------
function renderRadar() {
  const q = ($("#radar-q").value || "").toLowerCase();
  const rows = (S.radar || []).filter((r) => !q || r.name.toLowerCase().includes(q) || r.quest.toLowerCase().includes(q));
  $("#radar-list").innerHTML = rows.length
    ? `<table><tr><th>Item</th><th>Need</th><th>For</th><th>Craft alternative</th></tr>${rows
        .map((r) => `<tr><td>${esc(r.name)}</td><td>×${r.count} FiR</td><td>${esc(r.quest)} ${r.ahead ? `<span class="tag ahead">1-step ahead</span>` : ""}</td><td>${r.craft ? `${esc(r.craft.station || "Hideout")} L${r.craft.level ?? "?"}` : '<span class="dim">—</span>'}</td></tr>`)
        .join("")}</table>`
    : `<div class="panel">No FiR needs match.</div>`;
}

// ---------- Session ----------
function renderSession() {
  const h = S.health || {};
  const raids = (S.raids || [])
    .map((r) => `<tr><td>${esc(r.map)}</td><td>${esc(r.side)}</td><td>${fmtTs(r.start_utc)}</td><td>${fmtDur(r.duration_s)}</td><td>${r.outcome ?? '<span class="dim">unknown</span>'}</td></tr>`)
    .join("");
  const sigs = (S.signals || [])
    .map((s) => `<div class="${s.type === "insurance.failed" ? "sig-failed" : "sig-ok"}">· ${esc(s.type)}${s.item ? " — " + esc(s.item) : ""} <span class="dim">${fmtTs(s.ts_utc)}</span></div>`)
    .join("");
  $("#session-body").innerHTML = `
    <div class="kv">
      <div class="cell"><div class="k">PMC Level</div><div class="v">${S.level?.value ?? "—"}</div></div>
      <div class="cell"><div class="k">Mode</div><div class="v">${esc(S.mode || "—")}</div></div>
      <div class="cell"><div class="k">Active quests</div><div class="v">${activeQuests().length}</div></div>
      <div class="cell"><div class="k">Completed</div><div class="v">${(S.quests || []).filter((q) => q.state === "completed").length}</div></div>
    </div>
    <div class="panel"><h3 style="margin:2px 0 8px">Recent raids</h3>
      ${raids ? `<table><tr><th>Map</th><th>Side</th><th>Start</th><th>Duration</th><th>Outcome</th></tr>${raids}</table>` : '<span class="dim">No raids parsed yet.</span>'}
    </div>
    <div class="panel"><h3 style="margin:2px 0 8px">Flea / insurance signals</h3>${sigs || '<span class="dim">None yet.</span>'}</div>
    <div class="panel"><h3 style="margin:2px 0 8px">Parser health</h3>
      <div>Game version: <b>${esc(h.game_version || "?")}</b></div>
      <div>Parse errors: <b>${h.parse_errors || 0}</b></div>
      <div>Last event: <b>${fmtTs(h.last_event_utc)}</b></div>
      <div>Unknown quest ids (dataset lag): <b>${(h.unknown_template_ids || []).length}</b></div>
      ${(h.unknown_template_ids || []).length ? `<div class="dim" style="word-break:break-all">${h.unknown_template_ids.map(esc).join(", ")}</div>` : ""}
    </div>`;
}

// ---------- wiring ----------
document.querySelectorAll("nav button").forEach((b) =>
  b.addEventListener("click", () => {
    document.querySelectorAll("nav button").forEach((x) => x.classList.toggle("on", x === b));
    document.querySelectorAll(".view").forEach((v) => v.classList.toggle("on", v.id === "view-" + b.dataset.view));
  })
);
$("#radar-q").addEventListener("input", renderRadar);
$("#refresh").addEventListener("click", async () => {
  $("#refresh").textContent = "… working";
  await load("/api/refresh", { method: "POST" });
  $("#refresh").textContent = "↻ Refresh";
});
load();
