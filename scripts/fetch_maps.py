#!/usr/bin/env python3
"""Fetch tarkov.dev (pvp-season) map metadata, extracts, and quest objective
positions and build data/maps-meta.json for eft-hq's per-map quest view.

Projection math mirrors the-hideout/tarkov-dev's src/pages/map/index.jsx
(pos(p) = [p.z, p.x], applyRotation by coordinateRotation, L.CRS.Simple
transformation normalized against getBounds(bounds)).

Defaults to all 9 verified interactive SVG maps:
woods, interchange, customs, factory, ground-zero, lighthouse, reserve,
shoreline, streets-of-tarkov. Adding other maps later requires only listing
their normalized slug when both an interactive projection config and matching
SVG exist.

Never invents or guesses pin coordinates: objectives without tarkov.dev
zones or possibleLocations on the target map get an empty positions array.
"""
import argparse
import json
import math
import os
import re
import sys
import time
import urllib.request

BASE = "https://json.tarkov.dev/pvp-season"
FALLBACK_MODES = ("regular", "pve")
TARKOV_DEV_MAPS_JSON = (
    "https://raw.githubusercontent.com/the-hideout/tarkov-dev/main/src/data/maps.json"
)
TARKOV_DEV_SVG_BASE = (
    "https://raw.githubusercontent.com/the-hideout/tarkov-dev-svg-maps/main"
)
UA = {
    "User-Agent": (
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
        "(KHTML, like Gecko) Chrome/131.0 Safari/537.36 muse-eft-hq/1.0"
    )
}
REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
OUT_META = os.path.join(REPO_ROOT, "data", "maps-meta.json")
OUT_SVG_DIR = os.path.join(REPO_ROOT, "ui", "assets", "maps")

DEFAULT_MAPS = [
    "woods",
    "interchange",
    "customs",
    "factory",
    "ground-zero",
    "lighthouse",
    "reserve",
    "shoreline",
    "streets-of-tarkov",
]


def fetch_json(url, required=True):
    req = urllib.request.Request(url, headers=UA)
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            return json.load(r)
    except Exception as e:
        if required:
            raise
        print(f"warn: {url} unavailable ({e})", file=sys.stderr)
        return None


def fetch_data(name, required=True, base=BASE):
    resp = fetch_json(f"{base}/{name}", required=required)
    return resp["data"] if resp and "data" in resp else ({} if not required else resp)


def fetch_text(url):
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=120) as r:
        return r.read().decode("utf-8")


def apply_rotation(lat, lng, rotation_deg):
    """Exact port of tarkov-dev applyRotation(latLng, rotation)."""
    if not lng and not lat:
        return (0.0, 0.0)
    if not rotation_deg:
        return (lat, lng)
    rad = math.radians(rotation_deg)
    cos_a = math.cos(rad)
    sin_a = math.sin(rad)
    rx = lng * cos_a - lat * sin_a
    ry = lng * sin_a + lat * cos_a
    return (ry, rx)


def make_projector(bounds, transform, rotation_deg):
    """Project world (x, z) -> normalized (u, v) in [0, 1] top-left origin."""
    scale_x = float(transform[0])
    margin_x = float(transform[1])
    scale_y = -float(transform[2])
    margin_y = float(transform[3])

    def proj(lat, lng):
        ry, rx = apply_rotation(lat, lng, rotation_deg)
        return (scale_x * rx + margin_x, scale_y * ry + margin_y)

    # tarkov-dev getBounds swaps [x, z] -> [lat=z, lng=x]
    c0 = proj(float(bounds[0][1]), float(bounds[0][0]))
    c1 = proj(float(bounds[1][1]), float(bounds[1][0]))
    min_x, max_x = min(c0[0], c1[0]), max(c0[0], c1[0])
    min_y, max_y = min(c0[1], c1[1]), max(c0[1], c1[1])
    span_x = max_x - min_x
    span_y = max_y - min_y

    def project(x, z, clamp=True):
        px, py = proj(float(z), float(x))
        u = (px - min_x) / span_x
        v = (py - min_y) / span_y
        if clamp:
            u = max(0.0, min(1.0, u))
            v = max(0.0, min(1.0, v))
        return (round(u, 5), round(v, 5))

    return project


