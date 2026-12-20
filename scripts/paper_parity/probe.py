#!/usr/bin/env python3
"""probe.py CMDFILE: run the same lines on both servers and print the raw replies. Lines: 'step N', 'sleep N', else a command."""
import sys, time
from concurrent.futures import ThreadPoolExecutor
from rig import Server
def run(kind):
    s = Server(kind, 'probe').wait(); out = []
    try:
        s('gamerule spawn_mobs false'); s('gamerule advance_time false'); s('gamerule random_tick_speed 0'); s('time set 6000')
        s.client('Tester', 'wait 900'); s.online('Tester'); s('gamemode creative Tester'); s('tp Tester 0 108 0'); s('forceload add -16 -16 31 31')
        s('fill -10 99 -10 10 99 10 stone'); s('tick freeze'); time.sleep(1)
        for l in open(sys.argv[1]).read().splitlines():
            if not l or l.startswith('#'): continue
            if l.startswith('step '): s.step(int(l[5:])); out.append(l)
            elif l.startswith('sleep '): time.sleep(float(l[6:])); out.append(l)
            else: out.append(f'{l}\n      -> {s(l)[:600]}')
        return out
    finally:
        s.stop()
with ThreadPoolExecutor(2) as ex:
    a, b = ex.submit(run, 'paper'), ex.submit(run, 'horizon')
    for k, r in (('PAPER', a.result()), ('HORIZON', b.result())):
        print('=====', k); print('\n'.join(r))
