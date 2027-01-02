#!/usr/bin/env python3
"""Fetch tarkov.dev (pvp-season) data and build data/tarkov-meta.json for eft-hq.

Reuses the patterns of ~/workspace/custom-skills/tarkov_data/tarkov.py:
extensionless endpoints under https://json.tarkov.dev/pvp-season, a UA header
(the API 403s default agents), and *_en localization maps for display names.
On any failure, PRESERVES the previous tarkov-meta.json (a failed fetch must
never clobber good data with an empty stub) and exits non-zero with the reason
on stderr. Writes are atomic (tmp file + os.replace).
"""
import json, os, sys, time, urllib.request

BASE = "https://json.tarkov.dev/pvp-season"
# v2.27: quest-item template names live in NO tarkov.dev dataset (quest
# items are not regular items) — they resolve from the SPT global en
# locale ("<tplId> Name"), with the SeasonBackport 1.4.0.0 backport
# locales as a second source for newer templates. Both are optional:
# a failed locale fetch degrades to the previous behavior, never a
# failed build.
SPT_LOCALE_URL = ("https://raw.githubusercontent.com/sp-tarkov/server/master/"
                  "project/assets/database/locales/global/en.json")
SB_LOCALE_URLS = (
    "https://raw.githubusercontent.com/SP-Tushonka/SeasonBackport/master/"
    "SPTushonka.SeasonBackport.Server/SPT_Data/database/locales/global/en.json",
    "https://raw.githubusercontent.com/SP-Tushonka/SeasonBackport/master/"
    "SPTushonka.SeasonBackport.Server/SPT_Data/changes/database/locales/global/en.json",
)
FALLBACK_MODES = ("regular", "pve")
UA = {"User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
                    "(KHTML, like Gecko) Chrome/131.0 Safari/537.36 muse-eft-hq/1.0"}
OUT = os.path.join(os.path.dirname(__file__), "..", "data", "tarkov-meta.json")


def int_count(v):
    """Item counts are integers. The upstream dataset expresses some
    currency-denominated barter requirements (Ref's GP coin barters) as
    fractions — a RUB cost divided by the coin's price — which rendered
    in the app as "GP coin x157.68". Round UP: a player hands over whole
    items, and a requirement must never be understated."""
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        return 1
    import math
    return max(1, int(math.ceil(v)))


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


def fetch_json_url(url):
    """Fetch a whole JSON document by URL. Optional-source discipline:
    any failure warns and yields {} so the meta build proceeds."""
    req = urllib.request.Request(url, headers=UA)
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            d = json.load(r)
            return d if isinstance(d, dict) else {}
    except Exception as e:
        print(f"warn: {url} unavailable ({e})", file=sys.stderr)
        return {}


