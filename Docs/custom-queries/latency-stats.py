#!/usr/bin/env python3
"""Summarise gouer-rust timing logs piped from 正式主機 (aggregates only, no chat data).

Input: `docker logs` JSON lines, then a line "=== host" followed by plain host facts.
"""
import collections
import json
import statistics
import sys

handled, queued, answered = [], [], []
cards = collections.defaultdict(list)
per_second = collections.Counter()
calls = collections.defaultdict(list)
host = []
in_host = False
first = last = None

for raw in sys.stdin:
    line = raw.rstrip("\n")
    if line.startswith("=== host"):
        in_host = True
        continue
    if in_host:
        host.append(line)
        continue
    try:
        entry = json.loads(line)
    except ValueError:
        continue
    fields = entry.get("fields", {})
    stamp = entry.get("timestamp", "")
    if fields.get("message") == "update processed":
        handled.append(fields.get("handled_ms", 0))
        queued.append(fields.get("queued_ms", 0))
        if "answered_ms" in fields and fields.get("answered_ms", 0) > fields.get("handled_ms", 0):
            answered.append(fields["answered_ms"])
        per_second[stamp[:19]] += 1
        first = first or stamp
        last = stamp
    elif fields.get("message") == "telegram call":
        calls[fields.get("method", "?")].append(fields.get("elapsed_ms", 0))
    elif fields.get("message") == "telegram upload":
        calls[fields.get("method", "?") + " (upload)"].append(fields.get("elapsed_ms", 0))
        cards["upload_kb"].append(fields.get("bytes", 0) // 1024)
    elif fields.get("message") == "telegram file download":
        calls["file download"].append(fields.get("elapsed_ms", 0))
    elif fields.get("message") == "card reused":
        cards["reused_fetch_ms"].append(fields.get("fetch_ms", 0))
    elif fields.get("message") == "card rendered":
        cards["fetch_ms"].append(fields.get("fetch_ms", 0))
        cards["render_ms"].append(fields.get("render_ms", 0))
        cards["card_kb"].append(fields.get("bytes", 0) // 1024)


def pct(values, p):
    if not values:
        return 0
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(len(ordered) * p))]


print(f"updates processed: {len(handled)}  ({first} → {last})")
if handled:
    avg = statistics.mean(handled)
    print(f"handled_ms  avg {avg:.0f}  p50 {pct(handled, .5)}  p90 {pct(handled, .9)}  max {max(handled)}")
    print(f"queued_ms   avg {statistics.mean(queued):.0f}  p90 {pct(queued, .9)}  max {max(queued)}")
    print(f"sequential capacity ≈ {1000 / avg:.1f} updates/s (1000 / avg handled_ms)")
    if answered:
        print(f"answered_ms (private, pickup to screen sent) avg {statistics.mean(answered):.0f}  p50 {pct(answered, .5)}  p90 {pct(answered, .9)}  n={len(answered)}")
    peak = per_second.most_common(1)[0]
    print(f"busiest second observed: {peak[1]} updates at {peak[0]}")
print("telegram calls (count, avg ms, p90 ms):")
for method, values in sorted(calls.items(), key=lambda kv: -len(kv[1])):
    print(f"  {method:24s} {len(values):6d}  avg {statistics.mean(values):5.0f}  p90 {pct(values, .9):5d}")
if cards["fetch_ms"] or cards["reused_fetch_ms"]:
    print(f"cards rendered: {len(cards['fetch_ms'])}  reused by file id: {len(cards['reused_fetch_ms'])}  (fetch = photo + database reads)")
    for key in ("fetch_ms", "render_ms", "card_kb", "upload_kb", "reused_fetch_ms"):
        values = cards[key]
        if values:
            print(f"  {key:10s} avg {statistics.mean(values):6.0f}  p50 {pct(values, .5):6d}  p90 {pct(values, .9):6d}  max {max(values):6d}")
print("host:")
for line in host:
    print("  " + line)
