//! Port of FarLandsPaper 1.3.1 (dev.zadko.farlands, Zadko): the Overworld is vanilla up to +-12,550,821 blocks on X or
//! Z; every chunk that touches or passes that line is built by this plugin's own terrain function ("Far Lands
//! style": walls, rifts, chaos noise, a classic grass/dirt/sand surface) with no caves, structures or decorations
//! (`generator.vanilla-before-farlands.*` only govern the vanilla side). The jar plugs in as a Bukkit
//! `ChunkGenerator` through bukkit.yml; here it is the engine's `chunk_generate` hook (`NativeGenerate::Replaced`
//! with nothing but the blocks, no surface rule, carvers, structures or features), for `minecraft:overworld`.
//!
//! The terrain function is the jar's, line by line (including its `float` arithmetic in `farBand`'s argument and
//! Java's `Math.sin/pow/round` through `horizon_core::jmath`); `tests::matches_the_java_generator` compares whole
//! chunks with the decompiled generator run on stub Bukkit classes (lanes/mp/mp-small1/flo). Config:
//! `config/hplug/farlandspaper.json` or `plugins/FarLandsPaper/config.yml` (same `generator.*` keys).
mod yaml;

use horizon_core::jmath;
use hplug::json::{self, Value};
use hplug::{NativeGenerate, Plugin};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Clone, Debug)]
pub struct Settings {
    pub seed: i64,
    pub farlands_start: i32,
    pub transition_blocks: i32,
    pub sea_level: i32,
    pub min_terrain_y: i32,
    pub max_terrain_y: i32,
    pub wall_frequency: f64,
    pub chaos_scale: f64,
    pub water: bool,
    pub caves: bool,
    pub bedrock_floor: bool,
}
impl Settings {
    /// `FarLandsSettings.from`: `generator.*` keys with the jar's defaults.
    pub fn from_config(v: &Value) -> Settings {
        let g = &v["generator"];
        let i = |k: &str, d: i64| g[k].as_i64().unwrap_or(d);
        let f = |k: &str, d: f64| g[k].as_f64().unwrap_or(d);
        let b = |k: &str, d: bool| g[k].as_bool().unwrap_or(d);
        Settings {
            seed: i("seed", 8675309),
            farlands_start: i("farlands-start", 12550821) as i32,
            transition_blocks: i("transition-blocks", 0) as i32,
            sea_level: i("sea-level", 63) as i32,
            min_terrain_y: i("min-terrain-y", 0) as i32,
            max_terrain_y: i("max-terrain-y", 319) as i32,
            wall_frequency: f("wall-frequency", 19.0),
            chaos_scale: f("chaos-scale", 1.0),
            water: b("water", true),
            caves: b("caves", true),
            bedrock_floor: b("bedrock-floor", true),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Mat {
    Air,
    Water,
    Bedrock,
    Deepslate,
    Stone,
    Andesite,
    Diorite,
    Granite,
    Dirt,
    GrassBlock,
    Sand,
    Sandstone,
    Gravel,
}
impl Mat {
    pub fn id(self) -> &'static str {
        match self {
            Mat::Air => "minecraft:air",
            Mat::Water => "minecraft:water",
            Mat::Bedrock => "minecraft:bedrock",
            Mat::Deepslate => "minecraft:deepslate",
            Mat::Stone => "minecraft:stone",
            Mat::Andesite => "minecraft:andesite",
            Mat::Diorite => "minecraft:diorite",
            Mat::Granite => "minecraft:granite",
            Mat::Dirt => "minecraft:dirt",
            Mat::GrassBlock => "minecraft:grass_block",
            Mat::Sand => "minecraft:sand",
            Mat::Sandstone => "minecraft:sandstone",
            Mat::Gravel => "minecraft:gravel",
        }
    }
}
const ORE_NOISE: [Mat; 7] = [
    Mat::Stone,
    Mat::Stone,
    Mat::Stone,
    Mat::Stone,
    Mat::Andesite,
    Mat::Diorite,
    Mat::Granite,
];

fn clamp(v: i32, lo: i32, hi: i32) -> i32 {
    v.max(lo).min(hi)
}
fn clamp01(v: f64) -> f64 {
    v.max(0.0).min(1.0)
}
fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}
fn fast_floor(v: f64) -> i32 {
    let i = v as i32; // Java's (int) cast saturates like Rust's `as`
    if v < i as f64 { i - 1 } else { i }
}
/// `Math.signum(float)` (what `Math.signum(int)` picks).
fn signum_f32(x: f32) -> f32 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        x
    }
}

