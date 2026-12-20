//! The Distant Horizons plugin-message protocol (version 15) on `distant_horizons:msg`, as DHSupport 0.14.0 speaks
//! it: `short protocolVersion, short messageType, [int tracker], body`, big-endian (Guava `ByteArrayDataOutput`).
pub const CHANNEL: &str = "distant_horizons:msg";
pub const PROTOCOL: i16 = 15;

pub mod ty {
    pub const CLOSE_REASON: i16 = 1;
    pub const LEVEL_INIT: i16 = 2;
    pub const LEVEL_INIT_REQUEST: i16 = 3;
    pub const REMOTE_PLAYER_CONFIG: i16 = 4;
    pub const CANCEL: i16 = 5;
    pub const EXCEPTION: i16 = 6;
    pub const FULL_DATA_REQUEST: i16 = 7;
    pub const FULL_DATA_RESPONSE: i16 = 8;
    pub const PARTIAL_UPDATE: i16 = 9;
    pub const FULL_DATA_CHUNK: i16 = 10;
}

/// `ExceptionMessage.TYPE_*`.
pub const EX_RATE_LIMITED: i32 = 0;
pub const EX_OUT_OF_RANGE: i32 = 1;
pub const EX_REQUEST_REJECTED: i32 = 2;
pub const EX_SECTION_REQUIRES_SPLITTING: i32 = 3;

/// `LodHandler.CHUNK_SIZE`: the data of a LOD travels in pieces of this size.
pub const CHUNK_SIZE: usize = 16384;

#[derive(Default)]
pub struct Enc(pub Vec<u8>);

impl Enc {
    pub fn new() -> Self {
        Enc(Vec::with_capacity(64))
    }
    pub fn byte(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.byte(v as u8)
    }
    pub fn short(&mut self, v: i16) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn int(&mut self, v: i32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn long(&mut self, v: i64) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn raw(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
    /// `writeShortString`: a short byte length, then UTF-8 (the Java code writes the char count, equal for ASCII).
    pub fn short_string(&mut self, s: &str) -> &mut Self {
        self.short(s.len() as i16).raw(s.as_bytes())
    }
    /// `writeString`: an int length.
    pub fn string(&mut self, s: &str) -> &mut Self {
        self.int(s.len() as i32).raw(s.as_bytes())
    }
}

pub struct Dec<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Dec<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Dec { b, i: 0 }
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i.checked_add(n)?)?;
        self.i += n;
        Some(s)
    }
    pub fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|s| s[0])
    }
    pub fn bool(&mut self) -> Option<bool> {
        self.byte().map(|v| v != 0)
    }
    pub fn short(&mut self) -> Option<i16> {
        self.take(2).map(|s| i16::from_be_bytes([s[0], s[1]]))
    }
    pub fn int(&mut self) -> Option<i32> {
        self.take(4)
            .map(|s| i32::from_be_bytes(s.try_into().unwrap()))
    }
    pub fn long(&mut self) -> Option<i64> {
        self.take(8)
            .map(|s| i64::from_be_bytes(s.try_into().unwrap()))
    }
    pub fn short_string(&mut self) -> Option<String> {
        let n = self.short()?;
        if n < 0 {
            return None;
        }
        self.take(n as usize)
            .map(|s| String::from_utf8_lossy(s).into_owned())
    }
    pub fn string(&mut self) -> Option<String> {
        let n = self.int()?;
        if !(0..=1 << 20).contains(&n) {
            return None;
        }
        self.take(n as usize)
            .map(|s| String::from_utf8_lossy(s).into_owned())
    }
    pub fn rest(&self) -> &'a [u8] {
        &self.b[self.i..]
    }
}

/// A section position as DH packs it: detail level (8 bits), x (28 bits, signed), z (28 bits, signed).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SectionPos(pub i64);

impl SectionPos {
    pub fn new(detail: u8, x: i32, z: i32) -> Self {
        SectionPos(detail as i64 | ((x as i64 & 0xFFF_FFFF) << 8) | ((z as i64 & 0xFFF_FFFF) << 36))
    }
    pub fn detail(self) -> u8 {
        (self.0 & 0xFF) as u8
    }
    fn signed28(raw: i64) -> i32 {
        let r = (raw & 0xFFF_FFFF) as i32;
        if r & 0x800_0000 != 0 {
            r | !0xFFF_FFFF
        } else {
            r
        }
    }
    pub fn x(self) -> i32 {
        Self::signed28(self.0 >> 8)
    }
    pub fn z(self) -> i32 {
        Self::signed28(self.0 >> 36)
    }
}

