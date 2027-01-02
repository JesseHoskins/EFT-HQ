#!/usr/bin/env python3
"""Download and bundle quest task art from tarkov.dev (taskImageLink).

Rules:
- Reuses suitable quest-infobox images already present in dormant/pin-images/
  instead of re-downloading them.
- Fetches taskImageLink from json.tarkov.dev (pvp-season, then regular, then pve
  to match scripts/fetch_meta.py).
- Caps width at 800px and re-encodes lossless/oversized WebP to lossy WebP
  (requires Pillow) so the full bundle stays under the 10 MB budget.
- Failed downloads are recorded and skipped (no placeholder art).
- A quest with no art anywhere gets NO entry in data/quest_art.json.
- Writes data/quest-art/* and data/quest_art.json (disk-first manifest).
"""

from __future__ import annotations

import concurrent.futures
import hashlib
import io
import json
import os
import re
import shutil
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

try:
    from PIL import Image
    HAS_PIL = True
except ImportError:
    Image = None  # type: ignore[assignment]
    HAS_PIL = False

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
META_PATH = ROOT / "data" / "tarkov-meta.json"
PIN_IMAGES_DIR = ROOT / "dormant" / "pin-images"
PIN_MANIFEST_PATH = PIN_IMAGES_DIR / "pin_images.json"
OUT_DIR = ROOT / "data" / "quest-art"
MANIFEST_PATH = ROOT / "data" / "quest_art.json"

MAX_WIDTH = 800
WEBP_QUALITY = 80
MAX_BUNDLE_BYTES = 10_000_000  # strict 10 MB decimal budget

MODES = ("pvp-season", "regular", "pve")
USER_AGENT = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36 eft-hq-quest-art/1.0"


def fetch_json(url: str) -> dict:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=90) as resp:
        return json.load(resp)["data"]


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
    return (s[:max_len].rstrip("-")) or "quest"


def is_lossless_webp(data: bytes) -> bool:
    return (
        len(data) >= 16
        and data[:4] == b"RIFF"
        and data[8:12] == b"WEBP"
        and data[12:16] == b"VP8L"
    )


def optimize_image(data: bytes, content_type: str, url: str) -> tuple[bytes, str]:
    """Cap width at MAX_WIDTH and shrink lossless/large images to lossy WebP."""
    ext = detect_ext(data, content_type, url)
    if not HAS_PIL or ext == ".gif":
        return data, ext
    try:
        with Image.open(io.BytesIO(data)) as im:
            im.load()
            resized = False
            if im.width > MAX_WIDTH:
                new_h = max(1, round(im.height * (MAX_WIDTH / im.width)))
                im = im.resize((MAX_WIDTH, new_h), Image.Resampling.LANCZOS)
                resized = True
            should_reencode = resized or is_lossless_webp(data) or ext != ".webp" or len(data) > 22_000
            if not should_reencode:
                return data, ext
            if im.mode not in ("RGB", "RGBA"):
                im = im.convert("RGBA" if "A" in im.getbands() else "RGB")
            buf = io.BytesIO()
            im.save(buf, format="WEBP", quality=WEBP_QUALITY, method=6)
            out = buf.getvalue()
            if resized or len(out) < len(data):
                return out, ".webp"
            return data, ext
    except Exception:
        return data, ext


def download_one(qid: str, url: str, stem: str) -> tuple[str, str | None, int, str | None]:
    existing = [p for p in OUT_DIR.glob(f"{stem}.*") if p.is_file() and p.stat().st_size > 0]
    if existing:
        p = existing[0]
        return qid, p.name, p.stat().st_size, None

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
                raw = resp.read()
                if not raw:
                    raise RuntimeError("empty response body")
                if not ct.lower().startswith("image/") and detect_ext(raw, ct, url) == ".bin":
                    raise RuntimeError(f"non-image response (Content-Type: {ct!r})")
                data, ext = optimize_image(raw, ct, url)
                filename = f"{stem}{ext}"
                out_path = OUT_DIR / filename
                tmp_path = OUT_DIR / f".{filename}.tmp"
                tmp_path.write_bytes(data)
                os.replace(tmp_path, out_path)
                return qid, filename, len(data), None
        except Exception as exc:  # noqa: BLE001
            last_err = f"{type(exc).__name__}: {exc}"
            if isinstance(exc, urllib.error.HTTPError) and exc.code in (400, 403, 404, 410):
                break
            time.sleep(0.5 * (attempt + 1))
    return qid, None, 0, last_err


