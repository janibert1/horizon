use crate::{
    geometry::Pos,
    nbt::{self, Nbt},
};
use std::collections::BTreeMap;

pub const MAX_BLOCKS: usize = 8_000_000;
pub const MAX_ENTITIES: usize = 16_384;
#[derive(Clone, Debug, PartialEq)]
pub struct BiomeClipboard {
    pub palette: Vec<String>,
    pub blocks: Vec<u32>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Clipboard {
    pub size: [u32; 3],
    /// Minimum corner relative to the player's copy origin.
    pub offset: Pos,
    pub palette: Vec<String>,
    /// x + z*width + y*width*length (Sponge/MCEdit order).
    pub blocks: Vec<u32>,
    pub block_entities: BTreeMap<Pos, Nbt>,
    pub entities: Vec<Nbt>,
    pub biomes: Option<BiomeClipboard>,
    pub data_version: i32,
}
impl Clipboard {
    pub fn index(&self, p: Pos) -> Option<usize> {
        if (0..3).any(|i| p[i] < 0 || p[i] as u32 >= self.size[i]) {
            return None;
        }
        Some(
            p[0] as usize
                + self.size[0] as usize * (p[2] as usize + self.size[2] as usize * p[1] as usize),
        )
    }
    pub fn pos(&self, n: usize) -> Pos {
        let w = self.size[0] as usize;
        let l = self.size[2] as usize;
        [(n % w) as i32, (n / (w * l)) as i32, ((n / w) % l) as i32]
    }
    pub fn state(&self, p: Pos) -> Option<&str> {
        self.palette
            .get(*self.blocks.get(self.index(p)?)? as usize)
            .map(String::as_str)
    }
    /// Rotate around the copy origin, retaining negative paste offsets.
    pub fn rotate_y(&mut self, quarter_turns: i32) -> Result<(), String> {
        for _ in 0..quarter_turns.rem_euclid(4) {
            let old = self.clone();
            let entities = old
                .entities
                .iter()
                .map(|e| transform_entity(e, old.size, 0, false, 0))
                .collect::<Result<Vec<_>, _>>()?;
            self.size = [old.size[2], old.size[1], old.size[0]];
            self.offset = [
                -old.offset[2] - old.size[2] as i32 + 1,
                old.offset[1],
                old.offset[0],
            ];
            for n in 0..old.blocks.len() {
                let p = old.pos(n);
                let q = [old.size[2] as i32 - 1 - p[2], p[1], p[0]];
                let i = self.index(q).unwrap();
                self.blocks[i] = old.blocks[n];
                if let (Some(b), Some(source)) = (&mut self.biomes, &old.biomes) {
                    b.blocks[i] = source.blocks[n];
                }
            }
            self.block_entities = old
                .block_entities
                .into_iter()
                .map(|(p, t)| ([old.size[2] as i32 - 1 - p[2], p[1], p[0]], t))
                .collect();
            self.palette = self
                .palette
                .iter()
                .map(|s| transform_state(s, 0, false))
                .collect();
            self.entities = entities;
        }
        Ok(())
    }
    pub fn flip(&mut self, axis: usize) -> Result<(), String> {
        if axis > 2 {
            return Err("Invalid flip axis".into());
        }
        let old = self.clone();
        let entities = old
            .entities
            .iter()
            .map(|e| transform_entity(e, old.size, axis, true, 0))
            .collect::<Result<Vec<_>, _>>()?;
        self.offset[axis] = -old.offset[axis] - old.size[axis] as i32 + 1;
        for n in 0..old.blocks.len() {
            let mut p = old.pos(n);
            p[axis] = old.size[axis] as i32 - 1 - p[axis];
            let i = self.index(p).unwrap();
            self.blocks[i] = old.blocks[n];
            if let (Some(b), Some(source)) = (&mut self.biomes, &old.biomes) {
                b.blocks[i] = source.blocks[n];
            }
        }
        self.block_entities = old
            .block_entities
            .into_iter()
            .map(|(mut p, t)| {
                p[axis] = old.size[axis] as i32 - 1 - p[axis];
                (p, t)
            })
            .collect();
        self.palette = self
            .palette
            .iter()
            .map(|s| transform_state(s, axis, true))
            .collect();
        self.entities = entities;
        Ok(())
    }
}
fn numeric(value: &Nbt) -> Option<f64> {
    match value {
        Nbt::Double(n) => Some(f64::from_bits(*n)),
        Nbt::Float(n) => Some(f64::from(f32::from_bits(*n))),
        _ => value.int().map(f64::from),
    }
}
pub fn entity_position(value: &Nbt) -> Result<[f64; 3], String> {
    let Some(Nbt::List(_, values)) = value.get("Pos") else {
        return Err("Entity position is missing".into());
    };
    if values.len() != 3 {
        return Err("Entity position must have three coordinates".into());
    }
    let mut p = [0.0; 3];
    for i in 0..3 {
        p[i] = numeric(&values[i])
            .filter(|v| v.is_finite())
            .ok_or("Entity coordinate must be finite")?;
    }
    Ok(p)
}
fn transform_entity(
    entity: &Nbt,
    size: [u32; 3],
    axis: usize,
    flip: bool,
    depth: usize,
) -> Result<Nbt, String> {
    if depth > 32 {
        return Err("Entity passenger nesting limit".into());
    }
    let mut p = entity_position(entity)?;
    if flip {
        p[axis] = f64::from(size[axis]) - p[axis];
    } else {
        p = [f64::from(size[2]) - p[2], p[1], p[0]];
    }
    let Nbt::Compound(mut data) = entity.clone() else {
        return Err("Entity compound required".into());
    };
    data.insert(
        "Pos".into(),
        Nbt::List(6, p.into_iter().map(|n| Nbt::Double(n.to_bits())).collect()),
    );
    if let Some(Nbt::List(_, values)) = data.get_mut("Rotation") {
        if values.len() != 2 {
            return Err("Entity rotation must have yaw and pitch".into());
        }
        let mut yaw = numeric(&values[0])
            .filter(|n| n.is_finite())
            .ok_or("Invalid entity yaw")?;
        let mut pitch = numeric(&values[1])
            .filter(|n| n.is_finite())
            .ok_or("Invalid entity pitch")?;
        if !flip {
            yaw += 90.0;
        } else if axis == 0 {
            yaw = -yaw;
        } else if axis == 2 {
            yaw = 180.0 - yaw;
        } else {
            pitch = -pitch;
        }
        *values = vec![
            Nbt::Float((yaw.rem_euclid(360.0) as f32).to_bits()),
            Nbt::Float((pitch as f32).to_bits()),
        ];
    }
    if let Some(Nbt::List(_, values)) = data.get_mut("Motion") {
        if values.len() != 3 {
            return Err("Entity motion must have three coordinates".into());
        }
        let mut p = [0.0; 3];
        for i in 0..3 {
            p[i] = numeric(&values[i])
                .filter(|n| n.is_finite())
                .ok_or("Invalid entity motion")?;
        }
        if flip {
            p[axis] = -p[axis];
        } else {
            p = [-p[2], p[1], p[0]];
        }
        *values = p.into_iter().map(|n| Nbt::Double(n.to_bits())).collect();
    }
    for key in ["Facing", "facing"] {
        if let Some(value) = data.get_mut(key)
            && let Some(n) = value.int()
        {
            let name = match n {
                0 => "down",
                1 => "up",
                2 => "north",
                3 => "south",
                4 => "west",
                5 => "east",
                _ => continue,
            };
            let n = match direction(name, axis, flip) {
                "down" => 0,
                "up" => 1,
                "north" => 2,
                "south" => 3,
                "west" => 4,
                _ => 5,
            };
            *value = Nbt::Byte(n);
        }
    }
    if let Some(Nbt::List(_, passengers)) = data.get_mut("Passengers") {
        for passenger in passengers {
            *passenger = transform_entity(passenger, size, axis, flip, depth + 1)?;
        }
    }
    Ok(Nbt::Compound(data))
}

fn direction(s: &str, axis: usize, flip: bool) -> &str {
    if !flip {
        match s {
            "north" => "east",
            "east" => "south",
            "south" => "west",
            "west" => "north",
            x => x,
        }
    } else {
        match (axis, s) {
            (0, "east") => "west",
            (0, "west") => "east",
            (1, "up") => "down",
            (1, "down") => "up",
            (2, "north") => "south",
            (2, "south") => "north",
            (_, x) => x,
        }
    }
}
fn transform_state(s: &str, axis: usize, flip: bool) -> String {
    let Some((name, props)) = s.split_once('[') else {
        return s.into();
    };
    let mut m: BTreeMap<String, String> = props
        .trim_end_matches(']')
        .split(',')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    if let Some(v) = m.get_mut("facing") {
        *v = direction(v, axis, flip).into();
    }
    // Fences, walls, vines, redstone wire and mushroom faces store connections
    // in property names, rather than in a single facing property.
    let connections: Vec<_> = ["north", "east", "south", "west", "up", "down"]
        .into_iter()
        .filter_map(|k| m.remove(k).map(|v| (k, v)))
        .collect();
    for (k, v) in connections {
        m.insert(direction(k, axis, flip).into(), v);
    }
    if !flip && let Some(v) = m.get_mut("axis") {
        *v = match v.as_str() {
            "x" => "z",
            "z" => "x",
            x => x,
        }
        .into();
    }
    if let Some(v) = m.get_mut("rotation")
        && let Ok(n) = v.parse::<i32>()
    {
        *v = if !flip {
            (n + 4).rem_euclid(16)
        } else if axis == 0 {
            (-n).rem_euclid(16)
        } else if axis == 2 {
            (8 - n).rem_euclid(16)
        } else {
            n
        }
        .to_string();
    }
    if flip && axis == 1 {
        for key in ["half", "type"] {
            if let Some(v) = m.get_mut(key) {
                *v = match v.as_str() {
                    "top" => "bottom",
                    "bottom" => "top",
                    x => x,
                }
                .into();
            }
        }
        if let Some(v) = m.get_mut("face") {
            *v = match v.as_str() {
                "floor" => "ceiling",
                "ceiling" => "floor",
                x => x,
            }
            .into();
        }
    }
    if flip
        && axis != 1
        && let Some(v) = m.get_mut("hinge")
    {
        *v = match v.as_str() {
            "left" => "right",
            "right" => "left",
            x => x,
        }
        .into();
    }
    if let Some(v) = m.get_mut("shape") {
        if name.ends_with("_stairs") {
            if flip && axis != 1 {
                *v = match v.as_str() {
                    "inner_left" => "inner_right",
                    "inner_right" => "inner_left",
                    "outer_left" => "outer_right",
                    "outer_right" => "outer_left",
                    x => x,
                }
                .into();
            }
        } else if name.ends_with("rail") {
            if let Some(d) = v.strip_prefix("ascending_") {
                let mut d = direction(d, axis, flip).to_owned();
                if flip && axis == 1 {
                    d = direction(&d, if d == "east" || d == "west" { 0 } else { 2 }, true).into();
                }
                *v = format!("ascending_{d}");
            } else if let Some((a, b)) = v.split_once('_') {
                let a = direction(a, axis, flip);
                let b = direction(b, axis, flip);
                let has = |n| a == n || b == n;
                *v = if has("north") && has("south") {
                    "north_south"
                } else if has("east") && has("west") {
                    "east_west"
                } else if has("north") && has("east") {
                    "north_east"
                } else if has("north") && has("west") {
                    "north_west"
                } else if has("south") && has("east") {
                    "south_east"
                } else {
                    "south_west"
                }
                .into();
            }
        }
    }
    format!(
        "{name}[{}]",
        m.into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn integer(t: &Nbt, k: &str) -> Result<i32, String> {
    t.get(k)
        .and_then(Nbt::int)
        .ok_or_else(|| format!("Missing integer {k}"))
}
fn vector(t: Option<&Nbt>) -> Option<Pos> {
    if let Some(Nbt::Ints(v)) = t {
        v.as_slice().try_into().ok()
    } else {
        None
    }
}
fn volume(size: [u32; 3]) -> Result<usize, String> {
    let n = size
        .into_iter()
        .try_fold(1usize, |n, s| n.checked_mul(s as usize))
        .ok_or("Schematic size overflow")?;
    if n == 0 || n > MAX_BLOCKS {
        return Err("Schematic volume outside 1..8,000,000 blocks".into());
    }
    Ok(n)
}
pub fn load(bytes: &[u8]) -> Result<Clipboard, String> {
    load_with_legacy(bytes, &legacy_state)
}
pub fn load_with_legacy(
    bytes: &[u8],
    legacy_mapper: &dyn Fn(u16, u8) -> Result<String, String>,
) -> Result<Clipboard, String> {
    let (_, root) = nbt::read(bytes)?;
    let root = root.get("Schematic").unwrap_or(&root);
    let size = [
        integer(root, "Width")? as u16 as u32,
        integer(root, "Height")? as u16 as u32,
        integer(root, "Length")? as u16 as u32,
    ];
    let n = volume(size)?;
    if root
        .get("Blocks")
        .is_some_and(|b| matches!(b, Nbt::Bytes(_)))
    {
        return legacy(root, size, n, legacy_mapper);
    }
    let version = integer(root, "Version")?;
    if ![2, 3].contains(&version) {
        return Err(format!("Unsupported Sponge version {version}"));
    }
    let section = if version == 3 {
        root.get("Blocks").ok_or("Missing Blocks compound")?
    } else {
        root
    };
    let Some(Nbt::Compound(pal)) = section.get("Palette") else {
        return Err("Missing Palette".into());
    };
    if pal.is_empty() || pal.len() > n.max(4096) {
        return Err("Invalid palette size".into());
    }
    let mut palette = vec![String::new(); pal.len()];
    for (state, id) in pal {
        let id = id.int().ok_or("Invalid palette ID")?;
        if id < 0 || id as usize >= palette.len() || !palette[id as usize].is_empty() {
            return Err("Non-contiguous or duplicate palette ID".into());
        }
        palette[id as usize] = state.clone();
    }
    let Some(Nbt::Bytes(data)) = section.get(if version == 3 { "Data" } else { "BlockData" })
    else {
        return Err("Missing block data".into());
    };
    let mut blocks = Vec::with_capacity(n);
    let mut at = 0;
    for _ in 0..n {
        let mut v = 0u32;
        let mut done = false;
        for shift in (0..35).step_by(7) {
            let b = *data.get(at).ok_or("Truncated block VarInt")?;
            at += 1;
            if shift == 28 && b > 15 {
                return Err("Block VarInt overflow".into());
            }
            v |= u32::from(b & 127) << shift;
            if b & 128 == 0 {
                done = true;
                break;
            }
        }
        if !done || v as usize >= palette.len() {
            return Err("Invalid block palette index".into());
        }
        blocks.push(v);
    }
    if at != data.len() {
        return Err("Trailing block data".into());
    }
    let offset = vector(root.get("Offset")).unwrap_or([0; 3]);
    let metadata = root.get("Metadata");
    // Both versions store min-origin. V3 Metadata.WorldEdit.Origin restores
    // the absolute clipboard origin; it must not be subtracted a second time.
    let offset = if version == 2 {
        if let Some(m) = metadata {
            match (
                integer(m, "WEOffsetX"),
                integer(m, "WEOffsetY"),
                integer(m, "WEOffsetZ"),
            ) {
                (Ok(x), Ok(y), Ok(z)) => [x, y, z],
                _ => offset,
            }
        } else {
            offset
        }
    } else {
        offset
    };
    let mut c = Clipboard {
        size,
        offset,
        palette,
        blocks,
        block_entities: BTreeMap::new(),
        entities: vec![],
        biomes: read_biomes(root, version, size)?,
        data_version: root.get("DataVersion").and_then(Nbt::int).unwrap_or(0),
    };
    if let Some(Nbt::List(_, list)) = section.get("BlockEntities") {
        for e in list {
            let p = vector(e.get("Pos")).ok_or("Block entity lacks Pos")?;
            if c.index(p).is_none() {
                return Err("Block entity outside schematic".into());
            }
            let mut d = e.get("Data").cloned().unwrap_or_else(|| e.clone());
            if let Nbt::Compound(m) = &mut d {
                m.remove("Pos");
                if let Some(id) = e.get("Id") {
                    m.insert("id".into(), id.clone());
                }
                m.remove("Id");
            }
            c.block_entities.insert(p, d);
        }
    }
    if let Some(Nbt::List(_, v)) = root.get("Entities") {
        if v.len() > MAX_ENTITIES {
            return Err("Too many schematic entities".into());
        }
        c.entities = v.iter().map(normalize_entity).collect::<Result<_, _>>()?;
    }
    Ok(c)
}
pub fn save(c: &Clipboard, version: i32) -> Result<Vec<u8>, String> {
    if c.entities.len() > MAX_ENTITIES {
        return Err("Too many schematic entities".into());
    }
    if ![2, 3].contains(&version) {
        return Err("Write formats: sponge.2, sponge.3".into());
    }
    if volume(c.size)? != c.blocks.len() || c.size.iter().any(|n| *n > 65535) {
        return Err("Invalid clipboard dimensions".into());
    }
    // Datafixing can collapse distinct old states to one current state. A
    // compound cannot contain duplicate palette names, so assign dense IDs
    // again and remap every block before writing its VarInt.
    let mut dense = BTreeMap::new();
    let mut remap = Vec::with_capacity(c.palette.len());
    for name in &c.palette {
        let next = dense.len() as u32;
        remap.push(*dense.entry(name.clone()).or_insert(next));
    }
    let mut data = Vec::new();
    for &id in &c.blocks {
        if id as usize >= c.palette.len() {
            return Err("Invalid clipboard palette index".into());
        }
        let mut x = remap[id as usize];
        loop {
            let mut b = (x & 127) as u8;
            x >>= 7;
            if x > 0 {
                b |= 128;
            }
            data.push(b);
            if x == 0 {
                break;
            }
        }
    }
    let palette = Nbt::compound(
        dense
            .iter()
            .map(|(s, id)| (s.clone(), Nbt::Int(*id as i32))),
    );
    let entities = Nbt::List(
        10,
        c.block_entities
            .iter()
            .map(|(p, data)| {
                if version == 3 {
                    let id = data
                        .get("id")
                        .cloned()
                        .unwrap_or(Nbt::String(String::new()));
                    Nbt::compound([
                        ("Pos", Nbt::Ints(p.to_vec())),
                        ("Id", id),
                        ("Data", data.clone()),
                    ])
                } else {
                    let mut d = data.clone();
                    if let Nbt::Compound(m) = &mut d {
                        m.insert("Pos".into(), Nbt::Ints(p.to_vec()));
                        if let Some(id) = m.remove("id") {
                            m.insert("Id".into(), id);
                        }
                    }
                    d
                }
            })
            .collect(),
    );
    let mut root = BTreeMap::from([
        ("Version".into(), Nbt::Int(version)),
        ("DataVersion".into(), Nbt::Int(c.data_version)),
        ("Width".into(), Nbt::Short(c.size[0] as i16)),
        ("Height".into(), Nbt::Short(c.size[1] as i16)),
        ("Length".into(), Nbt::Short(c.size[2] as i16)),
        ("Offset".into(), Nbt::Ints(c.offset.to_vec())),
        (
            "Entities".into(),
            Nbt::List(
                10,
                c.entities
                    .iter()
                    .map(|e| encode_entity(e, version))
                    .collect::<Result<_, _>>()?,
            ),
        ),
    ]);
    if version == 3 {
        root.insert(
            "Blocks".into(),
            Nbt::compound([
                ("Palette", palette),
                ("Data", Nbt::Bytes(data)),
                ("BlockEntities", entities),
            ]),
        );
        if let Some(b) = &c.biomes {
            root.insert("Biomes".into(), biome_section(b, &b.blocks)?);
        }
    } else {
        root.insert("PaletteMax".into(), Nbt::Int(c.palette.len() as i32));
        root.insert("Palette".into(), palette);
        root.insert("BlockData".into(), Nbt::Bytes(data));
        root.insert("BlockEntities".into(), entities);
        if let Some(b) = &c.biomes {
            let columns = &b.blocks[..(c.size[0] as usize * c.size[2] as usize)];
            let section = biome_section(b, columns)?;
            root.insert(
                "BiomePalette".into(),
                section.get("Palette").unwrap().clone(),
            );
            root.insert("BiomePaletteMax".into(), Nbt::Int(b.palette.len() as i32));
            root.insert("BiomeData".into(), section.get("Data").unwrap().clone());
        }
    }
    if version == 3 {
        nbt::write(
            "",
            &Nbt::compound([("Schematic", Nbt::Compound(root))]),
            true,
        )
    } else {
        nbt::write("Schematic", &Nbt::Compound(root), true)
    }
}
fn normalize_entity(e: &Nbt) -> Result<Nbt, String> {
    let mut data = e.get("Data").cloned().unwrap_or_else(|| e.clone());
    let id = e
        .get("Id")
        .or_else(|| e.get("id"))
        .or_else(|| data.get("id"))
        .cloned()
        .ok_or("Entity type is missing")?;
    let pos = e
        .get("Pos")
        .or_else(|| data.get("Pos"))
        .cloned()
        .ok_or("Entity position is missing")?;
    let Nbt::Compound(m) = &mut data else {
        return Err("Entity data must be a compound".into());
    };
    m.remove("Id");
    m.insert("id".into(), id);
    m.insert("Pos".into(), pos);
    Ok(data)
}
fn encode_entity(e: &Nbt, version: i32) -> Result<Nbt, String> {
    let Nbt::Compound(mut m) = e.clone() else {
        return Err("Entity compound required".into());
    };
    let id = m.remove("id").ok_or("Entity ID required")?;
    if version == 2 {
        m.insert("Id".into(), id);
        Ok(Nbt::Compound(m))
    } else {
        let pos = m.remove("Pos").ok_or("Entity position required")?;
        Ok(Nbt::compound([
            ("Id", id),
            ("Pos", pos),
            ("Data", Nbt::Compound(m)),
        ]))
    }
}

fn read_biomes(root: &Nbt, version: i32, size: [u32; 3]) -> Result<Option<BiomeClipboard>, String> {
    let section;
    let t = if version == 3 {
        let Some(t) = root.get("Biomes") else {
            return Ok(None);
        };
        t
    } else {
        let Some(palette) = root.get("BiomePalette") else {
            return Ok(None);
        };
        let data = root.get("BiomeData").ok_or("Missing BiomeData")?;
        section = Nbt::compound([("Palette", palette.clone()), ("Data", data.clone())]);
        &section
    };
    let Some(Nbt::Compound(palette)) = t.get("Palette") else {
        return Err("Missing biome palette".into());
    };
    if palette.is_empty() {
        return Err("Empty biome palette".into());
    }
    let mut names = vec![String::new(); palette.len()];
    for (name, id) in palette {
        let i = id.int().ok_or("Invalid biome ID")?;
        if i < 0 || i as usize >= names.len() || !names[i as usize].is_empty() {
            return Err("Duplicate/noncontiguous biome ID".into());
        }
        names[i as usize] = name.clone();
    }
    let Some(Nbt::Bytes(data)) = t.get("Data") else {
        return Err("Missing biome data".into());
    };
    let count = if version == 3 {
        volume(size)?
    } else {
        size[0] as usize * size[2] as usize
    };
    let mut blocks = Vec::with_capacity(volume(size)?);
    let mut at = 0;
    for _ in 0..count {
        let mut v = 0u32;
        let mut end = false;
        for shift in (0..35).step_by(7) {
            let b = *data.get(at).ok_or("Truncated biome data")?;
            at += 1;
            if shift == 28 && b > 15 {
                return Err("Biome VarInt overflow".into());
            }
            v |= u32::from(b & 127) << shift;
            if b & 128 == 0 {
                end = true;
                break;
            }
        }
        if !end || v as usize >= names.len() {
            return Err("Invalid biome palette index".into());
        }
        blocks.push(v);
    }
    if at != data.len() {
        return Err("Trailing biome data".into());
    }
    if version == 2 {
        for _ in 1..size[1] {
            blocks.extend_from_within(..count);
        }
    }
    Ok(Some(BiomeClipboard {
        palette: names,
        blocks,
    }))
}
fn biome_section(b: &BiomeClipboard, blocks: &[u32]) -> Result<Nbt, String> {
    let palette = Nbt::compound(
        b.palette
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), Nbt::Int(i as i32))),
    );
    let mut data = Vec::new();
    for &index in blocks {
        if index as usize >= b.palette.len() {
            return Err("Invalid clipboard biome index".into());
        }
        let mut x = index;
        loop {
            let byte = (x & 127) as u8;
            x >>= 7;
            data.push(byte | if x == 0 { 0 } else { 128 });
            if x == 0 {
                break;
            }
        }
    }
    Ok(Nbt::compound([
        ("Palette", palette),
        ("Data", Nbt::Bytes(data)),
    ]))
}