/// `RemotePlayerConfigMessage`: what a client wants and what the server allows (the same message both ways).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct RemoteConfig {
    pub distant_generation_enabled: bool,
    pub render_distance: i32,
    pub border_center_x: i32,
    pub border_center_z: i32,
    pub border_radius: i32,
    pub full_data_request_concurrency_limit: i32,
    pub real_time_updates_enabled: bool,
    pub real_time_update_radius: i32,
    pub login_data_sync_enabled: bool,
    pub login_data_sync_radius: i32,
    pub login_data_sync_rc_limit: i32,
    pub max_data_transfer_speed: i32,
}

impl RemoteConfig {
    fn write(&self, e: &mut Enc) {
        e.bool(self.distant_generation_enabled)
            .int(self.render_distance)
            .int(self.border_center_x)
            .int(self.border_center_z)
            .int(self.border_radius)
            .int(self.full_data_request_concurrency_limit)
            .bool(self.real_time_updates_enabled)
            .int(self.real_time_update_radius)
            .bool(self.login_data_sync_enabled)
            .int(self.login_data_sync_radius)
            .int(self.login_data_sync_rc_limit)
            .int(self.max_data_transfer_speed);
    }
    fn read(d: &mut Dec) -> Option<Self> {
        Some(RemoteConfig {
            distant_generation_enabled: d.bool()?,
            render_distance: d.int()?,
            border_center_x: d.int()?,
            border_center_z: d.int()?,
            border_radius: d.int()?,
            full_data_request_concurrency_limit: d.int()?,
            real_time_updates_enabled: d.bool()?,
            real_time_update_radius: d.int()?,
            login_data_sync_enabled: d.bool()?,
            login_data_sync_radius: d.int()?,
            login_data_sync_rc_limit: d.int()?,
            max_data_transfer_speed: d.int()?,
        })
    }
}

/// What a client can send.
#[derive(Debug, PartialEq)]
pub enum In {
    CloseReason(String),
    LevelInitRequest(String),
    Config(RemoteConfig),
    Cancel {
        tracker: i32,
    },
    FullDataRequest {
        tracker: i32,
        world: String,
        pos: SectionPos,
        timestamp: Option<i64>,
    },
    /// A type this server never receives (or an unknown id).
    Other(i16),
}

#[derive(Debug, PartialEq)]
pub enum ParseError {
    /// The protocol version differs: tell the client who is outdated (`Server is outdated.` / `Client is outdated.`).
    Version {
        client: i16,
    },
    Malformed,
}

pub fn parse(data: &[u8]) -> Result<In, ParseError> {
    let mut d = Dec::new(data);
    let v = d.short().ok_or(ParseError::Malformed)?;
    if v != PROTOCOL {
        return Err(ParseError::Version { client: v });
    }
    let t = d.short().ok_or(ParseError::Malformed)?;
    let bad = || ParseError::Malformed;
    Ok(match t {
        ty::CLOSE_REASON => In::CloseReason(d.string().ok_or_else(bad)?),
        ty::LEVEL_INIT_REQUEST => In::LevelInitRequest(d.short_string().ok_or_else(bad)?),
        ty::REMOTE_PLAYER_CONFIG => In::Config(RemoteConfig::read(&mut d).ok_or_else(bad)?),
        ty::CANCEL => In::Cancel {
            tracker: d.int().ok_or_else(bad)?,
        },
        ty::FULL_DATA_REQUEST => {
            let tracker = d.int().ok_or_else(bad)?;
            let world = d.short_string().ok_or_else(bad)?;
            let pos = SectionPos(d.long().ok_or_else(bad)?);
            let timestamp = if d.bool().ok_or_else(bad)? {
                Some(d.long().ok_or_else(bad)?)
            } else {
                None
            };
            In::FullDataRequest {
                tracker,
                world,
                pos,
                timestamp,
            }
        }
        other => In::Other(other),
    })
}

