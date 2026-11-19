use crate::{
    geometry::Pos,
    nbt::{self, Nbt},
};
use std::collections::BTreeMap;

pub const MAX_BLOCKS: usize = 8_000_000;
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
    pub biomes: Option<Nbt>,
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
        if !self.entities.is_empty() {
            return Err("Clipboard entities cannot yet be rotated safely".into());
        }
        for _ in 0..quarter_turns.rem_euclid(4) {
            let old = self.clone();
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
            // Entity positions/yaw and block-entity internals need their own transformations.
            if !self.entities.is_empty() {
                return Err("Clipboard entities cannot yet be rotated safely".into());
            }
        }
        Ok(())
    }
    pub fn flip(&mut self, axis: usize) -> Result<(), String> {
        if axis > 2 {
            return Err("Invalid flip axis".into());
        }
        if !self.entities.is_empty() {
            return Err("Clipboard entities cannot yet be flipped safely".into());
        }
        let old = self.clone();
        self.offset[axis] = -old.offset[axis] - old.size[axis] as i32 + 1;
        for n in 0..old.blocks.len() {
            let mut p = old.pos(n);
            p[axis] = old.size[axis] as i32 - 1 - p[axis];
            let i = self.index(p).unwrap();
            self.blocks[i] = old.blocks[n];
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
        Ok(())
    }
}
fn transform_state(s: &str, axis: usize, flip: bool) -> String {
    let Some((name, props)) = s.split_once('[') else {
        return s.into();
    };
    let mut m: BTreeMap<&str, String> = props
        .trim_end_matches(']')
        .split(',')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k, v.to_owned()))
        .collect();
    if let Some(v) = m.get_mut("facing") {
        *v = if !flip {
            match v.as_str() {
                "north" => "east",
                "east" => "south",
                "south" => "west",
                "west" => "north",
                x => x,
            }
            .into()
        } else {
            match (axis, v.as_str()) {
                (0, "east") => "west",
                (0, "west") => "east",
                (1, "up") => "down",
                (1, "down") => "up",
                (2, "north") => "south",
                (2, "south") => "north",
                (_, x) => x,
            }
            .into()
        };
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
    // v2 WEOffset describes min-origin. v3 Offset is absolute min, Origin is WE copy origin.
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
        let origin = vector(
            metadata
                .and_then(|m| m.get("WorldEdit"))
                .and_then(|m| m.get("Origin")),
        )
        .unwrap_or([0; 3]);
        std::array::from_fn(|i| offset[i].saturating_sub(origin[i]))
    };
    let mut c = Clipboard {
        size,
        offset,
        palette,
        blocks,
        block_entities: BTreeMap::new(),
        entities: vec![],
        biomes: root.get("Biomes").cloned(),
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
        c.entities = v.clone();
    }
    Ok(c)
}
pub fn save(c: &Clipboard, version: i32) -> Result<Vec<u8>, String> {
    if ![2, 3].contains(&version) {
        return Err("Write formats: sponge.2, sponge.3".into());
    }
    if volume(c.size)? != c.blocks.len() || c.size.iter().any(|n| *n > 65535) {
        return Err("Invalid clipboard dimensions".into());
    }
    let mut data = Vec::new();
    for &id in &c.blocks {
        if id as usize >= c.palette.len() {
            return Err("Invalid clipboard palette index".into());
        }
        let mut x = id;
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
        c.palette
            .iter()
            .enumerate()
            .map(|(i, s)| (s.clone(), Nbt::Int(i as i32))),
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
        ("Entities".into(), Nbt::List(10, c.entities.clone())),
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
            root.insert("Biomes".into(), b.clone());
        }
    } else {
        root.insert("PaletteMax".into(), Nbt::Int(c.palette.len() as i32));
        root.insert("Palette".into(), palette);
        root.insert("BlockData".into(), Nbt::Bytes(data));
        root.insert("BlockEntities".into(), entities);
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
    }
}
