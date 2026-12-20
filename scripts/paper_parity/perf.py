#!/usr/bin/env python3
"""Time `tick sprint N` in a few world states on each server (engine kind from argv)."""
import sys, time
from rig import Server
out = {}
for kind in sys.argv[1:]:
    s = Server(kind, 'perf').wait()
    try:
        for g in ['spawn_mobs false', 'advance_time false', 'random_tick_speed 0', 'fire_spread_radius_around_player 128']: s('gamerule ' + g)
        s.client('Tester', 'wait 900'); s.online('Tester'); s('gamemode creative Tester'); s('tp Tester 0 108 0')
        s('forceload add -48 -48 47 47'); s('fill -24 98 -24 24 99 24 stone'); s('tick freeze'); time.sleep(3)
        def t(label, n):
            g = s.gametime(); a = time.time(); s(f'tick sprint {n}')
            while s.gametime() < g + n: time.sleep(0.05)
            out.setdefault(label, {})[kind] = round((time.time() - a) * 1000 / n, 2)
        t('idle flat, rts 0', 600)
        s('gamerule random_tick_speed 3'); t('idle flat, rts 3', 600)
        s('gamerule random_tick_speed 100'); t('idle flat, rts 100', 300)
        s('gamerule random_tick_speed 0'); s('fill -24 99 -24 24 99 24 oak_planks')
        for x in range(-21, 22, 6):
            for z in range(-21, 22, 6): s(f'setblock {x} 100 {z} fire')
        s('gamerule random_tick_speed 3'); t('burning planks, rts 3', 600)
    finally:
        s.stop()
for k, v in out.items(): print(f'{k}: ms/tick {v}')
