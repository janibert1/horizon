//! The `vivecraft:data` plugin channel, as the Vivecraft Spigot Extension 1.3.15 speaks it (read from its
//! `PayloadIdentifier`, `*PayloadC2S` / `*PayloadS2C`, `VrPlayerState`, `BufferUtils`). Big-endian `DataOutputStream`
//! fields; the first byte of every message is the payload id.
use std::cmp::Ordering;

pub const CHANNEL: &str = "vivecraft:data";

pub mod id {
    pub const VERSION: u8 = 0;
    pub const REQUESTDATA: u8 = 1;
    pub const HEADDATA: u8 = 2;
    pub const CONTROLLER0DATA: u8 = 3;
    pub const CONTROLLER1DATA: u8 = 4;
    pub const WORLDSCALE: u8 = 5;
    pub const DRAW: u8 = 6;
    pub const UBERPACKET: u8 = 8;
    pub const TELEPORT: u8 = 9;
    pub const CLIMBING: u8 = 10;
    pub const SETTING_OVERRIDE: u8 = 11;
    pub const HEIGHT: u8 = 12;
    pub const ACTIVEHAND: u8 = 13;
    pub const CRAWL: u8 = 14;
    pub const NETWORK_VERSION: u8 = 15;
    pub const VR_SWITCHING: u8 = 16;
    pub const IS_VR_ACTIVE: u8 = 17;
    pub const VR_PLAYER_STATE: u8 = 18;
    pub const DUAL_WIELDING: u8 = 19;
    pub const HAPTIC: u8 = 20;
    pub const SERVER_VR_CHANGES: u8 = 21;
    pub const DAMAGE_DIRECTION: u8 = 22;
    pub const ATTACK_WHILE_BLOCKING: u8 = 23;
    pub const AIM_DIRECTION_OVERRIDE: u8 = 24;
    pub const AIM_OVERRIDE_RESET: u8 = 25;
    pub const AIM_POSITION_OVERRIDE: u8 = 26;
    pub const JUMPING: u8 = 27;
}

/// `NetworkVersion.protocolVersion()`: LEGACY is -1, NEW_NETWORKING 0 ... AIM_OVERRIDE 8.
pub const LEGACY: i32 = -1;
pub const NEW_NETWORKING: i32 = 0;
pub const FBT: i32 = 1;
pub const DUAL_WIELDING: i32 = 2;
#[allow(dead_code)]
pub const HEAD_AIM: i32 = 3;
pub const HAPTIC_PACKET: i32 = 4;
pub const SERVER_VR_CHANGES: i32 = 5;
#[allow(dead_code)]
pub const DAMAGE_DIRECTION: i32 = 6;
pub const OPTION_TOGGLE: i32 = 7;
pub const AIM_OVERRIDE: i32 = 8;
pub const MAX_SUPPORTED: i32 = AIM_OVERRIDE;
pub const MIN_SUPPORTED: i32 = NEW_NETWORKING;

/// `NetworkVersion.X.accepts(client)`: the client speaks X or later.
pub fn accepts(feature: i32, client: i32) -> bool {
    client >= feature
}

#[derive(Debug, PartialEq)]
pub struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Reader { b, i: 0 }
    }
    pub fn available(&self) -> usize {
        self.b.len() - self.i
    }
    pub fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    pub fn bool(&mut self) -> Option<bool> {
        self.u8().map(|v| v != 0)
    }
    pub fn f32(&mut self) -> Option<f32> {
        let s = self.b.get(self.i..self.i + 4)?;
        self.i += 4;
        Some(f32::from_be_bytes(s.try_into().ok()?))
    }
    pub fn rest(&mut self) -> &'a [u8] {
        let r = &self.b[self.i..];
        self.i = self.b.len();
        r
    }
}