def main():
    try:
        tasks = fetch("tasks")["tasks"]
        tasks_en = fetch("tasks_en", required=False)
        traders = fetch("traders")
        traders_en = fetch("traders_en", required=False)
        maps = fetch("maps")["maps"]
        maps_en = fetch("maps_en", required=False)
        items_payload = fetch("items")
        items = items_payload["items"]
        item_categories = items_payload.get("itemCategories") or {}
        flea_cfg = items_payload.get("fleaMarket") or {}
        items_en = fetch("items_en", required=False)
        prices_raw = fetch("prices", required=False)
        prices_source = "pvp-season"
        pvp_rub_count = sum(
            1 for v in (prices_raw.get("prices") or {}).values()
            if isinstance(v, dict) and isinstance(v.get("RUB"), dict)
            and ((v["RUB"].get("avg24hPrice") or 0) > 0 or (v["RUB"].get("lastLowPrice") or 0) > 0)
        )
        regular_flea_cfg = {}
        if pvp_rub_count < 50:
            fb_prices = fetch("prices", required=False, base="https://json.tarkov.dev/regular")
            if fb_prices.get("prices"):
                prices_raw = fb_prices
                prices_source = "regular"
            fb_items = fetch("items", required=False, base="https://json.tarkov.dev/regular")
            regular_flea_cfg = fb_items.get("fleaMarket") or {}
        try:
            crafts_raw = fetch("crafts")
        except Exception as e:
            print(f"warn: crafts unavailable ({e}); continuing without crafts", file=sys.stderr)
            crafts_raw = []
        barters_raw = fetch("barters", required=False)
        barters_source = "pvp-season" if isinstance(barters_raw, list) and barters_raw else None
        if not barters_source:
            barters_raw = []
            for mode in FALLBACK_MODES:
                fb_base = f"https://json.tarkov.dev/{mode}"
                fb_barters = fetch("barters", required=False, base=fb_base)
                if isinstance(fb_barters, list) and fb_barters:
                    barters_raw = fb_barters
                    barters_source = mode
                    break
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
        # Never clobber: a previous tarkov-meta.json (even a stale one) is
        # strictly better than an empty stub. Leave OUT untouched.
        print(f"meta fetch FAILED: {e} (existing tarkov-meta.json preserved)", file=sys.stderr)
        return 1

    # v2.27: quest-item name sources (see SPT_LOCALE_URL). Flat dicts;
    # item template names live under "<tplId> Name".
    spt_locale = fetch_json_url(SPT_LOCALE_URL)
    sb_locales = [fetch_json_url(u) for u in SB_LOCALE_URLS]
    qi_seen = set()
    qi_resolved_by = {"spt_locale": set(), "seasonbackport": set(), "tarkov_items": set()}

    def quest_item_name(qid):
        """Resolve a questItem template id to its real client name.
        Order: SPT global locale, SeasonBackport locales, then the
        tarkov.dev items dataset (a few quest items are regular items).
        Returns None when no source carries the id — the caller then
        emits nothing rather than a fabricated name."""
        qi_seen.add(qid)
        n = spt_locale.get(f"{qid} Name")
        if n:
            qi_resolved_by["spt_locale"].add(qid)
            return n
        for loc in sb_locales:
            n = loc.get(f"{qid} Name")
            if n:
                qi_resolved_by["seasonbackport"].add(qid)
                return n
        n = items_en.get(qid) or item_name(qid)
        if n:
            qi_resolved_by["tarkov_items"].add(qid)
        return n

    def item_name(iid):
        it = items.get(iid)
        if not it:
            return None
        return items_en.get(it.get("name"), it.get("normalizedName") or iid)

    # Category ancestry helpers (used for both shared item-category labels
    # on large alternative-item objectives and item_market pricing below).
    cat_norm = {cid: (c.get("normalizedName") or "") for cid, c in item_categories.items()}
    cat_ancestors = {}
    cat_depth = {}
    for cid in item_categories:
        seen_c = set()
        cur = cid
        d = 0
        while cur and cur not in seen_c:
            seen_c.add(cur)
            d += 1
            cobj = item_categories.get(cur)
            cur = cobj.get("parent") if isinstance(cobj, dict) else None
        cat_ancestors[cid] = seen_c
        cat_depth[cid] = d

    def cat_display_name(cid):
        cobj = item_categories.get(cid)
        if not isinstance(cobj, dict):
            return None
        return items_en.get(cobj.get("name"), cobj.get("normalizedName") or cid)

    GENERIC_ROOT_CATS = {"item", "compound-item", "stackable-item"}

    def shared_item_category(item_ids):
        """Return the deepest shared non-root category name from the items
        dataset for `item_ids`, or None if no shared category exists."""
        if not item_ids:
            return None
        common = None
        for iid in item_ids:
            it = items.get(iid)
            if not it:
                return None
            all_c = set()
            for cid in (it.get("categories") or []):
                all_c.update(cat_ancestors.get(cid, {cid}))
            if common is None:
                common = all_c
            else:
                common &= all_c
            if not common:
                return None
        candidates = [c for c in common if cat_norm.get(c, "") not in GENERIC_ROOT_CATS]
        if not candidates:
            return None
        best = max(candidates, key=lambda c: (cat_depth.get(c, 0), cat_norm.get(c, "")))
        return cat_display_name(best)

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
        objectives, fir_items, required_items, quest_items = [], [], [], []
        obj_meta = []  # v2.25A: structured shadow of `objectives` for milestone collapse
        obj_struct = []  # v2.25B: structured objectives for Dispatch digests/classification
        marker_agg = {}  # v2.25B addendum: markerItem id -> [count_sum, all_optional]
        seen_req = set()
        qi_best = {}  # v2.27: questItem id -> (kind_rank, entry); emitted after the loop
        qi_order = []
        for o in t.get("objectives", []):
            desc = t_en.get(o.get("description", ""), "")
            otype = o.get("type", "")
            optional = bool(o.get("optional"))
            cnt = int(o.get("count") or 1)
            fir = bool(o.get("foundInRaid"))
            its = o.get("items") or ([o["item"]] if o.get("item") else [])
            names = [item_name(x) for x in its if item_name(x)]
            weapon_fam = None
            # v2.25B addendum: mark objectives carry their marker in
            # `markerItem`, NOT in items/item — it was never extracted,
            # so marker requirements (MS2000 etc.) could be missing from
            # BRING entirely. Aggregate counts across the quest's mark
            # objectives (2 trucks = 2 markers); the required_items entry
            # is appended after the loop with kind "mark".
            marker_id = o.get("markerItem")
            if isinstance(marker_id, str) and marker_id:
                agg = marker_agg.setdefault(marker_id, [0, True])
                agg[0] += cnt
                agg[1] = agg[1] and optional
            if its and otype != "sellItem" and len(its) <= 5:
                for iid in its:
                    iname = item_name(iid)
                    if not iname:
                        continue
                    req_key = (iid, otype, fir, optional)
                    if req_key not in seen_req:
                        seen_req.add(req_key)
                        required_items.append({
                            "item": iid,
                            "name": iname,
                            "count": cnt,
                            "fir": fir,
                            "kind": otype or "item",
                            "optional": optional,
                        })
            qitem_id = o.get("questItem")
            if isinstance(qitem_id, str) and qitem_id:
                # v2.27 diagnosis: the upstream payload carries the
                # template id as a plain string — it was never lost or
                # nested upstream. The old code dropped the entry
                # because neither name source it consulted contains
                # quest-item templates (items_en is keyed by item NAME,
                # and quest items are absent from the items dataset),
                # so resolution always failed and quest_items shipped
                # empty for all 555 quests. Names now resolve via
                # quest_item_name (SPT locale et al.). NEVER fall back
                # to the objective description as the "name" — that
                # leaked raw objective text into the app's Bring line
                # (e.g. "Quest item: Locate and obtain the lab journal
                # on Factory"). One entry per template id: a find+give
                # pair for the same disk is one item to bring, so the
                # find kind wins over the hand-over.
                q_label = quest_item_name(qitem_id)
                if q_label:
                    rank = {"findQuestItem": 0, "plantQuestItem": 1,
                            "giveQuestItem": 2}.get(otype, 3)
                    entry = {"item": qitem_id, "name": q_label,
                             "count": cnt, "kind": otype or "questItem"}
                    prev = qi_best.get(qitem_id)
                    if prev is None:
                        qi_order.append(qitem_id)
                        qi_best[qitem_id] = (rank, entry)
                    elif rank < prev[0]:
                        qi_best[qitem_id] = (rank, entry)
            if otype == "shoot":
                # Weapon requirements live in `usingWeapon`, NOT in
                # items/item — build_quest previously dropped them, so a
                # quest like One-Way Ticket (Steyr AUG) showed no kit
                # requirement anywhere. A short variant list with a shared
                # name family is a specific weapon ("Steyr AUG A1/A3/..."
                # -> "Steyr AUG"); a long diverse list is a weapon CLASS
                # (any bolt-action, any grenade) which the objective text
                # already describes — skip those.
                uw = [x for x in (o.get("usingWeapon") or []) if isinstance(x, str)]
                if uw:
                    wnames = [item_name(x) for x in uw]
                    wnames = [n for n in wnames if n]
                    fam = None
                    if len(wnames) == 1:
                        fam = wnames[0]
                    elif wnames:
                        pref = []
                        for col in zip(*(n.split() for n in wnames)):
                            if len(set(col)) == 1:
                                pref.append(col[0])
                            else:
                                break
                        if len(pref) >= 2:
                            fam = " ".join(pref)
                    weapon_fam = fam
                    if fam:
                        wkey = (uw[0], "weapon", False, optional)
                        if wkey not in seen_req:
                            seen_req.add(wkey)
                            required_items.append({
                                "item": uw[0],
                                "name": fam,
                                "count": 1,
                                "fir": False,
                                "kind": "weapon",
                                "optional": optional,
                            })
            if otype in ("findItem", "giveItem") and names:
                line = f"{'Find' if otype == 'findItem' else 'Hand over'} {' or '.join(names)} x{cnt}"
                if fir:
                    line += " (FiR)"
                if fir and len(its) == 1:
                    fir_items.append({"item": its[0], "name": names[0], "count": cnt})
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
                obj_meta.append({
                    "type": otype,
                    "items": list(its),
                    "quest_item": qitem_id if isinstance(qitem_id, str) and qitem_id else None,
                    "zones": sorted({z.get("id") for z in (o.get("zones") or []) if isinstance(z, dict) and z.get("id")}),
                    "optional": optional,
                })
                # v2.25B: the structured shadow the Dispatch digest and
                # the mapless-quest classifier are built from. Only
                # fields the dataset actually carries — zone display
                # names exist for a small minority of zones, so `zones`
                # holds names only where upstream provides one (never a
                # slug dressed up as a name).
                def _cond_names(lst):
                    out = []
                    for w in lst or []:
                        if isinstance(w, dict) and w.get("name"):
                            out.append(w["name"])
                        elif isinstance(w, str):
                            n = item_name(w)
                            if n:
                                out.append(n)
                    return out
                exit_status = [str(x) for x in (o.get("exitStatus") or [])]
                t_from = o.get("timeFromHour") or 0
                t_until = o.get("timeUntilHour") or 0
                obj_entry = {
                    "type": otype,
                    "items": names,
                    "count": cnt,
                    "fir": fir,
                    "optional": optional,
                    "zones": [z["name"] for z in (o.get("zones") or []) if isinstance(z, dict) and z.get("name")],
                    "maps": [n for mid in (o.get("maps") or []) if (n := map_name(mid))],
                    "targets": [str(x) for x in (o.get("targetNames") or []) if x],
                    "weapon": weapon_fam,
                    "wearing": _cond_names(o.get("wearing")),
                    "not_wearing": _cond_names(o.get("notWearing")),
                    "time": [t_from, t_until] if (t_from or t_until) else None,
                    "exit": o.get("exitName") if isinstance(o.get("exitName"), str) and o.get("exitName") else None,
                    "transit": any("marathon" in s.lower() for s in exit_status) and "ExpBonusSurvived" not in exit_status,
                    "quest_item": quest_item_name(qitem_id) if isinstance(qitem_id, str) and qitem_id else None,
                    "marker": item_name(marker_id) if isinstance(marker_id, str) and marker_id else None,
                    "shot": o.get("shotType") if isinstance(o.get("shotType"), str) and o.get("shotType") else None,
                    "body": [str(b).rsplit("/", 1)[-1] for b in (o.get("bodyParts") or []) if b],
                }
                if len(names) > 8:
                    resolved_ids = [x for x in its if item_name(x)]
                    shared_cat = shared_item_category(resolved_ids)
                    if shared_cat:
                        obj_entry["item_category"] = shared_cat
                obj_struct.append(obj_entry)
        # v2.27: emit the deduped quest-item entries (first-seen order).
        for _qid in qi_order:
            quest_items.append(qi_best[_qid][1])
        # v2.25B addendum: emit the aggregated marker requirements.
        for mid, (mcnt, m_all_opt) in marker_agg.items():
            mname = item_name(mid)
            if not mname:
                continue
            required_items.append({
                "item": mid,
                "name": mname,
                "count": mcnt,
                "fir": False,
                "kind": "mark",
                "optional": m_all_opt,
            })
        keys = []
        key_items = []
        seen_keys = set()
        for nk in t.get("neededKeys") or []:
            for k in (nk.get("keys") or []) if isinstance(nk, dict) else []:
                kid = k.get("id") if isinstance(k, dict) else k
                if kid in items:
                    kn = item_name(kid)
                    keys.append(kn)
                    if kid not in seen_keys:
                        seen_keys.add(kid)
                        key_items.append({"item": kid, "name": kn})
        key_items.sort(key=lambda x: x["name"].lower())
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
                "count": int_count(ir.get("count")),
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
        quest_maps = sorted({
            n for o in t.get("objectives") or []
            for mid in (o.get("maps") or [])
            if (n := map_name(mid))
        })
        if not quest_maps and t.get("map"):
            n = map_name(t["map"])
            if n:
                quest_maps = [n]
        # v2.25A: milestone collapse for the High-Leverage card. Chained
        # sub-steps on the same target become ONE line (findQuestItem +
        # giveQuestItem on the same quest item; visit/mark/plant
        # objectives sharing one zone). Hand-in chains (a giveItem
        # objective, plus the findItem objective for the same item) drop
        # out of the list entirely — the card surfaces those through the
        # bring derivation's [Stash: ...] tag instead. Built ONLY from
        # structured objective fields (type / items / questItem /
        # zones), never from prose matching, and only kept when it
        # actually shortens the list. `objectives` stays complete for
        # every other surface.
        milestones = []
        if len(obj_meta) == len(objectives) and len(objectives) > 1:
            give_item_ids = {iid for s in obj_meta if s["type"] == "giveItem" for iid in s["items"]}
            consumed = set()
            chain_line = {}
            qi_chains = {}
            for i, s in enumerate(obj_meta):
                if s["optional"] or not s["quest_item"]:
                    continue
                if s["type"] in ("findQuestItem", "giveQuestItem"):
                    qi_chains.setdefault(s["quest_item"], []).append(i)
            for idxs in qi_chains.values():
                types = {obj_meta[i]["type"] for i in idxs}
                if len(idxs) >= 2 and "findQuestItem" in types and "giveQuestItem" in types:
                    give_i = next(i for i in idxs if obj_meta[i]["type"] == "giveQuestItem")
                    rest = objectives[give_i]
                    if rest.startswith("Hand over "):
                        rest = rest[len("Hand over "):]
                    chain_line[idxs[0]] = "Obtain and hand over " + rest
                    consumed.update(idxs)
            zone_groups = {}
            for i, s in enumerate(obj_meta):
                if i in consumed:
                    continue
                if s["type"] in ("visit", "mark", "plantItem", "plantQuestItem") and len(s["zones"]) == 1:
                    zone_groups.setdefault(s["zones"][0], []).append(i)
            prio = {"mark": 0, "plantItem": 1, "plantQuestItem": 1, "visit": 2}
            for idxs in zone_groups.values():
                # Collapse only when a REQUIRED step anchors the group:
                # upstream flags the paired "Locate ..." visit as
                # optional (Humanitarian Supplies' truck visits), but
                # it is the same trip as the required mark — while a
                # group of purely optional steps stays untouched.
                if len(idxs) < 2 or all(obj_meta[i]["optional"] for i in idxs):
                    continue
                best = min(idxs, key=lambda i: prio.get(obj_meta[i]["type"], 3))
                chain_line[idxs[0]] = objectives[best]
                consumed.update(idxs)
            for i, s in enumerate(obj_meta):
                if i in consumed:
                    continue
                if s["type"] == "giveItem":
                    consumed.add(i)
                elif s["type"] == "findItem" and any(iid in give_item_ids for iid in s["items"]):
                    consumed.add(i)
            for i, line in enumerate(objectives):
                if i in chain_line:
                    milestones.append(chain_line[i])
                elif i not in consumed:
                    milestones.append(line)
            if len(milestones) >= len(objectives):
                milestones = []
        return {
            "name": t_en.get(t.get("name"), t.get("normalizedName") or qid),
            "trader": trader_name(t.get("trader")),
            "map": map_name(t.get("map")) if t.get("map") else None,
            "maps": quest_maps,
            "wiki": t.get("wikiLink"),
            "min_level": t.get("minPlayerLevel"),
            "experience": t.get("experience") or 0,
            "kappa_required": bool(t.get("kappaRequired")),
            "lightkeeper_required": bool(t.get("lightkeeperRequired")),
            "objectives": objectives[:50],
            "obj_struct": obj_struct[:50],
            "milestones": milestones[:50],
            "fir_items": fir_items,
            "required_items": required_items,
            "quest_items": quest_items,
            "key_items": key_items,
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
    def quest_display_name(qid):
        if not qid:
            return None
        q = quests.get(qid)
        return q.get("name") if q else None

    crafts = []
    for c in crafts_raw:
        prod = c.get("productItem") or {}
        if not prod.get("item"):
            rewards = c.get("rewardItems") or []
            prod = rewards[0] if rewards else {}
        pid = prod.get("item")
        if not pid or pid not in items:
            continue
        reqs = [{"item": r["item"], "name": item_name(r["item"]), "count": int_count(r.get("count"))}
                for r in c.get("requiredItems", [])
                if r.get("item") in items and not (r.get("attributes") or {}).get("tool")]
        tu = c.get("taskUnlock")
        craft_entry = {"station": station_name.get(c.get("station"), c.get("station")),
                       "level": c.get("level"), "product": pid,
                       "product_name": item_name(pid), "product_count": int_count(prod.get("count")),
                       "requires": reqs}
        if tu:
            craft_entry["task_unlock"] = tu
            tname = quest_display_name(tu)
            if tname:
                craft_entry["task_unlock_name"] = tname
        crafts.append(craft_entry)

    barters = []
    for b in barters_raw:
        if not isinstance(b, dict):
            continue
        off = b.get("offeredItem") or {}
        oid = off.get("item")
        if not oid or oid not in items:
            continue
        reqs = []
        for r in b.get("requiredItems") or []:
            rid = r.get("item")
            if not rid or rid not in items:
                continue
            reqs.append({
                "item": rid,
                "name": item_name(rid) or rid,
                "count": int_count(r.get("count")),
            })
        tu = b.get("taskUnlock")
        b_entry = {
            "item": oid,
            "item_name": item_name(oid),
            "trader": trader_name(b.get("trader")),
            "level": b.get("minTraderLevel"),
            "requires": reqs,
        }
        if tu:
            b_entry["task_unlock"] = tu
            tname = quest_display_name(tu)
            if tname:
                b_entry["task_unlock_name"] = tname
        if b.get("buyLimit") is not None:
            b_entry["buy_limit"] = b.get("buyLimit")
        barters.append(b_entry)

    trader_offers = []
    for iid, it in items.items():
        for o in it.get("buyFromTrader") or []:
            if not isinstance(o, dict):
                continue
            tu = o.get("taskUnlock")
            o_entry = {
                "item": iid,
                "item_name": item_name(iid),
                "trader": trader_name(o.get("trader")),
                "level": o.get("minTraderLevel"),
                "price": o.get("price"),
                "currency": o.get("currency"),
                "price_rub": o.get("priceRUB"),
            }
            if tu:
                o_entry["task_unlock"] = tu
                tname = quest_display_name(tu)
                if tname:
                    o_entry["task_unlock_name"] = tname
            if o.get("buyLimit") is not None:
                o_entry["buy_limit"] = o.get("buyLimit")
            trader_offers.append(o_entry)

    item_icons = {}
    for iid, it in items.items():
        icon = it.get("iconLink") or it.get("gridImageLink") or it.get("baseImageLink")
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
                "construction_time": int(lv.get("constructionTime") or 0),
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

    # Build item_market: best trader sell price (RUB traders) and flea market price per slot.
    # Expand category ancestry once so buyAllowed / buyProhibited match accurately.
    cat_norm = {cid: (c.get("normalizedName") or "") for cid, c in item_categories.items()}

    def loot_group(anc_names):
        # One primary filter group per item for the Items tab chips.
        # Priority resolves multi-category items deterministically.
        if "key" in anc_names:
            return "key"
        if "fuel" in anc_names:
            return "fuel"
        if "food-and-drink" in anc_names:
            return "food"
        if "meds" in anc_names:
            return "meds"
        if "ammo" in anc_names or "ammo-container" in anc_names:
            return "ammo"
        if anc_names & {"weapon", "weapon-mod", "knife", "throwable-weapon"}:
            return "weap"
        if anc_names & {"equipment", "searchable-item"}:
            return "gear"
        if "barter-item" in anc_names:
            return "barter"
        return "other"

    cat_ancestors = {}
    for cid in item_categories:
        seen_c = set()
        cur = cid
        while cur and cur not in seen_c:
            seen_c.add(cur)
            cobj = item_categories.get(cur)
            cur = cobj.get("parent") if isinstance(cobj, dict) else None
        cat_ancestors[cid] = seen_c

    rub_traders = []
    for tid, t in traders.items():
        if t.get("currency") != "RUB":
            continue
        lvls = t.get("levels") or []
        if not lvls:
            continue
        pay_rate = float(lvls[0].get("payRate") or 0.0)
        if pay_rate <= 0.01:
            continue
        ba = t.get("buyAllowed") or {}
        bp = t.get("buyProhibited") or {}
        rub_traders.append({
            "name": trader_name(tid) or tid,
            "pay_rate": pay_rate,
            "allow_items": set(ba.get("items") or []),
            "allow_cats": set(ba.get("category") or []),
            "deny_items": set(bp.get("items") or []),
            "deny_cats": set(bp.get("category") or []),
        })
    rub_traders.sort(key=lambda x: (-x["pay_rate"], x["name"]))

    prices_map = prices_raw.get("prices") or {}
    item_market = {}
    for iid, it in items.items():
        if iid in CURRENCY_IDS:
            continue
        types = it.get("types") or []
        if "preset" in types:
            continue
        w = max(1, int(it.get("width") or 1))
        h = max(1, int(it.get("height") or 1))
        slots = max(1, w * h)
        base_price = int(it.get("basePrice") or 0)
        no_flea = "noFlea" in types

        all_cats = set()
        for cid in (it.get("categories") or []):
            all_cats.update(cat_ancestors.get(cid, {cid}))

        best_trader = None
        best_trader_price = 0
        best_trader_rate = 0.0
        if base_price > 0:
            for tr in rub_traders:
                if iid in tr["deny_items"] or (all_cats & tr["deny_cats"]):
                    continue
                if iid in tr["allow_items"] or (all_cats & tr["allow_cats"]):
                    val = int(round(base_price * tr["pay_rate"]))
                    if val > best_trader_price:
                        best_trader_price = val
                        best_trader = tr["name"]
                        best_trader_rate = tr["pay_rate"]

        flea_price = 0
        flea_low = 0
        flea_high = 0
        flea_offers = 0
        flea_chg = None
        if not no_flea:
            pentry = prices_map.get(iid) or {}
            rub_p = pentry.get("RUB") if isinstance(pentry, dict) else None
            if isinstance(rub_p, dict):
                avg = int(rub_p.get("avg24hPrice") or 0)
                last_low = int(rub_p.get("lastLowPrice") or 0)
                flea_price = avg if avg > 0 else last_low
                flea_low = int(rub_p.get("low24hPrice") or last_low or 0)
                flea_high = int(rub_p.get("high24hPrice") or 0)
                flea_offers = int(rub_p.get("lastOfferCount") or 0)
                chg = rub_p.get("changeLast48hPercent")
                if isinstance(chg, (int, float)):
                    flea_chg = round(float(chg), 1)

        if best_trader_price <= 0 and flea_price <= 0:
            continue

        anc_names = {cat_norm.get(cid, "") for cid in all_cats}
        entry = {
            "w": w,
            "h": h,
            "s": slots,
            "g": loot_group(anc_names),
        }
        if no_flea:
            entry["nf"] = True
        if best_trader_price > 0 and best_trader:
            entry["t"] = best_trader
            entry["tp"] = best_trader_price
            entry["tps"] = int(round(best_trader_price / slots))
            entry["tr"] = round(best_trader_rate, 2)
        if flea_price > 0:
            entry["fp"] = flea_price
            entry["fps"] = int(round(flea_price / slots))
            if flea_low > 0:
                entry["fl"] = flea_low
            if flea_high > 0:
                entry["fh"] = flea_high
            if flea_offers > 0:
                entry["fo"] = flea_offers
            if flea_chg is not None:
                entry["fc"] = flea_chg
        item_market[iid] = entry

    # v2.25A: every item whose category ancestry includes the Key
    # category, independent of price — the bring derivation routes
    # these to the KEYS bucket by real item type, not by name.
    key_item_ids = []
    for iid, it in items.items():
        all_cats = set()
        for cid in (it.get("categories") or []):
            all_cats.update(cat_ancestors.get(cid, {cid}))
        if any(cat_norm.get(cid, "") == "key" for cid in all_cats):
            key_item_ids.append(iid)
    key_item_ids.sort()

    effective_min_level = int(
        (regular_flea_cfg.get("minPlayerLevel") if prices_source == "regular" else None)
        or flea_cfg.get("minPlayerLevel")
        or 15
    )
    if effective_min_level < 1:
        effective_min_level = 15
    flea_meta = {
        "source": prices_source,
        "min_level": effective_min_level,
        "enabled": bool(flea_cfg.get("enabled", True)),
        "allowed_currencies": flea_cfg.get("allowedCurrencies") or [],
        "pvp_season_rub_count": pvp_rub_count,
        "fetched_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }

    meta = {"version": 3,
            "fetched_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
            "quests": quests,
            "key_item_ids": key_item_ids,
            "items": {iid: item_name(iid) for iid in items},
            "item_icons": item_icons,
            "item_market": item_market,
            "flea_meta": flea_meta,
            "traders": {tid: trader_name(tid) for tid in traders},
            "trader_levels": trader_levels,
            "crafts": crafts,
            "barters": barters,
            "barters_source": barters_source,
            "trader_offers": trader_offers,
            "hideout_source": hideout_source,
            "hideout_fallback": hideout_fallback,
            "hideout_stations": hideout_stations}
    if not quests:
        print("meta fetch FAILED: built 0 quests (existing tarkov-meta.json preserved)", file=sys.stderr)
        return 1
    # Regression guard (Dec 31, 2026, sibling of the fetch_maps.py
    # guard): CI fetches live data before testing and packaging, so
    # an upstream restructure that shrinks the quest set must never
    # overwrite the shipped last-known-good file.
    if os.path.exists(OUT):
        try:
            with open(OUT, encoding="utf-8") as f:
                existing_quests = len(json.load(f).get("quests", {}))
            if len(quests) < existing_quests * 0.95:
                print(f"meta fetch REGRESSED: quests {existing_quests} -> {len(quests)} — existing tarkov-meta.json preserved", file=sys.stderr)
                return 1
        except Exception as e:
            print(f"warn: regression guard could not read existing tarkov-meta ({e}); writing fresh data", file=sys.stderr)
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    tmp_out = OUT + ".tmp"
    with open(tmp_out, "w", encoding="utf-8") as f:
        json.dump(meta, f)
    os.replace(tmp_out, OUT)
    extra_info = f" (merged: {merged_extra})" if merged_extra else ""
    hs_label = hideout_source or "none"
    if hideout_fallback:
        hs_label += " [fallback]"
    print(f"tarkov-meta.json: {len(quests)} quests{extra_info}, {len(meta['items'])} items, {len(item_market)} priced items (flea={prices_source}), {len(barters)} barters ({barters_source or 'none'}), {len(trader_offers)} trader offers, {len(crafts)} crafts, {len(hideout_stations)} hideout stations ({hs_label})")
    qi_unresolved = (qi_seen - qi_resolved_by["spt_locale"]
                     - qi_resolved_by["seasonbackport"] - qi_resolved_by["tarkov_items"])
    print(f"quest-item names: {len(qi_seen)} template ids — spt_locale {len(qi_resolved_by['spt_locale'])}, seasonbackport {len(qi_resolved_by['seasonbackport'])}, tarkov_items {len(qi_resolved_by['tarkov_items'])}, unresolved {len(qi_unresolved)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
