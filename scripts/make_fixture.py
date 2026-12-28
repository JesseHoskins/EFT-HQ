#!/usr/bin/env python3
"""Build a sanitized golden fixture from the Dec 27 2026 session logs in ~/uploads.
Keeps only: ChatMessageReceived quest blocks (type 10/12) from push-notifications,
raid-lifecycle lines from application, userMatchOver + Level lines from output.
Sanitizes IPs, profile/account ids, SIDs, message ids. Quest templateIds are
public game IDs and are kept."""
import glob, json, os, re, sys

DEST = os.path.join(os.path.dirname(__file__), "..", "tests", "fixture",
                    "log_2026.12.27_11-13-52_1.4.0.0.49581")
os.makedirs(DEST, exist_ok=True)

def src(suffix):
    hits = glob.glob(os.path.expanduser(f"~/uploads/*/*{suffix}"))
    assert hits, suffix
    return hits[0]

def sanitize(s):
    s = re.sub(r"Ip: \d+\.\d+\.\d+\.\d+", "Ip: 203.0.113.1", s)          # canary IP (TEST-NET-3)
    s = re.sub(r"Profileid: [0-9a-f]{24}", "Profileid: 000000000000000000000000", s)
    s = re.sub(r"ProfileId:[0-9a-f]{24}", "ProfileId:000000000000000000000000", s)
    s = re.sub(r"AccountId:\d+", "AccountId:0", s)
    s = re.sub(r"group id: \d+", "group id: 0", s)
    s = re.sub(r"Sid: [^,']+", "Sid: FIXTURE_SID", s)
    s = re.sub(r"`[0-9a-f]{24}`", "`000000000000000000000000`", s)
    s = re.sub(r"[A-Za-z]:\\Users\\[^\\'\"]+", r"C:\\Users\\FIXTURE", s)
    return s

# ---- push-notifications: first line + quest blocks only ----
lines = open(src("push-notifications_000.log"), encoding="utf-8", errors="replace").read().splitlines()
out = [lines[0]]  # websocket line, no PII
i, kept = 0, 0
while i < len(lines):
    ln = lines[i]
    if "|" in ln and i + 1 < len(lines) and lines[i+1].strip() == "{":
        depth, j, buf = 0, i + 1, []
        while j < len(lines):
            buf.append(lines[j]); depth += lines[j].count("{") - lines[j].count("}")
            if depth == 0: break
            j += 1
        if "ChatMessageReceived" in ln:
            try:
                obj = json.loads("\n".join(buf))
                mt = (obj.get("message") or {}).get("type")
            except Exception:
                mt = None
            if mt in (10, 12):
                block = [ln] + buf
                block = [re.sub(r'"(eventId|_id)": "[0-9a-f]{24}"',
                                r'"\1": "000000000000000000000000"', b) for b in block]
                out.extend(block); kept += 1
        i = j + 1
    else:
        i += 1
open(os.path.join(DEST, "push-notifications_000.log"), "w").write("\n".join(out) + "\n")
print(f"push-notifications: kept {kept} quest blocks")

# ---- application: raid lifecycle slice ----
KEEP = ("Session mode", "scene preset path", "NetworkGameCreate", "GamePrepared",
        "GameCreated", "GameStarted", "GameStarting", "Matching with group id",
        "PrepareSelectedProfileLocally", "CompleteSelectedProfile")
app = [sanitize(l) for l in open(src("application_000.log"), encoding="utf-8", errors="replace")
       if any(k in l for k in KEEP)]
open(os.path.join(DEST, "application_000.log"), "w").write("\n".join(app) + "\n")
print(f"application: kept {len(app)} lines")

# ---- output: ALL userMatchOver lines + Level fragments, each fragment paired
# with the nearest preceding header line (fragments carry no timestamp of
# their own; the parser attributes them to the last header line, as in the
# real file where a profile dump follows its log-call header). ----
raw = open(src("output_000.log"), encoding="utf-8", errors="replace").read().splitlines()
sel, last_header, n_match, n_level = [], None, 0, 0
for l in raw:
    if re.match(r"^\d{4}-\d{2}-\d{2} ", l):
        last_header = l
    if "payloadType=userMatchOver" in l:
        sel.append(re.sub(r"trackingId=[0-9a-f]{24}", "trackingId=0000000000000000000000ff", l))
        n_match += 1
    elif '"Level":' in l and len(l) < 220 and n_level < 6:
        if last_header and (not sel or sel[-1] != last_header):
            sel.append(last_header)
        sel.append(l)
        n_level += 1
open(os.path.join(DEST, "output_000.log"), "w").write("\n".join(sel) + "\n")
print(f"output: kept {len(sel)} lines ({n_match} matchOver, {n_level} level fragments)")