pub struct Gen {
    pub s: Settings,
}
impl Gen {
    fn hash(&self, x: i32, y: Option<i32>, z: i32, salt: i64) -> f64 {
        let mut n = self.s.seed;
        n ^= (x as i64).wrapping_mul(-7046029254386353131);
        if let Some(y) = y {
            n ^= (y as i64).wrapping_mul(-2960836687051489901);
        }
        n ^= (z as i64).wrapping_mul(-4417276706812531889);
        n ^= salt.wrapping_mul(1609587929392839161);
        n = (n ^ ((n as u64) >> 30) as i64).wrapping_mul(-4658895280553007687);
        n = (n ^ ((n as u64) >> 27) as i64).wrapping_mul(-7723592293110705685);
        n ^= ((n as u64) >> 31) as i64;
        let value = ((n as u64) >> 11) as f64 * (1.110223E-16f32 as f64);
        value * 2.0 - 1.0
    }
    fn value_noise(&self, x: i32, z: i32, scale: f64, salt: i64) -> f64 {
        let (sx, sz) = (x as f64 * scale, z as f64 * scale);
        let (x0, z0) = (fast_floor(sx), fast_floor(sz));
        let (fx, fz) = (sx - x0 as f64, sz - z0 as f64);
        let (tx, tz) = (smooth(fx), smooth(fz));
        let a = self.hash(x0, None, z0, salt);
        let b = self.hash(x0 + 1, None, z0, salt);
        let c = self.hash(x0, None, z0 + 1, salt);
        let d = self.hash(x0 + 1, None, z0 + 1, salt);
        lerp(lerp(a, b, tx), lerp(c, d, tx), tz)
    }
    fn value_noise_3d(&self, x: i32, y: i32, z: i32, scale: f64, salt: i64) -> f64 {
        let (sx, sy, sz) = (x as f64 * scale, y as f64 * scale, z as f64 * scale);
        let (x0, y0, z0) = (fast_floor(sx), fast_floor(sy), fast_floor(sz));
        let (fx, fy, fz) = (
            smooth(sx - x0 as f64),
            smooth(sy - y0 as f64),
            smooth(sz - z0 as f64),
        );
        let h = |dx: i32, dy: i32, dz: i32| self.hash(x0 + dx, Some(y0 + dy), z0 + dz, salt);
        let (c000, c100, c010, c110) = (h(0, 0, 0), h(1, 0, 0), h(0, 1, 0), h(1, 1, 0));
        let (c001, c101, c011, c111) = (h(0, 0, 1), h(1, 0, 1), h(0, 1, 1), h(1, 1, 1));
        let x00 = lerp(c000, c100, fx);
        let x10 = lerp(c010, c110, fx);
        let x01 = lerp(c001, c101, fx);
        let x11 = lerp(c011, c111, fx);
        lerp(lerp(x00, x10, fy), lerp(x01, x11, fy), fz)
    }
    fn far_factor(&self, x: i32, z: i32) -> f64 {
        let start = self.s.farlands_start.max(0);
        if start == 0 {
            return 1.0;
        }
        let distance = (x as f64).abs().max((z as f64).abs());
        if distance < start as f64 {
            return 0.0;
        }
        let transition = self.s.transition_blocks.max(0);
        if transition == 0 {
            return 1.0;
        }
        smooth(clamp01((distance - start as f64) / transition as f64))
    }
    fn far_band(&self, along: f64, cross: f64, period: f64, salt: i64) -> f64 {
        let warp = self.value_noise(cross as i32, fast_floor(along / 8.0), 0.018, salt) * 4.5
            + self.value_noise(cross as i32, fast_floor(along / 8.0), 0.004, salt + 11) * 8.0;
        let phase = along / period + warp;
        let sine = jmath::sin(phase);
        let broad = 0.58 - sine.abs();
        let ridge = jmath::pow(1.0 - sine.abs(), 5.0) * 1.2;
        let broken =
            self.value_noise(fast_floor(along / 2.0), cross as i32, 0.055, salt + 29) * 0.22;
        broad + ridge + broken
    }
    fn diagonal_rift(&self, axis: f64, cross: f64, period: f64, salt: i64) -> f64 {
        let warp =
            self.value_noise(fast_floor(cross / 8.0), fast_floor(axis / 8.0), 0.012, salt) * 8.0;
        let r = 1.0 - jmath::sin((axis + warp) / period).abs();
        jmath::pow(r.max(0.0), 7.0)
    }
    fn far_slice(&self, x: i32, z: i32, period: f64, salt: i64) -> f64 {
        let a =
            1.0 - jmath::sin((x as f64 + self.value_noise(x, z, 0.006, salt) * 9.0) / period).abs();
        let b = 1.0
            - jmath::sin((z as f64 + self.value_noise(z, x, 0.006, salt + 1) * 9.0) / period).abs();
        jmath::pow(a, 6.0).max(jmath::pow(b, 6.0))
    }
    /// `density(x, y, z, sea, floor, top)`: positive is solid.
    pub fn density(&self, x: i32, y: i32, z: i32, sea: i32, floor: i32, top: i32) -> f64 {
        let start = self.s.farlands_start.max(0);
        let far_x = start == 0 || (x as i64).abs() >= start as i64;
        let far_z = start == 0 || (z as i64).abs() >= start as i64;
        let far = self.far_factor(x, z);
        let chaos = self.s.chaos_scale.max(0.1);
        let frequency = self.s.wall_frequency.max(8.0);
        let base_height = sea as f64
            + 7.0
            + self.value_noise(x, z, 0.0028, 1001) * 18.0
            + self.value_noise(x, z, 0.01, 1002) * 7.0;
        let base = (base_height - y as f64) / 21.0;
        // `(float) x - Math.signum(x) * (float) start`: float arithmetic, then widened
        let fx = ((x as f32) - signum_f32(x as f32) * (start as f32)) as f64;
        let fz = ((z as f32) - signum_f32(z as f32) * (start as f32)) as f64;
        let x_band = if far_x {
            self.far_band(fx, z as f64, frequency, 2001)
        } else {
            0.0
        };
        let z_band = if far_z {
            self.far_band(fz, x as f64, frequency, 2002)
        } else {
            0.0
        };
        let band = if far_x && far_z {
            x_band.max(z_band) + x_band.min(z_band) * 0.45
        } else {
            x_band + z_band
        };
        let diag_a = self.diagonal_rift((x + z) as f64, (x - z) as f64, frequency * 3.2, 3001);
        let diag_b =
            self.diagonal_rift((x - z) as f64, (x + z) as f64, frequency * 3.85, 3002) * 0.72;
        let rifts = diag_a.max(diag_b);
        let n3 = self.value_noise_3d(x, y, z, 0.03, 4001) * 0.95
            + self.value_noise_3d(x, y, z, 0.064, 4002) * 0.38;
        let y01 = clamp01((y - floor) as f64 / ((top - floor) as f64).max(1.0));
        let strata =
            jmath::sin(y as f64 * 0.235 + self.value_noise(x, z, 0.006, 5001) * 4.0) * 0.23;
        let top_cut = y01 * y01 * 1.05;
        let vertical_body = 0.48 - y01 * 0.1;
        let mut density = vertical_body + chaos * band * 2.7 + chaos * n3 * 0.82 + strata
            - chaos * rifts * (1.05 + y01 * 0.75)
            - 0.42
            - top_cut * 0.42;
        if y < sea + 18 {
            density = density.max(base - 0.16);
        }
        let from_start = (x as f64).abs().max((z as f64).abs()) - start as f64;
        if (0.0..48.0).contains(&from_start) {
            density += (1.0 - from_start / 48.0) * 0.72;
        }
        if self.s.caves && y > sea - 26 && y < top - 3 {
            let cave = self.value_noise_3d(x, y, z, 0.02, 6001).abs()
                + self
                    .value_noise_3d(x + 991, y - 337, z - 181, 0.017, 6002)
                    .abs();
            let slice = self.far_slice(x, z, frequency * 1.65, 6003) * 0.65;
            if cave + slice > 1.42 {
                density -= 2.05;
            }
        }
        lerp(base, density, far)
    }
    fn raw_stone(&self, x: i32, y: i32, z: i32) -> Mat {
        if y < 0 {
            return Mat::Deepslate;
        }
        if y < 6 {
            return Mat::Stone;
        }
        let v = (self.value_noise_3d(x, y, z, 0.095, 9001) + 1.0) * 3.2;
        ORE_NOISE[(jmath::round(v) as i32).rem_euclid(ORE_NOISE.len() as i32) as usize]
    }
    pub fn touches_farlands(&self, cx: i32, cz: i32) -> bool {
        let start = self.s.farlands_start.max(0) as i64;
        if start == 0 {
            return true;
        }
        let (min_x, min_z) = ((cx as i64) << 4, (cz as i64) << 4);
        let (max_x, max_z) = (min_x + 15, min_z + 15);
        [min_x, max_x, min_z, max_z]
            .iter()
            .any(|v| v.abs() >= start)
    }
    fn is_solid(m: Mat) -> bool {
        matches!(
            m,
            Mat::Stone
                | Mat::Deepslate
                | Mat::Andesite
                | Mat::Diorite
                | Mat::Granite
                | Mat::Dirt
                | Mat::GrassBlock
                | Mat::Sand
                | Mat::Sandstone
                | Mat::Gravel
        )
    }
    /// `generateNoise` + `applyClassicSurface`: the chunk's blocks, `[(x * 16 + z) * height + (y - min_y)]`.
    pub fn chunk(&self, cx: i32, cz: i32, min_y: i32, height: i32) -> Vec<Mat> {
        let max_y = min_y + height;
        let mut b = vec![Mat::Air; (16 * 16 * height) as usize];
        let at = |x: i32, y: i32, z: i32| ((x * 16 + z) * height + (y - min_y)) as usize;
        let sea = clamp(self.s.sea_level, min_y + 1, max_y - 2);
        let floor = clamp(self.s.min_terrain_y, min_y + 1, max_y - 3);
        let top = clamp(self.s.max_terrain_y, floor + 32, max_y - 1);
        for lx in 0..16 {
            let bx = (cx << 4) + lx;
            for lz in 0..16 {
                let bz = (cz << 4) + lz;
                for y in min_y..floor {
                    b[at(lx, y, lz)] = if self.s.bedrock_floor && y <= min_y + 1 {
                        Mat::Bedrock
                    } else if y < 0 {
                        Mat::Deepslate
                    } else {
                        Mat::Stone
                    };
                }
                for y in floor..=top {
                    b[at(lx, y, lz)] = if self.density(bx, y, bz, sea, floor, top) > 0.0 {
                        self.raw_stone(bx, y, bz)
                    } else if self.s.water && y <= sea {
                        Mat::Water
                    } else {
                        Mat::Air
                    };
                }
                // above `top`: air (already)
            }
        }
        // applyClassicSurface
        for lx in 0..16 {
            let bx = (cx << 4) + lx;
            for lz in 0..16 {
                let bz = (cz << 4) + lz;
                let mut dirt_depth = 0;
                for y in (floor..=top).rev() {
                    let t = b[at(lx, y, lz)];
                    if !Self::is_solid(t) {
                        dirt_depth = 0;
                        continue;
                    }
                    let above = if y + 1 < max_y {
                        b[at(lx, y + 1, lz)]
                    } else {
                        Mat::Air
                    };
                    let exposed = matches!(above, Mat::Air | Mat::Water);
                    if exposed {
                        dirt_depth = 1;
                        b[at(lx, y, lz)] = if y <= sea + 1 {
                            Mat::Sand
                        } else if y > top - 24 && self.value_noise(bx, bz, 0.018, 7001) > 0.35 {
                            Mat::Stone
                        } else {
                            Mat::GrassBlock
                        };
                        continue;
                    }
                    if dirt_depth <= 0 || dirt_depth >= 5 {
                        continue;
                    }
                    dirt_depth += 1;
                    b[at(lx, y, lz)] = if y <= sea + 1 {
                        Mat::Sandstone
                    } else {
                        Mat::Dirt
                    };
                }
                if !self.s.water {
                    continue;
                }
                let mut y = sea - 2;
                while y <= sea + 1 && y <= top {
                    if y >= floor {
                        let t = b[at(lx, y, lz)];
                        if t == Mat::GrassBlock || t == Mat::Dirt {
                            let beach = self.value_noise(bx, bz, 0.04, 8001);
                            b[at(lx, y, lz)] = if beach > 0.55 { Mat::Gravel } else { Mat::Sand };
                        }
                    }
                    y += 1;
                }
            }
        }
        b
    }
}