fn frame(t: i16) -> Enc {
    let mut e = Enc::new();
    e.short(PROTOCOL).short(t);
    e
}

pub fn close_reason(reason: &str) -> Vec<u8> {
    let mut e = frame(ty::CLOSE_REASON);
    e.string(reason);
    e.0
}

pub fn level_init(
    namespaced_key: &str,
    server_key: &str,
    level_key: &str,
    time_ms: i64,
) -> Vec<u8> {
    let mut e = frame(ty::LEVEL_INIT);
    e.short_string(namespaced_key)
        .short_string(server_key)
        .short_string(level_key)
        .long(time_ms);
    e.0
}

pub fn remote_config(c: &RemoteConfig) -> Vec<u8> {
    let mut e = frame(ty::REMOTE_PLAYER_CONFIG);
    c.write(&mut e);
    e.0
}

pub fn exception(tracker: i32, kind: i32, message: &str) -> Vec<u8> {
    let mut e = frame(ty::EXCEPTION);
    e.int(tracker).int(kind).short_string(message);
    e.0
}

/// `FullDataSourceResponseMessage`: nothing to send (the client's copy is current) is `buffer: None`.
pub fn full_data_response(tracker: i32, buffer: Option<(i32, &[u8])>) -> Vec<u8> {
    let mut e = frame(ty::FULL_DATA_RESPONSE);
    e.int(tracker);
    match buffer {
        Some((id, beacons)) => {
            e.bool(true).int(id).raw(beacons);
        }
        None => {
            e.bool(false);
        }
    }
    e.0
}

pub fn partial_update(level_key: &str, buffer_id: i32, beacons: &[u8]) -> Vec<u8> {
    let mut e = frame(ty::PARTIAL_UPDATE);
    e.short_string(level_key).int(buffer_id).raw(beacons);
    e.0
}

pub fn data_chunk(buffer_id: i32, data: &[u8], first: bool) -> Vec<u8> {
    let mut e = frame(ty::FULL_DATA_CHUNK);
    e.int(buffer_id)
        .int(data.len() as i32)
        .raw(data)
        .bool(first);
    e.0
}

/// The pieces a LOD travels in: `(data slice, is_first)` as `LodHandler` cuts it.
pub fn pieces(data: &[u8]) -> Vec<(&[u8], bool)> {
    data.chunks(CHUNK_SIZE)
        .enumerate()
        .map(|(i, c)| (c, i == 0))
        .collect()
}

/// A world's side of the config merge (`PlayerConfigHandler`).
#[derive(Clone, Debug, PartialEq)]
pub struct ServerLimits {
    pub distant_generation_enabled: bool,
    pub render_distance: i32,
    pub concurrency: i32,
    pub real_time_updates_enabled: bool,
    pub real_time_update_radius: i32,
    pub login_data_sync_enabled: bool,
    pub login_data_sync_radius: i32,
    pub login_data_sync_rc_limit: i32,
    pub max_data_transfer_speed: i32,
    /// the world border as the server sets it (`None`: none; sent as -1)
    pub border: Option<(i32, i32, i32)>,
}

pub enum Notice {
    /// "This server supports Distant Horizons, but you have disabled Distant Generation in your DH settings."
    ClientDisabledGeneration,
    /// the player is denied by `distant_horizons.worlds.<world>`
    Denied,
}

