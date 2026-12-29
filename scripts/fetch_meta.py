#!/usr/bin/env python3
"""Fetch tarkov.dev (pvp-season) data and build data/tarkov-meta.json for eft-hq.

Reuses the patterns of ~/workspace/custom-skills/tarkov_data/tarkov.py:
extensionless endpoints under https://json.tarkov.dev/pvp-season, a UA header
(the API 403s default agents), and *_en localization maps for display names.
On any failure, writes an empty meta so the hub runs on season_overrides.json
alone, and exits non-zero with the reason on stderr.
"""
import json, os, sys, time, urllib.request

BASE = "https://json.tarkov.dev/pvp-season"
FALLBACK_MODES = ("regular", "pve")
UA = {"User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
                    "(KHTML, like Gecko) Chrome/131.0 Safari/537.36 muse-eft-hq/1.0"}
OUT = os.path.join(os.path.dirname(__file__), "..", "data", "tarkov-meta.json")


def fetch(name, required=True, base=BASE):
    req = urllib.request.Request(f"{base}/{name}", headers=UA)
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            return json.load(r)["data"]
    except Exception as e:
        if required:
            raise
        print(f"warn: {base}/{name} unavailable ({e})", file=sys.stderr)
        return {}


def main():
    try:
        tasks = fetch("tasks")["tasks"]
        tasks_en = fetch("tasks_en", required=False)
        traders = fetch("traders")
        traders_en = fetch("traders_en", required=False)
        maps = fetch("maps")["maps"]
        maps_en = fetch("maps_en", required=False)
        items = fetch("items")["items"]
        items_en = fetch("items_en", required=False)
        crafts_raw = fetch("crafts")
        hideout = fetch("hideout", required=False)
        hideout_source = "pvp-season" if hideout else None
        hideout_fallback = False
        hideout_en = fetch("hideout_en", required=False) if hideout else {}
        if not hideout:
            for mode in FALLBACK_MODES:
                fb_base = f"https://json.tarkov.dev/{mode}"
                fb_hideout = fetch("hideout", required=False, base=fb_base)
                if fb_hideout:
                    hideout = fb_hideout
                    hideout_en = fetch("hideout_en", required=False, base=fb_base)
                    hideout_source = mode
                    hideout_fallback = True
                    break
    except Exception as e:
        os.makedirs(os.path.dirname(OUT), exist_ok=True)
        with open(OUT, "w", encoding="utf-8") as f:
            json.dump({"version": 1, "fetched_utc": None, "quests": {}, "items": {},
                       "traders": {}, "crafts": [],
                       "hideout_source": None, "hideout_fallback": False,
                       "hideout_stations": {}, "fetch_error": str(e)}, f)
        print(f"meta fetch FAILED: {e}", file=sys.stderr)
        return 1

    def item_name(iid):
        it = items.get(iid)
        if not it:
            return None
        return items_en.get(it.get("name"), it.get("normalizedName") or iid)

    def trader_name(tid):
        t = traders.get(tid)
        return traders_en.get(t.get("name"), t.get("normalizedName")) if t else None

    def map_name(mid):
        m = maps.get(mid)
        return maps_en.get(m.get("name"), m.get("name")) if m else None

    station_name = {sid: hideout_en.get(s.get("name"), s.get("normalizedName"))
                    for sid, s in hideout.items()}

    CURRENCY_IDS = {
        "5449016a4bdc2d6f028b456f",  # Roubles
        "5696686a4bdc2da3298b456a",  # Dollars
        "569668774bdc2da2298b4568",  # Euros
    }

    def build_quest(qid, t, t_en, src_label):
        objectives, fir_items = [], []
        for o in t.get("objectives", []):
            desc = t_en.get(o.get("description", ""), "")
            otype = o.get("type", "")
            its = o.get("items") or ([o["item"]] if o.get("item") else [])
            names = [item_name(x) for x in its if item_name(x)]
            if otype in ("findItem", "giveItem") and names:
                line = f"{'Find' if otype == 'findItem' else 'Hand over'} {' or '.join(names)} x{o.get('count') or 1}"
                if o.get("foundInRaid"):
                    line += " (FiR)"
                if o.get("foundInRaid") and len(its) == 1:
                    fir_items.append({"item": its[0], "name": names[0], "count": o.get("count") or 1})
            elif desc:
                line = desc
            elif names:
                line = f"{otype}: {', '.join(names)}"
            else:
                line = otype
            if line:
                # Never slice objective text mid-word (fixes Dandies clipping bug).
                if len(line) > 240:
                    cut = line[:240].rsplit(" ", 1)[0]
                    line = (cut if cut else line[:240]) + "…"
                objectives.append(line)
        keys = []
        for nk in t.get("neededKeys") or []:
            for k in (nk.get("keys") or []) if isinstance(nk, dict) else []:
                kid = k.get("id") if isinstance(k, dict) else k
                if kid in items:
                    keys.append(item_name(kid))
        fr = t.get("finishRewards") or {}
        rep_rewards = []
        for ts in fr.get("traderStanding") or []:
            tr = trader_name(ts.get("trader"))
            st = ts.get("standing")
            if tr and isinstance(st, (int, float)) and st != 0:
                rep_rewards.append({"trader": tr, "standing": round(float(st), 4)})
        item_rewards = []
        for ir in fr.get("items") or []:
            iid = ir.get("item")
            if not iid or iid in CURRENCY_IDS or iid not in items:
                continue
            item_rewards.append({
                "item": iid,
                "name": item_name(iid),
                "count": ir.get("count") or 1,
            })
        offer_unlocks = []
        for ou in fr.get("offerUnlock") or []:
            iid = ou.get("item")
            if not iid or iid not in items:
                continue
            offer_unlocks.append({
                "item": iid,
                "name": item_name(iid),
                "trader": trader_name(ou.get("trader")),
                "level": ou.get("level"),
            })
        craft_unlocks = []
        for cu in fr.get("craftUnlock") or []:
            iid = cu.get("item")
            if not iid or iid not in items:
                continue
            craft_unlocks.append({
                "item": iid,
                "name": item_name(iid),
                "station": station_name.get(cu.get("station"), cu.get("station")),
                "level": cu.get("level"),
            })
        return {
            "name": t_en.get(t.get("name"), t.get("normalizedName") or qid),
            "trader": trader_name(t.get("trader")),
            "map": map_name(t.get("map")) if t.get("map") else None,
            "wiki": t.get("wikiLink"),
            "min_level": t.get("minPlayerLevel"),
            "experience": t.get("experience") or 0,
            "kappa_required": bool(t.get("kappaRequired")),
            "lightkeeper_required": bool(t.get("lightkeeperRequired")),
            "objectives": objectives[:6],
            "fir_items": fir_items,
            "keys": sorted(set(keys)),
            "requires": [r.get("task") for r in t.get("taskRequirements") or [] if r.get("task")],
            "rep_rewards": rep_rewards,
            "item_rewards": item_rewards,
            "offer_unlocks": offer_unlocks,
            "craft_unlocks": craft_unlocks,
            "source": src_label,
        }

    quests = {}
    for qid, t in tasks.items():
        quests[qid] = build_quest(qid, t, tasks_en, "pvp-season")

    # Merge any task IDs missing from pvp-season using regular/pve json.tarkov.dev datasets.
    merged_extra = {}
    for mode in FALLBACK_MODES:
        fb_base = f"https://json.tarkov.dev/{mode}"
        fb_tasks = fetch("tasks", required=False, base=fb_base).get("tasks", {})
        if not fb_tasks:
            continue
        fb_en = fetch("tasks_en", required=False, base=fb_base)
        count = 0
        for qid, t in fb_tasks.items():
            if qid not in quests:
                quests[qid] = build_quest(qid, t, fb_en, mode)
                count += 1
        if count:
            merged_extra[mode] = count
    crafts = []
    for c in crafts_raw:
        prod = c.get("productItem") or {}
        if not prod.get("item"):
            rewards = c.get("rewardItems") or []
            prod = rewards[0] if rewards else {}
        pid = prod.get("item")
        if not pid or pid not in items:
            continue
        reqs = [{"item": r["item"], "name": item_name(r["item"]), "count": r.get("count") or 1}
                for r in c.get("requiredItems", [])
                if r.get("item") in items and not (r.get("attributes") or {}).get("tool")]
        crafts.append({"station": station_name.get(c.get("station"), c.get("station")),
                       "level": c.get("level"), "product": pid,
                       "product_name": item_name(pid), "product_count": prod.get("count") or 1,
                       "requires": reqs})

    item_icons = {}
    for iid, it in items.items():
        icon = it.get("iconLink") or it.get("gridImageLink")
        if icon:
            item_icons[iid] = icon

    trader_levels = {}
    for tid, t in traders.items():
        lvls = []
        for l in t.get("levels") or []:
            lv = l.get("level")
            if not isinstance(lv, int):
                continue
            lvls.append({
                "level": lv,
                "min_level": int(l.get("requiredPlayerLevel") or 0),
                "min_rep": float(l.get("requiredReputation") or 0.0),
            })
        lvls.sort(key=lambda x: x["level"])
        if lvls:
            trader_levels[tid] = lvls

    hideout_stations = {}
    for sid, s in (hideout or {}).items():
        if not isinstance(s, dict):
            continue
        s_name = station_name.get(sid) or s.get("normalizedName") or s.get("name") or sid
        s_norm = s.get("normalizedName") or s_name.lower().replace(" ", "-")
        levels_out = []
        for lv in s.get("levels") or []:
            if not isinstance(lv, dict):
                continue
            lv_num = lv.get("level")
            if not isinstance(lv_num, int):
                continue
            items_req = []
            for ir in lv.get("itemRequirements") or []:
                if not isinstance(ir, dict):
                    continue
                iid = ir.get("item")
                if not iid:
                    continue
                attrs = ir.get("attributes") or {}
                items_req.append({
                    "item": iid,
                    "name": item_name(iid) or iid,
                    "count": int(ir.get("count") or 1),
                    "fir": bool(attrs.get("foundInRaid")),
                })
            trader_reqs = []
            for tr in lv.get("traderRequirements") or []:
                if not isinstance(tr, dict):
                    continue
                tid = tr.get("trader")
                t_disp = trader_name(tid) or tid or "Unknown"
                val = tr.get("value")
                if val is None:
                    val = tr.get("level")
                t_lvl = int(val) if isinstance(val, (int, float)) else 0
                rtype = tr.get("requirementType") or "level"
                note = f"{t_disp} LL{t_lvl}" if rtype == "level" else f"{t_disp} {rtype} {t_lvl}"
                trader_reqs.append({
                    "trader": t_disp,
                    "level": t_lvl,
                    "note": note,
                })
            skill_reqs = []
            for sk in lv.get("skillRequirements") or []:
                if not isinstance(sk, dict):
                    continue
                sk_name = sk.get("skill") or sk.get("name") or ""
                if not sk_name:
                    continue
                sk_lvl = int(sk.get("level") or 0)
                skill_reqs.append({
                    "skill": sk_name,
                    "level": sk_lvl,
                    "note": f"{sk_name} Lv. {sk_lvl}",
                })
            station_reqs = []
            for sr in lv.get("stationLevelRequirements") or []:
                if not isinstance(sr, dict):
                    continue
                req_sid = sr.get("station")
                if not req_sid or req_sid == sid:
                    continue
                req_sname = station_name.get(req_sid) or req_sid
                req_lvl = int(sr.get("level") or 0)
                station_reqs.append({
                    "station": req_sname,
                    "level": req_lvl,
                    "note": f"{req_sname} Lv. {req_lvl}",
                })
            levels_out.append({
                "level": lv_num,
                "items": items_req,
                "trader_requirements": trader_reqs,
                "skill_requirements": skill_reqs,
                "station_requirements": station_reqs,
            })
        levels_out.sort(key=lambda x: x["level"])
        hideout_stations[sid] = {
            "id": sid,
            "name": s_name,
            "normalized_name": s_norm,
            "levels": levels_out,
        }

    meta = {"version": 2,
            "fetched_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "quests": quests,
            "items": {iid: item_name(iid) for iid in items},
            "item_icons": item_icons,
            "traders": {tid: trader_name(tid) for tid in traders},
            "trader_levels": trader_levels,
            "crafts": crafts,
            "hideout_source": hideout_source,
            "hideout_fallback": hideout_fallback,
            "hideout_stations": hideout_stations}
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8") as f:
        json.dump(meta, f)
    extra_info = f" (merged: {merged_extra})" if merged_extra else ""
    hs_label = hideout_source or "none"
    if hideout_fallback:
        hs_label += " [fallback]"
    print(f"tarkov-meta.json: {len(quests)} quests{extra_info}, {len(meta['items'])} items, {len(crafts)} crafts, {len(hideout_stations)} hideout stations ({hs_label})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