def svg_viewbox_size(svg_text):
    m = re.search(r'viewBox="([^"]+)"', svg_text)
    if not m:
        return (1000.0, 1000.0)
    parts = [float(p) for p in m.group(1).split()]
    if len(parts) == 4 and parts[2] > 0 and parts[3] > 0:
        return (parts[2], parts[3])
    return (1000.0, 1000.0)


def ensure_svg_dimensions(svg_text):
    """Ensure the root <svg> tag declares explicit width/height matching viewBox.

    Without explicit dimensions, Chromium assigns a tiny intrinsic size (~156x150)
    to <img>-loaded SVGs, compounding blur when zoomed.
    """
    m = re.search(r"<svg\b[^>]*>", svg_text)
    if not m:
        return svg_text
    tag = m.group(0)
    vb = re.search(r'viewBox="([^"]+)"', tag)
    if not vb:
        return svg_text
    parts = vb.group(1).split()
    if len(parts) != 4:
        return svg_text
    w, h = parts[2], parts[3]
    add = ""
    if not re.search(r'\bwidth\s*=', tag):
        add += f' width="{w}"'
    if not re.search(r'\bheight\s*=', tag):
        add += f' height="{h}"'
    if not add:
        return svg_text
    new_tag = tag[:-1] + add + ">"
    return svg_text[: m.start()] + new_tag + svg_text[m.end() :]


def extract_display_name(raw_name, maps_en):
    return maps_en.get(raw_name, raw_name) or raw_name


def _extract_matches_switch_name(disp_name, sw_name):
    d = re.sub(r"[^a-z0-9]+", "", (disp_name or "").lower())
    s = re.sub(r"[^a-z0-9]+", "", (sw_name or "").lower())
    if not d or not s:
        return False
    if d in s:
        return True
    # tarkov.dev spells the ZB-1013 switch "ZB-013 Power Switch".
    if d == "zb1013" and "zb013" in s:
        return True
    # tarkov.dev spells the Medical Block Elevator switch "Med Elevator Extract Button".
    if d == "medicalblockelevator" and "medelevator" in s:
        return True
    return False


def extract_conditions(ext, disp_name, item_name_fn, switch_names=None, broadcast_switch_id=None):
    conds = []
    sw_id = ext.get("switch")
    if sw_id:
        # tarkov.dev currently broadcasts ZB-013 Power Switch onto all 29 Customs extracts.
        # When every extract on a map shares the same single switch ID, only keep it when
        # the switch's localized name references this extract (e.g. "ZB-013 Power Switch").
        if broadcast_switch_id and sw_id == broadcast_switch_id:
            sw_name = (switch_names or {}).get(sw_id, "")
            if _extract_matches_switch_name(disp_name, sw_name):
                conds.append("Switch required")
        else:
            conds.append("Switch required")
    ti = ext.get("transferItem")
    if isinstance(ti, dict) and ti.get("item"):
        iname = item_name_fn(ti["item"]) or ti["item"]
        cnt = int(ti.get("count") or 1)
        conds.append(f"{iname} x{cnt}" if cnt != 1 else iname)
    low = (disp_name or "").lower()
    if "co-op" in low and "Co-op" not in conds:
        conds.append("Co-op")
    if "(flare)" in low and "Flare" not in conds:
        conds.append("Flare")
    if "v-ex" in low and not any("rouble" in c.lower() or "euro" in c.lower() for c in conds):
        conds.append("Vehicle extract")
    return conds


def build_extracts(raw_extracts, maps_en, project, item_name_fn, raw_switches=None):
    raw_list = raw_extracts or []
    switch_names = {
        s["id"]: (maps_en.get(s.get("name"), s.get("name")) or "")
        for s in (raw_switches or [])
        if isinstance(s, dict) and s.get("id")
    }
    sw_vals = [ext.get("switch") for ext in raw_list if isinstance(ext, dict)]
    broadcast_switch_id = None
    if len(sw_vals) > 1 and all(sw_vals) and len(set(sw_vals)) == 1:
        broadcast_switch_id = sw_vals[0]

    # Merge identical pmc+scav pairs at the same spot (e.g. Outskirts, UN Roadblock).
    merged = []
    for ext in raw_list:
        pos = ext.get("position")
        if not pos or "x" not in pos or "z" not in pos:
            continue
        raw_name = ext.get("name") or ""
        disp = extract_display_name(raw_name, maps_en)
        faction = (ext.get("faction") or "pmc").lower()
        u, v = project(pos["x"], pos["z"], clamp=True)
        conds = extract_conditions(
            ext,
            disp,
            item_name_fn,
            switch_names=switch_names,
            broadcast_switch_id=broadcast_switch_id,
        )

        match = None
        for cur in merged:
            if cur["name"] == disp and abs(cur["x"] - u) < 0.015 and abs(cur["y"] - v) < 0.015:
                match = cur
                break
        if match:
            factions = {match["faction"], faction}
            if factions == {"pmc", "scav"} or "shared" in factions:
                match["faction"] = "shared"
            for c in conds:
                if c not in match["conditions"]:
                    match["conditions"].append(c)
        else:
            merged.append({
                "id": ext.get("id") or f"{disp.lower().replace(' ', '-')}",
                "name": disp,
                "faction": faction if faction in ("pmc", "scav", "shared") else "pmc",
                "x": u,
                "y": v,
                "conditions": conds,
            })
    merged.sort(key=lambda e: (e["faction"], e["name"].lower()))
    return merged


