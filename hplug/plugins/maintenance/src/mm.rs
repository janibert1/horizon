//! MiniMessage (Adventure) to legacy `§` text, the part Maintenance's messages use: named and hex colours (hex goes to
//! the nearest of the 16 legacy colours: legacy text cannot carry more), `<gradient:a:b>` (per character, nearest
//! legacy colour), `<b> <i> <u> <st> <obf> <reset>`, `<br>`/`<newline>`; click/hover/other tags are dropped.
const NAMES: [(&str, usize); 18] = [
    ("black", 0),
    ("dark_blue", 1),
    ("dark_green", 2),
    ("dark_aqua", 3),
    ("dark_red", 4),
    ("dark_purple", 5),
    ("gold", 6),
    ("gray", 7),
    ("grey", 7),
    ("dark_gray", 8),
    ("dark_grey", 8),
    ("blue", 9),
    ("green", 10),
    ("aqua", 11),
    ("red", 12),
    ("light_purple", 13),
    ("yellow", 14),
    ("white", 15),
];
const RGB: [u32; 16] = [
    0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xFFAA00, 0xAAAAAA, 0x555555,
    0x5555FF, 0x55FF55, 0x55FFFF, 0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF,
];
fn code(i: usize) -> char {
    std::char::from_digit(i as u32, 16).unwrap()
}
fn nearest(rgb: u32) -> usize {
    let (r, g, b) = (
        (rgb >> 16) as i32,
        ((rgb >> 8) & 255) as i32,
        (rgb & 255) as i32,
    );
    (0..16)
        .min_by_key(|&i| {
            let c = RGB[i];
            let (cr, cg, cb) = ((c >> 16) as i32, ((c >> 8) & 255) as i32, (c & 255) as i32);
            (r - cr).pow(2) + (g - cg).pow(2) + (b - cb).pow(2)
        })
        .unwrap()
}
fn color_of(name: &str) -> Option<usize> {
    let name = name.trim();
    if let Some(hex) = name.strip_prefix('#')
        && hex.len() == 6
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        return Some(nearest(v));
    }
    NAMES
        .iter()
        .find(|(n, _)| *n == name.to_lowercase())
        .map(|(_, i)| *i)
}
fn hex_of(name: &str) -> Option<u32> {
    if let Some(hex) = name.trim().strip_prefix('#') {
        return u32::from_str_radix(hex, 16).ok();
    }
    color_of(name).map(|i| RGB[i])
}
fn lerp(a: u32, b: u32, t: f64) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f64, ((b >> s) & 255) as f64);
        ((x + (y - x) * t).round() as u32) & 255
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// `formats`: also write `§l §o §n §m §k` (a Minecraft client shows them; hplug's chat text ignores them).
pub fn to_legacy(src: &str, formats: bool) -> String {
    let mut out = String::new();
    let mut stack: Vec<(String, Option<usize>)> = vec![]; // open tag name, the colour it set
    let bytes: Vec<char> = src.chars().collect();
    let mut i = 0;
    let current = |stack: &Vec<(String, Option<usize>)>| stack.iter().rev().find_map(|(_, c)| *c);
    while i < bytes.len() {
        let c = bytes[i];
        if c != '<' {
            out.push(c);
            i += 1;
            continue;
        }
        let Some(end) = bytes[i..].iter().position(|&x| x == '>') else {
            out.push(c);
            i += 1;
            continue;
        };
        let tag: String = bytes[i + 1..i + end].iter().collect();
        let after = i + end + 1;
        i = after;
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.split(':').next().unwrap_or("").to_lowercase();
            if let Some(p) = stack
                .iter()
                .rposition(|(n, _)| *n == name || (name == "color" && n == "color"))
            {
                let had = stack[p].1.is_some()
                    || matches!(
                        stack[p].0.as_str(),
                        "b" | "bold"
                            | "i"
                            | "italic"
                            | "u"
                            | "underlined"
                            | "st"
                            | "strikethrough"
                            | "obf"
                            | "obfuscated"
                    );
                stack.truncate(p);
                if had {
                    out.push_str("§r");
                    if let Some(c) = current(&stack) {
                        out.push('§');
                        out.push(code(c));
                    }
                }
            }
            continue;
        }
        let mut parts = tag.split(':');
        let name = parts.next().unwrap_or("").to_lowercase();
        let args: Vec<&str> = parts.collect();
        match name.as_str() {
            "br" | "newline" => out.push('\n'),
            "reset" => {
                stack.clear();
                out.push_str("§r");
            }
            "b" | "bold" | "i" | "italic" | "u" | "underlined" | "st" | "strikethrough" | "obf"
            | "obfuscated" => {
                if formats {
                    out.push_str(match name.as_str() {
                        "b" | "bold" => "§l",
                        "i" | "italic" => "§o",
                        "u" | "underlined" => "§n",
                        "st" | "strikethrough" => "§m",
                        _ => "§k",
                    });
                }
                stack.push((name, None));
            }
            "color" | "c" | "colour" => {
                let c = args.first().and_then(|a| color_of(a));
                if let Some(c) = c {
                    out.push('§');
                    out.push(code(c));
                }
                stack.push(("color".into(), c));
            }
            "gradient" => {
                // find the matching close, colour each visible character between the stops
                let stops: Vec<u32> = args.iter().filter_map(|a| hex_of(a)).collect();
                let close: Vec<char> = "</gradient>".chars().collect();
                let rel = (after..bytes.len()).find(|&k| bytes[k..].starts_with(&close[..]));
                let stop_at = rel.unwrap_or(bytes.len());
                let inner: String = bytes[after..stop_at].iter().collect();
                let visible: String = to_legacy(&inner, formats);
                let plain: Vec<char> = {
                    // characters that will be coloured: not part of a "§x" pair and not a newline
                    let mut v = vec![];
                    let mut it = visible.chars();
                    while let Some(ch) = it.next() {
                        if ch == '§' {
                            it.next();
                        } else {
                            v.push(ch);
                        }
                    }
                    v
                };
                let n = plain
                    .iter()
                    .filter(|c| **c != '\n' && **c != ' ')
                    .count()
                    .max(1);
                let (mut k, mut it) = (0usize, visible.chars().peekable());
                while let Some(ch) = it.next() {
                    if ch == '§' {
                        // a colour inside the gradient is overridden by it; formats stay
                        let next = it.next().unwrap_or('r');
                        if !next.is_ascii_hexdigit()
                            || next == 'r'
                            || next == 'l'
                            || next == 'o'
                            || next == 'n'
                            || next == 'm'
                            || next == 'k'
                        {
                            out.push('§');
                            out.push(next);
                        }
                        continue;
                    }
                    if ch != '\n' && ch != ' ' && !stops.is_empty() {
                        let t = if n > 1 {
                            k as f64 / (n - 1) as f64
                        } else {
                            0.0
                        };
                        let seg = (stops.len() - 1).max(1) as f64;
                        let pos = (t * seg).min(seg);
                        let s0 = (pos.floor() as usize).min(stops.len() - 1);
                        let s1 = (s0 + 1).min(stops.len() - 1);
                        let rgb = lerp(stops[s0], stops[s1], pos - pos.floor());
                        out.push('§');
                        out.push(code(nearest(rgb)));
                        k += 1;
                    }
                    out.push(ch);
                }
                i = rel.map(|r| r + close.len()).unwrap_or(bytes.len());
                if rel.is_some() {
                    out.push_str("§r");
                    if let Some(c) = current(&stack) {
                        out.push('§');
                        out.push(code(c));
                    }
                }
            }
            n if color_of(n).is_some() || (n.starts_with('#') && color_of(n).is_some()) => {
                let c = color_of(n);
                out.push('§');
                out.push(code(c.unwrap()));
                stack.push((n.to_owned(), c));
            }
            "click" | "hover" | "insertion" | "font" | "key" | "lang" | "score" | "selector"
            | "nbt" | "transition" | "rainbow" | "shadow" => {
                stack.push((name, None));
            }
            _ => out.push_str(&format!("<{tag}>")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_colours_and_breaks() {
        assert_eq!(
            to_legacy("<red>Hello<br><gray>there", false),
            "§cHello\n§7there"
        );
        assert_eq!(
            to_legacy("<dark_gray>[<yellow>Maintenance<dark_gray>] ", false),
            "§8[§eMaintenance§8] "
        );
    }
    #[test]
    fn closing_restores_the_outer_colour() {
        assert_eq!(to_legacy("<red>a<gold>b</gold>c", false), "§ca§6b§r§cc");
    }
    #[test]
    fn hex_goes_to_the_nearest_legacy_colour() {
        assert_eq!(to_legacy("<color:#aa55ee>x", false), "§9x"); // nearest of the 16 (blue 5555FF)
        assert_eq!(to_legacy("<#ff0000>x", false), "§4x"); // dark red AA0000 is nearer than red FF5555
    }
    #[test]
    fn gradient_colours_each_character_and_closes() {
        let g = to_legacy("<gradient:#ff0000:#0000ff>abc</gradient>!", false);
        assert!(g.starts_with("§4a"), "{g}");
        assert!(g.contains("c") && g.ends_with("§r!"), "{g}");
        assert_eq!(g.matches('§').count(), 4);
    }
    #[test]
    fn formats_only_when_asked_and_unknown_tags_stay() {
        assert_eq!(to_legacy("<b>x</b>", true), "§lx§r");
        assert_eq!(to_legacy("<b>x</b>", false), "x§r");
        assert_eq!(to_legacy("1 < 2 and <weird>", false), "1 < 2 and <weird>");
        assert_eq!(
            to_legacy("<click:open_url:https://x.y>c</click>", false),
            "c"
        );
    }
}
