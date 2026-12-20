#!/usr/bin/env python3
"""Survival-SMP behaviour, scripted identically on Paper and Horizon.
  ./run.sh survival.py SCENARIO... (names of the sc_ functions)"""
import json, re, sys, time, pathlib
from concurrent.futures import ThreadPoolExecutor
from rig import Server, RIG

Y = 100

class W:
    """One server, with coordinates relative to the running scenario's origin."""
    def __init__(self, srv, ox): self.s, self.ox, self.out = srv, ox, {}
    def at(self, x, y, z): return f'{self.ox + x} {Y + y} {z}'
    def cmd(self, c):
        r = self.s(c)
        if re.search(r'Unknown|Incorrect|Expected|Invalid|<--\[HERE\]', r): self.out.setdefault('rejected', []).append(f'{c} -> {r}')
        return r
    def put(self, x, y, z, b): return self.cmd(f'setblock {self.at(x, y, z)} {b}')
    def fill(self, a, b, block): return self.cmd(f'fill {self.at(*a)} {self.at(*b)} {block}')
    def isb(self, x, y, z, pred): return 'passed' in self.s(f'execute if block {self.at(x, y, z)} {pred}')
    def count_blocks(self, cells, pred): return sum(self.isb(x, y, z, pred) for x, y, z in cells)
    def count(self, selector):
        r = self.s(f'execute if entity {selector}')
        m = re.search(r'count: (\d+)', r, re.I); return int(m.group(1)) if m else (1 if 'passed' in r else 0)
    def near(self, typ, x, y, z, d, extra=''):
        return self.count(f'@e[type={typ},x={self.ox + x},y={Y + y},z={z},distance=..{d}{extra}]')
    def data(self, target, path):
        r = self.s(f'data get {target} {path}')
        return r.split('data: ', 1)[1] if 'data: ' in r else ('-' if ('Found no' in r or 'No entity' in r) else r)
    def block(self, x, y, z, path): return self.data(f'block {self.at(x, y, z)}', path)
    def pos(self, sel):
        r = self.data(f'entity {sel}', 'Pos')
        v = [float(a) for a in re.findall(r'(-?[\d.]+)d', r)]
        return [round(v[0] - self.ox, 2), round(v[1] - Y, 2), round(v[2], 2)] if len(v) == 3 else r
    def step(self, n): self.s.step(n)
    def stacks(self, target, path='Items'):
        """{item: count}, read slot by slot (Paper abbreviates long `data get` replies)."""
        got = {}
        for i in range(46):
            r = self.data(target, f'{path}[{i}].id')
            m = re.search(r'"minecraft:([a-z_]+)"', r)
            if not m: break
            c = re.findall(r'\d+', self.data(target, f'{path}[{i}].count'))
            got[m.group(1)] = got.get(m.group(1), 0) + int(c[-1] if c else 1)
        return dict(sorted(got.items()))
    def bitems(self, x, y, z): return self.stacks(f'block {self.at(x, y, z)}')
    def platform(self, r=12, block='stone'):
        self.cmd(f'forceload add {self.ox - 16} -32 {self.ox + 32} 32')
        self.fill((-r, 0, -r), (r, 20, r), 'air'); self.fill((-r, -2, -r), (r, -2, r), "stone"); self.fill((-r, -1, -r), (r, -1, r), block)
    def actor(self, script, gamemode='survival', at=(0, 0, -5)):
        """A real player running an hp-client script; it waits for go('x') messages."""
        self.s.client('Actor', script + ' ; wait 2'); self.s.online('Actor')
        self.cmd('clear Actor'); self.cmd(f'gamemode {gamemode} Actor'); self.cmd('effect clear Actor')
        self.cmd(f'tp Actor {self.at(*at)}'); time.sleep(1.5)
    def go(self, tag, secs=1.0):
        self.cmd(f'say {tag}'); time.sleep(secs)
    def hold(self, item, slot=0):
        self.cmd(f'item replace entity Actor hotbar.{slot} with {item}')
    def inv(self, who='Actor'): return self.stacks(f'entity {who}', 'Inventory')
    def leave(self):
        self.s(f'kick Actor'); time.sleep(1)

def sc_furnaces(w):
    w.platform(8)
    for x, b, i in [(0, 'furnace', 'raw_iron'), (2, 'blast_furnace', 'raw_iron'), (4, 'smoker', 'beef')]:
        w.put(x, 0, 0, b)
        w.cmd(f'item replace block {w.at(x, 0, 0)} container.0 with {i} 16'); w.cmd(f'item replace block {w.at(x, 0, 0)} container.1 with coal 2')
    w.put(6, 0, 0, 'brewing_stand')
    for slot, it in [(0, 'potion[potion_contents={potion:"minecraft:water"}]'), (1, 'potion[potion_contents={potion:"minecraft:water"}]'), (3, 'nether_wart'), (4, 'blaze_powder 2')]:
        w.cmd(f'item replace block {w.at(6, 0, 0)} container.{slot} with {it}')
    for t, label in [(99, 99), (101, 200), (200, 400), (1400, 1800)]:
        w.step(t)
        for x, n in [(0, 'furnace'), (2, 'blast'), (4, 'smoker')]:
            w.out[f'{n}@{label}'] = w.bitems(x, 0, 0)
        w.out[f'brewing@{label}'] = (w.bitems(6, 0, 0), 'awkward' in w.data(f'block {w.at(6, 0, 0)}', 'Items[0].components'))

