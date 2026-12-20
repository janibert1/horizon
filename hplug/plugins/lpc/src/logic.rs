//! Pure rules of LPC 3.7.2 (PM2): colour and hex handling of chat messages and the `{placeholder}` format.
use hplug::json::Value;

/// `translateHexColorCodes`: `&#rrggbb` and `&x&r&r&g&g&b&b` become `§x§r§r§g§g§b§b`.
pub fn translate_hex(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '&'
            && cs.get(i + 1) == Some(&'#')
            && cs.len() >= i + 8
            && cs[i + 2..i + 8].iter().all(|c| c.is_ascii_hexdigit())
        {
            out.push_str("§x");
            for c in &cs[i + 2..i + 8] {
                out.push('§');
                out.push(*c);
            }
            i += 8;
            continue;
        }
        if cs[i] == '&'
            && cs.get(i + 1) == Some(&'x')
            && cs.len() >= i + 14
            && (0..6).all(|k| cs[i + 2 + 2 * k] == '&' && cs[i + 3 + 2 * k].is_ascii_hexdigit())
        {
            out.push_str("§x");
            for k in 0..6 {
                out.push('§');
                out.push(cs[i + 3 + 2 * k]);
            }
            i += 14;
            continue;
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}
/// `ChatColor.translateAlternateColorCodes('&', s)`
pub fn colorize(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for (i, c) in cs.iter().enumerate() {
        if *c == '&'
            && cs
                .get(i + 1)
                .is_some_and(|n| "0123456789AaBbCcDdEeFfKkLlMmNnOoRrXx".contains(*n))
        {
            out.push('§');
        } else {
            out.push(*c);
        }
    }
    out
}
/// `stripColorCodes`: `&0-9a-fk-or` removed.
pub fn strip_colors(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '&'
            && cs
                .get(i + 1)
                .is_some_and(|n| "0123456789abcdefklmnorABCDEFKLMNOR".contains(*n))
        {
            i += 2;
        } else {
            out.push(cs[i]);
            i += 1;
        }
    }
    out
}
/// `stripHexCodes`: `&#rrggbb` and `&x&r&r&g&g&b&b` removed.
pub fn strip_hex(s: &str) -> String {
    let t = translate_hex(s);
    // translate_hex turned them into §x§.. runs: drop those
    let cs: Vec<char> = t.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '§' && cs.get(i + 1) == Some(&'x') && cs.len() >= i + 14 {
            i += 14;
        } else {
            out.push(cs[i]);
            i += 1;
        }
    }
    out
}
/// `processMessage`
pub fn process_message(message: &str, color: bool, rgb: bool) -> String {
    match (color, rgb) {
        (true, true) => colorize(&translate_hex(message)),
        (true, false) => colorize(&strip_hex(message)),
        (false, true) => strip_colors(&translate_hex(message)),
        (false, false) => strip_colors(&strip_hex(message)),
    }
}
/// The player's data for `buildFormat`.
#[derive(Default, Clone)]
pub struct Who {
    pub prefix: String,
    pub suffix: String,
    pub prefixes: Vec<String>,
    pub suffixes: Vec<String>,
    pub world: String,
    pub name: String,
    pub displayname: String,
    pub username_color: String,
    pub message_color: String,
}
/// `buildFormat` without PlaceholderAPI: `{prefix} {suffix} {prefixes} {suffixes} {world} {name} {displayname}
/// {username-color} {message-color}` replaced, hex translated, then `&` colorized. `{message}` stays.
pub fn build_format(format: &str, w: &Who) -> String {
    let f = format
        .replace("{prefix}", &w.prefix)
        .replace("{suffix}", &w.suffix)
        .replace("{prefixes}", &w.prefixes.concat())
        .replace("{suffixes}", &w.suffixes.concat())
        .replace("{world}", &w.world)
        .replace("{name}", &w.name)
        .replace("{displayname}", &w.displayname)
        .replace("{username-color}", &w.username_color)
        .replace("{message-color}", &w.message_color);
    colorize(&translate_hex(&f))
}
/// The format: `group-formats.<group>` if set, else `chat-format`, else the built-in fallback.
pub fn pick_format(cfg: &Value, group: &str) -> String {
    cfg.get("group-formats")
        .and_then(|g| g.get(group))
        .and_then(|v| v.as_str())
        .or_else(|| cfg.get("chat-format").and_then(|v| v.as_str()))
        .unwrap_or("{prefix}{name}&r: {message}")
        .to_owned()
}
/// The configured format rendered for a player (`{message}` left in).
pub fn pick_format_render(cfg: &Value, group: &str, w: &Who) -> String {
    build_format(&pick_format(cfg, group), w)
}
/// `§x§r§r§g§g§b§b` and `§c` codes of `s` as `(text, 0xRRGGBB colour or None)` runs.
pub fn runs(s: &str) -> Vec<(String, Option<u32>)> {
    const COLORS: [u32; 16] = [
        0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xFFAA00, 0xAAAAAA, 0x555555,
        0x5555FF, 0x55FF55, 0x55FFFF, 0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF,
    ];
    let cs: Vec<char> = s.chars().collect();
    let mut out: Vec<(String, Option<u32>)> = Vec::new();
    let (mut run, mut color) = (String::new(), None);
    let mut i = 0;
    let flush = |out: &mut Vec<(String, Option<u32>)>, run: &mut String, color: Option<u32>| {
        if !run.is_empty() {
            out.push((std::mem::take(run), color));
        }
    };
    while i < cs.len() {
        if cs[i] == '§' && i + 1 < cs.len() {
            let code = cs[i + 1].to_ascii_lowercase();
            if code == 'x' && cs.len() >= i + 14 && (0..6).all(|k| cs[i + 2 + 2 * k] == '§') {
                let hex: String = (0..6).map(|k| cs[i + 3 + 2 * k]).collect();
                if let Ok(v) = u32::from_str_radix(&hex, 16) {
                    flush(&mut out, &mut run, color);
                    color = Some(v);
                    i += 14;
                    continue;
                }
            }
            flush(&mut out, &mut run, color);
            if let Some(d) = code.to_digit(16) {
                color = Some(COLORS[d as usize]);
            } else if code == 'r' {
                color = None;
            }
            i += 2;
        } else {
            run.push(cs[i]);
            i += 1;
        }
    }
    flush(&mut out, &mut run, color);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hplug::json::json;
    #[test]
    fn hex_forms() {
        assert_eq!(translate_hex("a&#FF0000b"), "a§x§F§F§0§0§0§0b");
        assert_eq!(translate_hex("&x&1&2&3&4&5&6"), "§x§1§2§3§4§5§6");
        assert_eq!(translate_hex("&#12345"), "&#12345");
        assert_eq!(strip_hex("a&#ff0000b&x&1&2&3&4&5&6c"), "abc");
    }
    #[test]
    fn colour_codes_and_perm_matrix() {
        assert_eq!(colorize("&aHi &lthere &z"), "§aHi §lthere &z");
        assert_eq!(strip_colors("&aHi &#fff &kx"), "Hi &#fff x");
        assert_eq!(
            process_message("&aA &#00ff00B", true, true),
            "§aA §x§0§0§f§f§0§0B"
        );
        assert_eq!(process_message("&aA &#00ff00B", true, false), "§aA B");
        assert_eq!(
            process_message("&aA &#00ff00B", false, true),
            "A §x§0§0§f§f§0§0B"
        );
        assert_eq!(process_message("&aA &#00ff00B", false, false), "A B");
    }
    #[test]
    fn format_placeholders_and_picking() {
        let w = Who {
            prefix: "&6[Owner] ".into(),
            name: "Jan".into(),
            world: "world".into(),
            ..Default::default()
        };
        assert_eq!(
            build_format("{prefix}{name}&r: {message}", &w),
            "§6[Owner] Jan§r: {message}"
        );
        assert_eq!(build_format("[{world}] {name}", &w), "[world] Jan");
        let cfg =
            json!({"chat-format": "{name}: {message}", "group-formats": {"admin": "A {name}"}});
        assert_eq!(pick_format(&cfg, "admin"), "A {name}");
        assert_eq!(pick_format(&cfg, "default"), "{name}: {message}");
        assert_eq!(pick_format(&json!({}), "x"), "{prefix}{name}&r: {message}");
    }
    #[test]
    fn runs_split_on_colours() {
        assert_eq!(
            runs("a§cb§rc"),
            vec![
                ("a".to_string(), None),
                ("b".to_string(), Some(0xFF5555)),
                ("c".to_string(), None)
            ]
        );
        assert_eq!(
            runs("§x§1§2§3§4§5§6z"),
            vec![("z".to_string(), Some(0x123456))]
        );
    }
}