/// What the player ends up with: the lower of server and client numbers, both flags on, the border the server's,
/// and everything off for a player without the world's permission.
pub fn merge_config(
    server: &ServerLimits,
    client: &RemoteConfig,
    allowed: bool,
) -> (RemoteConfig, Vec<Notice>) {
    let mut notes = vec![];
    let generation = if allowed {
        if !client.distant_generation_enabled {
            notes.push(Notice::ClientDisabledGeneration);
        }
        server.distant_generation_enabled && client.distant_generation_enabled
    } else {
        notes.push(Notice::Denied);
        false
    };
    let (bx, bz, br) = server
        .border
        .map(|(x, z, r)| (x, z, r))
        .unwrap_or((-1, -1, -1));
    let cfg = RemoteConfig {
        distant_generation_enabled: generation,
        render_distance: server.render_distance.min(client.render_distance),
        border_center_x: bx,
        border_center_z: bz,
        border_radius: br,
        full_data_request_concurrency_limit: server
            .concurrency
            .min(client.full_data_request_concurrency_limit),
        real_time_updates_enabled: allowed
            && server.real_time_updates_enabled
            && client.real_time_updates_enabled,
        real_time_update_radius: server
            .real_time_update_radius
            .min(client.real_time_update_radius),
        login_data_sync_enabled: server.login_data_sync_enabled && client.login_data_sync_enabled,
        login_data_sync_radius: server
            .login_data_sync_radius
            .min(client.login_data_sync_radius),
        login_data_sync_rc_limit: server
            .login_data_sync_rc_limit
            .min(client.login_data_sync_rc_limit),
        max_data_transfer_speed: server
            .max_data_transfer_speed
            .min(client.max_data_transfer_speed),
    };
    (cfg, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_position_matches_the_live_database() {
        // the first long of a real LOD blob of the live DB: section (7, -31) at detail level 6
        let p = SectionPos(0xFFFFFE1000000706u64 as i64);
        assert_eq!((p.detail(), p.x(), p.z()), (6, 7, -31));
        assert_eq!(SectionPos::new(6, 7, -31), p);
        let q = SectionPos::new(6, -3, 1000);
        assert_eq!((q.x(), q.z()), (-3, 1000));
    }

    #[test]
    fn frames_have_the_documented_layout() {
        let m = level_init("minecraft:overworld", "", "world", 0x0102030405060708);
        assert_eq!(&m[..4], &[0, 15, 0, 2]);
        assert_eq!(&m[4..6], &[0, 19]);
        assert_eq!(&m[6..25], b"minecraft:overworld");
        assert_eq!(&m[25..27], &[0, 0]);
        assert_eq!(&m[27..29], &[0, 5]);
        assert_eq!(&m[29..34], b"world");
        assert_eq!(&m[34..], &[1, 2, 3, 4, 5, 6, 7, 8]);
        // exception: tracker, type, message
        assert_eq!(
            exception(7, EX_REQUEST_REJECTED, "No"),
            [0, 15, 0, 6, 0, 0, 0, 7, 0, 0, 0, 2, 0, 2, b'N', b'o']
        );
        // response with data and without
        assert_eq!(
            full_data_response(1, Some((9, &[0xAA]))),
            [0, 15, 0, 8, 0, 0, 0, 1, 1, 0, 0, 0, 9, 0xAA]
        );
        assert_eq!(full_data_response(1, None), [0, 15, 0, 8, 0, 0, 0, 1, 0]);
        // chunk: buffer id, length, data, isFirst
        assert_eq!(
            data_chunk(3, &[1, 2], true),
            [0, 15, 0, 10, 0, 0, 0, 3, 0, 0, 0, 2, 1, 2, 1]
        );
        assert_eq!(
            close_reason("Server is outdated."),
            [&[0u8, 15, 0, 1, 0, 0, 0, 19][..], b"Server is outdated."].concat()
        );
        assert_eq!(
            partial_update("world", 4, &[0, 0, 0, 0]),
            [
                &[0u8, 15, 0, 9, 0, 5][..],
                b"world",
                &[0, 0, 0, 4, 0, 0, 0, 0][..]
            ]
            .concat()
        );
    }

    #[test]
    fn requests_parse_and_bad_ones_do_not() {
        let mut e = frame(ty::FULL_DATA_REQUEST);
        e.int(42)
            .short_string("world")
            .long(SectionPos::new(6, 1, -2).0)
            .bool(true)
            .long(1234);
        assert_eq!(
            parse(&e.0),
            Ok(In::FullDataRequest {
                tracker: 42,
                world: "world".into(),
                pos: SectionPos::new(6, 1, -2),
                timestamp: Some(1234)
            })
        );
        let mut e = frame(ty::FULL_DATA_REQUEST);
        e.int(1)
            .short_string("w")
            .long(SectionPos::new(6, 0, 0).0)
            .bool(false);
        assert!(matches!(
            parse(&e.0),
            Ok(In::FullDataRequest {
                timestamp: None,
                ..
            })
        ));
        let mut e = frame(ty::LEVEL_INIT_REQUEST);
        e.short_string("minecraft:the_nether");
        assert_eq!(
            parse(&e.0),
            Ok(In::LevelInitRequest("minecraft:the_nether".into()))
        );
        let mut e = frame(ty::CANCEL);
        e.int(5);
        assert_eq!(parse(&e.0), Ok(In::Cancel { tracker: 5 }));
        assert_eq!(
            parse(&[0, 14, 0, 3]),
            Err(ParseError::Version { client: 14 })
        );
        assert_eq!(parse(&[0, 15, 0]), Err(ParseError::Malformed));
        let mut e = frame(ty::FULL_DATA_REQUEST);
        e.int(1).short(500);
        assert_eq!(parse(&e.0), Err(ParseError::Malformed));
        assert_eq!(parse(&[0, 15, 0, 99]), Ok(In::Other(99)));
    }

    #[test]
    fn config_roundtrips_and_merges_like_the_java_handler() {
        let client = RemoteConfig {
            distant_generation_enabled: true,
            render_distance: 512,
            full_data_request_concurrency_limit: 10,
            real_time_updates_enabled: true,
            real_time_update_radius: 200,
            login_data_sync_enabled: true,
            login_data_sync_radius: 100,
            login_data_sync_rc_limit: 50,
            max_data_transfer_speed: 0,
            ..Default::default()
        };
        let mut e = frame(ty::REMOTE_PLAYER_CONFIG);
        client.write(&mut e);
        assert_eq!(parse(&e.0), Ok(In::Config(client.clone())));
        assert_eq!(e.0.len(), 4 + 1 + 4 * 5 + 1 + 4 + 1 + 4 + 4 + 4);
        // the live server: render 256, concurrency 3, real time radius 64, login sync radius 64 / limit 5
        let live = ServerLimits {
            distant_generation_enabled: true,
            render_distance: 256,
            concurrency: 3,
            real_time_updates_enabled: true,
            real_time_update_radius: 64,
            login_data_sync_enabled: true,
            login_data_sync_radius: 64,
            login_data_sync_rc_limit: 5,
            max_data_transfer_speed: 0,
            border: None,
        };
        let (m, notes) = merge_config(&live, &client, true);
        assert!(notes.is_empty());
        assert_eq!(
            (
                m.render_distance,
                m.full_data_request_concurrency_limit,
                m.real_time_update_radius,
                m.login_data_sync_radius,
                m.login_data_sync_rc_limit
            ),
            (256, 3, 64, 64, 5)
        );
        assert!(
            m.distant_generation_enabled
                && m.real_time_updates_enabled
                && m.login_data_sync_enabled
        );
        assert_eq!(
            (m.border_center_x, m.border_center_z, m.border_radius),
            (-1, -1, -1)
        );
        // a client that turned distant generation off is told so and gets it off
        let mut off = client.clone();
        off.distant_generation_enabled = false;
        let (m, notes) = merge_config(&live, &off, true);
        assert!(
            !m.distant_generation_enabled
                && matches!(notes[..], [Notice::ClientDisabledGeneration])
        );
        // no permission for the world: no generation, no real-time updates
        let (m, notes) = merge_config(&live, &client, false);
        assert!(
            !m.distant_generation_enabled
                && !m.real_time_updates_enabled
                && matches!(notes[..], [Notice::Denied])
        );
        // a smaller client number wins
        let mut small = client.clone();
        small.render_distance = 64;
        assert_eq!(merge_config(&live, &small, true).0.render_distance, 64);
        // a server border is passed through
        let mut b = live.clone();
        b.border = Some((10, -20, 5000));
        let m = merge_config(&b, &client, true).0;
        assert_eq!(
            (m.border_center_x, m.border_center_z, m.border_radius),
            (10, -20, 5000)
        );
    }

    #[test]
    fn data_is_cut_into_16k_pieces() {
        let data = vec![7u8; CHUNK_SIZE * 2 + 5];
        let p = pieces(&data);
        assert_eq!(
            p.iter().map(|(d, f)| (d.len(), *f)).collect::<Vec<_>>(),
            [(CHUNK_SIZE, true), (CHUNK_SIZE, false), (5, false)]
        );
        assert!(pieces(&[]).is_empty());
    }
}
