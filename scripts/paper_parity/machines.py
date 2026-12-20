#!/usr/bin/env python3
"""Redstone machines (upstream's tools/redstone_diff.py circuits and random soups, plus ours) on Paper and on
Horizon, frozen world stepped tick by tick, block states compared from the saved region files."""
import ast, json, os, pathlib, random, sys, threading, glob, time
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / 'tools'))
import anvil_dump as anvil
from rig import Server, RIG

HERE = pathlib.Path(__file__).resolve().parent
# upstream's definitions, without its imports of the vanilla client driver
src = (HERE.parent.parent / 'tools' / 'redstone_diff.py').read_text()
tree = ast.parse(src)
keep = [n for n in tree.body if (isinstance(n, ast.FunctionDef) and n.name in ('box_of', 'component', 'soup', 'fixed', 'norm'))
        or (isinstance(n, ast.Assign) and n.targets[0].id in ('PRELUDE', 'ORIGIN', 'SPACING', 'SIZE', 'SIX', 'FOUR', 'DEFAULT', 'FIXED'))]
ns = {'random': random, 're': __import__('re')}
exec(compile(ast.Module(body=keep, type_ignores=[]), 'redstone_diff', 'exec'), ns)
exec((HERE / 'extra_machines.py').read_text(), ns)

