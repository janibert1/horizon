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
}
struct R<'a> {
    b: &'a [u8],
    i: usize,
    handles: Vec<H>,
    depth: usize,
}
type Res<T> = Result<T, String>;
impl R<'_> {
    fn u8(&mut self) -> Res<u8> {
        let v = *self.b.get(self.i).ok_or("eof")?;
        self.i += 1;
        Ok(v)
    }
    fn take(&mut self, n: usize) -> Res<&[u8]> {
        let s = self.b.get(self.i..self.i + n).ok_or("eof")?;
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
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn new_handle(&mut self, h: H) -> usize {
        self.handles.push(h);
        self.handles.len() - 1
    }
    fn class_desc(&mut self) -> Res<Option<Rc<Desc>>> {
        match self.u8()? {
            0x70 => Ok(None),
            0x71 => {
                let h = (self.i32()? - 0x7e0000) as usize;
                match self.handles.get(h) {
                    Some(H::Desc(d)) => Ok(Some(d.clone())),
                    _ => Err("bad class desc reference".into()),
                }
            }
            0x72 => {
                let name = self.utf()?;
                self.take(8)?; // serialVersionUID
                let slot = self.new_handle(H::Val(V::Null));
                let flags = self.u8()?;
                let n = self.u16()? as usize;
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
                let h = (self.i32()? - 0x7e0000) as usize;
                match self.handles.get(h) {
                    Some(H::Val(v)) => Ok(v.clone()),
                    _ => Ok(V::Other),
                }
            }
            0x74 | 0x7c => {
                let s = if tag == 0x74 {
                    self.utf()?
                } else {
                    let n = i64::from_be_bytes(self.take(8)?.try_into().unwrap()) as usize;
                    String::from_utf8_lossy(self.take(n)?).into_owned()
                };
                let v = V::Str(s);
                self.new_handle(H::Val(v.clone()));
                Ok(v)
            }
            0x75 => {
                let d = self.class_desc()?.ok_or("array without class")?;
                let slot = self.new_handle(H::Val(V::Null));
                let n = self.i32()?.max(0) as usize;
                let prim = d.name.as_bytes().get(1).copied().unwrap_or(b'L');
                let mut items = vec![];
                for _ in 0..n {
                    items.push(match prim {
                        b'L' | b'[' => self.content()?,
                        b'B' | b'Z' => {
                            self.take(1)?;
                            V::Other
                        }
                        b'S' | b'C' => {
                            self.take(2)?;
                            V::Other
                        }
                        b'I' | b'F' => V::Int(self.i32()?),
                        b'J' | b'D' => {
                            self.take(8)?;
                            V::Other
                        }
                        _ => return Err("bad array type".into()),
                    });
                }
                let v = V::Arr(items);
                self.handles[slot] = H::Val(v.clone());
                Ok(v)
            }
            0x73 => {
                let d = self.class_desc()?.ok_or("object without class")?;
                let slot = self.new_handle(H::Val(V::Null));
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
                                b'B' | b'Z' => {
                                    self.take(1)?;
                                    V::Other
                                }
                                b'S' | b'C' => {
                                    self.take(2)?;
                                    V::Other
                                }
                                b'I' | b'F' => V::Int(self.i32()?),
                                b'J' | b'D' => {
                                    self.take(8)?;
                                    V::Other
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
                let v = if obj.class == "java.lang.Integer" {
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
            0x7e => Err("enum not supported".into()),
            t => Err(format!("unsupported tag {t:#x}")),
        }
    }
}

/// Reads the first object of a serialization stream.
pub fn read(bytes: &[u8]) -> Result<V, String> {
    if bytes.len() < 4 || bytes[0] != 0xac || bytes[1] != 0xed {
        return Err("not a Java serialization stream".into());
    }
    let mut r = R {
        b: bytes,
        i: 4,
        handles: vec![],
        depth: 0,
    };
    r.content()
}

/// A serialized `org.bukkit.inventory.ItemStack` as SNBT (`{id:"..",count:N,components:{..}}`), the format
/// `hplug::item_from_snbt` reads. Component values are the JSON/SNBT texts Paper stored for each component type.
pub fn item_snbt(b64: &str) -> Result<String, String> {
    let bytes = base64_decode(b64)?;
    let root = read(&bytes)?;
    let V::Obj(w) = root else {
        return Err("not a wrapper".into());
    };
    let map = w
        .fields
        .iter()
        .find(|(n, _)| n == "map")
        .map(|(_, v)| v)
        .ok_or("no map")?;
    let V::Obj(m) = map else {
        return Err("no serialized map".into());
    };
    let key = |n: &str| m.fields.iter().find(|(f, _)| f == n).map(|(_, v)| v);
    let (Some(V::Arr(keys)), Some(V::Arr(values))) = (key("keys"), key("values")) else {
        return Err("map without keys".into());
    };
    let mut id = None;
    let mut count = 1;
    let mut comps: Vec<(String, String)> = vec![];
    for (k, v) in keys.iter().zip(values) {
        let V::Str(k) = k else { continue };
        match (k.as_str(), v) {
            ("id", V::Str(s)) => id = Some(s.clone()),
            ("count" | "amount", V::Int(n)) => count = *n,
            ("components", V::Obj(o)) => {
                for p in o.extra.chunks(2) {
                    if let [V::Str(a), V::Str(b)] = p {
                        comps.push((a.clone(), b.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    let id = id.ok_or("item without id")?;
    let mut out = format!("{{id:{},count:{count}", quote(&id));
    if !comps.is_empty() {
        out.push_str(",components:{");
        out.push_str(
            &comps
                .iter()
                .map(|(k, v)| format!("{}:{v}", quote(k)))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('}');
    }
    out.push('}');
    Ok(out)
}
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return Err(format!("bad base64 byte {c}")),
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    // Two real stacks from the live deaths.json (VillagerLogger 1.0): 24 paper, and a bow with Power I.
    const PAPER24: &str = "rO0ABXNyABpvcmcuYnVra2l0LnV0aWwuaW8uV3JhcHBlcvJQR+zxEm8FAgABTAADbWFwdAAPTGphdmEvdXRpbC9NYXA7eHBzcgA1Y29tLmdvb2dsZS5jb21tb24uY29sbGVjdC5JbW11dGFibGVNYXAkU2VyaWFsaXplZEZvcm0AAAAAAAAAAAIAAkwABGtleXN0ABJMamF2YS9sYW5nL09iamVjdDtMAAZ2YWx1ZXNxAH4ABHhwdXIAE1tMamF2YS5sYW5nLk9iamVjdDuQzlifEHMpbAIAAHhwAAAABXQAAj09dAALRGF0YVZlcnNpb250AAJpZHQABWNvdW50dAAOc2NoZW1hX3ZlcnNpb251cQB+AAYAAAAFdAAeb3JnLmJ1a2tpdC5pbnZlbnRvcnkuSXRlbVN0YWNrc3IAEWphdmEubGFuZy5JbnRlZ2VyEuKgpPeBhzgCAAFJAAV2YWx1ZXhyABBqYXZhLmxhbmcuTnVtYmVyhqyVHQuU4IsCAAB4cAAAErZ0AA9taW5lY3JhZnQ6cGFwZXJzcQB+AA8AAAAYc3EAfgAPAAAAAQ==";
    const BOW: &str = "rO0ABXNyABpvcmcuYnVra2l0LnV0aWwuaW8uV3JhcHBlcvJQR+zxEm8FAgABTAADbWFwdAAPTGphdmEvdXRpbC9NYXA7eHBzcgA1Y29tLmdvb2dsZS5jb21tb24uY29sbGVjdC5JbW11dGFibGVNYXAkU2VyaWFsaXplZEZvcm0AAAAAAAAAAAIAAkwABGtleXN0ABJMamF2YS9sYW5nL09iamVjdDtMAAZ2YWx1ZXNxAH4ABHhwdXIAE1tMamF2YS5sYW5nLk9iamVjdDuQzlifEHMpbAIAAHhwAAAABnQAAj09dAALRGF0YVZlcnNpb250AAJpZHQABWNvdW50dAAKY29tcG9uZW50c3QADnNjaGVtYV92ZXJzaW9udXEAfgAGAAAABnQAHm9yZy5idWtraXQuaW52ZW50b3J5Lkl0ZW1TdGFja3NyABFqYXZhLmxhbmcuSW50ZWdlchLioKT3gYc4AgABSQAFdmFsdWV4cgAQamF2YS5sYW5nLk51bWJlcoaslR0LlOCLAgAAeHAAABK2dAANbWluZWNyYWZ0OmJvd3NxAH4AEAAAAAFzcgAXamF2YS51dGlsLkxpbmtlZEhhc2hNYXA0wE5cEGzA+wIAAVoAC2FjY2Vzc09yZGVyeHIAEWphdmEudXRpbC5IYXNoTWFwBQfawcMWYNEDAAJGAApsb2FkRmFjdG9ySQAJdGhyZXNob2xkeHA/QAAAAAAADHcIAAAAEAAAAAF0ABZtaW5lY3JhZnQ6ZW5jaGFudG1lbnRzdAAVeyJtaW5lY3JhZnQ6cG93ZXIiOjF9eABxAH4AFA==";
    #[test]
    fn reads_a_plain_stack() {
        assert_eq!(
            item_snbt(PAPER24).unwrap(),
            r#"{id:"minecraft:paper",count:24}"#
        );
    }
    #[test]
    fn reads_components_of_a_bow() {
        assert_eq!(
            item_snbt(BOW).unwrap(),
            r#"{id:"minecraft:bow",count:1,components:{"minecraft:enchantments":{"minecraft:power":1}}}"#
        );
    }
    #[test]
    fn rejects_garbage() {
        assert!(item_snbt("AAAA").is_err());
        assert!(item_snbt("rO0ABXQAAmhp").is_err()); // a bare string, no wrapper
    }
}