def build_transits(raw_transits, maps_raw, maps_en, project):
    """Build calibrated transit entries from json.tarkov.dev maps payload.

    Never invents or estimates coordinates: transits without usable (x, z)
    positions are skipped. Destination names resolve strictly from the
    referenced destination map ID in maps_raw + maps_en.
    """
    out = []
    for tr in raw_transits or []:
        if not isinstance(tr, dict):
            continue
        pos = tr.get("position")
        if not isinstance(pos, dict) or "x" not in pos or "z" not in pos:
            continue
        dest_id = tr.get("map") or ""
        dest_raw = maps_raw.get(dest_id) if dest_id else None
        if isinstance(dest_raw, dict):
            dest_slug = (dest_raw.get("normalizedName") or "").strip().lower()
            dest_name = (
                maps_en.get(dest_raw.get("name"), dest_raw.get("nameId") or dest_slug)
                or dest_slug
            ).strip()
        else:
            dest_slug = ""
            dest_name = ""
        if not dest_name:
            continue
        raw_desc = (tr.get("description") or tr.get("name") or "").strip()
        loc_desc = (maps_en.get(raw_desc) or "").strip() if raw_desc else ""
        # When upstream leaves a localization key untranslated (e.g.
        # "tr_woods_eol_01_DESC"), synthesize the readable display name
        # strictly from the resolved destination map name rather than
        # leaking an internal key.
        if loc_desc and "_" not in loc_desc:
            disp_name = loc_desc
        else:
            disp_name = f"Transit to {dest_name}"
        u, v = project(pos["x"], pos["z"], clamp=True)
        tid = str(tr.get("id") or f"{dest_slug or 'transit'}-{len(out) + 1}")
        out.append({
            "id": tid,
            "name": disp_name,
            "destination_map": dest_slug,
            "destination_name": dest_name,
            "x": u,
            "y": v,
        })
    out.sort(key=lambda t: (t["destination_name"].lower(), t["id"]))
    return out


def format_objective_text(obj, t_en, item_name_fn):
    desc = t_en.get(obj.get("description", ""), "") if t_en else ""
    otype = obj.get("type", "")
    its = obj.get("items") or ([obj["item"]] if obj.get("item") else [])
    names = [item_name_fn(x) for x in its if item_name_fn(x)]
    if otype in ("findItem", "giveItem") and names:
        line = f"{'Find' if otype == 'findItem' else 'Hand over'} {' or '.join(names)} x{obj.get('count') or 1}"
        if obj.get("foundInRaid"):
            line += " (FiR)"
    elif desc:
        line = desc
    elif names:
        line = f"{otype}: {', '.join(names)}"
    else:
        line = otype
    if len(line) > 240:
        cut = line[:240].rsplit(" ", 1)[0]
        line = (cut if cut else line[:240]) + "…"
    return line


