use crate::geometry::Pos;
#[derive(Clone, Debug)]
pub enum Mask {
    Any,
    None,
    Hand,
    Clipboard,
    Existing,
    Solid,
    Surface,
    Angle(f64, f64),
    Block(String),
    Tag(String),
    Chance(f64),
    Not(Box<Mask>),
    Or(Vec<Mask>),
    And(Vec<Mask>),
    Offset(Pos, Box<Mask>),
}
pub trait View {
    fn hand(&self) -> Option<String> {
        None
    }
    fn clipboard_block(&self, _p: Pos) -> Option<String> {
        None
    }
    fn tag_block(&self, _tag: &str, _random: f64) -> Option<String> {
        None
    }
    fn block(&self, p: Pos) -> Option<String>;
    fn in_tag(&self, _state: &str, _tag: &str) -> bool {
        false
    }
    fn solid(&self, state: &str) -> bool {
        !is_air(state)
            && !matches!(
                state.split('[').next().unwrap_or(state),
                "minecraft:water" | "minecraft:lava"
            )
    }
}
pub fn is_air(s: &str) -> bool {
    matches!(
        s,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" | ""
    )
}
/// Split only at top level; block properties, expressions and nested masks contain commas.
pub fn split(s: &str, delim: char) -> Result<Vec<&str>, String> {
    let mut depth = 0i32;
    let mut start = 0;
    let mut out = Vec::new();
    for (i, c) in s.char_indices() {
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => {
                depth -= 1;
                if depth < 0 {
                    return Err("Unbalanced brackets".into());
                }
            }
            _ => {}
        }
        if c == delim && depth == 0 {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    if depth != 0 {
        return Err("Unbalanced brackets".into());
    }
    out.push(&s[start..]);
    Ok(out)
}
pub fn state(s: &str) -> Result<String, String> {
    let s = s.trim();
    let s = if s.contains(':') {
        s.to_owned()
    } else {
        format!("minecraft:{s}")
    };
    let name = s.split('[').next().unwrap_or("");
    if name == "minecraft:"
        || name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_:/.-".contains(c))
    {
        return Err(format!("Invalid block: {s}"));
    }
    if let Some((_, p)) = s.split_once('[') {
        if !p.ends_with(']') || p[..p.len() - 1].split(',').any(|x| !x.contains('=')) {
            return Err("Invalid block properties".into());
        }
    }
    Ok(s)
}
impl Mask {
    pub fn parse(s: &str) -> Result<Self, String> {
        Self::parse_depth(s.trim(), 0)
    }
    fn parse_depth(s: &str, d: usize) -> Result<Self, String> {
        if d > 32 {
            return Err("Mask nesting limit".into());
        }
        if s.is_empty() {
            return Ok(Self::Any);
        }
        let v = split(s, ',')?;
        if v.len() > 1 {
            return Ok(Self::Or(
                v.into_iter()
                    .map(|s| Self::parse_depth(s, d + 1))
                    .collect::<Result<_, _>>()?,
            ));
        }
        let v = split(s, '&')?;
        if v.len() > 1 {
            return Ok(Self::And(
                v.into_iter()
                    .map(|s| Self::parse_depth(s, d + 1))
                    .collect::<Result<_, _>>()?,
            ));
        }
        if let Some(s) = s.strip_prefix('!') {
            return Ok(Self::Not(Box::new(Self::parse_depth(s, d + 1)?)));
        }
        if s.starts_with('(') && s.ends_with(')') {
            return Self::parse_depth(&s[1..s.len() - 1], d + 1);
        }
        if let Some(s) = s.strip_prefix('%') {
            let p: f64 = s.parse().map_err(|_| "Invalid probability")?;
            if !p.is_finite() || !(0.0..=100.0).contains(&p) {
                return Err("Probability must be 0..100".into());
            }
            return Ok(Self::Chance(p / 100.0));
        }
        if let Some(s) = s.strip_prefix('<') {
            return Ok(Self::Offset(
                [0, -1, 0],
                Box::new(Self::parse_depth(s, d + 1)?),
            ));
        }
        if let Some(s) = s.strip_prefix('>') {
            return Ok(Self::Offset(
                [0, 1, 0],
                Box::new(Self::parse_depth(s, d + 1)?),
            ));
        }
        Ok(match s {
            "*" | "#true" | "#all" => Self::Any,
            "#false" | "#none" => Self::None,
            "#air" => Self::Not(Box::new(Self::Existing)),
            "#hand" => Self::Hand,
            "#clipboard" | "#copy" => Self::Clipboard,
            "#existing" | "#ex" => Self::Existing,
            "#solid" => Self::Solid,
            "#surface" => Self::Surface,
            _ => {
                if let Some(args) = s.strip_prefix("#angle[").and_then(|s| s.strip_suffix(']')) {
                    let a: Vec<_> = if args.contains("][") {
                        args.split("][").collect()
                    } else {
                        args.split(',').collect()
                    };
                    if a.len() > 2 {
                        return Err("Angle expects minimum and maximum".into());
                    }
                    let lo: f64 = a[0].parse().map_err(|_| "Angle minimum")?;
                    let hi: f64 = a
                        .get(1)
                        .unwrap_or(&"90")
                        .parse()
                        .map_err(|_| "Angle maximum")?;
                    if !lo.is_finite() || !hi.is_finite() || lo > hi {
                        return Err("Invalid angle interval".into());
                    }
                    Self::Angle(lo, hi)
                } else if let Some(tag) = s.strip_prefix("##").or_else(|| s.strip_prefix('#')) {
                    Self::Tag(if tag.contains(':') {
                        tag.into()
                    } else {
                        format!("minecraft:{tag}")
                    })
                } else {
                    Self::Block(state(s)?)
                }
            }
        })
    }
    pub fn matches(&self, v: &impl View, p: Pos, random: f64) -> bool {
        let b = || v.block(p).unwrap_or_default();
        match self {
            Self::Any => true,
            Self::None => false,
            Self::Hand => v.hand().is_some_and(|want| block_matches(&want, &b())),
            Self::Clipboard => v
                .clipboard_block(p)
                .is_some_and(|want| block_matches(&want, &b())),
            Self::Existing => !is_air(&b()),
            Self::Solid => v.solid(&b()),
            Self::Block(want) => block_matches(want, &b()),
            Self::Tag(t) => v.in_tag(&b(), t),
            Self::Chance(n) => random < *n,
            Self::Not(m) => !m.matches(v, p, random),
            Self::Or(m) => m.iter().any(|m| m.matches(v, p, random)),
            Self::And(m) => m.iter().all(|m| m.matches(v, p, random)),
            Self::Offset(d, m) => {
                let q = std::array::from_fn(|i| p[i].saturating_add(d[i]));
                m.matches(v, q, random)
            }
            Self::Surface => {
                v.solid(&b())
                    && NEIGHBORS.iter().any(|d| {
                        v.block(std::array::from_fn(|i| p[i].saturating_add(d[i])))
                            .is_some_and(|s| !v.solid(&s))
                    })
            }
            Self::Angle(lo, hi) => {
                if !v.solid(&b()) {
                    return false;
                }
                let h = |dx: i32, dz: i32| -> f64 {
                    for dy in (-8..=8).rev() {
                        if v.block([
                            p[0].saturating_add(dx),
                            p[1].saturating_add(dy),
                            p[2].saturating_add(dz),
                        ])
                        .is_some_and(|s| v.solid(&s))
                        {
                            return f64::from(dy);
                        }
                    }
                    -8.0
                };
                let slope = (((h(1, 0) - h(-1, 0)) / 2.0).powi(2)
                    + ((h(0, 1) - h(0, -1)) / 2.0).powi(2))
                .sqrt()
                .atan()
                .to_degrees();
                slope >= *lo && slope <= *hi
            }
        }
    }
}
pub const NEIGHBORS: [Pos; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];
pub fn block_matches(want: &str, actual: &str) -> bool {
    let (wn, wp) = want.split_once('[').unwrap_or((want, ""));
    let (an, ap) = actual.split_once('[').unwrap_or((actual, ""));
    wn == an
        && (wp.is_empty()
            || wp
                .trim_end_matches(']')
                .split(',')
                .all(|p| ap.trim_end_matches(']').split(',').any(|a| a == p)))
}
#[derive(Clone, Debug)]
pub enum Pattern {
    Block(String),
    Existing,
    Tag(String),
    Hand,
    Clipboard,
    Weighted(Vec<(f64, Pattern)>),
}
impl Pattern {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("Pattern required".into());
        }
        let items = split(s, ',')?;
        if items.len() > 1 {
            let mut v = Vec::new();
            for item in items {
                let (w, p) = if let Some((n, p)) = item.split_once('%') {
                    let w: f64 = n.parse().map_err(|_| "Invalid pattern weight")?;
                    if !w.is_finite() || w <= 0.0 {
                        return Err("Pattern weight must be positive".into());
                    }
                    (w, p)
                } else {
                    (1.0, item)
                };
                v.push((w, Self::parse(p)?));
            }
            return Ok(Self::Weighted(v));
        }
        if let Some((n, p)) = s.split_once('%') {
            let w: f64 = n.parse().map_err(|_| "Invalid pattern weight")?;
            if !w.is_finite() || w <= 0.0 || p.contains('%') {
                return Err("Invalid pattern weight".into());
            }
            return Ok(Self::Weighted(vec![(w, Self::parse(p)?)]));
        }
        Ok(match s {
            "#existing" => Self::Existing,
            "#hand" => Self::Hand,
            "#clipboard" | "#copy" => Self::Clipboard,
            _ if s.starts_with('#') => Self::Tag(s.trim_start_matches('#').to_owned()),
            _ => Self::Block(state(s)?),
        })
    }
    pub fn tags(&self, out: &mut std::collections::BTreeSet<String>) {
        match self {
            Self::Tag(tag) => {
                out.insert(if tag.contains(':') {
                    tag.clone()
                } else {
                    format!("minecraft:{tag}")
                });
            }
            Self::Weighted(list) => {
                for (_, p) in list {
                    p.tags(out);
                }
            }
            _ => {}
        }
    }
    pub fn resolve(
        &self,
        view: &impl View,
        p: Pos,
        r: f64,
        hand: &str,
        clip: impl Fn() -> Option<String> + Copy,
    ) -> Option<String> {
        match self {
            Self::Existing => view.block(p),
            Self::Tag(tag) => view.tag_block(
                &if tag.contains(':') {
                    tag.clone()
                } else {
                    format!("minecraft:{tag}")
                },
                r,
            ),
            Self::Weighted(list) => {
                let total = list.iter().map(|(w, _)| w).sum::<f64>();
                let mut n = r * total;
                for (weight, pattern) in list {
                    if n < *weight {
                        return pattern.resolve(
                            view,
                            p,
                            (n / weight).clamp(0.0, 1.0 - f64::EPSILON),
                            hand,
                            clip,
                        );
                    }
                    n -= weight;
                }
                list.last()?.1.resolve(view, p, r, hand, clip)
            }
            _ => self.choose(r, hand, clip),
        }
    }
    pub fn choose(
        &self,
        r: f64,
        hand: &str,
        clip: impl Fn() -> Option<String> + Copy,
    ) -> Option<String> {
        match self {
            Self::Block(s) => Some(s.clone()),
            Self::Tag(_) | Self::Existing => None,
            Self::Hand => Some(hand.into()),
            Self::Clipboard => clip(),
            Self::Weighted(v) => {
                let total: f64 = v.iter().map(|x| x.0).sum();
                let mut x = r * total;
                for (w, p) in v {
                    if x < *w {
                        return p.choose((x / w).clamp(0.0, 1.0 - f64::EPSILON), hand, clip);
                    }
                    x -= w;
                }
                v.last()?.1.choose(r, hand, clip)
            }
        }
    }
}
/// Small deterministic expression evaluator for //generate; bounded recursion, no code execution.
/// Operators: + - * / % ^, comparisons, && ||; x y z, pi, e; sin cos tan abs sqrt floor ceil min max.
#[derive(Clone, Debug)]
pub enum Expr {
    Num(f64),
    Var(u8),
    Unary(char, Box<Expr>),
    Bin(String, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}
impl Expr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut p = Parser {
            s: s.as_bytes(),
            at: 0,
            depth: 0,
        };
        let e = p.expr(0)?;
        p.ws();
        if p.at != p.s.len() {
            return Err("Trailing expression input".into());
        }
        Ok(e)
    }
    pub fn eval(&self, p: [f64; 3]) -> f64 {
        match self {
            Self::Num(n) => *n,
            Self::Var(i) => p[*i as usize],
            Self::Unary(c, e) => {
                let n = e.eval(p);
                if *c == '-' {
                    -n
                } else if *c == '!' {
                    (n == 0.0) as u8 as f64
                } else {
                    n
                }
            }
            Self::Bin(op, a, b) => {
                let (a, b) = (a.eval(p), b.eval(p));
                match op.as_str() {
                    "+" => a + b,
                    "-" => a - b,
                    "*" => a * b,
                    "/" => a / b,
                    "%" => a % b,
                    "^" => a.powf(b),
                    "<" => (a < b) as u8 as f64,
                    ">" => (a > b) as u8 as f64,
                    "<=" => (a <= b) as u8 as f64,
                    ">=" => (a >= b) as u8 as f64,
                    "==" => (a == b) as u8 as f64,
                    "!=" => (a != b) as u8 as f64,
                    "&&" => (a != 0.0 && b != 0.0) as u8 as f64,
                    "||" => (a != 0.0 || b != 0.0) as u8 as f64,
                    _ => f64::NAN,
                }
            }
            Self::Call(f, a) => {
                let x = a[0].eval(p);
                match f.as_str() {
                    "sin" => x.sin(),
                    "cos" => x.cos(),
                    "tan" => x.tan(),
                    "abs" => x.abs(),
                    "sqrt" => x.sqrt(),
                    "floor" => x.floor(),
                    "ceil" => x.ceil(),
                    "min" => x.min(a[1].eval(p)),
                    "max" => x.max(a[1].eval(p)),
                    _ => f64::NAN,
                }
            }
        }
    }
}
struct Parser<'a> {
    s: &'a [u8],
    at: usize,
    depth: usize,
}
impl Parser<'_> {
    fn ws(&mut self) {
        while self.s.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }
    fn expr(&mut self, min: u8) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > 64 {
            return Err("Expression nesting limit".into());
        }
        self.ws();
        let c = *self.s.get(self.at).ok_or("Expected expression")?;
        let mut lhs = if [b'-', b'+', b'!'].contains(&c) {
            self.at += 1;
            Expr::Unary(c as char, Box::new(self.expr(7)?))
        } else if c == b'(' {
            self.at += 1;
            let e = self.expr(0)?;
            self.ws();
            if self.s.get(self.at) != Some(&b')') {
                return Err("Missing )".into());
            }
            self.at += 1;
            e
        } else if c.is_ascii_digit() || c == b'.' {
            let start = self.at;
            self.at += 1;
            while self
                .s
                .get(self.at)
                .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
            {
                self.at += 1;
            }
            Expr::Num(
                std::str::from_utf8(&self.s[start..self.at])
                    .unwrap()
                    .parse()
                    .map_err(|_| "Invalid number")?,
            )
        } else {
            let start = self.at;
            while self
                .s
                .get(self.at)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            {
                self.at += 1;
            }
            if start == self.at {
                return Err("Expected number or variable".into());
            }
            let name = std::str::from_utf8(&self.s[start..self.at])
                .unwrap()
                .to_owned();
            match name.as_str() {
                "x" => Expr::Var(0),
                "y" => Expr::Var(1),
                "z" => Expr::Var(2),
                "pi" => Expr::Num(std::f64::consts::PI),
                "e" => Expr::Num(std::f64::consts::E),
                _ => {
                    let count = match name.as_str() {
                        "sin" | "cos" | "tan" | "abs" | "sqrt" | "floor" | "ceil" => 1,
                        "min" | "max" => 2,
                        _ => return Err(format!("Unknown function {name}")),
                    };
                    self.ws();
                    if self.s.get(self.at) != Some(&b'(') {
                        return Err("Expected (".into());
                    }
                    self.at += 1;
                    let mut args = vec![self.expr(0)?];
                    if count == 2 {
                        self.ws();
                        if self.s.get(self.at) != Some(&b',') {
                            return Err("Expected comma".into());
                        }
                        self.at += 1;
                        args.push(self.expr(0)?);
                    }
                    self.ws();
                    if self.s.get(self.at) != Some(&b')') {
                        return Err("Expected )".into());
                    }
                    self.at += 1;
                    Expr::Call(name, args)
                }
            }
        };
        loop {
            self.ws();
            let rest = &self.s[self.at..];
            let found = [
                ("||", 1),
                ("&&", 2),
                ("==", 3),
                ("!=", 3),
                ("<=", 4),
                (">=", 4),
                ("<", 4),
                (">", 4),
                ("+", 5),
                ("-", 5),
                ("*", 6),
                ("/", 6),
                ("%", 6),
                ("^", 8),
            ]
            .into_iter()
            .find(|(s, _)| rest.starts_with(s.as_bytes()));
            let Some((op, prec)) = found else {
                break;
            };
            if prec < min {
                break;
            }
            self.at += op.len();
            let rhs = self.expr(if op == "^" { prec } else { prec + 1 })?;
            lhs = Expr::Bin(op.into(), Box::new(lhs), Box::new(rhs));
        }
        self.depth -= 1;
        Ok(lhs)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masks_patterns_and_generation() {
        struct V;
        impl View for V {
            fn block(&self, p: Pos) -> Option<String> {
                Some(
                    if p[1] < 0 {
                        "minecraft:stone"
                    } else {
                        "minecraft:air"
                    }
                    .into(),
                )
            }
            fn in_tag(&self, s: &str, t: &str) -> bool {
                s == "minecraft:stone" && t == "minecraft:stone_ore_replaceables"
            }
        }
        let m = Mask::parse("#existing&!dirt,#stone_ore_replaceables").unwrap();
        assert!(m.matches(&V, [0, -1, 0], 0.5));
        assert!(!m.matches(&V, [0, 0, 0], 0.5));
        assert!(
            Mask::parse("#surface")
                .unwrap()
                .matches(&V, [0, -1, 0], 0.2)
        );
        assert!(!Mask::parse("%50").unwrap().matches(&V, [0, 0, 0], 0.8));
        let p = Pattern::parse("25%stone,75%oak_log[axis=x]").unwrap();
        assert_eq!(p.choose(0.1, "", || None).unwrap(), "minecraft:stone");
        assert_eq!(
            p.choose(0.5, "", || None).unwrap(),
            "minecraft:oak_log[axis=x]"
        );
        assert!(Pattern::parse("0%stone,dirt").is_err());
        assert_eq!(
            Pattern::parse("50%stone")
                .unwrap()
                .choose(0.9, "", || None)
                .as_deref(),
            Some("minecraft:stone")
        );
        assert!(Pattern::parse("").is_err());
        assert!(Mask::parse("#air").unwrap().matches(&V, [0, 0, 0], 0.5));
        let e = Expr::parse("x*x+y*y+z*z <= 1 && abs(y) < 0.5").unwrap();
        assert_eq!(e.eval([0.5, 0.1, 0.5]), 1.0);
        assert_eq!(e.eval([1.0, 1.0, 1.0]), 0.0);
        assert!(Expr::parse("system(1)").is_err());
    }
}
