#!/usr/bin/env python3
"""Round 5 table from HPLUG_PROFILE jsonl. usage: prof1202_table.py FILE [base_tick] [topN]
Window = first snapshot with tick>=base_tick .. last. Plugin total = its `server_tick` + all other guarded hooks (every:*, sub:*, tasks are
nested in server_tick). Prints ms/tick per plugin (+ top nested rows) and a per-hook-name sum over all plugins."""
import json, sys, collections
f = sys.argv[1]; base = int(sys.argv[2]) if len(sys.argv) > 2 else 1000; top = int(sys.argv[3]) if len(sys.argv) > 3 else 12
sn = [json.loads(l) for l in open(f) if l.strip()]
a = next((s for s in sn if s["tick"] >= base), sn[0]); b = sn[-1]; t = b["tick"] - a["tick"]
da = {(r[0], r[1]): (r[2], r[3]) for r in a["rows"]}
pl = collections.defaultdict(float); nest = collections.defaultdict(dict); hk = collections.defaultdict(lambda: [0, 0.0]); calls = {}
for r in b["rows"]:
    c0, n0 = da.get((r[0], r[1]), (0, 0)); ns = r[3] - n0; c = r[2] - c0
    nested = r[1].startswith(("every:", "sub:")) or r[1] == "tasks"
    if nested: nest[r[0]][r[1]] = (ns, c)
    else: pl[r[0]] += ns
    k = r[1]; hk[k][0] += c; hk[k][1] += ns
print("window ticks", t, "(%d..%d)" % (a["tick"], b["tick"]))
tot = sum(pl.values()); print("TOTAL plugin hooks: %.3f ms/tick" % (tot / t / 1e6))
print("\n| plugin | ms/tick | share | top nested (ms/tick; ms per call) |\n|---|---:|---:|---|")
for p, ns in sorted(pl.items(), key=lambda x: -x[1])[:top]:
    n = sorted(nest[p].items(), key=lambda x: -x[1][0])[:2]
    print("| %s | %.4f | %.1f%% | %s |" % (p, ns / t / 1e6, 100 * ns / tot, "; ".join("%s %.4f (%.3f ms/call)" % (k, v[0] / t / 1e6, v[0] / max(v[1], 1) / 1e6) for k, v in n)))
print("\n| hook / row (summed over plugins) | calls/tick | ms/tick | us/call |\n|---|---:|---:|---:|")
for k, (c, ns) in sorted(hk.items(), key=lambda x: -x[1][1])[:top]:
    print("| %s | %.2f | %.4f | %.2f |" % (k, c / t, ns / t / 1e6, ns / max(c, 1) / 1e3))