def build_map_tasks(map_tarkov_id, tasks_by_mode, project, trader_name_fn, item_name_fn):
    out = {}
    for tasks, t_en in tasks_by_mode:
        for qid, t in tasks.items():
            if qid in out:
                continue
            t_map = t.get("map")
            on_this_map = (t_map == map_tarkov_id)
            obj_entries = []
            has_any_obj_on_map = False
            for obj in t.get("objectives") or []:
                omaps = obj.get("maps") or []
                zones = [
                    z for z in (obj.get("zones") or [])
                    if z.get("map") == map_tarkov_id and z.get("position")
                ]
                plocs = [
                    pl for pl in (obj.get("possibleLocations") or [])
                    if pl.get("map") == map_tarkov_id and pl.get("positions")
                ]
                if map_tarkov_id in omaps or zones or plocs:
                    has_any_obj_on_map = True
                    positions = []
                    seen_pos = set()
                    exact_coords = set()
                    for z in zones:
                        p = z["position"]
                        u, v = project(p["x"], p["z"], clamp=True)
                        zid = z.get("id") or ""
                        coord = (round(u, 4), round(v, 4))
                        key = (zid, coord[0], coord[1])
                        exact_coords.add(coord)
                        if key not in seen_pos:
                            seen_pos.add(key)
                            positions.append({
                                "zone_id": zid,
                                "x": u,
                                "y": v,
                                "possible": False,
                            })
                    for pl in plocs:
                        for p in pl.get("positions") or []:
                            if "x" not in p or "z" not in p:
                                continue
                            u, v = project(p["x"], p["z"], clamp=True)
                            coord = (round(u, 4), round(v, 4))
                            # If the exact same rounded coordinate already came from zones,
                            # keep the exact ("possible": False) entry.
                            if coord in exact_coords:
                                continue
                            key = ("", coord[0], coord[1])
                            if key not in seen_pos:
                                seen_pos.add(key)
                                positions.append({
                                    "zone_id": "",
                                    "x": u,
                                    "y": v,
                                    "possible": True,
                                })
                    has_exact = any(not p["possible"] for p in positions)
                    has_possible = any(p["possible"] for p in positions)
                    if has_exact and has_possible:
                        location_kind = "mixed"
                    elif has_exact:
                        location_kind = "exact"
                    elif has_possible:
                        location_kind = "possible"
                    else:
                        location_kind = "none"
                    obj_entry = {
                        "id": obj.get("id") or "",
                        "type": obj.get("type") or "",
                        "text": format_objective_text(obj, t_en, item_name_fn),
                        "location_kind": location_kind,
                        "positions": positions,
                    }
                    raw_count = obj.get("count")
                    if (
                        isinstance(raw_count, (int, float))
                        and not isinstance(raw_count, bool)
                        and int(raw_count) > 0
                    ):
                        obj_entry["count"] = int(raw_count)
                    obj_entries.append(obj_entry)
            if not on_this_map and not has_any_obj_on_map:
                continue
            out[qid] = {
                "name": t_en.get(t.get("name"), t.get("normalizedName") or qid),
                "trader": trader_name_fn(t.get("trader")),
                "primary_map": on_this_map,
                "objectives": obj_entries,
            }
    return out


def find_tarkov_dev_map_cfg(td_maps, slug):
    for entry in td_maps:
        if entry.get("normalizedName") == slug:
            for m in entry.get("maps") or []:
                if m.get("projection") == "interactive" and m.get("bounds") and m.get("transform"):
                    return m
    return None



# v2.5 WS5(d): upstream tarkov.dev labels for these POIs are Cyrillic;
# the app renders English only. Keys are the exact upstream strings.
LABEL_TEXT_OVERRIDES = {
    "ТАРЗДРАВ": "Tarzdrav",
    "МЕБЕЛЬ МК": "Mebel MK",
    "ПУШКИН": "Pushkin",
    "МУЗЕЙ ИСТОРИИ": "History Museum",
    "ЗАКРЫТО НА РЕМОНТ": "Closed for Renovation",
    "НА-СВЯЗИ": "Na-Svyazi",
    "СКОРО ОТКРЫТИЕ": "Opening Soon",
    "АПТЕКА": "Pharmacy",
    "д - Warehouse Bunkers": "D - Warehouse Bunkers",
}