fn legacy(
    t: &Nbt,
    size: [u32; 3],
    n: usize,
    legacy_mapper: &dyn Fn(u16, u8) -> Result<String, String>,
) -> Result<Clipboard, String> {
    let Some(Nbt::Bytes(ids)) = t.get("Blocks") else {
        unreachable!()
    };
    let Some(Nbt::Bytes(meta)) = t.get("Data") else {
        return Err("Legacy schematic lacks Data".into());
    };
    if ids.len() != n || meta.len() != n {
        return Err("Wrong legacy array length".into());
    }
    let add = match t.get("AddBlocks") {
        Some(Nbt::Bytes(b)) => Some(b),
        _ => None,
    };
    let mut palette = Vec::new();
    let mut blocks = Vec::with_capacity(n);
    for i in 0..n {
        let high = add.and_then(|a| a.get(i / 2)).copied().unwrap_or(0);
        let id =
            u16::from(ids[i]) | ((u16::from(if i & 1 == 0 { high & 15 } else { high >> 4 })) << 8);
        let s = legacy_mapper(id, meta[i] & 15)?;
        let ix = palette.iter().position(|p| p == &s).unwrap_or_else(|| {
            palette.push(s);
            palette.len() - 1
        });
        blocks.push(ix as u32);
    }
    let mut c = Clipboard {
        size,
        offset: [
            integer(t, "WEOffsetX").unwrap_or(0),
            integer(t, "WEOffsetY").unwrap_or(0),
            integer(t, "WEOffsetZ").unwrap_or(0),
        ],
        palette,
        blocks,
        block_entities: BTreeMap::new(),
        entities: vec![],
        biomes: None,
        data_version: 1343,
    };
    if let Some(Nbt::List(_, v)) = t.get("TileEntities") {
        for e in v {
            let p = [integer(e, "x")?, integer(e, "y")?, integer(e, "z")?];
            if c.index(p).is_none() {
                return Err("Legacy block entity outside bounds".into());
            }
            c.block_entities.insert(p, e.clone());
        }
    }
    if let Some(Nbt::List(_, v)) = t.get("Entities") {
        if v.len() > MAX_ENTITIES {
            return Err("Too many schematic entities".into());
        }
        c.entities = v.clone();
    }
    Ok(c)
}
fn legacy_state(id: u16, meta: u8) -> Result<String, String> {
    let name = match id {
        0 => "air",
        1 => match meta {
            1 => "granite",
            2 => "polished_granite",
            3 => "diorite",
            4 => "polished_diorite",
            5 => "andesite",
            6 => "polished_andesite",
            _ => "stone",
        },
        2 => "grass_block",
        3 => {
            if meta == 1 {
                "coarse_dirt"
            } else if meta == 2 {
                "podzol"
            } else {
                "dirt"
            }
        }
        4 => "cobblestone",
        5 => [
            "oak_planks",
            "spruce_planks",
            "birch_planks",
            "jungle_planks",
            "acacia_planks",
            "dark_oak_planks",
        ]
        .get(meta as usize)
        .copied()
        .ok_or("Legacy plank metadata")?,
        7 => "bedrock",
        8 | 9 => "water",
        10 | 11 => "lava",
        12 => {
            if meta == 1 {
                "red_sand"
            } else {
                "sand"
            }
        }
        13 => "gravel",
        14 => "gold_ore",
        15 => "iron_ore",
        16 => "coal_ore",
        17 => {
            let species = ["oak", "spruce", "birch", "jungle"][usize::from(meta & 3)];
            let axis = match meta & 12 {
                0 => "y",
                4 => "x",
                8 => "z",
                _ => return Ok(format!("minecraft:{species}_wood")),
            };
            return Ok(format!("minecraft:{species}_log[axis={axis}]"));
        }
        20 => "glass",
        24 => "sandstone",
        35 => {
            return Ok(format!(
                "minecraft:{}_wool",
                [
                    "white",
                    "orange",
                    "magenta",
                    "light_blue",
                    "yellow",
                    "lime",
                    "pink",
                    "gray",
                    "light_gray",
                    "cyan",
                    "purple",
                    "blue",
                    "brown",
                    "green",
                    "red",
                    "black"
                ][meta as usize]
            ));
        }
        41 => "gold_block",
        42 => "iron_block",
        45 => "bricks",
        46 => "tnt",
        47 => "bookshelf",
        48 => "mossy_cobblestone",
        49 => "obsidian",
        50 => "torch",
        54 => "chest",
        56 => "diamond_ore",
        57 => "diamond_block",
        58 => "crafting_table",
        79 => "ice",
        80 => "snow_block",
        82 => "clay",
        87 => "netherrack",
        88 => "soul_sand",
        89 => "glowstone",
        98 => "stone_bricks",
        112 => "nether_bricks",
        121 => "end_stone",
        133 => "emerald_block",
        152 => "redstone_block",
        155 => "quartz_block",
        159 => {
            return Ok(format!(
                "minecraft:{}_terracotta",
                [
                    "white",
                    "orange",
                    "magenta",
                    "light_blue",
                    "yellow",
                    "lime",
                    "pink",
                    "gray",
                    "light_gray",
                    "cyan",
                    "purple",
                    "blue",
                    "brown",
                    "green",
                    "red",
                    "black"
                ][meta as usize]
            ));
        }
        172 => "terracotta",
        173 => "coal_block",
        174 => "packed_ice",
        _ => {
            return Err(format!(
                "Legacy block {id}:{meta} needs a datafix mapping; refused rather than replaced"
            ));
        }
    };
    Ok(format!("minecraft:{name}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_collapsed_palette_preserves_every_block() {
        let mut c = load(include_bytes!(
            "../fixture/config/hplug/worldedit/schematics/medieval-house-astra.schem"
        ))
        .unwrap();
        // Model datafixing: several legacy palette states become the same current state.
        for name in &mut c.palette {
            if name.contains("stairs") {
                *name = "minecraft:oak_stairs[facing=north]".into();
            }
        }
        let expected: Vec<_> = c
            .blocks
            .iter()
            .map(|id| c.palette[*id as usize].as_str())
            .collect();
        for version in [2, 3] {
            let saved = load(&save(&c, version).unwrap()).unwrap();
            let actual: Vec<_> = saved
                .blocks
                .iter()
                .map(|id| saved.palette[*id as usize].as_str())
                .collect();
            assert_eq!(actual, expected);
            assert!(saved.palette.len() < c.palette.len());
        }
    }
    #[test]
    fn real_schematics_paste_offsets_and_roundtrip() {
        let samples: [&[u8]; 4] = [
            include_bytes!(
                "../fixture/config/hplug/worldedit/schematics/medieval-house-astra.schem"
            ),
            include_bytes!(
                "../fixture/config/hplug/worldedit/schematics/medieval-house-opus.schem"
            ),
            include_bytes!("../fixture/config/hplug/worldedit/schematics/medieval-house.schem"),
            include_bytes!("../fixture/config/hplug/worldedit/schematics/cottage.schem"),
        ];
        for bytes in samples {
            let c = load(bytes).expect("real schematic");
            assert!(c.blocks.len() > 100);
            assert!(c.palette.iter().any(|s| s.contains("planks")));
            let target = [100, 70, -100];
            let mut world = BTreeMap::new();
            for n in 0..c.blocks.len() {
                let p = c.pos(n);
                world.insert(
                    std::array::from_fn::<_, 3, _>(|i| target[i] + c.offset[i] + p[i]),
                    c.palette[c.blocks[n] as usize].clone(),
                );
            }
            assert_eq!(world.len(), c.blocks.len());
            assert!(world.values().any(|s| !s.ends_with(":air")));
            for version in [2, 3] {
                let d = load(&save(&c, version).unwrap()).unwrap();
                assert_eq!(d, c);
            }
            let mut d = c.clone();
            d.rotate_y(4).unwrap();
            assert_eq!(d, c);
        }
        assert!(load(&[10, 0, 0, 7]).is_err());
    }
    #[test]
    fn rotate_clipboard_preserves_origin_and_facing() {
        let mut c = Clipboard {
            size: [2, 1, 1],
            offset: [-1, 0, 2],
            palette: vec!["minecraft:oak_stairs[facing=north]".into()],
            blocks: vec![0; 2],
            block_entities: BTreeMap::new(),
            entities: vec![],
            biomes: None,
            data_version: 0,
        };
        c.rotate_y(1).unwrap();
        assert_eq!(c.size, [1, 1, 2]);
        assert_eq!(c.offset, [-2, 0, -1]);
        assert_eq!(c.palette[0], "minecraft:oak_stairs[facing=east]");
        c.flip(2).unwrap();
        assert_eq!(c.offset, [-2, 0, 0]);
        assert_eq!(
            transform_state(
                "minecraft:redstone_wire[east=side,north=up,south=none,west=none]",
                0,
                false
            ),
            "minecraft:redstone_wire[east=up,north=none,south=side,west=none]"
        );
        assert_eq!(
            transform_state("minecraft:rail[shape=north_east]", 0, false),
            "minecraft:rail[shape=south_east]"
        );
        assert_eq!(
            transform_state(
                "minecraft:oak_stairs[facing=east,half=bottom,shape=inner_left]",
                0,
                true
            ),
            "minecraft:oak_stairs[facing=west,half=bottom,shape=inner_right]"
        );
        assert_eq!(
            transform_state("minecraft:stone_slab[type=top,waterlogged=false]", 1, true),
            "minecraft:stone_slab[type=bottom,waterlogged=false]"
        );
    }
    #[test]
    fn sponge_offset_metadata_and_biomes() {
        let mut c = Clipboard {
            size: [2, 2, 1],
            offset: [-3, 4, 5],
            palette: vec!["minecraft:stone".into()],
            blocks: vec![0; 4],
            block_entities: BTreeMap::new(),
            entities: vec![],
            biomes: Some(BiomeClipboard {
                palette: vec!["minecraft:plains".into(), "minecraft:desert".into()],
                blocks: vec![0, 1, 0, 1],
            }),
            data_version: 3465,
        };
        let bytes = save(&c, 3).unwrap();
        let (_, mut tag) = nbt::read(&bytes).unwrap();
        if let Nbt::Compound(root) = &mut tag
            && let Some(Nbt::Compound(root)) = root.get_mut("Schematic")
        {
            root.insert(
                "Metadata".into(),
                Nbt::compound([(
                    "WorldEdit",
                    Nbt::compound([("Origin", Nbt::Ints(vec![100, 70, -40]))]),
                )]),
            );
        }
        assert_eq!(load(&nbt::write("", &tag, true).unwrap()).unwrap(), c);
        assert_eq!(load(&save(&c, 2).unwrap()).unwrap(), c);
        c.rotate_y(1).unwrap();
        assert_eq!(c.biomes.as_ref().unwrap().blocks, vec![0, 1, 0, 1]);
        c.flip(2).unwrap();
        assert_eq!(c.biomes.as_ref().unwrap().blocks, vec![1, 0, 1, 0]);
    }
    #[test]
    fn entity_formats_and_transforms_preserve_location_and_rotation() {
        let e = Nbt::compound([
            ("id", Nbt::String("minecraft:pig".into())),
            (
                "Pos",
                Nbt::List(
                    6,
                    [0.25f64, 1.5, 2.75]
                        .into_iter()
                        .map(|v| Nbt::Double(v.to_bits()))
                        .collect(),
                ),
            ),
            (
                "Rotation",
                Nbt::List(
                    5,
                    [0.0f32, 10.0]
                        .into_iter()
                        .map(|v| Nbt::Float(v.to_bits()))
                        .collect(),
                ),
            ),
        ]);
        let mut c = Clipboard {
            size: [2, 3, 4],
            offset: [-1, 0, -2],
            palette: vec!["minecraft:air".into()],
            blocks: vec![0; 24],
            block_entities: BTreeMap::new(),
            entities: vec![e],
            biomes: None,
            data_version: 3465,
        };
        for version in [2, 3] {
            assert_eq!(load(&save(&c, version).unwrap()).unwrap(), c);
        }
        c.rotate_y(1).unwrap();
        assert_eq!(entity_position(&c.entities[0]).unwrap(), [1.25, 1.5, 0.25]);
        assert_eq!(
            c.entities[0].get("Rotation"),
            Some(&Nbt::List(
                5,
                vec![Nbt::Float(90.0f32.to_bits()), Nbt::Float(10.0f32.to_bits())]
            ))
        );
        c.flip(0).unwrap();
        assert_eq!(entity_position(&c.entities[0]).unwrap(), [2.75, 1.5, 0.25]);
    }
}