// ---- Horizon glue ----
static GEN: OnceLock<Gen> = OnceLock::new();
static LOGGED: AtomicBool = AtomicBool::new(false);
fn generator() -> &'static Gen {
    GEN.get_or_init(|| {
        let own = std::path::Path::new("config/hplug/farlandspaper.json");
        let legacy = std::path::Path::new("plugins/FarLandsPaper/config.yml");
        let cfg = std::fs::read_to_string(own)
            .ok()
            .and_then(|t| json::from_str::<Value>(&t).ok())
            .or_else(|| {
                std::fs::read_to_string(legacy)
                    .ok()
                    .map(|t| yaml::parse(&t))
            })
            .unwrap_or_else(|| yaml::parse(include_str!("../defaults/config.yml")));
        let s = Settings::from_config(&cfg);
        println!(
            "[farlandspaper] Far Lands start at +/-{} (seed {})",
            s.farlands_start, s.seed
        );
        Gen { s }
    })
}

pub fn plugin() -> Plugin {
    Plugin::new("farlandspaper").on_chunk_generate(|g| {
        if g.dimension != "minecraft:overworld" || g.flat {
            return;
        }
        let gen_ = generator();
        let [cx, cz] = g.chunk;
        if !gen_.touches_farlands(cx, cz) {
            return;
        }
        if !LOGGED.swap(true, Relaxed) {
            println!("[farlandspaper] First Far Lands chunk generated at chunk {cx}, {cz} / block X {}..{} Z {}..{}.", cx << 4, (cx << 4) + 15, cz << 4, (cz << 4) + 15);
        }
        let (min_y, height) = g.chunk_out.level();
        let blocks = gen_.chunk(cx, cz, min_y, height);
        let reg = g.chunk_out.registry();
        let mut ids = std::collections::HashMap::new();
        for m in [Mat::Air, Mat::Water, Mat::Bedrock, Mat::Deepslate, Mat::Stone, Mat::Andesite, Mat::Diorite, Mat::Granite, Mat::Dirt, Mat::GrassBlock, Mat::Sand, Mat::Sandstone, Mat::Gravel] {
            if let Some(id) = reg.default_state(m.id()) {
                ids.insert(m, id);
            }
        }
        for x in 0..16 {
            for z in 0..16 {
                for y in min_y..min_y + height {
                    let m = blocks[((x * 16 + z) * height + (y - min_y)) as usize];
                    if m != Mat::Air
                        && let Some(&id) = ids.get(&m)
                    {
                        g.chunk_out.set_block((cx << 4) + x, y, (cz << 4) + z, id);
                    }
                }
            }
        }
        // the jar's shouldGenerateSurface/Caves/Decorations/Structures are all false for these chunks
        *g.generate = NativeGenerate::Replaced { surface: false, carvers: false, structures: false, decorations: false };
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_gen() -> Gen {
        Gen {
            s: Settings::from_config(&yaml::parse(include_str!("../defaults/config.yml"))),
        }
    }
    fn checksum(b: &[Mat]) -> (i64, Vec<usize>) {
        const ALL: [Mat; 14] = [
            Mat::Air,
            Mat::Air,
            Mat::Water,
            Mat::Bedrock,
            Mat::Deepslate,
            Mat::Stone,
            Mat::Andesite,
            Mat::Diorite,
            Mat::Granite,
            Mat::Dirt,
            Mat::GrassBlock,
            Mat::Sand,
            Mat::Sandstone,
            Mat::Gravel,
        ];
        // the Java enum's ordinals: AIR, CAVE_AIR, WATER, BEDROCK, DEEPSLATE, STONE, ANDESITE, DIORITE, GRANITE, DIRT, GRASS_BLOCK, SAND, SANDSTONE, GRAVEL
        let ord = |m: Mat| match m {
            Mat::Air => 0,
            Mat::Water => 2,
            Mat::Bedrock => 3,
            Mat::Deepslate => 4,
            Mat::Stone => 5,
            Mat::Andesite => 6,
            Mat::Diorite => 7,
            Mat::Granite => 8,
            Mat::Dirt => 9,
            Mat::GrassBlock => 10,
            Mat::Sand => 11,
            Mat::Sandstone => 12,
            Mat::Gravel => 13,
        };
        let _ = ALL;
        let mut sum = 0i64;
        let mut counts = vec![0usize; 14];
        for &m in b {
            sum = sum.wrapping_mul(31).wrapping_add(ord(m));
            counts[ord(m) as usize] += 1;
        }
        (sum, counts)
    }
    // Oracle: lanes/mp/mp-small1/flo (the decompiled FarLandsGenerator on stub Bukkit classes), default config.
    #[test]
    fn matches_the_java_generator() {
        let g = default_gen();
        let (sum, c) = checksum(&g.chunk(784427, 0, -64, 384));
        assert_eq!(sum, -1811307610322513581);
        assert_eq!(
            c,
            vec![
                15460, 0, 3263, 512, 15872, 38447, 13535, 7064, 1008, 1863, 486, 159, 635, 0
            ]
        );
        let (sum, c) = checksum(&g.chunk(784427, 5, -64, 384));
        assert_eq!(sum, 9134090962331362719);
        assert_eq!(
            c,
            vec![
                43772, 0, 0, 512, 15872, 24066, 7385, 3491, 420, 2214, 572, 0, 0, 0
            ]
        );
        let (sum, c) = checksum(&g.chunk(-800000, -800000, -64, 384));
        assert_eq!(sum, 4548686618632334716);
        assert_eq!(
            c,
            vec![
                53762, 0, 4474, 512, 15872, 11193, 5824, 3186, 550, 1315, 347, 266, 1003, 0
            ]
        );
    }
    #[test]
    fn matches_the_java_generator_at_the_world_border() {
        // x = z = +-29,999,984 (the vanilla border): beyond 2^24 the jar's float arithmetic rounds
        let g = default_gen();
        let (sum, c) = checksum(&g.chunk(1874999, 1874999, -64, 384));
        assert_eq!(sum, -9090934645003067821);
        assert_eq!(
            c,
            vec![
                22346, 0, 0, 512, 15872, 30839, 16410, 8813, 1461, 1609, 286, 0, 156, 0
            ]
        );
        let (sum, c) = checksum(&g.chunk(-1874999, -1874999, -64, 384));
        assert_eq!(sum, -8616859090895017016);
        assert_eq!(
            c,
            vec![
                49281, 0, 0, 512, 15872, 20234, 8123, 2146, 150, 1386, 403, 0, 197, 0
            ]
        );
    }
    #[test]
    fn the_far_lands_line_is_the_configured_one() {
        let g = default_gen();
        // block 12,550,821 is in chunk 784426 (x 12,550,816..12,550,831): that chunk touches, the one before does not
        assert!(g.touches_farlands(784426, 0));
        assert!(!g.touches_farlands(784425, 0));
        assert!(g.touches_farlands(0, -784427)); // negative side: the chunk's |min| = 12,550,832 >= start
        assert!(!g.touches_farlands(0, -784426)); // z -12,550,816..-12,550,801 stays short of it
        assert!(!g.touches_farlands(-784425, 0));
        assert!(!g.touches_farlands(0, 0));
        assert!(g.touches_farlands(1_875_000, 0)); // 30,000,000: far past it, same terrain family
    }
    #[test]
    fn config_defaults_are_the_jars() {
        let s = Settings::from_config(&Value::Null);
        assert_eq!(
            (s.seed, s.farlands_start, s.sea_level, s.max_terrain_y),
            (8675309, 12550821, 63, 319)
        );
        assert!(s.water && s.caves && s.bedrock_floor);
    }
    #[test]
    fn float_signum_matches_java() {
        assert_eq!(signum_f32(-5.0), -1.0);
        assert_eq!(signum_f32(0.0), 0.0);
        assert_eq!(signum_f32(3.0), 1.0);
    }
}
