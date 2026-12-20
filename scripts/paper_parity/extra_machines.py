# Our own circuits (exec'ed inside redstone_diff's names). Same shape as fixed().
EXTRA = ['qc-piston', 'qc-dropper', 'dust-decay', 'repeater-lock', 'observer-clock', 'torch-burnout', 'short-pulse',
         'hopper-chain', 'hopper-lock', 'dropper-chest', 'dispenser-water', 'slime-honey', 'piston-immovable',
         'water-flow', 'water-source', 'lava-flow', 'cobble-gen', 'comparator-chest']

def extra(i, name, ticks):
    ox, oy, oz = ORIGIN[0] + SPACING * i, ORIGIN[1], ORIGIN[2]
    at = lambda x, y, z: f'{ox + x} {oy + y} {oz + z}'
    setup = [f'fill {at(-1, -1, -1)} {at(15, -1, 8)} stone']
    events = {}
    put = lambda x, y, z, s: setup.append(f'setblock {at(x, y, z)} {s}')
    ev = lambda t, x, y, z, s: events.setdefault(t, []).append(f'setblock {at(x, y, z)} {s}')
    if name == 'qc-piston':
        put(2, 0, 2, 'piston[facing=east]'); ev(2, 2, 2, 2, 'redstone_block'); ev(8, 5, 0, 5, 'stone'); ev(12, 2, 1, 2, 'stone')
    elif name == 'qc-dropper':
        put(2, 0, 2, 'dropper[facing=east]{Items:[{Slot:0b,id:"minecraft:stone",count:5}]}'); put(3, 0, 2, 'chest')
        ev(2, 2, 2, 2, 'redstone_block'); ev(6, 2, 1, 2, 'stone')
    elif name == 'dust-decay':
        for x in range(1, 16): put(x, 0, 2, 'redstone_wire')
        for x in range(1, 16): put(x, 0, 4, 'redstone_wire')
        ev(2, 0, 0, 2, 'redstone_block'); ev(8, 0, 0, 2, 'air')
    elif name == 'repeater-lock':
        put(2, 0, 2, 'repeater[facing=west,delay=2]'); put(2, 0, 1, 'repeater[facing=north,delay=1]')
        ev(2, 1, 0, 2, 'redstone_block'); ev(8, 2, 0, 0, 'redstone_block'); ev(12, 1, 0, 2, 'air'); ev(18, 2, 0, 0, 'air')
    elif name == 'observer-clock':
        put(2, 0, 2, 'observer[facing=east]'); ev(1, 3, 0, 2, 'observer[facing=west]')
    elif name == 'torch-burnout':
        put(2, 0, 2, 'stone'); put(3, 0, 2, 'redstone_wall_torch[facing=east]'); put(2, 1, 2, 'redstone_wire')
        put(3, 1, 2, 'redstone_wire'); put(4, 0, 2, 'redstone_wire'); ev(2, 3, 1, 2, 'air')
        for t in range(2, 30, 3): ev(t, 1, 0, 2, 'redstone_block'); ev(t + 1, 1, 0, 2, 'air')
    elif name == 'short-pulse':
        put(2, 0, 2, 'sticky_piston[facing=east]'); put(3, 0, 2, 'stone'); ev(2, 2, 1, 2, 'redstone_block'); ev(3, 2, 1, 2, 'air')
    elif name in ('hopper-chain', 'hopper-lock'):
        put(5, 0, 2, 'chest'); put(4, 0, 2, 'hopper[facing=east]'); put(3, 0, 2, 'hopper[facing=east]')
        put(2, 0, 2, 'hopper[facing=east]{Items:[{Slot:0b,id:"minecraft:stone",count:3}]}')
        put(6, 0, 2, 'comparator[facing=west]'); put(7, 0, 2, 'redstone_wire')
        if name == 'hopper-lock': ev(10, 3, 0, 3, 'redstone_block'); ev(30, 3, 0, 3, 'air')
    elif name == 'dropper-chest':
        put(2, 0, 2, 'dropper[facing=east]{Items:[{Slot:0b,id:"minecraft:stone",count:64}]}'); put(3, 0, 2, 'barrel')
        put(4, 0, 2, 'comparator[facing=west]'); put(5, 0, 2, 'redstone_wire')
        for t in range(1, 40, 4): ev(t, 2, 1, 2, 'redstone_block'); ev(t + 2, 2, 1, 2, 'air')
    elif name == 'dispenser-water':
        put(2, 0, 2, 'dispenser[facing=east]{Items:[{Slot:0b,id:"minecraft:water_bucket",count:1}]}')
        ev(2, 2, 1, 2, 'redstone_block'); ev(6, 2, 1, 2, 'air'); ev(20, 2, 1, 2, 'redstone_block'); ev(24, 2, 1, 2, 'air')
    elif name == 'slime-honey':
        put(2, 0, 3, 'sticky_piston[facing=east]'); put(3, 0, 3, 'slime_block'); put(3, 0, 4, 'honey_block'); put(3, 1, 3, 'slime_block')
        put(4, 1, 3, 'honey_block'); put(3, 0, 2, 'stone'); ev(2, 1, 0, 3, 'redstone_block'); ev(10, 1, 0, 3, 'air')
    elif name == 'piston-immovable':
        for z, s in enumerate(['obsidian', 'chest', 'hopper', 'glazed_terracotta_placeholder', 'furnace', 'white_glazed_terracotta']):
            if s.startswith('glazed'): s = 'note_block'
            put(2, 0, z, 'sticky_piston[facing=east]'); put(3, 0, z, s); ev(2, 1, 0, z, 'redstone_block'); ev(10, 1, 0, z, 'air')
    elif name == 'water-flow':
        ev(1, 2, 0, 3, 'water')
    elif name == 'water-source':
        for x in range(1, 5): put(x, 0, 2, 'stone'); put(x, 0, 4, 'stone')
        put(1, 0, 3, 'stone'); put(4, 0, 3, 'stone'); ev(1, 2, 0, 3, 'water'); ev(1, 3, 0, 3, 'water'); ev(20, 2, 0, 3, 'air')
    elif name == 'lava-flow':
        ev(1, 3, 0, 3, 'lava')
    elif name == 'cobble-gen':
        for x in range(0, 9): put(x, 0, 2, 'stone'); put(x, 0, 4, 'stone')
        put(0, 0, 3, 'stone'); put(8, 0, 3, 'stone'); ev(1, 1, 0, 3, 'water'); ev(1, 5, 0, 3, 'lava'); ev(70, 4, 0, 3, 'air')
    elif name == 'comparator-chest':
        for z, n in enumerate([0, 1, 4, 27]):
            items = ','.join(f'{{Slot:{k}b,id:"minecraft:stone",count:64}}' for k in range(n))
            put(2, 0, z * 2, f'chest{{Items:[{items}]}}'); put(3, 0, z * 2, 'comparator[facing=west]')
            for x in range(4, 8): put(x, 0, z * 2, 'redstone_wire')
    else:
        raise ValueError(name)
    return {'name': name, 'setup': setup, 'events': events, 'box': box_of(i, (15, 3, 8)), 'ticks': ticks}
