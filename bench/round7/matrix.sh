#!/bin/zsh
# usage: matrix.sh RUNSPEC...   each KIND:BOTS:BEHAVIOUR:SCENARIO:REP . One line per finished run.
# KIND: paper | h59 | h0 (binaries in rel/) | fix (all plugins, binaries in rel-fix/). A run with a result is skipped.
cd /Users/jan/horizon-port/b1220-bench
for s in "$@"; do
  a=(${(s.:.)s}); l=r7_${a[4]}_${a[2]}_${a[1]}_${a[5]}
  k=$a[1]; bin=rel; [ $k = fix ] && { k=h59; bin=rel-fix; }
  [ -s out/$l.json ] || R7_BIN=$PWD/$bin nice -n 19 python3 -I r7_bench.py $l $k $a[2] $a[3] --scenario $a[4] --measure ${MEASURE:-120} > /dev/null 2>&1
  python3 -I -c '
import json,sys; r=json.load(open("out/%s.json"%sys.argv[1])); m=r.get("mspt") or {}
print(sys.argv[1], r.get("error") or "", "avg",m.get("average"),"p99",m.get("p99"),"worst",r.get("mspt_worst_p99"),"rss",(r.get("rss_mb") or {}).get("mean"),
"cpu",r.get("cpu_percent"),"ch/s",r.get("chunks_per_second"),"tps",r.get("tps"),"ent",r.get("entities_setup"),r.get("entities_end"),"rs",r.get("redstone_hits"),"joined",r.get("bots_joined"),"load",r.get("load_during_mean"))' $l
done
