#!/usr/bin/env python3
"""Download bundled primary pin images from dormant/pin-images/pin-image-candidates.json.

Rules:
- Item entries (`image_kind == "item"`) use `image_url`.
- Wiki entries (`location`, `quest-infobox`) MUST use `bundle_url_800px`
  (never the full-size wiki original).
- Failed downloads are recorded and skipped (no placeholder art).
- Writes `dormant/pin-images/pin-images/*` and `dormant/pin-images/pin_images.json`.
"""

from __future__ import annotations

import concurrent.futures
import hashlib
import json
import os
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
SEED_PATH = HERE / "pin-image-candidates.json"
MAPS_META_PATH = ROOT / "data" / "maps-meta.json"
OUT_DIR = HERE / "pin-images"
MANIFEST_PATH = HERE / "pin_images.json"
MAX_BUNDLE_BYTES = 15_000_000  # 15 MB strict decimal budget

USER_AGENT = "eft-hq-pin-images/1.0 (+https://github.com/JesseHoskins/EFT-HQ)"


def detect_ext(data: bytes, content_type: str, fallback_url: str) -> str:
    if len(data) >= 12 and data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return ".webp"
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        return ".png"
    if data[:3] == b"\xff\xd8\xff":
        return ".jpg"
    if data[:6] in (b"GIF87a", b"GIF89a"):
        return ".gif"
    ct = (content_type or "").split(";")[0].strip().lower()
    if ct == "image/webp":
        return ".webp"
    if ct == "image/png":
        return ".png"
    if ct in ("image/jpeg", "image/jpg"):
        return ".jpg"
    if ct == "image/gif":
        return ".gif"
    path = urllib.parse.urlparse(fallback_url).path.lower()
    for ext in (".webp", ".png", ".jpg", ".jpeg", ".gif"):
        if path.endswith(ext):
            return ".jpg" if ext == ".jpeg" else ext
    return ".bin"


def safe_slug(text: str, max_len: int = 36) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return (s[:max_len].rstrip("-")) or "img"


def primary_url_for(entry: dict) -> str:
    kind = entry.get("image_kind", "")
    if kind == "item":
        url = (entry.get("image_url") or "").strip()
        if not url:
            raise ValueError("item entry missing image_url")
        return url
    url = (entry.get("bundle_url_800px") or "").strip()
    if not url:
        raise ValueError(f"wiki entry ({kind}) missing bundle_url_800px")
    if "static.wikia.nocookie.net" in url and "/scale-to-width-down/800" not in url:
        raise ValueError(f"refusing non-800px wiki url: {url}")
    return url


def stem_for(entry: dict, url: str) -> str:
    h8 = hashlib.sha256(url.encode("utf-8")).hexdigest()[:8]
    kind = entry.get("image_kind", "")
    if kind == "item":
        item_id = (entry.get("item_id") or "").strip()
        if item_id and re.fullmatch(r"[a-zA-Z0-9_-]+", item_id):
            return f"item-{item_id}-{h8}"
        return f"item-{h8}"
    parsed = urllib.parse.urlparse(url)
    # Typical wikia path: .../images/d/dc/WoodsVanLocation.png/revision/latest/scale-to-width-down/800
    m = re.search(r"/([^/]+\.(?:png|jpe?g|webp|gif))/revision/", parsed.path, re.IGNORECASE)
    base = m.group(1).rsplit(".", 1)[0] if m else Path(parsed.path).stem
    return f"wiki-{safe_slug(base)}-{h8}"


def download_one(url: str, stem: str) -> tuple[str, str | None, int, str | None]:
    # Check if already downloaded on disk
    existing = [p for p in OUT_DIR.glob(f"{stem}.*") if p.is_file() and p.stat().st_size > 0]
    if existing:
        p = existing[0]
        return url, p.name, p.stat().st_size, None

    last_err = None
    for attempt in range(3):
        try:
            req = urllib.request.Request(
                url,
                headers={
                    "User-Agent": USER_AGENT,
                    "Accept": "image/webp,image/png,image/jpeg,image/*;q=0.8",
                },
            )
            with urllib.request.urlopen(req, timeout=30) as resp:
                status = getattr(resp, "status", 200)
                if status != 200:
                    raise RuntimeError(f"HTTP {status}")
                ct = resp.headers.get("Content-Type", "")
                data = resp.read()
                if not data:
                    raise RuntimeError("empty response body")
                if not ct.lower().startswith("image/") and detect_ext(data, ct, url) == ".bin":
                    raise RuntimeError(f"non-image response (Content-Type: {ct!r})")
                ext = detect_ext(data, ct, url)
                filename = f"{stem}{ext}"
                out_path = OUT_DIR / filename
                tmp_path = OUT_DIR / f".{filename}.tmp"
                tmp_path.write_bytes(data)
                os.replace(tmp_path, out_path)
                return url, filename, len(data), None
        except Exception as exc:  # noqa: BLE001
            last_err = f"{type(exc).__name__}: {exc}"
            if isinstance(exc, urllib.error.HTTPError) and exc.code in (400, 403, 404, 410):
                break
            time.sleep(0.5 * (attempt + 1))
    return url, None, 0, last_err