def sc_crops(w):
    """Random ticks at speed 100 for 600 ticks; counts out of 49 plants."""
    w.platform(12); w.cmd('gamerule random_tick_speed 100')
    plots = {}
    cells = lambda x0, z0, y=0: [(x0 + i, y, z0 + k) for i in range(7) for k in range(7) if not (i == 3 and k == 3)]
    def plot(name, x0, z0, soil, crop, water=True):
        w.fill((x0, -1, z0), (x0 + 6, -1, z0 + 6), soil)
        if water: w.put(x0 + 3, -1, z0 + 3, 'water')
        for c in cells(x0, z0): w.put(*c, crop)
        plots[name] = cells(x0, z0)
    plot('wheat', -12, -12, 'farmland[moisture=7]', 'wheat'); plot('carrots', -4, -12, 'farmland[moisture=7]', 'carrots')
    plot('nether_wart', 4, -12, 'soul_sand', 'nether_wart', False); plot('berries', -12, -4, 'grass_block', 'sweet_berry_bush', False)
    # cane, cactus, bamboo, kelp, stems
    for i in range(12):
        w.put(-4 + i, -1, -3, 'water'); w.put(-4 + i, -1, -2, 'sand'); w.put(-4 + i, 0, -2, 'sugar_cane')
        w.put(-4 + i, -1, 0, 'dirt'); w.put(-4 + i, 0, 0, 'bamboo')
        w.put(-4 + 2 * (i % 6), -1, 2 + 2 * (i // 6), 'sand'); w.put(-4 + 2 * (i % 6), 0, 2 + 2 * (i // 6), 'cactus')
    w.fill((-12, -1, 5), (-1, -1, 12), 'farmland[moisture=7]')
    for z in (6, 9, 11):
        w.fill((-12, -1, z - 1), (-1, -1, z - 1), 'water') if z == 6 else None
    for i in range(6):
        w.put(-12 + 2 * i, 0, 7, 'melon_stem'); w.put(-12 + 2 * i, 0, 10, 'pumpkin_stem')
    w.fill((2, -1, 6), (12, -1, 12), 'dirt'); w.fill((2, 0, 6), (12, 8, 12), 'stone'); w.fill((3, 0, 7), (11, 7, 11), 'water')
    for x in range(3, 12): w.put(x, 0, 9, 'kelp')
    w.step(1500)
    ripe = {'wheat': 'wheat[age=7]', 'carrots': 'carrots[age=7]', 'nether_wart': 'nether_wart[age=3]', 'berries': 'sweet_berry_bush[age=3]'}
    for n, pred in ripe.items(): w.out[f'{n} ripe/48'] = w.count_blocks(plots[n], pred)
    w.out['cane blocks above base/12'] = w.count_blocks([(-4 + i, h, -2) for i in range(12) for h in (1, 2)], 'sugar_cane')
    w.out['cane over 3 tall'] = w.count_blocks([(-4 + i, 3, -2) for i in range(12)], 'sugar_cane')
    w.out['bamboo blocks above base'] = w.count_blocks([(-4 + i, h, 0) for i in range(12) for h in range(1, 17)], 'bamboo')
    w.out['cactus blocks above base'] = w.count_blocks([(-4 + 2 * (i % 6), h, 2 + 2 * (i // 6)) for i in range(12) for h in (1, 2, 3)], 'cactus')
    w.out['melons'] = w.count_blocks([(x, 0, z) for x in range(-13, 1) for z in (6, 8)], 'melon')
    w.out['kelp blocks above base'] = w.count_blocks([(x, h, 9) for x in range(3, 12) for h in range(1, 8)], '#minecraft:climbable') if False else \
        w.count_blocks([(x, h, 9) for x in range(3, 12) for h in range(1, 8)], 'kelp') + w.count_blocks([(x, h, 9) for x in range(3, 12) for h in range(1, 8)], 'kelp_plant')

def sc_vehicles(w):
    w.platform(20)
    w.fill((-18, -1, 0), (18, -1, 0), 'redstone_block'); w.fill((-18, 0, 0), (18, 0, 0), 'powered_rail[shape=east_west,powered=true]')
    w.cmd(f'summon minecart {w.ox - 17}.5 {Y} 0.5 {{Motion:[0.3d,0d,0d],Tags:["cart"]}}')
    w.fill((-18, -1, 4), (18, -1, 4), 'stone'); w.fill((-18, 0, 4), (18, 0, 4), 'rail[shape=east_west]')
    w.cmd(f'summon minecart {w.ox - 17}.5 {Y} 4.5 {{Motion:[0.4d,0d,0d],Tags:["coast"]}}')
    for z, floor in [(8, 'stone'), (11, 'blue_ice'), (14, 'water')]:
        w.fill((-18, -1, z - 1), (18, -1, z + 1), floor)
        w.cmd(f'summon oak_boat {w.ox - 17}.5 {Y + 0.2} {z}.5 {{Motion:[0.5d,0d,0d],Tags:["boat{z}"]}}')
    for t, lab in [(10, 10), (20, 30), (70, 100)]:
        w.step(t)
        for tag in ('cart', 'coast', 'boat8', 'boat11', 'boat14'):
            w.out[f'{tag}@{lab}'] = w.pos(f'@e[tag={tag},limit=1]')
    # hopper minecart picks items off the floor
    w.fill((-5, -1, -6), (5, -1, -6), 'stone'); w.put(0, 0, -6, 'rail')
    w.cmd(f'summon hopper_minecart {w.ox}.5 {Y} -5.5 {{Tags:["hc"]}}')
    w.cmd(f'summon item {w.ox}.5 {Y + 0.6} -5.5 {{Item:{{id:"minecraft:diamond",count:5}}}}'); w.step(20)
    w.out['hopper minecart'] = w.stacks('entity @e[tag=hc,limit=1]')

def sc_portals(w):
    w.platform(12)
    w.fill((0, -1, 0), (3, 3, 0), 'obsidian'); w.fill((1, 0, 0), (2, 2, 0), 'air'); w.put(1, 0, 0, 'fire'); w.step(2)
    w.out['frame lit'] = w.count_blocks([(x, y, 0) for x in (1, 2) for y in (0, 1, 2)], 'nether_portal')
    w.cmd('tick unfreeze')
    w.cmd(f'summon pig {w.ox + 1}.7 {Y} 0.5 {{Tags:["trav{w.ox}"],PersistenceRequired:1b}}')
    w.cmd(f'summon item {w.ox + 2}.3 {Y + 0.2} 0.5 {{Item:{{id:"minecraft:emerald",count:7}},Tags:["gem"]}}')
    time.sleep(5)
    nx = (w.ox + 1.5) / 8
    for tag, n in [(f'trav{w.ox}', 'pig'), ('gem', 'item')]:
        w.out[f'{n} arrived in nether near x/8'] = 'passed' in w.s(f'execute in minecraft:the_nether positioned {nx} 80 0 if entity @e[tag={tag},distance=..140]')
    w.put(8, -1, 8, 'end_portal')
    w.cmd(f'summon item {w.ox + 8}.5 {Y + 0.5} 8.5 {{Item:{{id:"minecraft:gold_ingot",count:1}},Tags:["gold"]}}'); time.sleep(3)
    w.out['end portal item in the_end at platform'] = 'passed' in w.s('execute in minecraft:the_end positioned 100 50 0 if entity @e[tag=gold,distance=..12]')
    # a player through the nether portal and back
    w.actor('await done', at=(0, 0, -5))
    w.cmd(f'tp Actor {w.ox + 1}.5 {Y} 0.5'); time.sleep(8)
    w.out['player dimension'] = w.data('entity Actor', 'Dimension')
    p = [float(a) for a in re.findall(r'(-?[\d.]+)d', w.data('entity Actor', 'Pos'))]
    w.out['player nether pos'] = [round(p[0]), round(p[1]), round(p[2])]
    w.out['portal blocks in nether'] = 'passed' in w.s(f'execute in the_nether positioned {p[0]} {p[1]} {p[2]} if block ~ ~ ~ nether_portal')
    w.go('done'); w.cmd('tick freeze')

def sc_animals(w):
    w.platform(10)
    w.fill((-10, 0, -10), (10, 2, -10), 'glass'); w.fill((-10, 0, 10), (10, 2, 10), 'glass'); w.fill((-10, 0, -10), (-10, 2, 10), 'glass'); w.fill((10, 0, -10), (10, 2, 10), 'glass')
    for i, a in enumerate(['cow', 'sheep', 'pig', 'chicken']):
        for k in (0, 1):
            w.cmd(f'summon {a} {w.ox - 6 + 4 * i}.{5 + k} {Y} 0.5 {{InLove:600,Tags:["p{w.ox}"]}}')
    w.step(200)
    for a in ['cow', 'sheep', 'pig', 'chicken']: w.out[a] = w.near(a, 0, 0, 0, 20)
    w.out['xp orbs'] = w.near('experience_orb', 0, 0, 0, 20) > 0
    w.cmd(f'summon mooshroom {w.ox}.5 {Y} 5.5'); w.cmd(f'summon sheep {w.ox + 4}.5 {Y} 5.5 {{Sheared:1b}}')
    w.fill((3, -1, 4), (5, -1, 6), 'grass_block'); w.step(1200)
    w.out['cow after 1400t (babies still babies)'] = w.near('cow', 0, 0, 0, 20, ',nbt={Age:0}')
    w.out['chicken eggs laid in 1400t'] = 'n/a'

def _villagers(w, n, food=True):
    inv = ',Inventory:[{id:"minecraft:bread",count:24}]' if food else ''
    for i in range(n):
        w.cmd(f'summon villager {w.ox - 2 + i}.5 {Y} 0.5 {{PersistenceRequired:1b,Tags:["v{w.ox}"]{inv}}}')

def _room(w, r=6):
    w.platform(r + 2)
    for a, b in [((-r, 0, -r), (r, 3, -r)), ((-r, 0, r), (r, 3, r)), ((-r, 0, -r), (-r, 3, r)), ((r, 0, -r), (r, 3, r))]: w.fill(a, b, 'glass')

def sc_breeding(w):
    _room(w); w.cmd('time set 1000')
    for i in range(6): w.put(-4 + i, 0, 3, 'red_bed[facing=south,part=foot]'); w.put(-4 + i, 0, 4, 'red_bed[facing=south,part=head]')
    _villagers(w, 2); w.step(2400)
    w.out['villagers after 2400t'] = w.near('villager', 0, 0, 0, 14)

def sc_golem(w):
    """Iron-farm mechanism in six separate rooms at night: three villagers that slept recently see a zombie."""
    w.cmd('time set 14000'); base = w.ox
    rooms = [(dx, dz) for dx in (-40, 0, 40) for dz in (-20, 20)]
    w.cmd(f'forceload add {base - 56} -40 {base + 56} 40'); w.cmd(f'tp Tester {base} {Y + 12} 0'); time.sleep(2)
    for dx, dz in rooms:
        x, z = base + dx, dz
        w.cmd(f'fill {x - 9} {Y - 2} {z - 9} {x + 9} {Y - 1} {z + 9} stone')
        w.cmd(f'fill {x - 6} {Y} {z - 6} {x + 6} {Y + 2} {z + 6} glass outline')
        w.cmd(f'fill {x - 5} {Y} {z - 5} {x + 5} {Y + 2} {z + 5} air')
    slept = f'Brain:{{memories:{{"minecraft:last_slept":{{value:{w.s.gametime()}L}}}}}}'
    for dx, dz in rooms:
        x, z = base + dx, dz
        for i in range(3): w.cmd(f'summon villager {x - 2 + 2 * i}.5 {Y} {z}.5 {{PersistenceRequired:1b,{slept}}}')
        w.cmd(f'summon zombie {x}.5 {Y} {z - 3}.5 {{NoAI:1b,PersistenceRequired:1b,Silent:1b}}')
    golems = lambda: sum(w.count(f'@e[type=iron_golem,x={base + dx},y={Y},z={dz},distance=..19]') > 0 for dx, dz in rooms)
    for t in (100, 200, 600):
        w.step(t - (100 if t == 200 else 200 if t == 600 else 0))
        w.out[f'rooms with a golem by {t}t /6'] = golems()
    w.cmd('kill @e[type=!player]')

def sc_cure(w):
    _room(w, 4); w.cmd('time set 14000'); w.cmd('tick unfreeze'); w.fill((-4, 4, -4), (4, 4, 4), 'stone')
    w.cmd(f'summon zombie_villager {w.ox}.5 {Y} 0.5 {{PersistenceRequired:1b,NoAI:1b}}')
    w.actor('await a1 ; interact-last ; await done', at=(0, 0, -2))
    w.cmd(f'tp Actor {w.ox - 30} {Y + 1} 0'); w.cmd(f'tp Actor {w.ox}.5 {Y} -1.5'); time.sleep(1)
    w.cmd(f'effect give @e[type=zombie_villager,x={w.ox},y={Y},z=0,distance=..8] weakness 200'); w.hold('golden_apple')
    w.go('a1', 2)
    w.out['apple consumed'] = w.inv().get('golden_apple', 0) == 0
    w.cmd('tick freeze'); w.step(6200); w.cmd('tick unfreeze'); time.sleep(1)
    w.out['cured after 6200t'] = w.near('villager', 0, 0, 0, 10)
    w.go('done'); w.cmd('tick freeze')

def sc_trade(w):
    """Sell to a villager with its job site until locked, then let it work and restock."""
    w.s('infinitetrades off')   # Horizon's plugin port of the SMP's infinite-trades; off = the game's own rules
    _room(w, 3); w.cmd('time set 2000')
    w.put(1, 0, 0, 'composter')
    w.cmd(f'summon villager {w.ox}.5 {Y} 0.5 {{PersistenceRequired:1b,VillagerData:{{profession:"minecraft:farmer",level:1,type:"minecraft:plains"}},Xp:1,'
          'Offers:{Recipes:[{buy:{id:"minecraft:wheat",count:20},sell:{id:"minecraft:emerald",count:1},maxUses:2,uses:0,xp:2,priceMultiplier:0.05f,rewardExp:1b}]}}')
    w.cmd('tick unfreeze')
    w.actor('await a1 ; interact-last ; trade 0 ; trade 0 ; trade 0 ; close ; await done', at=(0, 0, -2))
    w.cmd(f'tp Actor {w.ox - 30} {Y + 1} 0'); w.cmd(f'tp Actor {w.ox}.5 {Y} -1.5'); time.sleep(1)
    w.hold('wheat 64'); w.go('a1', 7)
    sel = f'@e[type=villager,x={w.ox},y={Y},z=0,distance=..8,limit=1]'
    w.out['after 3 clicks (max 2)'] = w.inv()
    w.out['uses'] = w.data(f'entity {sel}', 'Offers.Recipes[0].uses')
    w.cmd('tick freeze'); w.step(2600)
    w.out['uses after 2600t working day'] = w.data(f'entity {sel}', 'Offers.Recipes[0].uses')
    w.cmd('tick unfreeze'); w.go('done'); w.cmd('tick freeze')

def sc_chunks(w):
    """A furnace and a dropped item in chunks that unload while the only players are far away."""
    ox = w.ox + 2000; w.ox = ox
    w.cmd(f'tp Tester {ox} {Y + 6} 0'); time.sleep(2)
    w.cmd(f'forceload add {ox - 16} -32 {ox + 32} 32')
    w.fill((-4, -1, -4), (4, -1, 4), 'stone'); w.put(0, 0, 0, 'furnace')
    w.cmd(f'item replace block {w.at(0, 0, 0)} container.0 with raw_iron 64'); w.cmd(f'item replace block {w.at(0, 0, 0)} container.1 with coal 16')
    w.cmd(f'summon item {ox + 2}.5 {Y} 2.5 {{Item:{{id:"minecraft:diamond",count:1}},Tags:["it"],PickupDelay:32767s}}')
    w.cmd('forceload remove all'); w.step(400)
    w.out['furnace after 400t near player'] = w.bitems(0, 0, 0)
    w.cmd(f'tp Tester {ox - 1500} {Y + 6} 0'); time.sleep(4); w.step(1000)
    w.out['loaded while away'] = 'passed' in w.s(f'execute if loaded {w.at(0, 0, 0)}')
    w.cmd(f'tp Tester {ox} {Y + 6} 0'); time.sleep(4)
    w.out['furnace after 1000t away'] = w.bitems(0, 0, 0)
    w.out['item still there'] = w.count('@e[tag=it]')
    w.out['item age'] = w.data('entity @e[tag=it,limit=1]', 'Age')

def sc_spawner(w):
    w.platform(10); w.cmd('time set 18000')
    w.put(0, 0, 0, 'spawner{SpawnData:{entity:{id:"minecraft:zombie"}},Delay:20s,MinSpawnDelay:100,MaxSpawnDelay:100,SpawnCount:4,MaxNearbyEntities:6,RequiredPlayerRange:16,SpawnRange:4}')
    w.fill((-6, 5, -6), (6, 5, 6), 'stone')
    w.cmd(f'tp Tester {w.ox} {Y + 3} 0'); w.cmd('gamemode creative Tester'); time.sleep(1)
    w.step(100); w.out['zombies @100t'] = w.near('zombie', 0, 0, 0, 12)
    w.step(500); w.out['zombies @600t (cap 6 -> 6..9)'] = w.near('zombie', 0, 0, 0, 12)

def sc_spawning(w):
    """Natural spawning rate at night: a 64x64 platform high up, player 30 blocks above its centre."""
    w.ox += 4000; o = w.ox
    w.cmd(f'tp Tester {o} 200 0'); time.sleep(3)
    w.cmd(f'forceload add {o - 48} -48 {o + 48} 48')
    w.cmd(f'fill {o - 40} 179 -40 {o - 1} 179 40 stone'); w.cmd(f'fill {o} 179 -40 {o + 40} 179 40 stone')
    w.cmd(f'tp Tester {o} 215 0'); w.cmd('gamemode creative Tester'); w.cmd('time set 18000')
    w.cmd('kill @e[type=!player]'); w.cmd('gamerule spawn_mobs true'); w.cmd('difficulty hard')
    hostiles = ['zombie', 'skeleton', 'creeper', 'spider', 'enderman', 'witch', 'zombie_villager', 'slime']
    for t in (100, 400, 1200):
        w.step(t)
        c = {m: w.count(f'@e[type={m},x={o - 40},y=178,z=-40,dx=80,dy=6,dz=80]') for m in hostiles}
        w.out[f'hostiles on platform +{t}t'] = sum(c.values())
    w.out['by type at end'] = c
    w.out['hostiles anywhere'] = sum(w.count(f'@e[type={m}]') for m in hostiles)
    w.cmd('gamerule spawn_mobs false'); w.cmd('kill @e[type=!player]')

def sc_fire(w):
    w.platform(8, 'oak_planks'); w.cmd('gamerule random_tick_speed 3'); w.cmd('gamerule fire_spread_radius_around_player 128')
    for x in range(-6, 7, 3):
        for z in range(-6, 7, 3): w.put(x, 0, z, 'fire')
    w.step(600)
    cells = [(x, -1, z) for x in range(-8, 9) for z in range(-8, 9)]
    w.out['planks burnt /289'] = 289 - w.count_blocks(cells, 'oak_planks')
    w.cmd('weather rain'); w.step(600)
    w.out['fires left after rain'] = w.count_blocks([(x, 0, z) for x in range(-8, 9) for z in range(-8, 9)], 'fire')
    w.cmd('weather clear')

def sc_weather(w):
    w.platform(8)
    cells = [(x, 0, z) for x in range(-7, 8, 2) for z in range(-7, 8, 2)]
    for c in cells: w.put(*c, 'cauldron')
    w.cmd('gamerule random_tick_speed 3'); w.cmd('weather rain'); w.step(6000)
    w.out['cauldrons with water /64'] = w.count_blocks(cells, 'water_cauldron')
    w.cmd('weather clear'); w.step(20)



def sc_farmrate(w):
    """Bigger samples: 100 cacti, 90 cane, 600 ticks at random tick speed 100."""
    w.platform(22); w.cmd('gamerule random_tick_speed 100')
    cacti = [(-20 + 2 * i, -20 + 2 * k) for i in range(10) for k in range(10)]
    w.fill((-21, -1, -21), (-1, -1, -1), 'sand')
    for x, z in cacti: w.put(x, 0, z, 'cactus')
    cane = []
    for z in (2, 5, 8):
        w.fill((-20, -1, z), (9, -1, z), 'water'); w.fill((-20, -1, z + 1), (9, -1, z + 1), 'sand')
        w.fill((-20, 0, z + 1), (9, 0, z + 1), 'sugar_cane'); cane += [(x, z + 1) for x in range(-20, 10)]
    w.step(600)
    for h in (1, 2): w.out[f'cactus at height +{h} /100'] = w.count_blocks([(x, h, z) for x, z in cacti], 'cactus')
    w.out['cactus flowers'] = w.count_blocks([(x, h, z) for x, z in cacti for h in (1, 2, 3)], 'cactus_flower')
    for h in (1, 2): w.out[f'cane at height +{h} /90'] = w.count_blocks([(x, h, z) for x, z in cane], 'sugar_cane')

def sc_spawners(w):
    """Six separate spawners, 2000 ticks each way of counting: mobs killed after every round."""
    w.platform(22); w.cmd('time set 18000'); w.cmd('gamemode creative Tester')
    spots = [(x, z) for x in (-14, 0, 14) for z in (-6, 6)]
    for x, z in spots:
        w.put(x, 0, z, 'spawner{SpawnData:{entity:{id:"minecraft:zombie",custom_spawn_rules:{block_light_limit:[0,15],sky_light_limit:[0,15]}}},Delay:100s,MinSpawnDelay:100,MaxSpawnDelay:100,SpawnCount:4,MaxNearbyEntities:40,RequiredPlayerRange:32,SpawnRange:4}')
    w.cmd(f'tp Tester {w.ox} {Y + 6} 0'); time.sleep(1)
    total = 0
    for _ in range(8):
        w.cmd('kill @e[type=zombie]'); w.step(100)
        total += w.count(f'@e[type=zombie,x={w.ox},y={Y},z=0,distance=..40]')
    w.out['spawned over 48 spawner cycles (max 192)'] = total
    w.cmd('kill @e[type=zombie]')

def _ndata(w, target, path):
    m = re.findall(r'-?\d+(?:\.\d+)?', w.data(target, path)); return float(m[-1]) if m else None

def sc_death(w):
    w.platform(12); w.cmd('tick unfreeze')
    w.put(6, 0, 6, 'red_bed[facing=south,part=foot]'); w.put(6, 0, 7, 'red_bed[facing=south,part=head]')
    w.actor('await a1 ; use %d %d 6 ; wait 1 ; await a2 ; respawn ; wait 1 ; await a3 ; respawn ; wait 1 ; await done' % (w.ox + 6, Y), at=(6, 0, 4))
    w.go('a1', 2)
    def die(keep, tag):
        w.cmd(f'gamerule keep_inventory {keep}')
        w.cmd(f'tp Actor {w.at(0, 0, 0)}'); w.cmd('clear Actor'); w.cmd('give Actor diamond 5'); w.cmd('xp set Actor 10 levels')
        w.cmd('item replace entity Actor armor.head with iron_helmet'); time.sleep(1)
        w.cmd('kill Actor'); time.sleep(1.5)
        w.out[f'keep={keep}: item stacks on floor'] = w.near('item', 0, 0, 0, 14)
        w.out[f'keep={keep}: xp orb value'] = sum(int(_ndata(w, f'entity @e[type=experience_orb,limit=1,sort=nearest,x={w.ox},y={Y},z=0]', 'Value') or 0) for _ in [0])
        w.go(tag, 2)
        p = w.pos('Actor'); w.out[f'keep={keep}: respawns at bed'] = isinstance(p, list) and abs(p[0] - 6) < 3 and abs(p[2] - 6) < 4
        w.out[f'keep={keep}: inventory after'] = w.inv(); w.out[f'keep={keep}: level after'] = _ndata(w, 'entity Actor', 'XpLevel')
        w.cmd('kill @e[type=item]'); w.cmd('kill @e[type=experience_orb]')
    die('false', 'a2'); die('true', 'a3')
    w.cmd('gamerule keep_inventory false'); w.go('done'); w.cmd('tick freeze')

def sc_sleep(w):
    w.platform(6); w.cmd('time set 14000'); w.cmd('weather thunder')
    w.put(0, 0, 0, 'red_bed[facing=south,part=foot]'); w.put(0, 0, 1, 'red_bed[facing=south,part=head]')
    w.cmd('gamemode spectator Tester'); w.cmd('tick unfreeze'); w.cmd('gamerule advance_time true'); w.cmd('gamerule advance_weather true')
    w.actor('await a1 ; use %d %d 0 ; await done' % (w.ox, Y), at=(0, 0, -2))
    w.go('a1', 1)
    w.out['player sleeping'] = _ndata(w, 'entity Actor', 'sleeping_pos[1]') is not None or w.data('entity Actor', 'SleepTimer')
    time.sleep(7)
    t = int(re.findall(r'\d+', w.s('time query time') if False else w.s('time query daytime'))[-1]) % 24000
    w.out['morning after 8s'] = t < 2000 or t > 23000
    w.go('done'); w.cmd('tick freeze'); w.cmd('gamerule advance_time false'); w.cmd('gamerule advance_weather false')
    w.cmd('weather clear'); w.cmd('gamemode creative Tester')

def _menu(w, block, items, ops):
    """Open the block's menu as Actor (items in the hotbar, slot i) and run click ops."""
    w.platform(6); w.put(0, 0, 0, block); w.cmd('tick unfreeze')
    w.actor('await a1 ; use %d %d 0 ; wait 1 ; %s ; wait 1 ; close ; wait 1 ; await done' % (w.ox, Y, ops), at=(0, 0, -2))
    w.cmd('xp set Actor 30 levels')
    for i, it in enumerate(items): w.hold(it, i)
    w.cmd('item replace entity Actor hotbar.8 with air'); time.sleep(0.5)

def sc_anvil(w):
    _menu(w, 'anvil', ['diamond_sword', 'enchanted_book[stored_enchantments={sharpness:3}]'], 'click 30 0 1 ; click 31 0 1 ; click 2 0 1')
    w.cmd('item replace entity Actor weapon.offhand with air')
    w.go('a1', 5)
    w.out['result'] = w.inv(); w.out['enchant'] = 'sharpness' in w.data('entity Actor', 'Inventory[0].components'); w.out['levels left'] = _ndata(w, 'entity Actor', 'XpLevel')
    w.go('done'); w.cmd('tick freeze')

def sc_smithing(w):
    _menu(w, 'smithing_table', ['netherite_upgrade_smithing_template', 'diamond_pickaxe[damage=100]', 'netherite_ingot'], 'click 31 0 1 ; click 32 0 1 ; click 33 0 1 ; click 3 0 1')
    w.go('a1', 5)
    w.out['result'] = w.inv(); w.out['damage kept'] = w.data('entity Actor', 'Inventory[0].components."minecraft:damage"')
    w.go('done'); w.cmd('tick freeze')

def sc_enchant(w):
    _menu(w, 'enchanting_table', ['diamond_sword', 'lapis_lazuli 10'], 'click 29 0 1 ; click 30 0 1 ; wait 1 ; button 0 ; click 0 0 1')
    w.go('a1', 6)
    inv = w.inv(); w.out['items'] = inv
    w.out['sword enchanted'] = 'enchantments' in ''.join(w.data('entity Actor', f'Inventory[{i}].components') for i in range(len(inv)))
    w.out['levels left'] = _ndata(w, 'entity Actor', 'XpLevel')
    w.go('done'); w.cmd('tick freeze')

def sc_fishing(w):
    w.platform(8); w.fill((-4, -1, 1), (4, -1, 9), 'water'); w.cmd('tick unfreeze')
    casts = 4
    ops = ' ; '.join(f'await c{i} ; useitem 0 40 ; await r{i} ; useitem 0 40' for i in range(casts))
    w.actor(ops + ' ; await done', at=(0, 0, 0))
    w.hold('fishing_rod[enchantments={lure:3}]'); time.sleep(0.5)
    bites = 0
    for i in range(casts):
        w.go(f'c{i}', 2)
        if i == 0: w.out['bobber in water'] = w.count('@e[type=fishing_bobber]')
        t0 = time.time()
        while time.time() - t0 < 35:
            y = _ndata(w, 'entity @e[type=fishing_bobber,limit=1]', 'Motion[1]')
            if y is not None and y < -0.15: bites += 1; break
            time.sleep(0.05)
        w.go(f'r{i}', 2)
    got = w.inv(); got.pop('fishing_rod', None)
    w.out['bites seen /4'] = bites; w.out['catches /4'] = sum(got.values()); w.out['loot'] = got
    w.go('done'); w.cmd('tick freeze')

def sc_items(w):
    """Buckets, milking, ender pearl."""
    w.platform(12); w.cmd('tick unfreeze'); w.put(0, -1, 2, 'water')
    w.actor('await a1 ; useitem 0 45 ; await a2 ; use %d %d 2 ; await a3 ; useitem 0 -10 ; await done' % (w.ox + 3, Y - 1), at=(0, 0, 0))
    w.hold('bucket'); time.sleep(0.5); w.go('a1', 1.5); w.out['scoop water'] = w.inv()
    w.cmd(f'tp Actor {w.at(3, 0, 0)}'); time.sleep(0.5); w.go('a2', 1); w.cmd('tick freeze'); w.cmd('tick unfreeze')
    w.out['water placed by "use" on floor'] = (w.isb(3, 0, 2, 'water'), w.inv())
    w.cmd('clear Actor'); w.cmd(f'tp Actor {w.at(-8, 0, -8)}'); w.hold('ender_pearl'); time.sleep(0.5); w.go('a3', 3)
    p = w.pos('Actor'); w.out['pearl moved player forward'] = isinstance(p, list) and p[2] > -6
    w.out['pearl damage (health)'] = _ndata(w, 'entity Actor', 'Health')
    w.go('done'); w.cmd('tick freeze')

def sc_lightning(w):
    w.platform(10); w.cmd('tick unfreeze')
    for i, m in enumerate(['pig', 'villager', 'creeper', 'mooshroom']):
        x = -8 + 5 * i
        w.cmd(f'summon {m} {w.ox + x}.5 {Y} 0.5 {{NoAI:1b,PersistenceRequired:1b}}')
        w.cmd(f'summon lightning_bolt {w.ox + x}.5 {Y} 0.5')
    time.sleep(2)
    w.out['pig -> zombified piglin'] = w.near('zombified_piglin', -8, 0, 0, 2)
    w.out['villager -> witch'] = w.near('witch', -3, 0, 0, 2)
    w.out['creeper charged'] = w.data(f'entity @e[type=creeper,x={w.ox + 2},y={Y},z=0,distance=..3,limit=1]', 'powered')
    w.out['mooshroom turned brown'] = 'brown' in w.data(f'entity @e[type=mooshroom,x={w.ox + 7},y={Y},z=0,distance=..3,limit=1]', 'Type')
    w.cmd('kill @e[type=!player]'); w.cmd('tick freeze')

SCENARIOS = {n[3:]: f for n, f in globals().items() if n.startswith('sc_')}

def run(kind, names):
    srv = Server(kind, 'surv' + names[0]).wait()
    out = {}
    try:
        for g in ['send_command_feedback false', 'spawn_mobs false', 'advance_time false', 'advance_weather false', 'random_tick_speed 0']:
            srv('gamerule ' + g)
        srv('time set 6000'); srv('weather clear')
        srv.client('Tester', 'wait 900'); srv.online('Tester'); srv(f'gamemode creative Tester')
        srv('tick freeze')
        for i, n in enumerate(names):
            w = W(srv, 200 * i); t0 = time.time()
            try:
                if n not in ('chunks', 'spawning'): srv(f'tp Tester {w.ox} {Y + 8} 0'); time.sleep(1.5)
                for g in ['gamerule random_tick_speed 0', 'time set 6000', 'weather clear', 'tick freeze']: srv(g)
                SCENARIOS[n](w)
            except Exception as e:
                w.out['ERROR'] = f'{type(e).__name__}: {e}'
            w.leave()
            print(f'[{kind}] {n} {time.time() - t0:.0f}s', flush=True)
            out[n] = w.out
        return out
    finally:
        srv.stop()

def main():
    names = sys.argv[1:] or list(SCENARIOS)
    hk = 'horizon'
    with ThreadPoolExecutor(2) as ex:
        a, b = ex.submit(run, 'paper', names), ex.submit(run, hk, names)
        p, h = a.result(), b.result()
    for n in names:
        print(f'== {n}')
        for k in dict.fromkeys(list(p[n]) + list(h[n])):
            x, y = p[n].get(k), h[n].get(k)
            print(f'  {"  " if x == y else "!="} {k}: paper {x!s:.300} | horizon {y!s:.300}')
    json.dump({'paper': p, 'horizon': h}, open(RIG / f'survival-{names[0]}.json', 'w'), indent=1)

if __name__ == '__main__':
    main()
