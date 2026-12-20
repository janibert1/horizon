#!/bin/sh
# run.sh SCRIPT ARGS...: under the netcup memory/CPU cap
cd "$(dirname "$0")" && exec systemd-run --user --scope -q -p MemoryMax=3500M -p MemorySwapMax=0 -p CPUQuota=300% nice -n 10 python3 -u "$@"