def main() -> int:
    with SEED_PATH.open("r", encoding="utf-8") as f:
        candidates = json.load(f)["candidates"]
    with MAPS_META_PATH.open("r", encoding="utf-8") as f:
        maps_meta = json.load(f)["maps"]

    map_name_to_id = {m["name"].lower(): mid for mid, m in maps_meta.items()}
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    # Collect unique primary URLs -> stem
    url_to_stem: dict[str, str] = {}
    url_to_quests: dict[str, list[str]] = {}
    skipped_entries: list[dict] = []

    for e in candidates:
        try:
            url = primary_url_for(e)
        except ValueError as exc:
            skipped_entries.append({
                "quest_name": e.get("quest_name"),
                "objective_id": e.get("objective_id"),
                "map": e.get("map"),
                "reason": str(exc),
            })
            continue
        if url not in url_to_stem:
            url_to_stem[url] = stem_for(e, url)
        url_to_quests.setdefault(url, []).append(e.get("quest_name", "unknown"))

    print(f"Seed entries: {len(candidates)} | Unique primary URLs: {len(url_to_stem)}")

    results: dict[str, tuple[str | None, int, str | None]] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        futs = [pool.submit(download_one, u, st) for u, st in url_to_stem.items()]
        done = 0
        for fut in concurrent.futures.as_completed(futs):
            u, fname, sz, err = fut.result()
            results[u] = (fname, sz, err)
            done += 1
            if done % 50 == 0 or done == len(url_to_stem):
                print(f"  progress: {done}/{len(url_to_stem)}", flush=True)

    failures = []
    for u, (fname, _sz, err) in sorted(results.items()):
        if fname is None:
            failures.append({
                "url": u,
                "quests": sorted(set(url_to_quests[u])),
                "error": err,
            })

    # Build data/pin_images.json keyed by "<quest_id>:<objective_id>:<map_id>"
    images_map: dict[str, dict] = {}
    for e in candidates:
        try:
            url = primary_url_for(e)
        except ValueError:
            continue
        fname, _sz, _err = results.get(url, (None, 0, "missing"))
        if not fname:
            continue
        map_name = (e.get("map") or "").strip()
        map_id = map_name_to_id.get(map_name.lower(), safe_slug(map_name))
        qid = (e.get("quest_id") or "").strip()
        oid = (e.get("objective_id") or "").strip()
        if not qid or not oid or not map_id:
            continue
        kind = e.get("image_kind", "")
        credit = "tarkov.dev" if kind == "item" else "Escape from Tarkov Wiki"
        key = f"{qid}:{oid}:{map_id}"
        images_map[key] = {
            "file": f"pin-images/{fname}",
            "kind": kind,
            "source_url": (e.get("source_page") or "").strip(),
            "credit": credit,
        }

    # Remove stale files not referenced by the manifest
    referenced_names = {v["file"].split("/", 1)[1] for v in images_map.values()}
    removed_stale = 0
    for p in OUT_DIR.iterdir():
        if p.is_file() and p.name not in referenced_names:
            p.unlink()
            removed_stale += 1

    # Write deterministic manifest
    manifest = {
        "version": 1,
        "images": dict(sorted(images_map.items())),
    }
    MANIFEST_PATH.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    files = [p for p in OUT_DIR.iterdir() if p.is_file()]
    total_bytes = sum(p.stat().st_size for p in files)
    print(f"Downloaded files: {len(files)} (removed stale: {removed_stale})")
    print(f"Total bundle size: {total_bytes:,} bytes ({total_bytes / (1024 * 1024):.2f} MiB / {total_bytes / 1_000_000:.2f} MB)")
    print(f"Manifest entries: {len(images_map)} / {len(candidates)}")
    print(f"Failed unique URLs: {len(failures)}")
    if failures:
        print("FAILURES:")
        for fl in failures:
            print(f"  quests={fl['quests']} err={fl['error']} url={fl['url']}")
    if skipped_entries:
        print(f"Skipped invalid seed entries: {len(skipped_entries)}")
        for sk in skipped_entries:
            print(f"  {sk}")

    if total_bytes > MAX_BUNDLE_BYTES:
        print(f"ERROR: bundle size {total_bytes} exceeds 15 MB budget ({MAX_BUNDLE_BYTES})", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