def main():
    parser = argparse.ArgumentParser(description="Fetch tarkov.dev map metadata for eft-hq")
    parser.add_argument(
        "--maps",
        default=",".join(DEFAULT_MAPS),
        help="Comma-separated normalized map slugs (default: all 9 verified interactive SVG maps)",
    )
    parser.add_argument(
        "--svg",
        action="store_true",
        help="Also download top-down SVG base image(s) into ui/assets/maps/",
    )
    args = parser.parse_args()
    wanted = [s.strip().lower() for s in args.maps.split(",") if s.strip()]

    try:
        maps_raw = fetch_data("maps")["maps"]
        maps_en = fetch_data("maps_en", required=False)
        items = fetch_data("items")["items"]
        items_en = fetch_data("items_en", required=False)
        traders = fetch_data("traders")
        traders_en = fetch_data("traders_en", required=False)
        tasks_pvp = fetch_data("tasks")["tasks"]
        tasks_pvp_en = fetch_data("tasks_en", required=False)
        td_maps = fetch_json(TARKOV_DEV_MAPS_JSON)
    except Exception as e:
        print(f"maps fetch FAILED: {e}", file=sys.stderr)
        return 1

    tasks_by_mode = [(tasks_pvp, tasks_pvp_en)]
    for mode in FALLBACK_MODES:
        fb_base = f"https://json.tarkov.dev/{mode}"
        fb_tasks = (fetch_data("tasks", required=False, base=fb_base) or {}).get("tasks", {})
        if fb_tasks:
            fb_en = fetch_data("tasks_en", required=False, base=fb_base) or {}
            tasks_by_mode.append((fb_tasks, fb_en))

    def item_name(iid):
        it = items.get(iid)
        if not it:
            return None
        return items_en.get(it.get("name"), it.get("normalizedName") or iid)

    def trader_name(tid):
        t = traders.get(tid)
        return traders_en.get(t.get("name"), t.get("normalizedName")) if t else None

    out_maps = {}
    for slug in wanted:
        tarkov_id = None
        raw_map = None
        for mid, m in maps_raw.items():
            if (m.get("normalizedName") or "").lower() == slug:
                tarkov_id = mid
                raw_map = m
                break
        if not raw_map:
            print(f"warn: map '{slug}' not found in json.tarkov.dev/pvp-season/maps", file=sys.stderr)
            continue
        td_cfg = find_tarkov_dev_map_cfg(td_maps, slug)
        if not td_cfg:
            print(f"warn: interactive projection config for '{slug}' not found in tarkov-dev maps.json", file=sys.stderr)
            continue

        bounds = td_cfg["bounds"]
        svg_bounds = td_cfg.get("svgBounds")
        # tarkov-dev renders SVG overlays against svgBounds when provided,
        # falling back to bounds (see src/pages/map/index.jsx).
        proj_bounds = svg_bounds if svg_bounds else bounds
        transform = td_cfg["transform"]
        rotation = td_cfg.get("coordinateRotation", 0)
        svg_url = td_cfg.get("svgPath", "")
        svg_filename = os.path.basename(svg_url) if svg_url else f"{slug.capitalize()}.svg"
        local_svg_name = f"{slug}-topdown.svg"
        local_svg_path = os.path.join(OUT_SVG_DIR, local_svg_name)

        svg_text = None
        if args.svg:
            git_svg_url = f"{TARKOV_DEV_SVG_BASE}/{svg_filename}"
            svg_text = ensure_svg_dimensions(fetch_text(git_svg_url))
            os.makedirs(OUT_SVG_DIR, exist_ok=True)
            with open(local_svg_path, "w", encoding="utf-8") as f:
                f.write(svg_text)
            print(f"downloaded {local_svg_path} ({len(svg_text)} bytes)")
        elif os.path.exists(local_svg_path):
            with open(local_svg_path, "r", encoding="utf-8") as f:
                svg_text = f.read()

        if svg_text:
            vw, vh = svg_viewbox_size(svg_text)
        else:
            dx = abs(proj_bounds[1][0] - proj_bounds[0][0])
            dz = abs(proj_bounds[1][1] - proj_bounds[0][1])
            vw, vh = (dx, dz)

        project = make_projector(proj_bounds, transform, rotation)
        extracts = build_extracts(
            raw_map.get("extracts"),
            maps_en,
            project,
            item_name,
            raw_switches=raw_map.get("switches"),
        )
        transits = build_transits(raw_map.get("transits"), maps_raw, maps_en, project)
        tasks_map = build_map_tasks(tarkov_id, tasks_by_mode, project, trader_name, item_name)

        labels = []
        for lbl in td_cfg.get("labels") or []:
            if lbl.get("text") in LABEL_TEXT_OVERRIDES:
                lbl = {**lbl, "text": LABEL_TEXT_OVERRIDES[lbl["text"]]}
            lp = lbl.get("position")
            if isinstance(lp, list) and len(lp) == 2 and lbl.get("text"):
                u, v = project(lp[0], lp[1], clamp=True)
                labels.append({"text": lbl["text"], "x": u, "y": v})

        pinned_tasks = sum(
            1 for qt in tasks_map.values()
            if any(o["positions"] for o in qt["objectives"])
        )
        disp_name = maps_en.get(raw_map.get("name"), raw_map.get("nameId") or slug.capitalize())
        out_maps[slug] = {
            "id": slug,
            "tarkov_id": tarkov_id,
            "name": disp_name,
            "available": True,
            "image_url": f"/assets/maps/{local_svg_name}",
            "width": round(vw),
            "height": round(vh),
            "aspect_ratio": round(vw / vh, 5),
            "coordinate_rotation": rotation,
            "bounds": bounds,
            "transform": transform,
            "labels": labels,
            "extracts": extracts,
            "transits": transits,
            "tasks": tasks_map,
        }
        if svg_bounds:
            out_maps[slug]["svg_bounds"] = svg_bounds
        print(
            f"  {slug}: {len(extracts)} extracts, {len(transits)} transits, "
            f"{len(labels)} labels, {len(tasks_map)} tasks ({pinned_tasks} with zone positions)"
        )

    if not out_maps:
        print("maps fetch FAILED: no maps resolved", file=sys.stderr)
        return 1

    payload = {
        "version": 1,
        "source": "json.tarkov.dev/pvp-season",
        "fetched_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "maps": out_maps,
    }
    # Regression guard (Dec 31, 2026): tarkov.dev restructured its
    # maps dataset — vehicle extracts renamed/removed upstream and
    # raw internal ids (e.g. "woods_swimmer_exit") leaking as
    # display names; total extracts dropped 141 -> 130. CI fetches
    # live data before testing and packaging, so a degraded fetch
    # must never overwrite the shipped last-known-good file.
    # Doctrine: fetch failure preserves the dataset; fetch
    # REGRESSION preserves it too.
    if os.path.exists(OUT_META):
        try:
            with open(OUT_META, encoding="utf-8") as f:
                existing = json.load(f)
            old_total = sum(
                len(m.get("extracts", []))
                for m in existing.get("maps", {}).values()
            )
            new_total = sum(len(m.get("extracts", [])) for m in out_maps.values())
            old_tasks = sum(
                len(m.get("tasks", {}))
                for m in existing.get("maps", {}).values()
            )
            new_tasks = sum(len(m.get("tasks", {})) for m in out_maps.values())
            old_transits = sum(
                len(m.get("transits", []))
                for m in existing.get("maps", {}).values()
            )
            new_transits = sum(len(m.get("transits", [])) for m in out_maps.values())
            raw_names = [
                e["name"]
                for m in out_maps.values()
                for e in m.get("extracts", [])
                if "_" in e.get("name", "")
            ] + [
                t.get("name", "")
                for m in out_maps.values()
                for t in m.get("transits", [])
                if "_" in t.get("name", "") or "_" in t.get("destination_name", "")
            ]
            bad_transits = [
                t.get("id", "?")
                for m in out_maps.values()
                for t in m.get("transits", [])
                if not t.get("destination_name")
            ]
            if (
                new_total < old_total * 0.95
                or (old_tasks > 0 and new_tasks < old_tasks * 0.95)
                or (old_transits > 0 and new_transits < old_transits * 0.95)
                or raw_names
                or bad_transits
            ):
                print(
                    f"maps fetch REGRESSED: extracts {old_total} -> {new_total}, "
                    f"tasks {old_tasks} -> {new_tasks}, "
                    f"transits {old_transits} -> {new_transits}, "
                    f"raw internal names: {raw_names[:5]}, "
                    f"missing dest: {bad_transits[:5]} — "
                    "existing maps-meta.json preserved",
                    file=sys.stderr,
                )
                return 1
        except Exception as e:
            print(
                f"warn: regression guard could not read existing maps-meta ({e}); writing fresh data",
                file=sys.stderr,
            )
    os.makedirs(os.path.dirname(OUT_META), exist_ok=True)
    tmp_path = OUT_META + ".tmp"
    with open(tmp_path, "w", encoding="utf-8") as f:
        json.dump(payload, f)
    os.replace(tmp_path, OUT_META)
    print(f"maps-meta.json: wrote {len(out_maps)} map(s) to {OUT_META}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
