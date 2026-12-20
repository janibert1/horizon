//! LOD sections (64x64 columns, detail level 6) in Distant Horizons' full-data format, and the two builders of
//! DHSupport (`FullBuilder`, `FastOverworldBuilder`) ported over a `WorldView` the engine adapter fills.
use crate::wire::{Enc, SectionPos};
use crate::xz;
use std::collections::HashMap;

pub const WIDTH: usize = 64;
pub const DATA_FORMAT_VERSION: u8 = 1;
/// `CompressionType.LZMA2`
pub const COMPRESSION_LZMA2: u8 = 3;
/// `GenerationStep.LIGHT`
pub const GEN_STEP_LIGHT: u8 = 9;

/// A data point: mapping id (32 bits), height (12), start y (12), sky light (4), block light (4).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DataPoint(pub u64);

impl DataPoint {
    pub fn mapping(self) -> u32 {
        self.0 as u32
    }
    pub fn height(self) -> u32 {
        ((self.0 >> 32) & 0xFFF) as u32
    }
    pub fn start_y(self) -> u32 {
        ((self.0 >> 44) & 0xFFF) as u32
    }
    pub fn sky(self) -> u8 {
        ((self.0 >> 56) & 0xF) as u8
    }
    pub fn block(self) -> u8 {
        ((self.0 >> 60) & 0xF) as u8
    }
    pub fn set_mapping(&mut self, v: u32) {
        self.0 = (self.0 & !0xFFFF_FFFF) | v as u64;
    }
    pub fn set_height(&mut self, v: u32) {
        self.0 = (self.0 & !(0xFFF << 32)) | ((v as u64 & 0xFFF) << 32);
    }
    pub fn set_start_y(&mut self, v: u32) {
        self.0 = (self.0 & !(0xFFF << 44)) | ((v as u64 & 0xFFF) << 44);
    }
    pub fn set_sky(&mut self, v: u8) {
        self.0 = (self.0 & !(0xF << 56)) | ((v as u64 & 0xF) << 56);
    }
    pub fn set_block(&mut self, v: u8) {
        self.0 = (self.0 & !(0xF << 60)) | ((v as u64 & 0xF) << 60);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct IdMapping {
    pub biome: String,
    pub block: String,
    pub properties: Vec<(String, String)>,
}

impl IdMapping {
    pub fn serialize(&self) -> String {
        let mut s = format!("{}_DH-BSW_{}", self.biome, self.block);
        if !self.properties.is_empty() {
            s.push_str("_STATE_");
            for (k, v) in &self.properties {
                s.push_str(&format!("{{{k}:{v}}}"));
            }
        }
        s
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Beacon {
    pub pos: [i32; 3],
    pub color: i32,
}

/// `Encoder.writeCollection(beacons)`: a count, then x y z and the colour of each.
pub fn beacons_bytes(b: &[Beacon]) -> Vec<u8> {
    let mut e = Enc::new();
    e.int(b.len() as i32);
    for x in b {
        e.int(x.pos[0]).int(x.pos[1]).int(x.pos[2]).int(x.color);
    }
    e.0
}

pub struct Lod {
    pub position: SectionPos,
    pub mappings: Vec<IdMapping>,
    /// 64*64 columns, `x * 64 + z`
    pub columns: Vec<Vec<DataPoint>>,
    pub beacons: Vec<Beacon>,
}

impl Lod {
    pub fn encode(&self, now_ms: i64) -> Vec<u8> {
        let mut e = Enc::new();
        e.long(self.position.0);
        e.int(0);
        let mut cols = Enc::new();
        for c in &self.columns {
            cols.short(c.len() as i16);
            for p in c {
                cols.long(p.0 as i64);
            }
        }
        let z = xz::compress(&cols.0);
        e.int(z.len() as i32).raw(&z);
        // adjacent data: four empty neighbours
        e.int(0).int(0).int(0).int(0);
        let z = xz::compress(&vec![GEN_STEP_LIGHT; WIDTH * WIDTH]);
        e.int(z.len() as i32).raw(&z);
        let z = xz::compress(&vec![0u8; WIDTH * WIDTH]);
        e.int(z.len() as i32).raw(&z);
        let mut maps = Enc::new();
        maps.int(self.mappings.len() as i32);
        for m in &self.mappings {
            maps.short_string(&m.serialize());
        }
        let z = xz::compress(&maps.0);
        e.int(z.len() as i32).raw(&z);
        e.byte(DATA_FORMAT_VERSION)
            .byte(COMPRESSION_LZMA2)
            .bool(true)
            .bool(false)
            .long(now_ms)
            .long(now_ms);
        e.0
    }
}

/// What a builder asks of the world. One instance serves one section.
pub trait WorldView {
    fn min_y(&self) -> i32;
    fn max_y(&self) -> i32;
    fn sea_level(&self) -> i32;
    /// The highest block of the column that is not air (`getHighestBlockYAt`), or `min_y` for an empty one.
    fn highest_y(&mut self, x: i32, z: i32) -> i32;
    /// The (mapped) block id: `minecraft:stone`.
    fn material(&mut self, x: i32, y: i32, z: i32) -> String;
    /// The block state key the mapping table distinguishes (`minecraft:oak_stairs[facing=north,...]`).
    fn state_key(&mut self, x: i32, y: i32, z: i32) -> String;
    /// Sorted properties of the block state.
    fn properties(&mut self, x: i32, y: i32, z: i32) -> Vec<(String, String)>;
    fn biome(&mut self, x: i32, y: i32, z: i32) -> String;
    fn sky_light(&mut self, x: i32, y: i32, z: i32) -> u8;
    fn block_light(&mut self, x: i32, y: i32, z: i32) -> u8;
    fn is_beacon(&mut self, x: i32, y: i32, z: i32) -> bool;
    fn beacon_color(&mut self, x: i32, y: i32, z: i32) -> i32;
}

#[derive(Clone, Debug)]
pub struct BuildOptions {
    pub include_non_colliding_top: bool,
    pub underglow_hack: bool,
    pub sample_biomes_3d: bool,
    pub scan_to_sea_level: bool,
    pub fast_underfill: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions {
            include_non_colliding_top: true,
            underglow_hack: false,
            sample_biomes_3d: false,
            scan_to_sea_level: false,
            fast_underfill: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BuilderKind {
    Full,
    FastOverworld,
}

fn is_air(m: &str) -> bool {
    m == "minecraft:air" || m == "minecraft:void_air"
}

/// Builds a section column by column; `step` does a few columns so the server tick can stay short.
pub struct Builder {
    pub kind: BuilderKind,
    pub opts: BuildOptions,
    pub pos: SectionPos,
    next: usize,
    mappings: Vec<IdMapping>,
    // biome -> (material or state key) -> mapping id
    ids: HashMap<(String, String), u32>,
    columns: Vec<Vec<DataPoint>>,
    beacons: Vec<Beacon>,
}

impl Builder {
    pub fn new(kind: BuilderKind, opts: BuildOptions, pos: SectionPos) -> Self {
        Builder {
            kind,
            opts,
            pos,
            next: 0,
            mappings: vec![],
            ids: HashMap::new(),
            columns: Vec::with_capacity(WIDTH * WIDTH),
            beacons: vec![],
        }
    }
    pub fn done(&self) -> bool {
        self.next >= WIDTH * WIDTH
    }
    pub fn progress(&self) -> f32 {
        self.next as f32 / (WIDTH * WIDTH) as f32
    }
    pub fn finish(self) -> Lod {
        Lod {
            position: self.pos,
            mappings: self.mappings,
            columns: self.columns,
            beacons: self.beacons,
        }
    }
    pub fn step(&mut self, w: &mut dyn WorldView, columns: usize) {
        for _ in 0..columns {
            if self.done() {
                return;
            }
            let (rx, rz) = (self.next / WIDTH, self.next % WIDTH);
            self.next += 1;
            let col = match self.kind {
                BuilderKind::Full => self.full_column(w, rx as i32, rz as i32),
                BuilderKind::FastOverworld => self.fast_column(w, rx as i32, rz as i32),
            };
            self.columns.push(col);
        }
    }

    fn id_for(&mut self, biome: &str, key: &str, make: impl FnOnce() -> IdMapping) -> u32 {
        if let Some(i) = self.ids.get(&(biome.to_owned(), key.to_owned())) {
            return *i;
        }
        let m = make();
        self.mappings.push(m);
        let i = (self.mappings.len() - 1) as u32;
        self.ids.insert((biome.to_owned(), key.to_owned()), i);
        i
    }

    /// `FullBuilder.generate` for one column.
    fn full_column(&mut self, w: &mut dyn WorldView, rx: i32, rz: i32) -> Vec<DataPoint> {
        let (min_y, max_y) = (w.min_y(), w.max_y());
        let height = max_y - min_y;
        let (wx, wz) = (self.pos.x() * 64 + rx, self.pos.z() * 64 + rz);
        let original_step = 1;
        let mut y_step = 1;
        let hard_top = w.highest_y(wx, wz);
        let mut top = hard_top;
        if self.opts.include_non_colliding_top {
            while top + 1 < max_y && !is_air(&w.material(wx, top + 1, wz)) {
                top += 1;
            }
            if top != hard_top {
                y_step = 1;
            }
        }
        let rel_top = top - min_y;
        let mut biome = String::new();
        if !self.opts.sample_biomes_3d {
            biome = w.biome(wx, w.sea_level(), wz);
        }
        let mut column: Vec<DataPoint> = Vec::with_capacity(32);
        let mut prev: Option<usize> = None;
        let first_y = height - y_step;
        let mut rel_y = first_y;
        while rel_y >= 1 - y_step {
            let mut this_step = y_step;
            if rel_y < 0 {
                this_step -= -rel_y;
                rel_y = 0;
            }
            let low = min_y + rel_y;
            let high = low + this_step - 1;
            if high == hard_top {
                y_step = original_step;
            }
            let material = w.material(wx, high, wz);
            if w.is_beacon(wx, high, wz) {
                let color = w.beacon_color(wx, high, wz);
                self.beacons.push(Beacon {
                    pos: [wx, high, wz],
                    color,
                });
            }
            if self.opts.sample_biomes_3d {
                biome = w.biome(wx, high, wz);
            }
            let state = w.state_key(wx, high, wz);
            let key = format!("{material}\u{0}{state}");
            let id = {
                let (bio, mat) = (biome.clone(), material.clone());
                let st = state.clone();
                self.id_for(&biome, &key, || {
                    IdMapping {
                        biome: bio,
                        block: mat,
                        properties: Vec::new(),
                    }
                    .with_props_of(st)
                })
            };
            // properties are read lazily only for a new mapping (below)
            if let Some(p) = prev.filter(|p| column[*p].mapping() == id) {
                let pt = &mut column[p];
                pt.set_start_y(pt.start_y().wrapping_sub(this_step as u32));
                pt.set_height(pt.height() + this_step as u32);
                prev = Some(p);
            } else {
                let mut pt = DataPoint::default();
                pt.set_start_y(rel_y as u32);
                pt.set_height(this_step as u32);
                pt.set_mapping(id);
                pt.set_sky(w.sky_light(wx, high + 1, wz));
                pt.set_block(w.block_light(wx, high + 1, wz));
                column.push(pt);
                let idx = column.len() - 1;
                if is_air(&material) {
                    if rel_y == first_y {
                        let p = &mut column[idx];
                        p.set_start_y((rel_top + 1) as u32);
                        p.set_height((height - rel_top) as u32);
                        rel_y = rel_top + 1;
                    } else {
                        y_step = 1;
                        if self.opts.underglow_hack {
                            if let Some(pp) = prev.filter(|p| column[*p].height() > 2) {
                                let (sy, h, m) = (
                                    column[pp].start_y(),
                                    column[pp].height(),
                                    column[pp].mapping(),
                                );
                                column[pp].set_start_y(sy + 2);
                                column[pp].set_height(h - 2);
                                let mut bottom = DataPoint::default();
                                bottom.set_mapping(m);
                                bottom.set_start_y((rel_y + 1) as u32);
                                bottom.set_height(1);
                                bottom.set_sky(w.sky_light(wx, low, wz));
                                bottom.set_block(w.block_light(wx, low, wz));
                                column.push(bottom);
                                prev = Some(column.len() - 1);
                                rel_y -= y_step;
                                continue;
                            }
                        }
                    }
                } else {
                    y_step = original_step;
                }
                prev = Some(idx);
            }
            rel_y -= y_step;
        }
        column
    }

    /// `FastOverworldBuilder.generate` for one column.
    fn fast_column(&mut self, w: &mut dyn WorldView, rx: i32, rz: i32) -> Vec<DataPoint> {
        let (min_y, max_y) = (w.min_y(), w.max_y());
        let height = max_y - min_y;
        let sea = w.sea_level();
        let rel_sea = sea - min_y;
        let (wx, wz) = (self.pos.x() * 64 + rx, self.pos.z() * 64 + rz);
        let original_step = 1;
        let mut y_step = 1;
        let hard_top = w.highest_y(wx, wz);
        let mut top = hard_top;
        if self.opts.include_non_colliding_top {
            while top + 1 < max_y && !is_air(&w.material(wx, top + 1, wz)) {
                top += 1;
            }
            if top != hard_top {
                y_step = 1;
            }
        }
        let rel_top = top - min_y;
        let mut biome = String::new();
        if !self.opts.sample_biomes_3d {
            biome = w.biome(wx, sea, wz);
        }
        let mut column: Vec<DataPoint> = Vec::with_capacity(8);
        let mut prev: Option<usize> = None;
        let mut solid_ground: Option<i32> = None;
        let first_y = height - y_step;
        let mut rel_y = first_y;
        while (solid_ground.is_none() || rel_y >= solid_ground.unwrap()) && rel_y >= 1 - y_step {
            let mut this_step = y_step;
            if rel_y < 0 {
                this_step -= -rel_y;
                rel_y = 0;
            }
            let low = min_y + rel_y;
            let high = low + this_step - 1;
            if high == hard_top {
                y_step = original_step;
            }
            let material = w.material(wx, high, wz);
            if w.is_beacon(wx, high, wz) {
                let color = w.beacon_color(wx, high, wz);
                self.beacons.push(Beacon {
                    pos: [wx, high, wz],
                    color,
                });
            }
            if !(solid_ground.is_some() || self.opts.scan_to_sea_level && high > sea)
                && matches!(
                    material.as_str(),
                    "minecraft:stone"
                        | "minecraft:grass"
                        | "minecraft:dirt"
                        | "minecraft:gravel"
                        | "minecraft:sand"
                        | "minecraft:sandstone"
                        | "minecraft:mycelium"
                )
            {
                solid_ground = Some((rel_y - 10).min(rel_sea - 10));
            }
            if self.opts.sample_biomes_3d {
                biome = w.biome(wx, high, wz);
            }
            let id = {
                let (bio, mat) = (biome.clone(), material.clone());
                self.id_for(&biome, &material, || IdMapping {
                    biome: bio,
                    block: mat,
                    properties: Vec::new(),
                })
            };
            if let Some(p) = prev.filter(|p| column[*p].mapping() == id) {
                let pt = &mut column[p];
                pt.set_start_y(pt.start_y().wrapping_sub(this_step as u32));
                pt.set_height(pt.height() + this_step as u32);
            } else {
                let mut pt = DataPoint::default();
                pt.set_start_y(rel_y as u32);
                pt.set_height(this_step as u32);
                pt.set_mapping(id);
                pt.set_sky(w.sky_light(wx, high + 1, wz));
                pt.set_block(w.block_light(wx, high + 1, wz));
                column.push(pt);
                let idx = column.len() - 1;
                if is_air(&material) {
                    if rel_y == first_y {
                        let p = &mut column[idx];
                        p.set_start_y((rel_top + 1) as u32);
                        p.set_height((height - rel_top) as u32);
                        rel_y = rel_top + 1;
                    } else {
                        y_step = 1;
                    }
                } else {
                    y_step = original_step;
                }
                prev = Some(idx);
            }
            rel_y -= y_step;
        }
        if self.opts.fast_underfill {
            if let Some(p) = prev {
                let pt = &mut column[p];
                pt.set_height(pt.start_y() + pt.height());
                pt.set_start_y(0);
            }
        }
        column
    }

    /// The block properties of the mapping just created must come from the world: done by the caller through
    /// `with_props_of` (state keys carry them), kept here for the doc.
    #[allow(dead_code)]
    fn _doc() {}
}

impl IdMapping {
    /// Properties out of a state key `id[a=b,c=d]` (sorted by key as `Arrays.sort` of the `k=v` strings does).
    pub fn with_props_of(mut self, state_key: String) -> Self {
        if let Some(open) = state_key.find('[') {
            let inner = state_key[open + 1..state_key.len().saturating_sub(1)].to_owned();
            let mut kv: Vec<&str> = inner.split(',').filter(|s| !s.is_empty()).collect();
            kv.sort();
            self.properties = kv
                .iter()
                .filter_map(|s| s.split_once('='))
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
        }
        self
    }
}

/// Decodes a LOD blob (ours or the Java plugin's): the columns, the mapping strings and the format bytes. Streams
/// are read as far as they go (the Java plugin's end early), so a truncated part yields what was complete.
#[cfg(test)]
pub fn decode_for_test(blob: &[u8]) -> (SectionPos, Vec<Vec<DataPoint>>, Vec<String>, (u8, u8)) {
    use crate::wire::Dec;
    use std::io::Read;
    let unpack = |x: &[u8]| {
        // The Java plugin never finishes its XZOutputStream (it only flushes), so its streams end without index and
        // footer, and xz4rust holds back the bytes of the last chunk: read what comes and stop at the early end.
        let mut out = vec![];
        let mut r = xz4rust::XzReader::new(std::io::Cursor::new(x.to_vec()));
        let mut buf = [0u8; 4096];
        loop {
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => panic!("xz: {e}"),
            }
        }
        out
    };
    let mut d = Dec::new(blob);
    let pos = SectionPos(d.long().unwrap());
    assert_eq!(d.int().unwrap(), 0);
    let n = d.int().unwrap() as usize;
    let mut off = 8 + 4 + 4;
    let cols_raw = unpack(&blob[off..off + n]);
    off += n;
    for _ in 0..4 {
        assert_eq!(
            i32::from_be_bytes(blob[off..off + 4].try_into().unwrap()),
            0,
            "adjacent data"
        );
        off += 4;
    }
    let skip = |off: &mut usize| {
        let n = i32::from_be_bytes(blob[*off..*off + 4].try_into().unwrap()) as usize;
        let s = &blob[*off + 4..*off + 4 + n];
        *off += 4 + n;
        s.to_vec()
    };
    let _steps = skip(&mut off);
    let _comp = skip(&mut off);
    let maps_raw = unpack(&skip(&mut off));
    let (fmt, comp_type) = (blob[off], blob[off + 1]);
    let mut c = Dec::new(&cols_raw);
    let mut columns = vec![];
    loop {
        let Some(k) = c.short() else { break };
        let pts: Option<Vec<DataPoint>> = (0..k)
            .map(|_| c.long().map(|l| DataPoint(l as u64)))
            .collect();
        match pts {
            Some(p) => columns.push(p),
            None => break,
        }
    }
    let mut m = Dec::new(&maps_raw);
    let count = m.int().unwrap_or(0);
    let mut maps = vec![];
    for _ in 0..count {
        match m.short_string() {
            Some(s) => maps.push(s),
            None => break,
        }
    }
    (pos, columns, maps, (fmt, comp_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat world: bedrock at -64, stone to 59, dirt 60..=62, grass at 63, a flower on top at 64 in a chosen column.
    struct Flat {
        flower: Option<(i32, i32)>,
        beacon: Option<[i32; 3]>,
    }
    impl Flat {
        fn top(&self, x: i32, z: i32) -> i32 {
            if self.flower == Some((x, z)) { 64 } else { 63 }
        }
    }
    impl WorldView for Flat {
        fn min_y(&self) -> i32 {
            -64
        }
        fn max_y(&self) -> i32 {
            320
        }
        fn sea_level(&self) -> i32 {
            63
        }
        fn highest_y(&mut self, _x: i32, _z: i32) -> i32 {
            63
        }
        fn material(&mut self, x: i32, y: i32, z: i32) -> String {
            if self.beacon == Some([x, y, z]) {
                return "minecraft:beacon".into();
            }
            match y {
                -64 => "minecraft:bedrock",
                -63..=59 => "minecraft:stone",
                60..=62 => "minecraft:dirt",
                63 => "minecraft:grass_block",
                64 if self.flower == Some((x, z)) => "minecraft:poppy",
                _ => "minecraft:air",
            }
            .into()
        }
        fn state_key(&mut self, x: i32, y: i32, z: i32) -> String {
            let m = self.material(x, y, z);
            if m == "minecraft:grass_block" {
                format!("{m}[snowy=false]")
            } else {
                m
            }
        }
        fn properties(&mut self, _x: i32, _y: i32, _z: i32) -> Vec<(String, String)> {
            vec![]
        }
        fn biome(&mut self, _x: i32, _y: i32, _z: i32) -> String {
            "minecraft:plains".into()
        }
        fn sky_light(&mut self, _x: i32, y: i32, _z: i32) -> u8 {
            if y > 63 { 15 } else { 0 }
        }
        fn block_light(&mut self, _x: i32, _y: i32, _z: i32) -> u8 {
            0
        }
        fn is_beacon(&mut self, x: i32, y: i32, z: i32) -> bool {
            self.beacon == Some([x, y, z])
        }
        fn beacon_color(&mut self, _x: i32, _y: i32, _z: i32) -> i32 {
            0xFFFFFF
        }
    }

    fn build(kind: BuilderKind, w: &mut Flat) -> Lod {
        let mut b = Builder::new(kind, BuildOptions::default(), SectionPos::new(6, 2, -3));
        while !b.done() {
            b.step(w, 500);
        }
        b.finish()
    }

    #[test]
    fn data_point_bit_layout() {
        let mut p = DataPoint::default();
        p.set_mapping(0xDEADBEEF);
        p.set_height(384);
        p.set_start_y(0xABC);
        p.set_sky(15);
        p.set_block(9);
        assert_eq!(
            (p.mapping(), p.height(), p.start_y(), p.sky(), p.block()),
            (0xDEADBEEF, 384, 0xABC, 15, 9)
        );
        assert_eq!(
            p.0,
            0xDEADBEEF | (384u64 << 32) | (0xABCu64 << 44) | (15u64 << 56) | (9u64 << 60)
        );
        p.set_height(1);
        assert_eq!(
            (p.mapping(), p.height(), p.start_y()),
            (0xDEADBEEF, 1, 0xABC)
        );
    }

    #[test]
    fn id_mapping_strings() {
        let m = IdMapping {
            biome: "minecraft:plains".into(),
            block: "minecraft:oak_stairs".into(),
            properties: vec![
                ("facing".into(), "north".into()),
                ("half".into(), "top".into()),
            ],
        };
        assert_eq!(
            m.serialize(),
            "minecraft:plains_DH-BSW_minecraft:oak_stairs_STATE_{facing:north}{half:top}"
        );
        let m = IdMapping {
            biome: "minecraft:desert".into(),
            block: "minecraft:air".into(),
            properties: vec![],
        };
        assert_eq!(m.serialize(), "minecraft:desert_DH-BSW_minecraft:air");
        let p = IdMapping {
            biome: "b".into(),
            block: "x".into(),
            properties: vec![],
        }
        .with_props_of("x[half=top,facing=north]".into());
        assert_eq!(
            p.properties,
            [
                ("facing".to_string(), "north".to_string()),
                ("half".to_string(), "top".to_string())
            ]
        );
    }

    #[test]
    fn the_java_plugins_real_lod_blob_is_what_our_decoder_reads() {
        // one real row of the live data.sqlite (section 7,-31 of an overworld-like world, version 2)
        let text = include_str!("../fixture/lod-sample.txt");
        let mut lines = text.lines();
        let meta: Vec<&str> = lines.next().unwrap().split('|').collect();
        let hex = lines.next().unwrap();
        let blob: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        assert_eq!(blob.len().to_string(), meta[3]);
        let (pos, columns, maps, (fmt, comp)) = decode_for_test(&blob);
        assert_eq!((pos.detail(), pos.x(), pos.z()), (6, 7, -31));
        assert_eq!((fmt, comp), (DATA_FORMAT_VERSION, COMPRESSION_LZMA2));
        // the stream is cut short (see decode_for_test): the first columns are whole, which is plenty to check the layout
        assert!(columns.len() > 1000, "{}", columns.len());
        assert!(
            !maps.is_empty() && maps.iter().all(|m| m.contains("_DH-BSW_")),
            "{maps:?}"
        );
        // the format: the runs of a column go from the top down without a gap, ending at 0; the top run may stick
        // out by one (Java sets height = worldHeight - relTop for a start at relTop + 1)
        let top0 = columns[0][0].start_y() + columns[0][0].height();
        assert!(matches!(top0, 256 | 257 | 320 | 321 | 384 | 385), "{top0}");
        for (i, c) in columns.iter().enumerate() {
            let mut expect_top = c[0].start_y() + c[0].height();
            assert_eq!(expect_top, top0, "column {i}");
            for (j, p) in c.iter().enumerate() {
                if j > 0 {
                    assert_eq!(p.start_y() + p.height(), expect_top, "column {i} run {j}");
                }
                expect_top = p.start_y();
                assert!(p.height() > 0);
            }
            assert_eq!(expect_top, 0, "column {i}");
        }
        assert!(
            columns
                .iter()
                .flatten()
                .all(|p| (p.mapping() as i64) < 4096)
        );
    }

    #[test]
    fn full_builder_on_a_flat_world_covers_each_column_and_roundtrips() {
        let mut w = Flat {
            flower: Some((2 * 64 + 5, -3 * 64 + 7)),
            beacon: None,
        };
        let lod = build(BuilderKind::Full, &mut w);
        assert_eq!(lod.columns.len(), 4096);
        // an ordinary column: air above 63, grass, 3 dirt, stone, bedrock
        let c = &lod.columns[0];
        let heights: Vec<u32> = c.iter().map(|p| p.height()).collect();
        assert_eq!(heights, [257, 1, 3, 123, 1], "{c:?}");
        // start y is relative to the bottom of the world
        assert_eq!(c[0].start_y(), 128);
        assert_eq!((c[1].start_y(), c[4].start_y()), (127, 0));
        // the flower column has a poppy run (its own mapping) and the air above starts at 129
        let fc = &lod.columns[5 * 64 + 7];
        assert_eq!(fc[0].start_y(), 129);
        assert_eq!(fc[1].height(), 1);
        let names: Vec<String> = lod.mappings.iter().map(|m| m.serialize()).collect();
        assert!(
            names
                .iter()
                .any(|n| n == "minecraft:plains_DH-BSW_minecraft:poppy"),
            "{names:?}"
        );
        assert!(
            names
                .iter()
                .any(|n| n == "minecraft:plains_DH-BSW_minecraft:grass_block_STATE_{snowy:false}"),
            "{names:?}"
        );
        // every column sums to the world height; sky light above the surface is 15
        for c in &lod.columns {
            // the top run is one block taller than the space above the surface, as in the Java builder
            assert_eq!(c.iter().map(|p| p.height()).sum::<u32>(), 385);
            assert_eq!(c.last().unwrap().start_y(), 0);
        }
        assert_eq!(
            lod.columns[0][0].start_y() + lod.columns[0][0].height(),
            385
        );
        assert_eq!(c[0].sky(), 15);
        // encode and read back with an independent xz decoder
        let blob = lod.encode(1_700_000_000_000);
        let (pos, columns, maps, fmt) = decode_for_test(&blob);
        assert_eq!((pos.x(), pos.z(), fmt), (2, -3, (1, 3)));
        assert_eq!(columns, lod.columns);
        assert_eq!(maps, names);
    }

    #[test]
    fn beacons_are_collected() {
        let mut w = Flat {
            flower: None,
            beacon: Some([2 * 64 + 1, 63, -3 * 64 + 1]),
        };
        let lod = build(BuilderKind::Full, &mut w);
        assert_eq!(
            lod.beacons,
            [Beacon {
                pos: [129, 63, -191],
                color: 0xFFFFFF
            }]
        );
        let b = beacons_bytes(&lod.beacons);
        assert_eq!(b.len(), 4 + 16);
        assert_eq!(&b[..4], &[0, 0, 0, 1]);
        assert_eq!(beacons_bytes(&[]), [0, 0, 0, 0]);
    }

    #[test]
    fn fast_overworld_builder_stops_below_the_ground_and_underfills() {
        let mut w = Flat {
            flower: None,
            beacon: None,
        };
        let lod = build(BuilderKind::FastOverworld, &mut w);
        let c = &lod.columns[0];
        // air (one block taller than the sky above 63, as the Java code sets it), grass, dirt, then stone from 59
        // down to the "solid ground" limit min(rel - 10, relSea - 10) = 116 (dirt at rel 126 sets it); the underfill stretches the last run
        // to the bottom: its height becomes its start + its height
        let heights: Vec<u32> = c.iter().map(|p| p.height()).collect();
        assert_eq!(heights, [257, 1, 3, 124], "{c:?}");
        assert_eq!(c.last().unwrap().start_y(), 0);
        let mut no_fill = Builder::new(
            BuilderKind::FastOverworld,
            BuildOptions {
                fast_underfill: false,
                ..BuildOptions::default()
            },
            SectionPos::new(6, 0, 0),
        );
        no_fill.step(&mut w, 1);
        let raw = &no_fill.finish().columns[0];
        assert_eq!(
            raw.iter()
                .map(|p| (p.start_y(), p.height()))
                .collect::<Vec<_>>(),
            [(128, 257), (127, 1), (124, 3), (116, 8)]
        );
    }
}