#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn id(i: u8) -> Self {
        Writer(vec![i])
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.u8(v as u8)
    }
    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn u128(&mut self, v: u128) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    /// `BufferUtils.writeMCString`: varint byte length, UTF-8 (nothing for a string past 32767 chars).
    pub fn mc_string(&mut self, s: &str) -> &mut Self {
        if s.chars().count() > 32767 {
            return self;
        }
        let mut n = s.len() as u32;
        while n & !0x7F != 0 {
            self.0.push((n & 0x7F) as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    pub fn vec3(&mut self, v: [f32; 3]) -> &mut Self {
        self.f32(v[0]).f32(v[1]).f32(v[2])
    }
}

/// A position and an orientation quaternion `(w, x, y, z)`; serialised as x y z, then w x y z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub rot: [f32; 4],
}

impl Pose {
    pub fn read(r: &mut Reader) -> Option<Pose> {
        let pos = [r.f32()?, r.f32()?, r.f32()?];
        // `readQuat`: w first, then x y z
        let w = r.f32()?;
        let rot = [w, r.f32()?, r.f32()?, r.f32()?];
        Some(Pose { pos, rot })
    }
    pub fn write(&self, w: &mut Writer) {
        w.vec3(self.pos)
            .f32(self.rot[0])
            .f32(self.rot[1])
            .f32(self.rot[2])
            .f32(self.rot[3]);
    }
    pub fn offset(&self, by: [f64; 3]) -> Pose {
        Pose {
            pos: [
                (self.pos[0] as f64 + by[0]) as f32,
                (self.pos[1] as f64 + by[1]) as f32,
                (self.pos[2] as f64 + by[2]) as f32,
            ],
            rot: self.rot,
        }
    }
}

/// `FBTMode`: 0 arms only, 1 arms and legs (waist, feet), 2 with joints (knees, elbows).
#[derive(Clone, Debug, PartialEq)]
pub struct VrState {
    pub seated: bool,
    pub hmd: Pose,
    pub left_handed: bool,
    pub main: Pose,
    pub off: Pose,
    pub fbt: u8,
    /// waist, right foot, left foot, then (joints) right knee, left knee, right elbow, left elbow.
    pub trackers: Vec<Pose>,
}

impl VrState {
    /// `VrPlayerState.deserialize(buffer, 0)`: the FBT block is there when bytes remain after the hands.
    pub fn read(r: &mut Reader) -> Option<VrState> {
        let seated = r.bool()?;
        let hmd = Pose::read(r)?;
        let left_handed = r.bool()?;
        let main = Pose::read(r)?;
        let _legacy = r.bool()?;
        let off = Pose::read(r)?;
        let mut fbt = 0u8;
        let mut trackers = vec![];
        if r.available() > 0 {
            fbt = r.u8()?;
            if fbt > 2 {
                return None;
            }
            if fbt != 0 {
                for _ in 0..3 {
                    trackers.push(Pose::read(r)?);
                }
            }
            if fbt == 2 {
                for _ in 0..4 {
                    trackers.push(Pose::read(r)?);
                }
            }
        }
        Some(VrState {
            seated,
            hmd,
            left_handed,
            main,
            off,
            fbt,
            trackers,
        })
    }

    pub fn write(&self, w: &mut Writer) {
        w.bool(self.seated);
        self.hmd.write(w);
        w.bool(self.left_handed);
        self.main.write(w);
        w.bool(self.left_handed);
        self.off.write(w);
        if self.fbt != 0 {
            w.u8(self.fbt);
            for t in &self.trackers {
                t.write(w);
            }
        }
    }

    /// `new VrPlayerState(state, version, offset)`: FBT data only for clients that speak it, and the poses moved by
    /// `offset` (the player's position) for the old clients that expect world positions.
    pub fn for_client(&self, net: i32, offset: Option<[f64; 3]>) -> VrState {
        let mv = |p: &Pose| match offset {
            Some(o) => p.offset(o),
            None => *p,
        };
        let fbt_ok = accepts(FBT, net);
        VrState {
            seated: self.seated,
            hmd: mv(&self.hmd),
            left_handed: self.left_handed,
            main: mv(&self.main),
            off: mv(&self.off),
            fbt: if fbt_ok { self.fbt } else { 0 },
            trackers: if fbt_ok {
                self.trackers.clone()
            } else {
                vec![]
            },
        }
    }
}

/// What a client sends.
#[derive(Debug, PartialEq)]
pub enum C2s {
    /// `version`, `vr`, `max`, `min`, `legacy`.
    Version {
        version: String,
        vr: bool,
        max: i32,
        min: i32,
        legacy: bool,
    },
    IsVrActive(bool),
    Draw(f32),
    State(VrState),
    WorldScale(f32),
    Height(f32),
    Teleport([f32; 3]),
    Climbing,
    Jumping,
    ActiveHand {
        part: u8,
        use_for_aim: bool,
    },
    Crawl(bool),
    DamageDirection,
    AimReset(i8),
    AimDir([f32; 3]),
    AimPos([f32; 3]),
    LegacyHead {
        seated: bool,
        pose: Pose,
    },
    LegacyController0 {
        left_handed: bool,
        pose: Pose,
    },
    LegacyController1 {
        left_handed: bool,
        pose: Pose,
    },
    Unknown(u8),
}

pub fn parse_c2s(data: &[u8]) -> Option<C2s> {
    let mut r = Reader::new(data);
    let id = r.u8()?;
    Some(match id {
        id::VERSION => {
            let text = String::from_utf8_lossy(r.rest()).into_owned();
            let parts: Vec<&str> = text.split('\n').collect();
            let vr = !parts[0].contains("NONVR");
            if parts.len() >= 3 {
                C2s::Version {
                    version: parts[0].to_owned(),
                    vr,
                    max: parts[1].trim().parse().ok()?,
                    min: parts[2].trim().parse().ok()?,
                    legacy: false,
                }
            } else {
                C2s::Version {
                    version: parts[0].to_owned(),
                    vr,
                    max: LEGACY,
                    min: LEGACY,
                    legacy: true,
                }
            }
        }
        id::IS_VR_ACTIVE => C2s::IsVrActive(r.bool()?),
        id::DRAW => C2s::Draw(r.f32()?),
        id::VR_PLAYER_STATE => C2s::State(VrState::read(&mut r)?),
        id::WORLDSCALE => C2s::WorldScale(r.f32()?),
        id::HEIGHT => C2s::Height(r.f32()?),
        id::TELEPORT => C2s::Teleport([r.f32()?, r.f32()?, r.f32()?]),
        id::CLIMBING => C2s::Climbing,
        id::JUMPING => C2s::Jumping,
        id::ACTIVEHAND => {
            let part = r.u8()?;
            let use_for_aim = if r.available() > 0 { r.bool()? } else { false };
            C2s::ActiveHand { part, use_for_aim }
        }
        id::CRAWL => C2s::Crawl(r.bool()?),
        id::DAMAGE_DIRECTION => C2s::DamageDirection,
        id::AIM_OVERRIDE_RESET => C2s::AimReset(r.u8()? as i8),
        id::AIM_DIRECTION_OVERRIDE => C2s::AimDir([r.f32()?, r.f32()?, r.f32()?]),
        id::AIM_POSITION_OVERRIDE => C2s::AimPos([r.f32()?, r.f32()?, r.f32()?]),
        id::HEADDATA => C2s::LegacyHead {
            seated: r.bool()?,
            pose: Pose::read(&mut r)?,
        },
        id::CONTROLLER0DATA => C2s::LegacyController0 {
            left_handed: r.bool()?,
            pose: Pose::read(&mut r)?,
        },
        id::CONTROLLER1DATA => C2s::LegacyController1 {
            left_handed: r.bool()?,
            pose: Pose::read(&mut r)?,
        },
        other => C2s::Unknown(other),
    })
}

pub fn version_s2c(text: &str) -> Vec<u8> {
    let mut w = Writer::id(id::VERSION);
    w.mc_string(text);
    w.0
}
pub fn request_data() -> Vec<u8> {
    vec![id::REQUESTDATA]
}
/// `ClimbingPayloadS2C`: allowed, block mode ordinal (DISABLED 0, WHITELIST 1, BLACKLIST 2), then the block names.
pub fn climbing(allowed: bool, blockmode: u8, blocks: Option<&[String]>) -> Vec<u8> {
    let mut w = Writer::id(id::CLIMBING);
    w.bool(allowed).u8(blockmode);
    for b in blocks.unwrap_or(&[]) {
        w.mc_string(b);
    }
    w.0
}
/// `TeleportPayloadS2C` / `CrawlPayloadS2C`: the flag only goes to clients that know OPTION_TOGGLE.
pub fn toggle(id_: u8, allowed: bool, client: i32) -> Vec<u8> {
    let mut w = Writer::id(id_);
    if accepts(OPTION_TOGGLE, client) {
        w.bool(allowed);
    }
    w.0
}
pub fn flag(id_: u8, v: bool) -> Vec<u8> {
    let mut w = Writer::id(id_);
    w.bool(v);
    w.0
}
/// `SettingOverridePayloadS2C`: key/value pairs then `clearOverrides` + `clear`.
pub fn setting_override(pairs: &[(&str, String)], clear: bool) -> Vec<u8> {
    let mut w = Writer::id(id::SETTING_OVERRIDE);
    for (k, v) in pairs {
        w.mc_string(k).mc_string(v);
    }
    w.mc_string("clearOverrides").mc_string(&clear.to_string());
    w.0
}
pub fn server_vr_changes(changes: &[(String, String)]) -> Vec<u8> {
    let mut w = Writer::id(id::SERVER_VR_CHANGES);
    for (k, v) in changes {
        w.mc_string(k).mc_string(v);
    }
    w.0
}
pub fn network_version(v: i32) -> Vec<u8> {
    vec![id::NETWORK_VERSION, v as i8 as u8]
}
pub fn vr_active(vr: bool, player: u128) -> Vec<u8> {
    let mut w = Writer::id(id::IS_VR_ACTIVE);
    w.bool(vr).u128(player);
    w.0
}
pub fn haptic(part: u8, duration: f32, frequency: f32, amplitude: f32, delay: f32) -> Vec<u8> {
    let mut w = Writer::id(id::HAPTIC);
    w.u8(part)
        .f32(duration)
        .f32(frequency)
        .f32(amplitude)
        .f32(delay);
    w.0
}
#[allow(dead_code)]
pub fn damage_direction(dir: [f32; 3]) -> Vec<u8> {
    let mut w = Writer::id(id::DAMAGE_DIRECTION);
    w.vec3(dir);
    w.0
}
pub fn uber(player: u128, state: &VrState, world_scale: f32, height_scale: f32) -> Vec<u8> {
    let mut w = Writer::id(id::UBERPACKET);
    w.u128(player);
    state.write(&mut w);
    w.f32(world_scale).f32(height_scale);
    w.0
}

/// `ViveVersion`: "Vivecraft MC1.21.5 jrbudda-VR 1.3.4-b3" -> (major, minor, patch, alpha, beta, feature test).
#[derive(Clone, Debug, PartialEq)]
pub struct ViveVersion {
    pub full: String,
    pub major: i64,
    pub minor: i64,
    pub patch: i64,
    pub alpha: i64,
    pub beta: i64,
    pub feature_test: bool,
    pub unknown: bool,
}

impl ViveVersion {
    pub const UNKNOWN_TEXT: &'static str = "Unknown";
    pub fn unknown() -> Self {
        ViveVersion {
            full: Self::UNKNOWN_TEXT.into(),
            major: 0,
            minor: 0,
            patch: 0,
            alpha: 0,
            beta: 0,
            feature_test: false,
            unknown: true,
        }
    }
    pub fn parse(version: &str) -> Self {
        let bad = || ViveVersion {
            full: version.to_owned(),
            ..ViveVersion::unknown()
        };
        let words: Vec<&str> = version.split(' ').collect();
        let vive = if words.len() == 2 {
            words[0]
        } else {
            words[words.len() - 1]
        };
        let parts: Vec<&str> = vive.split('-').collect();
        let mut idx = parts.len() - 1;
        let (mut alpha, mut beta, mut feature_test) = (0, 0, false);
        if !parts[idx].contains('.') {
            if parts.len() < 2 {
                return bad();
            }
            idx = parts.len() - 2;
            let test = parts[parts.len() - 1];
            let digits = |s: &str| {
                s.chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse::<i64>()
                    .unwrap_or(0)
            };
            let starts = |c: char| {
                test.starts_with(c) && test[1..].chars().next().is_some_and(|d| d.is_ascii_digit())
            };
            if starts('a') {
                alpha = digits(test);
            } else if starts('b') {
                beta = digits(test);
            }
            let stripped: String = {
                let t = test.trim_start_matches(['a', 'b']);
                t.trim_start_matches(|c: char| c.is_ascii_digit())
                    .to_owned()
            };
            if (starts('a') || starts('b')) && !stripped.is_empty()
                || (!starts('a') && !starts('b') && !test.is_empty())
            {
                feature_test = true;
            }
        }
        let ints: Vec<&str> = parts[idx].split('.').collect();
        if ints.len() < 3 {
            return bad();
        }
        let n = |s: &str| {
            s.chars()
                .filter(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<i64>()
        };
        match (n(ints[0]), n(ints[1]), n(ints[2])) {
            (Ok(major), Ok(minor), Ok(patch)) => ViveVersion {
                full: version.to_owned(),
                major,
                minor,
                patch,
                alpha,
                beta,
                feature_test,
                unknown: false,
            },
            _ => bad(),
        }
    }
    fn number(&self) -> i128 {
        if self.unknown {
            return -1;
        }
        self.feature_test as i128
            + self.alpha as i128 * 10
            + self.beta as i128 * 1000
            + if self.alpha + self.beta == 0 {
                10000
            } else {
                0
            }
            + self.patch as i128 * 1_000_000
            + self.minor as i128 * 100_000_000
            + self.major as i128 * 10_000_000_000
    }
    pub fn is_valid(&self) -> bool {
        !self.unknown
    }
    /// `compareTo`: Java returns 1 when `self` is OLDER than `other` (the sign is inverted); here a plain ordering.
    pub fn cmp_version(&self, other: &ViveVersion) -> Ordering {
        self.number().cmp(&other.number())
    }
    /// The kick test: the player's version is older than the configured minimum.
    pub fn older_than(&self, min: &ViveVersion) -> bool {
        self.cmp_version(min) == Ordering::Less
    }
    pub fn version_string(&self) -> String {
        let mut s = format!("{}.{}.{}", self.major, self.minor, self.patch);
        if self.alpha > 0 {
            s.push_str(&format!("-a{}", self.alpha));
        }
        if self.beta > 0 {
            s.push_str(&format!("-b{}", self.beta));
        }
        if self.feature_test {
            s.push_str("_featuretest");
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(v: f32) -> [u8; 4] {
        v.to_be_bytes()
    }

    #[test]
    fn version_packet_both_shapes() {
        let mut m = vec![id::VERSION];
        m.extend_from_slice(b"Vivecraft MC1.21.5 jrbudda-VR 1.3.4-b3\n8\n0");
        match parse_c2s(&m).unwrap() {
            C2s::Version {
                version,
                vr,
                max,
                min,
                legacy,
            } => {
                assert_eq!(
                    (version.as_str(), vr, max, min, legacy),
                    ("Vivecraft MC1.21.5 jrbudda-VR 1.3.4-b3", true, 8, 0, false)
                );
            }
            o => panic!("{o:?}"),
        }
        let mut m = vec![id::VERSION];
        m.extend_from_slice(b"Vivecraft 1.2.5 jrbudda-NONVR");
        assert_eq!(
            parse_c2s(&m).unwrap(),
            C2s::Version {
                version: "Vivecraft 1.2.5 jrbudda-NONVR".into(),
                vr: false,
                max: -1,
                min: -1,
                legacy: true
            }
        );
    }

    #[test]
    fn scalar_packets() {
        let mut m = vec![id::DRAW];
        m.extend(f(0.75));
        assert_eq!(parse_c2s(&m), Some(C2s::Draw(0.75)));
        let mut m = vec![id::TELEPORT];
        m.extend(f(1.5));
        m.extend(f(64.0));
        m.extend(f(-2.0));
        assert_eq!(parse_c2s(&m), Some(C2s::Teleport([1.5, 64.0, -2.0])));
        assert_eq!(
            parse_c2s(&[id::IS_VR_ACTIVE, 1]),
            Some(C2s::IsVrActive(true))
        );
        assert_eq!(parse_c2s(&[id::CRAWL, 0]), Some(C2s::Crawl(false)));
        assert_eq!(
            parse_c2s(&[id::ACTIVEHAND, 1]),
            Some(C2s::ActiveHand {
                part: 1,
                use_for_aim: false
            })
        );
        assert_eq!(
            parse_c2s(&[id::ACTIVEHAND, 0, 1]),
            Some(C2s::ActiveHand {
                part: 0,
                use_for_aim: true
            })
        );
        assert_eq!(
            parse_c2s(&[id::AIM_OVERRIDE_RESET, 5]),
            Some(C2s::AimReset(5))
        );
        assert_eq!(parse_c2s(&[id::CLIMBING]), Some(C2s::Climbing));
        assert_eq!(parse_c2s(&[200]), Some(C2s::Unknown(200)));
        // a truncated float is not a packet
        assert_eq!(parse_c2s(&[id::DRAW, 0, 0]), None);
        assert_eq!(parse_c2s(&[]), None);
    }

    fn pose_bytes(base: f32) -> Vec<u8> {
        let mut v = vec![];
        for x in [base, base + 1.0, base + 2.0, 1.0, 0.0, 0.0, 0.0] {
            v.extend(f(x));
        }
        v
    }

    #[test]
    fn player_state_roundtrip_with_and_without_fbt() {
        // arms only: seated, hmd, leftHanded, main, legacy flag, off
        let mut m = vec![id::VR_PLAYER_STATE, 0];
        m.extend(pose_bytes(0.0));
        m.push(1);
        m.extend(pose_bytes(10.0));
        m.push(1);
        m.extend(pose_bytes(20.0));
        let Some(C2s::State(s)) = parse_c2s(&m) else {
            panic!()
        };
        assert!(!s.seated && s.left_handed && s.fbt == 0 && s.trackers.is_empty());
        assert_eq!(s.main.pos, [10.0, 11.0, 12.0]);
        assert_eq!(s.hmd.rot, [1.0, 0.0, 0.0, 0.0]);
        let mut w = Writer::default();
        s.write(&mut w);
        assert_eq!(w.0, m[1..].to_vec());
        // legs mode: three more poses after the mode byte
        let mut m2 = m.clone();
        m2.push(1);
        for i in 0..3 {
            m2.extend(pose_bytes(30.0 + i as f32 * 10.0));
        }
        let Some(C2s::State(s2)) = parse_c2s(&m2) else {
            panic!()
        };
        assert_eq!((s2.fbt, s2.trackers.len()), (1, 3));
        // a client that does not know FBT gets arms only
        let old = s2.for_client(0, None);
        assert_eq!((old.fbt, old.trackers.len()), (0, 0));
        let mut w = Writer::default();
        old.write(&mut w);
        assert_eq!(w.0.len(), m.len() - 1);
        // joints mode needs seven trackers
        let mut m3 = m.clone();
        m3.push(2);
        for i in 0..7 {
            m3.extend(pose_bytes(i as f32));
        }
        let Some(C2s::State(s3)) = parse_c2s(&m3) else {
            panic!()
        };
        assert_eq!(s3.trackers.len(), 7);
        m3.truncate(m3.len() - 10);
        assert_eq!(parse_c2s(&m3), None);
    }

    #[test]
    fn server_packets_bytes() {
        assert_eq!(
            version_s2c("Vivecraft-Spigot-Extension 1.3.15-1"),
            [&[0u8, 35][..], b"Vivecraft-Spigot-Extension 1.3.15-1"].concat()
        );
        assert_eq!(request_data(), [1]);
        assert_eq!(
            climbing(true, 1, Some(&["dirt".into(), "stone".into()])),
            [&[10u8, 1, 1, 4][..], b"dirt", &[5][..], b"stone"].concat()
        );
        assert_eq!(toggle(id::TELEPORT, true, OPTION_TOGGLE), [9, 1]);
        assert_eq!(toggle(id::TELEPORT, false, DUAL_WIELDING), [9]);
        assert_eq!(network_version(8), [15, 8]);
        assert_eq!(network_version(-1), [15, 255]);
        assert_eq!(flag(id::VR_SWITCHING, true), [16, 1]);
        let so = setting_override(&[("limitedTeleport", "true".into())], false);
        assert_eq!(&so[..2], &[11, 15]);
        assert!(so.ends_with(&[&[14u8][..], b"clearOverrides", &[5][..], b"false"].concat()));
        let a = vr_active(false, 0x0102);
        assert_eq!(a.len(), 18);
        assert_eq!(&a[..2], &[17, 0]);
        assert_eq!(&a[16..], &[1, 2]);
        let h = haptic(1, 0.1, 160.0, 1.0, 0.0);
        assert_eq!(h.len(), 1 + 1 + 16);
        assert_eq!(
            Writer::id(0).mc_string(&"x".repeat(200)).0[1..3],
            [0xC8, 0x01]
        );
    }

    #[test]
    fn uber_packet_layout() {
        let mut m = vec![0u8];
        m.extend(pose_bytes(0.0));
        m.push(0);
        m.extend(pose_bytes(1.0));
        m.push(0);
        m.extend(pose_bytes(2.0));
        let mut r = Reader::new(&m);
        let s = VrState::read(&mut r).unwrap();
        let u = uber(7, &s, 1.5, 0.9);
        assert_eq!(u[0], id::UBERPACKET);
        assert_eq!(&u[1..17], &7u128.to_be_bytes());
        assert_eq!(&u[u.len() - 8..], &[f(1.5), f(0.9)].concat()[..]);
        assert_eq!(u.len(), 1 + 16 + (1 + 28 + 1 + 28 + 1 + 28) + 8);
    }

    #[test]
    fn vive_versions_parse_and_compare() {
        let a = ViveVersion::parse("Vivecraft MC1.21.5 jrbudda-VR 1.3.4-b3");
        assert!(a.is_valid());
        assert_eq!(
            (a.major, a.minor, a.patch, a.alpha, a.beta, a.feature_test),
            (1, 3, 4, 0, 3, false)
        );
        assert_eq!(a.version_string(), "1.3.4-b3");
        let r = ViveVersion::parse("Vivecraft MC1.21.5 jrbudda-VR 1.3.4");
        assert_eq!(r.version_string(), "1.3.4");
        assert!(
            a.older_than(&r),
            "a beta of 1.3.4 is older than the release"
        );
        assert!(!r.older_than(&a));
        let min = ViveVersion::parse("1.3.0");
        assert!(ViveVersion::parse("Vivecraft MC1.21.5 jrbudda-VR 1.2.9").older_than(&min));
        assert!(!r.older_than(&min));
        assert!(!ViveVersion::parse("garbage").is_valid());
        // the two-word form takes the FIRST word, as the Java code does
        assert_eq!(
            ViveVersion::parse("1.3.4 jrbudda").version_string(),
            "1.3.4"
        );
        assert!(!ViveVersion::parse("Vivecraft 1.3.4").is_valid());
        assert_eq!(
            ViveVersion::parse("Vivecraft MC1.21.5 jrbudda-VR 1.3.4-b3_ft").version_string(),
            "1.3.4-b3_featuretest"
        );
        assert!(ViveVersion::unknown().older_than(&min));
    }
}
