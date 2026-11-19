//! Bounded, data-only reader (adapted from the VillagerLogger lane).
//! A minimal reader of Java object serialization streams (`java.io` protocol version 5), enough for the item stacks
//! VillagerLogger's `BukkitObjectOutputStream` wrote: a `org.bukkit.util.io.Wrapper` holding an
//! `ImmutableMap$SerializedForm` (`Object[] keys`, `Object[] values`) whose values are Strings, Integers and
//! a `LinkedHashMap<String,String>` of item components. Anything else is skipped as [`V::Other`].
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Null,
    Str(String),
    Int(i32),
    Bool(bool),
    Float(f64),
    Long(i64),
    Obj(Box<Obj>),
    Arr(Vec<V>),
    Other,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Obj {
    pub class: String,
    pub fields: Vec<(String, V)>,
    /// What the class's `writeObject` wrote after its fields (objects only; raw block data is dropped).
    pub extra: Vec<V>,
}
struct Desc {
    name: String,
    flags: u8,
    fields: Vec<(u8, String)>,
    sup: Option<Rc<Desc>>,
}
#[derive(Clone)]
enum H {
    Desc(Rc<Desc>),
    Val(V),
    Pending,
}
struct R<'a> {
    b: &'a [u8],
    i: usize,
    handles: Vec<H>,
    depth: usize,
    budget: usize,
}
type Res<T> = Result<T, String>;
impl R<'_> {
    fn u8(&mut self) -> Res<u8> {
        let v = *self.b.get(self.i).ok_or("eof")?;
        self.i += 1;
        Ok(v)
    }
    fn take(&mut self, n: usize) -> Res<&[u8]> {
        let s = self
            .b
            .get(self.i..self.i.checked_add(n).ok_or("length overflow")?)
            .ok_or("eof")?;
        self.i += n;
        Ok(s)
    }
    fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn utf(&mut self) -> Res<String> {
        let n = self.u16()? as usize;
        let bytes = self.take(n)?;
        modified_utf(bytes)
    }
    fn new_handle(&mut self, h: H) -> usize {
        self.handles.push(h);
        self.handles.len() - 1
    }
    fn class_desc(&mut self) -> Res<Option<Rc<Desc>>> {
        self.depth += 1;
        if self.depth > 64 {
            return Err("descriptor nesting limit".into());
        }
        let result = self.class_desc_inner();
        self.depth -= 1;
        result
    }
    fn class_desc_inner(&mut self) -> Res<Option<Rc<Desc>>> {
        match self.u8()? {
            0x70 => Ok(None),
            0x71 => {
                let h = self
                    .i32()?
                    .checked_sub(0x7e0000)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid handle")?;
                match self.handles.get(h) {
                    Some(H::Desc(d)) => Ok(Some(d.clone())),
                    _ => Err("bad class desc reference".into()),
                }
            }
            0x72 => {
                let name = self.utf()?;
                self.take(8)?; // serialVersionUID
                let slot = self.new_handle(H::Pending);
                let flags = self.u8()?;
                if flags & 0x04 != 0 || flags & 0x02 == 0 || flags & !0x13 != 0 {
                    return Err("unsupported serialization class flags".into());
                }
                let n = self.u16()? as usize;
                if n > 1024 {
                    return Err("field limit".into());
                }
                let mut fields = vec![];
                for _ in 0..n {
                    let t = self.u8()?;
                    let fname = self.utf()?;
                    if t == b'L' || t == b'[' {
                        self.content()?; // the field's type string
                    }
                    fields.push((t, fname));
                }
                // class annotations, up to TC_ENDBLOCKDATA
                loop {
                    if self.b.get(self.i) == Some(&0x78) {
                        self.i += 1;
                        break;
                    }
                    self.content()?;
                }
                let sup = self.class_desc()?;
                let d = Rc::new(Desc {
                    name,
                    flags,
                    fields,
                    sup,
                });
                self.handles[slot] = H::Desc(d.clone());
                Ok(Some(d))
            }
            t => Err(format!("unsupported class desc tag {t:#x}")),
        }
    }
    fn content(&mut self) -> Res<V> {
        self.budget = self.budget.checked_sub(1).ok_or("object limit")?;
        self.depth += 1;
        if self.depth > 64 {
            return Err("too deep".into());
        }
        let r = self.content_inner();
        self.depth -= 1;
        r
    }
    fn content_inner(&mut self) -> Res<V> {
        let tag = self.u8()?;
        match tag {
            0x70 => Ok(V::Null),
            0x71 => {
                let h = self
                    .i32()?
                    .checked_sub(0x7e0000)
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid handle")?;
                match self.handles.get(h) {
                    Some(H::Val(v)) => {
                        let cost = nodes(v);
                        self.budget = self
                            .budget
                            .checked_sub(cost)
                            .ok_or("reference expansion limit")?;
                        Ok(v.clone())
                    }
                    _ => Err("cyclic or invalid reference".into()),
                }
            }
            0x74 | 0x7c => {
                let s = if tag == 0x74 {
                    self.utf()?
                } else {
                    let n = i64::from_be_bytes(self.take(8)?.try_into().unwrap()) as usize;
                    modified_utf(self.take(n)?)?
                };
                self.budget = self
                    .budget
                    .checked_sub(s.len() / 8)
                    .ok_or("string budget")?;
                let v = V::Str(s);
                self.new_handle(H::Val(v.clone()));
                Ok(v)
            }
            0x75 => {
                let d = self.class_desc()?.ok_or("array without class")?;
                let slot = self.new_handle(H::Pending);
                let n = usize::try_from(self.i32()?).map_err(|_| "negative array length")?;
                if n > 10000 {
                    return Err("array limit".into());
                }
                self.budget = self.budget.checked_sub(n).ok_or("array budget")?;
                let prim = d.name.as_bytes().get(1).copied().unwrap_or(b'L');
                let mut items = vec![];
                for _ in 0..n {
                    items.push(match prim {
                        b'L' | b'[' => self.content()?,
                        b'B' => V::Int(self.u8()? as i8 as i32),
                        b'Z' => V::Bool(self.u8()? != 0),
                        b'S' | b'C' => V::Int(self.u16()? as i16 as i32),
                        b'I' => V::Int(self.i32()?),
                        b'F' => V::Float(f32::from_bits(self.i32()? as u32) as f64),
                        b'J' => V::Long(i64::from_be_bytes(self.take(8)?.try_into().unwrap())),
                        b'D' => V::Float(f64::from_be_bytes(self.take(8)?.try_into().unwrap())),
                        _ => return Err("bad array type".into()),
                    });
                }
                let v = V::Arr(items);
                self.handles[slot] = H::Val(v.clone());
                Ok(v)
            }
            0x73 => {
                let d = self.class_desc()?.ok_or("object without class")?;
                let slot = self.new_handle(H::Pending);
                let mut chain = vec![];
                let mut cur = Some(d.clone());
                while let Some(c) = cur {
                    cur = c.sup.clone();
                    chain.push(c);
                }
                chain.reverse();
                let mut obj = Obj {
                    class: d.name.clone(),
                    fields: vec![],
                    extra: vec![],
                };
                for c in &chain {
                    if c.flags & 0x02 != 0 {
                        for (t, name) in &c.fields {
                            let v = match t {
                                b'L' | b'[' => self.content()?,
                                b'B' => V::Int(self.u8()? as i8 as i32),
                                b'Z' => V::Bool(self.u8()? != 0),
                                b'S' | b'C' => V::Int(self.u16()? as i16 as i32),
                                b'I' => V::Int(self.i32()?),
                                b'F' => V::Float(f32::from_bits(self.i32()? as u32) as f64),
                                b'J' => {
                                    V::Long(i64::from_be_bytes(self.take(8)?.try_into().unwrap()))
                                }
                                b'D' => {
                                    V::Float(f64::from_be_bytes(self.take(8)?.try_into().unwrap()))
                                }
                                _ => return Err("bad field type".into()),
                            };
                            obj.fields.push((name.clone(), v));
                        }
                        if c.flags & 0x01 != 0 {
                            // writeObject data: block data and objects until TC_ENDBLOCKDATA
                            loop {
                                match self.b.get(self.i).copied() {
                                    Some(0x78) => {
                                        self.i += 1;
                                        break;
                                    }
                                    Some(0x77) => {
                                        self.i += 1;
                                        let n = self.u8()? as usize;
                                        self.take(n)?;
                                    }
                                    Some(0x7a) => {
                                        self.i += 1;
                                        let n = self.i32()? as usize;
                                        self.take(n)?;
                                    }
                                    Some(_) => {
                                        let v = self.content()?;
                                        obj.extra.push(v);
                                    }
                                    None => return Err("eof".into()),
                                }
                            }
                        }
                    }
                }
                // java.lang.Integer & friends hold their number in `value`
                let v = if matches!(
                    obj.class.as_str(),
                    "java.lang.Integer"
                        | "java.lang.Boolean"
                        | "java.lang.Double"
                        | "java.lang.Float"
                        | "java.lang.Long"
                        | "java.lang.Short"
                        | "java.lang.Byte"
                ) {
                    obj.fields
                        .iter()
                        .find(|(n, _)| n == "value")
                        .map(|(_, v)| v.clone())
                        .unwrap_or(V::Other)
                } else {
                    V::Obj(Box::new(obj))
                };
                self.handles[slot] = H::Val(v.clone());
                Ok(v)
            }
            0x7e => {
                self.class_desc()?.ok_or("enum without class")?;
                let slot = self.new_handle(H::Pending);
                let value = self.content()?;
                if !matches!(value, V::Str(_)) {
                    return Err("enum name missing".into());
                }
                self.handles[slot] = H::Val(value.clone());
                Ok(value)
            }
            t => Err(format!("unsupported tag {t:#x}")),
        }
    }
}