def main() -> int:
    if not HAS_PIL:
        print("warn: Pillow not installed; images will not be resized or re-encoded", file=sys.stderr)

    meta_quests = json.loads(META_PATH.read_text(encoding="utf-8")).get("quests", {})
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    # 1) Reuse suitable quest-infobox images from dormant/pin-images/
    reused_by_qid: dict[str, dict] = {}
    if PIN_MANIFEST_PATH.is_file():
        pin_manifest = json.loads(PIN_MANIFEST_PATH.read_text(encoding="utf-8")).get("images", {})
        for key, entry in sorted(pin_manifest.items()):
            if entry.get("kind") != "quest-infobox":
                continue
            qid = key.split(":", 1)[0].strip()
            if not qid or qid not in meta_quests or qid in reused_by_qid:
                continue
            rel = (entry.get("file") or "").strip()
            src_path = PIN_IMAGES_DIR / rel
            if not rel or not src_path.is_file():
                continue
            raw = src_path.read_bytes()
            if not raw:
                continue
            # Keep dormant file directly when already <= 800px and lossy WebP; otherwise optimize.
            opt_bytes, opt_ext = optimize_image(raw, "", src_path.name)
            dest_name = src_path.name if (opt_bytes is raw and opt_ext == src_path.suffix) else f"{src_path.stem}{opt_ext}"
            dest_path = OUT_DIR / dest_name
            if not dest_path.is_file():
                if opt_bytes is raw:
                    shutil.copy2(src_path, dest_path)
                else:
                    dest_path.write_bytes(opt_bytes)
            reused_by_qid[qid] = {
                "file": f"quest-art/{dest_name}",
                "source": "pin-images",
                "source_url": (entry.get("source_url") or "").strip(),
                "credit": (entry.get("credit") or "Escape from Tarkov Wiki").strip(),
            }

    print(f"Reused from dormant/pin-images/: {len(reused_by_qid)} quests ({len({v['file'] for v in reused_by_qid.values()})} unique files)")

    # 2) Fetch taskImageLink from tarkov.dev datasets for all remaining quests
    links: dict[str, str] = {}
    for mode in MODES:
        url = f"https://json.tarkov.dev/{mode}/tasks"
        try:
            tasks = fetch_json(url).get("tasks", {})
        except Exception as exc:  # noqa: BLE001
            print(f"warn: {url} unavailable ({exc})", file=sys.stderr)
            continue
        for qid, t in tasks.items():
            if qid not in links and isinstance(t, dict):
                img = (t.get("taskImageLink") or "").strip()
                if img:
                    links[qid] = img

    to_download: list[tuple[str, str, str]] = []
    no_art_quests: list[str] = []
    for qid in sorted(meta_quests.keys()):
        if qid in reused_by_qid:
            continue
        url = links.get(qid)
        if not url:
            no_art_quests.append(meta_quests[qid].get("name") or qid)
            continue
        h8 = hashlib.sha256(url.encode("utf-8")).hexdigest()[:8]
        stem = f"task-{qid}-{h8}"
        to_download.append((qid, url, stem))

    print(f"Downloading from tarkov.dev: {len(to_download)} quests (no URL: {len(no_art_quests)})")

    downloaded: dict[str, tuple[str | None, int, str | None]] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        futs = [pool.submit(download_one, qid, url, stem) for qid, url, stem in to_download]
        done = 0
        for fut in concurrent.futures.as_completed(futs):
            qid, fname, sz, err = fut.result()
            downloaded[qid] = (fname, sz, err)
            done += 1
            if done % 50 == 0 or done == len(to_download):
                print(f"  progress: {done}/{len(to_download)}", flush=True)

    images_map: dict[str, dict] = dict(reused_by_qid)
    failures: list[dict] = []
    for qid, url, _stem in to_download:
        fname, _sz, err = downloaded.get(qid, (None, 0, "missing"))
        if not fname:
            failures.append({
                "quest_id": qid,
                "quest_name": meta_quests[qid].get("name") or qid,
                "url": url,
                "error": err,
            })
            continue
        images_map[qid] = {
            "file": f"quest-art/{fname}",
            "source": "tarkov.dev",
            "source_url": url,
            "credit": "tarkov.dev",
        }

    # Remove stale files not referenced by manifest
    referenced = {v["file"].split("/", 1)[1] for v in images_map.values()}
    removed_stale = 0
    for p in OUT_DIR.iterdir():
        if p.is_file() and p.name not in referenced:
            p.unlink()
            removed_stale += 1

    manifest = {
        "version": 1,
        "images": dict(sorted(images_map.items())),
    }
    MANIFEST_PATH.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    files = [p for p in OUT_DIR.iterdir() if p.is_file()]
    total_bytes = sum(p.stat().st_size for p in files)
    print(f"Bundled files: {len(files)} (removed stale: {removed_stale})")
    print(f"Total bundle size: {total_bytes:,} bytes ({total_bytes / (1024 * 1024):.2f} MiB / {total_bytes / 1_000_000:.2f} MB)")
    print(f"Manifest entries: {len(images_map)} / {len(meta_quests)} quests")
    print(f"Quests with no art URL: {len(no_art_quests)}")
    if no_art_quests:
        for nm in no_art_quests:
            print(f"  no-art: {nm}")
    print(f"Failed downloads: {len(failures)}")
    if failures:
        print("FAILURES:")
        for fl in failures:
            print(f"  quest={fl['quest_name']} ({fl['quest_id']}) err={fl['error']} url={fl['url']}")

    if total_bytes > MAX_BUNDLE_BYTES:
        print(f"ERROR: bundle size {total_bytes} exceeds 10 MB budget ({MAX_BUNDLE_BYTES})", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
