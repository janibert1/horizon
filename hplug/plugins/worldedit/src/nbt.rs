//! Bounded Java big-endian NBT codec for schematic files. No game resources required.
use std::{
    collections::BTreeMap,
    io::{Read, Write},
};
#[derive(Clone, Debug, PartialEq)]
pub enum Nbt {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(u32),
    Double(u64),
    Bytes(Vec<u8>),
    String(String),
    List(u8, Vec<Nbt>),
    Compound(BTreeMap<String, Nbt>),
    Ints(Vec<i32>),
    Longs(Vec<i64>),
}
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
impl Nbt {
    pub fn compound(v: impl IntoIterator<Item = (impl Into<String>, Nbt)>) -> Self {
        Self::Compound(v.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
    pub fn get(&self, k: &str) -> Option<&Nbt> {
        if let Self::Compound(m) = self {
            m.get(k)
        } else {
            None
        }
    }
    pub fn int(&self) -> Option<i32> {
        match self {
            Self::Int(n) => Some(*n),
            Self::Short(n) => Some(i32::from(*n)),
            Self::Byte(n) => Some(i32::from(*n)),
            _ => None,
        }
    }
    pub fn string(&self) -> Option<&str> {
        if let Self::String(s) = self {
            Some(s)
        } else {
            None
        }
    }
    fn id(&self) -> u8 {
        match self {
            Self::Byte(_) => 1,
            Self::Short(_) => 2,
            Self::Int(_) => 3,
            Self::Long(_) => 4,
            Self::Float(_) => 5,
            Self::Double(_) => 6,
            Self::Bytes(_) => 7,
            Self::String(_) => 8,
            Self::List(..) => 9,
            Self::Compound(_) => 10,
            Self::Ints(_) => 11,
            Self::Longs(_) => 12,
        }
    }
    pub fn snbt(&self) -> String {
        match self {
            Self::Byte(n) => format!("{n}b"),
            Self::Short(n) => format!("{n}s"),
            Self::Int(n) => n.to_string(),
            Self::Long(n) => format!("{n}L"),
            Self::Float(n) => format!("{}f", f32::from_bits(*n)),
            Self::Double(n) => format!("{}d", f64::from_bits(*n)),
            Self::String(s) => serde_json::to_string(s).unwrap(),
            Self::Bytes(v) => format!(
                "[B;{}]",
                v.iter()
                    .map(|x| format!("{}b", *x as i8))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Ints(v) => format!(
                "[I;{}]",
                v.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Longs(v) => format!(
                "[L;{}]",
                v.iter()
                    .map(|x| format!("{x}L"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::List(_, v) => format!(
                "[{}]",
                v.iter().map(Self::snbt).collect::<Vec<_>>().join(",")
            ),
            Self::Compound(m) => format!(
                "{{{}}}",
                m.iter()
                    .map(|(k, v)| format!("{}:{}", serde_json::to_string(k).unwrap(), v.snbt()))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }
}
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    nodes: usize,
}
impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(n).ok_or("NBT length overflow")?;
        let s = self.b.get(self.at..end).ok_or("Truncated NBT")?;
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn len(&mut self) -> Result<usize, String> {
        let n = self.u32()? as i32;
        if !(0..=MAX_BYTES as i32).contains(&n) {
            return Err("Invalid NBT length".into());
        }
        Ok(n as usize)
    }
    fn string(&mut self) -> Result<String, String> {
        let n = self.u16()? as usize;
        decode_mutf8(self.take(n)?)
    }
    fn tag(&mut self, id: u8, depth: usize) -> Result<Nbt, String> {
        self.nodes += 1;
        if depth > 64 || self.nodes > 2_000_000 {
            return Err("NBT complexity limit".into());
        }
        Ok(match id {
            1 => Nbt::Byte(self.u8()? as i8),
            2 => Nbt::Short(self.u16()? as i16),
            3 => Nbt::Int(self.u32()? as i32),
            4 => Nbt::Long(self.u64()? as i64),
            5 => Nbt::Float(self.u32()?),
            6 => Nbt::Double(self.u64()?),
            7 => {
                let n = self.len()?;
                Nbt::Bytes(self.take(n)?.to_vec())
            }
            8 => Nbt::String(self.string()?),
            9 => {
                let t = self.u8()?;
                let n = self.len()?;
                if n > 2_000_000 {
                    return Err("NBT list too large".into());
                }
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.tag(t, depth + 1)?);
                }
                Nbt::List(t, v)
            }
            10 => {
                let mut m = BTreeMap::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let k = self.string()?;
                    if m.insert(k, self.tag(t, depth + 1)?).is_some() {
                        return Err("Duplicate NBT key".into());
                    }
                }
                Nbt::Compound(m)
            }
            11 => {
                let n = self.len()?;
                if n > self.b.len().saturating_sub(self.at) / 4 {
                    return Err("Truncated NBT array".into());
                }
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.u32()? as i32);
                }
                Nbt::Ints(v)
            }
            12 => {
                let n = self.len()?;
                if n > self.b.len().saturating_sub(self.at) / 8 {
                    return Err("Truncated NBT array".into());
                }
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.u64()? as i64);
                }
                Nbt::Longs(v)
            }
            _ => return Err(format!("Invalid NBT tag {id}")),
        })
    }
}
fn decode_mutf8(bytes: &[u8]) -> Result<String, String> {
    let mut units = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let a = bytes[i];
        i += 1;
        let u = if a < 128 {
            u16::from(a)
        } else if a & 0xe0 == 0xc0 {
            let b = *bytes.get(i).ok_or("Truncated MUTF-8")?;
            i += 1;
            if b & 0xc0 != 0x80 {
                return Err("Invalid MUTF-8".into());
            }
            (u16::from(a & 31) << 6) | u16::from(b & 63)
        } else if a & 0xf0 == 0xe0 {
            let b = *bytes.get(i).ok_or("Truncated MUTF-8")?;
            let c = *bytes.get(i + 1).ok_or("Truncated MUTF-8")?;
            i += 2;
            if b & 0xc0 != 0x80 || c & 0xc0 != 0x80 {
                return Err("Invalid MUTF-8".into());
            }
            (u16::from(a & 15) << 12) | (u16::from(b & 63) << 6) | u16::from(c & 63)
        } else {
            return Err("Invalid MUTF-8".into());
        };
        units.push(u);
    }
    String::from_utf16(&units).map_err(|_| "Unpaired surrogate in schematic string".into())
}
fn put_string(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
    let mut v = Vec::new();
    for u in s.encode_utf16() {
        if u > 0 && u < 128 {
            v.push(u as u8);
        } else if u < 2048 {
            v.push(0xc0 | (u >> 6) as u8);
            v.push(0x80 | (u & 63) as u8);
        } else {
            v.push(0xe0 | (u >> 12) as u8);
            v.push(0x80 | ((u >> 6) & 63) as u8);
            v.push(0x80 | (u & 63) as u8);
        }
    }
    let n = u16::try_from(v.len()).map_err(|_| "NBT string too long")?;
    out.extend(n.to_be_bytes());
    out.extend(v);
    Ok(())
}
fn payload(out: &mut Vec<u8>, t: &Nbt, depth: usize) -> Result<(), String> {
    if depth > 64 || out.len() > MAX_BYTES {
        return Err("NBT output limit".into());
    }
    match t {
        Nbt::Byte(n) => out.push(*n as u8),
        Nbt::Short(n) => out.extend(n.to_be_bytes()),
        Nbt::Int(n) => out.extend(n.to_be_bytes()),
        Nbt::Long(n) => out.extend(n.to_be_bytes()),
        Nbt::Float(n) => out.extend(n.to_be_bytes()),
        Nbt::Double(n) => out.extend(n.to_be_bytes()),
        Nbt::String(s) => put_string(out, s)?,
        Nbt::Bytes(v) => {
            out.extend((v.len() as i32).to_be_bytes());
            out.extend(v);
        }
        Nbt::Ints(v) => {
            out.extend((v.len() as i32).to_be_bytes());
            for x in v {
                out.extend(x.to_be_bytes());
            }
        }
        Nbt::Longs(v) => {
            out.extend((v.len() as i32).to_be_bytes());
            for x in v {
                out.extend(x.to_be_bytes());
            }
        }
        Nbt::List(id, v) => {
            out.push(*id);
            out.extend((v.len() as i32).to_be_bytes());
            for x in v {
                if x.id() != *id {
                    return Err("Mixed NBT list".into());
                }
                payload(out, x, depth + 1)?;
            }
        }
        Nbt::Compound(m) => {
            for (k, v) in m {
                out.push(v.id());
                put_string(out, k)?;
                payload(out, v, depth + 1)?;
            }
            out.push(0);
        }
    }
    Ok(())
}
pub fn read(bytes: &[u8]) -> Result<(String, Nbt), String> {
    let data = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut v = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut v)
            .map_err(|e| e.to_string())?;
        v
    } else {
        bytes.to_vec()
    };
    if data.len() > MAX_BYTES {
        return Err("Schematic exceeds 64 MiB decompression limit".into());
    }
    let mut r = Reader {
        b: &data,
        at: 0,
        nodes: 0,
    };
    let id = r.u8()?;
    let name = r.string()?;
    let tag = r.tag(id, 0)?;
    if r.at != data.len() {
        return Err("Trailing NBT data".into());
    }
    Ok((name, tag))
}
pub fn write(name: &str, tag: &Nbt, gzip: bool) -> Result<Vec<u8>, String> {
    let mut v = vec![tag.id()];
    put_string(&mut v, name)?;
    payload(&mut v, tag, 0)?;
    if v.len() > MAX_BYTES {
        return Err("NBT output limit".into());
    }
    if !gzip {
        return Ok(v);
    }
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&v).map_err(|e| e.to_string())?;
    z.finish().map_err(|e| e.to_string())
}