/// Reads the first object of a serialization stream.
pub fn read(bytes: &[u8]) -> Result<V, String> {
    if bytes.len() > 1_048_576 || !bytes.starts_with(&[0xac, 0xed, 0, 5]) {
        return Err("not a Java serialization stream".into());
    }
    let mut r = R {
        b: bytes,
        i: 4,
        handles: vec![],
        depth: 0,
        budget: 50000,
    };
    let value = r.content()?;
    if r.i != bytes.len() {
        return Err("trailing Java stream data".into());
    }
    Ok(value)
}

// Java uses UTF-16 code units encoded as modified UTF-8, including surrogate pairs.
fn modified_utf(bytes: &[u8]) -> Res<String> {
    let mut units = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let a = bytes[i];
        i += 1;
        let unit = match a {
            1..=127 => a as u16,
            0xc0..=0xdf => {
                let b = *bytes.get(i).ok_or("truncated UTF")?;
                i += 1;
                if b & 0xc0 != 0x80 {
                    return Err("invalid UTF".into());
                }
                ((a as u16 & 31) << 6) | (b as u16 & 63)
            }
            0xe0..=0xef => {
                let b = *bytes.get(i).ok_or("truncated UTF")?;
                let c = *bytes.get(i + 1).ok_or("truncated UTF")?;
                i += 2;
                if b & 0xc0 != 0x80 || c & 0xc0 != 0x80 {
                    return Err("invalid UTF".into());
                }
                ((a as u16 & 15) << 12) | ((b as u16 & 63) << 6) | (c as u16 & 63)
            }
            _ => return Err("invalid modified UTF".into()),
        };
        units.push(unit);
    }
    String::from_utf16(&units).map_err(|_| "invalid UTF-16".into())
}
fn nodes(v: &V) -> usize {
    match v {
        V::Obj(o) => {
            1 + o.fields.iter().map(|(_, v)| nodes(v)).sum::<usize>()
                + o.extra.iter().map(nodes).sum::<usize>()
        }
        V::Arr(v) => 1 + v.iter().map(nodes).sum::<usize>(),
        V::Str(s) => 1 + s.len() / 8,
        _ => 1,
    }
}
pub fn list(v: &V) -> Res<&[V]> {
    match v {
        V::Arr(v) => Ok(v),
        V::Obj(o) if o.class == "java.util.ArrayList" || o.class == "java.util.LinkedList" => {
            Ok(&o.extra)
        }
        V::Obj(o) if o.class == "java.util.Arrays$ArrayList" => list(field(o, "a")?),
        V::Obj(o) if o.class.starts_with("java.util.Collections$EmptyList") => Ok(&[]),
        _ => Err("unsupported Java list".into()),
    }
}
fn field<'a>(o: &'a Obj, name: &str) -> Res<&'a V> {
    o.fields
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v)
        .ok_or_else(|| format!("missing field {name}"))
}
pub fn pairs(v: &V) -> Res<Vec<(&V, &V)>> {
    let V::Obj(o) = v else {
        return Err("expected Java map".into());
    };
    if o.class == "org.bukkit.util.io.Wrapper" {
        return pairs(field(o, "map")?);
    }
    if o.class.ends_with("ImmutableMap$SerializedForm") {
        let keys = list(field(o, "keys")?)?;
        let values = list(field(o, "values")?)?;
        if keys.len() != values.len() {
            return Err("map length mismatch".into());
        }
        return Ok(keys.iter().zip(values).collect());
    }
    if matches!(
        o.class.as_str(),
        "java.util.HashMap" | "java.util.LinkedHashMap" | "java.util.TreeMap"
    ) {
        if o.extra.len() % 2 != 0 {
            return Err("invalid map entries".into());
        }
        return Ok(o.extra.chunks_exact(2).map(|p| (&p[0], &p[1])).collect());
    }
    if o.class.starts_with("java.util.Collections$EmptyMap") {
        return Ok(vec![]);
    }
    Err(format!("unsupported map {}", o.class))
}
pub fn map(v: &V) -> Res<Vec<(&str, &V)>> {
    pairs(v)?
        .into_iter()
        .map(|(k, v)| Ok((string(k)?, v)))
        .collect()
}
pub fn string(v: &V) -> Res<&str> {
    if let V::Str(v) = v {
        Ok(v)
    } else {
        Err("expected string".into())
    }
}
pub fn integer(v: &V) -> Res<i64> {
    match v {
        V::Int(n) => Ok(*n as i64),
        V::Long(n) => Ok(*n),
        _ => Err("expected integer".into()),
    }
}
pub fn boolean(v: &V) -> Res<bool> {
    if let V::Bool(v) = v {
        Ok(*v)
    } else {
        Err("expected boolean".into())
    }
}