def chunk_blocks(path, wanted):
    """{(x,y,z): state} of the wanted positions in one region file."""
    rx, rz = map(int, path.name.split('.')[1:3])
    chunks = anvil.region_chunks(path)
    out = {}
    for (cx, cz), poss in wanted.items():
        if (cx >> 5, cz >> 5) != (rx, rz): continue
        c = chunks[(cx & 31, cz & 31)]
        secs = {}
        for s in anvil.plain(c['sections'], True):
            bs = s.get('block_states')
            if bs: secs[s['Y']] = bs
        for x, y, z in poss:
            bs = secs.get(y >> 4)
            if not bs: out[(x, y, z)] = 'air'; continue
            pal = bs['palette']
            i = ((y & 15) << 8) | ((z & 15) << 4) | (x & 15)
            if len(pal) > 1:
                data = bs['data']; data = data[1] if isinstance(data, tuple) else data
                bits = max(4, (len(pal) - 1).bit_length()); per = 64 // bits
                i = ((data[i // per] & (2**64 - 1)) >> (i % per * bits)) & ((1 << bits) - 1)
            else: i = 0
            e = pal[i]
            if isinstance(e, str): e = {'id': e}
            name = e.get('id', e.get('')).removeprefix('minecraft:'); props = e.get('properties')
            out[(x, y, z)] = name + ('[' + ','.join(f'{k}={v}' for k, v in sorted(props.items())) + ']' if props else '')
    return out

def boxes_blocks(srv, machines):
    r = srv('save-all flush')
    wanted = {}
    for m in machines:
        x0, y0, z0, x1, y1, z1 = m['box']
        for x in range(x0, x1 + 1):
            for y in range(y0, y1 + 1):
                for z in range(z0, z1 + 1):
                    wanted.setdefault((x >> 4, z >> 4), []).append((x, y, z))
    blocks = {}
    regs = [pathlib.Path(p) for p in glob.glob(str(srv.dir / 'world/dimensions/minecraft/overworld/region/r.*.mca'))]
    for p in regs:
        blocks.update(chunk_blocks(p, wanted))
    return blocks

def build(names):
    out = []
    for i, name in enumerate(names):
        col, row = i % 8, i // 8
        if name.startswith('soup-'):
            _, seed, k = name.split('-')
            m = ns['soup'](col, random.Random(int(seed) * 100003 + int(k)), TICKS)
        elif name in ns['EXTRA']:
            m = ns['extra'](col, name, TICKS)
        else:
            m = ns['fixed'](col, name, TICKS)
        m['name'] = name
        dz = row * 24
        def shift(line):
            w = line.split()
            if w[0] == 'setblock' or w[0] == 'summon': at = [3 if w[0] == 'setblock' else 4]
            elif w[0] == 'fill': at = [3, 6]
            else: at = []
            for a in at: w[a] = str(int(float(w[a])) + dz) if w[0] != 'summon' else str(float(w[a]) + dz)
            return ' '.join(w)
        m['setup'] = [shift(l) for l in m['setup']]
        m['events'] = {t: [shift(l) for l in v] for t, v in m['events'].items()}
        b = m['box']; m['box'] = [b[0], b[1], b[2] + dz, b[3], b[4], b[5] + dz]
        out.append(m)
    return out

TICKS = 40
SAMPLES = sorted(set(range(0, 25)) | {26, 28, 32, 36, 40, 60, 100})

def run(kind, names):
    machines = build(names)
    srv = Server(kind, 'machines').wait()
    try:
        for c in ns['PRELUDE']: srv(c)
        srv('tick freeze')
        for m in machines:
            b = m['box']
            srv(f'forceload add {b[0]-16} {b[2]-16} {b[3]+16} {b[5]+16}')
        srv.client('Tester', 'wait 900'); srv.online('Tester')
        srv(f'gamemode spectator Tester'); srv(f'tp Tester {200+90} 270 {200+len(names)//8*12}')
        time.sleep(3)
        bad = []
        mutate = os.environ.get('MUTATE_HORIZON')
        if mutate and kind != 'paper':   # self-test: the comparison must notice one changed block
            machines[0]['setup'].append(mutate)
        for m in machines:
            for line in m['setup']:
                r = srv(line)
                if ('Unknown' in r or 'Incorrect' in r or 'Expected' in r) : bad.append((line, r))
        frames = {m['name']: [] for m in machines}
        tick = 0
        for s in SAMPLES:
            while tick < s:
                for m in machines:
                    for line in m['events'].get(tick, []): srv(line)
                srv.step(1); tick += 1
            blocks = boxes_blocks(srv, machines)
            for m in machines:
                x0, y0, z0, x1, y1, z1 = m['box']
                frames[m['name']].append((s, {f'{x-x0-1},{y-y0-1},{z-z0-1}': v for (x, y, z), v in blocks.items()
                                              if x0 <= x <= x1 and y0 <= y <= y1 and z0 <= z <= z1 and v != 'air'}))
        return frames, bad
    finally:
        srv.stop()

def main():
    import argparse
    ap = argparse.ArgumentParser()
    ap.add_argument('--soups', type=int, default=24); ap.add_argument('--seed', type=int, default=1)
    ap.add_argument('--only', nargs='*'); ap.add_argument('--horizon', default='horizon'); ap.add_argument('--out', default='machines.json')
    a = ap.parse_args()
    names = a.only or (ns['FIXED'] + ns['EXTRA'] + [f'soup-{a.seed}-{k}' for k in range(a.soups)])
    with ThreadPoolExecutor(2) as ex:
        fp = ex.submit(run, 'paper', names); fh = ex.submit(run, a.horizon, names)
        (p, pbad), (h, hbad) = fp.result(), fh.result()
    for line, r in pbad[:8]: print('paper rejected:', line, '->', r)
    for line, r in hbad[:8]: print('horizon rejected:', line, '->', r)
    res = {}; diff = 0
    for n in names:
        first = None
        for (t, x), (_, y) in zip(p[n], h[n]):
            if x != y:
                rows = [(k, x.get(k, 'air'), y.get(k, 'air')) for k in sorted(set(x) | set(y)) if x.get(k) != y.get(k)]
                first = (t, rows); break
        res[n] = first
        if first:
            diff += 1
            print(f'{n}: DIFFERS at tick {first[0]}: {len(first[1])} blocks')
            for k, x, y in first[1][:4]: print(f'     {k}: paper {x} | horizon {y}')
        else:
            print(f'{n}: same (non-air blocks at end: {len(p[n][-1][1])})')
    json.dump({'result': res, 'paper': p, 'horizon': h}, open(RIG / a.out, 'w'))
    print(f'{diff} of {len(names)} machines differ')

if __name__ == '__main__':
    main()
