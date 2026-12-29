#!/usr/bin/env python3
"""Fetch tarkov.dev (pvp-season) map metadata, extracts, and quest objective
positions and build data/maps-meta.json for eft-hq's per-map quest view.

Projection math mirrors the-hideout/tarkov-dev's src/pages/map/index.jsx
(pos(p) = [p.z, p.x], applyRotation by coordinateRotation, L.CRS.Simple
transformation normalized against getBounds(bounds)).

Prototype scope: defaults to Woods only (--maps woods). Adding other maps
later requires only listing their normalized slug (e.g. --maps woods,customs).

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

DEFAULT_MAPS = ["woods"]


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


def extract_display_name(raw_name, maps_en):
    return maps_en.get(raw_name, raw_name) or raw_name


def extract_conditions(ext, disp_name, item_name_fn):
    conds = []
    if ext.get("switch"):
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


def build_extracts(raw_extracts, maps_en, project, item_name_fn):
    # Merge identical pmc+scav pairs at the same spot (e.g. Outskirts, UN Roadblock).
    merged = []
    for ext in raw_extracts or []:
        pos = ext.get("position")
        if not pos or "x" not in pos or "z" not in pos:
            continue
        raw_name = ext.get("name") or ""
        disp = extract_display_name(raw_name, maps_en)
        faction = (ext.get("faction") or "pmc").lower()
        u, v = project(pos["x"], pos["z"], clamp=True)
        conds = extract_conditions(ext, disp, item_name_fn)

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
                    for z in zones:
                        p = z["position"]
                        u, v = project(p["x"], p["z"], clamp=True)
                        zid = z.get("id") or ""
                        key = (round(u, 4), round(v, 4))
                        if key not in seen_pos:
                            seen_pos.add(key)
                            positions.append({"zone_id": zid, "x": u, "y": v})
                    for pl in plocs:
                        for p in pl.get("positions") or []:
                            if "x" not in p or "z" not in p:
                                continue
                            u, v = project(p["x"], p["z"], clamp=True)
                            key = (round(u, 4), round(v, 4))
                            if key not in seen_pos:
                                seen_pos.add(key)
                                positions.append({"zone_id": "", "x": u, "y": v})
                    obj_entries.append({
                        "id": obj.get("id") or "",
                        "type": obj.get("type") or "",
                        "text": format_objective_text(obj, t_en, item_name_fn),
                        "positions": positions,
                    })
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


def main():
    parser = argparse.ArgumentParser(description="Fetch tarkov.dev map metadata for eft-hq")
    parser.add_argument(
        "--maps",
        default=",".join(DEFAULT_MAPS),
        help="Comma-separated normalized map slugs (default: woods)",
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
        transform = td_cfg["transform"]
        rotation = td_cfg.get("coordinateRotation", 0)
        svg_url = td_cfg.get("svgPath", "")
        svg_filename = os.path.basename(svg_url) if svg_url else f"{slug.capitalize()}.svg"
        local_svg_name = f"{slug}-topdown.svg"
        local_svg_path = os.path.join(OUT_SVG_DIR, local_svg_name)

        svg_text = None
        if args.svg:
            git_svg_url = f"{TARKOV_DEV_SVG_BASE}/{svg_filename}"
            svg_text = fetch_text(git_svg_url)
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
            dx = abs(bounds[1][0] - bounds[0][0])
            dz = abs(bounds[1][1] - bounds[0][1])
            vw, vh = (dx, dz)

        project = make_projector(bounds, transform, rotation)
        extracts = build_extracts(raw_map.get("extracts"), maps_en, project, item_name)
        tasks_map = build_map_tasks(tarkov_id, tasks_by_mode, project, trader_name, item_name)

        labels = []
        for lbl in td_cfg.get("labels") or []:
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
            "tasks": tasks_map,
        }
        print(
            f"  {slug}: {len(extracts)} extracts, {len(labels)} labels, "
            f"{len(tasks_map)} tasks ({pinned_tasks} with zone positions)"
        )

    payload = {
        "version": 1,
        "source": "json.tarkov.dev/pvp-season",
        "fetched_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "maps": out_maps,
    }
    os.makedirs(os.path.dirname(OUT_META), exist_ok=True)
    with open(OUT_META, "w", encoding="utf-8") as f:
        json.dump(payload, f)
    print(f"maps-meta.json: wrote {len(out_maps)} map(s) to {OUT_META}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
