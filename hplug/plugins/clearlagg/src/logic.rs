//! Pure rules of ClearLag++ 1.14.4 (fernsehheft): text, time, sound names, hostile list, clear selection, /proc readers.
use hplug::json::Value;

/// `LangManager.translate`: `<#rrggbb>`, `&#rrggbb`, `#rrggbb` hex and `&` colour codes become `§` codes.
pub fn translate(text: &str) -> String {
    let mut out = String::new();
    let cs: Vec<char> = text.chars().collect();
    let mut i = 0;
    let hex = |s: &[char]| -> Option<String> {
        if s.len() >= 6 && s[..6].iter().all(|c| c.is_ascii_hexdigit()) {
            Some(format!(
                "§x{}",
                s[..6].iter().map(|c| format!("§{c}")).collect::<String>()
            ))
        } else {
            None
        }
    };
    while i < cs.len() {
        let c = cs[i];
        if c == '<' && cs.get(i + 1) == Some(&'#') {
            if let (Some(h), Some('>')) = (hex(&cs[i + 2..]), cs.get(i + 8)) {
                out.push_str(&h);
                i += 9;
                continue;
            }
        }
        if c == '<' && cs.get(i + 1) == Some(&'/') && cs.get(i + 2) == Some(&'#') {
            let mut j = i + 3;
            while j < cs.len() && cs[j] != '>' {
                j += 1;
            }
            if j < cs.len() && j - i <= 10 {
                out.push_str("§r");
                i = j + 1;
                continue;
            }
        }
        if c == '&' && cs.get(i + 1) == Some(&'#') {
            if let Some(h) = hex(&cs[i + 2..]) {
                out.push_str(&h);
                i += 8;
                continue;
            }
        }
        if c == '#' {
            if let Some(h) = hex(&cs[i + 1..]) {
                out.push_str(&h);
                i += 7;
                continue;
            }
        }
        if c == '&'
            && cs
                .get(i + 1)
                .is_some_and(|n| "0123456789abcdefABCDEFklmnorKLMNOR".contains(*n))
        {
            out.push('§');
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}
/// `formatTime`: `1h 5m 3s`.
pub fn format_time(total: i64) -> String {
    let t = total.max(0);
    let (h, m, s) = (t / 3600, t % 3600 / 60, t % 60);
    let mut o = String::new();
    if h > 0 {
        o += &format!("{h}h ");
    }
    if m > 0 {
        o += &format!("{m}m ");
    }
    o += &format!("{s}s");
    o.trim().to_owned()
}
/// `formatExtendedTime` with the `time-units.*` words: `1 minute 30 seconds`.
pub fn format_extended(total: i64, unit: &dyn Fn(&str) -> String) -> String {
    if total <= 0 {
        return format!("0 {}", unit("seconds"));
    }
    let mut t = total;
    let mut parts: Vec<String> = Vec::new();
    for (singular, plural, size) in [
        ("year", "years", 31_536_000),
        ("month", "months", 2_592_000),
        ("day", "days", 86_400),
        ("hour", "hours", 3_600),
        ("minute", "minutes", 60),
        ("second", "seconds", 1),
    ] {
        let v = t / size;
        t %= size;
        if v > 0 {
            parts.push(format!(
                "{v} {}",
                unit(if v == 1 { singular } else { plural })
            ));
        }
    }
    parts.join(" ")
}
/// Bukkit `Sound` constant -> sound event id: `BLOCK_NOTE_BLOCK_PLING` -> `minecraft:block.note_block.pling`.
pub fn sound_id(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let mut s = lower.replace('_', ".");
    for (from, to) in [
        ("note.block", "note_block"),
        ("experience.orb", "experience_orb"),
        ("item.frame", "item_frame"),
        ("armor.stand", "armor_stand"),
        ("iron.golem", "iron_golem"),
        ("end.portal", "end_portal"),
        ("ender.dragon", "ender_dragon"),
        ("level.up", "levelup"),
    ] {
        s = s.replace(from, to);
    }
    format!("minecraft:{s}")
}
/// `Material`/`EntityType` constant -> id.
pub fn type_id(name: &str) -> String {
    format!("minecraft:{}", name.trim().to_lowercase())
}
pub fn type_ids(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(type_id)
                .collect()
        })
        .unwrap_or_default()
}

/// `isHostile`: the fixed list of ClearLag.
pub fn is_hostile(kind: &str) -> bool {
    const H: [&str; 28] = [
        "zombie",
        "skeleton",
        "creeper",
        "spider",
        "enderman",
        "witch",
        "blaze",
        "ghast",
        "magma_cube",
        "slime",
        "wither_skeleton",
        "zombified_piglin",
        "husk",
        "stray",
        "drowned",
        "phantom",
        "pillager",
        "ravager",
        "vindicator",
        "evoker",
        "shulker",
        "guardian",
        "elder_guardian",
        "ender_dragon",
        "wither",
        "piglin_brute",
        "hoglin",
        "zoglin",
    ];
    H.contains(&kind.trim_start_matches("minecraft:"))
}
/// Kinds ClearLag never touches in a clear: players, fishing hooks, armor stands, item frames, copper golems; and (here only)
/// what other Horizon plugins keep alive: displays, interaction/marker entities, NPC mannequins.
pub fn clear_immune(kind: &str) -> bool {
    let k = kind.trim_start_matches("minecraft:");
    matches!(
        k,
        "player"
            | "fishing_bobber"
            | "armor_stand"
            | "item_frame"
            | "glow_item_frame"
            | "copper_golem"
            | "interaction"
            | "marker"
            | "mannequin"
    ) || k.ends_with("_display")
}
/// `shouldClearAutoItem/Entity` and `isItemExcluded`: the list is a blacklist (`use_exclude`) or a whitelist.
pub fn listed_clear(listed: bool, use_exclude: bool) -> bool {
    if use_exclude { !listed } else { listed }
}
/// `isDayForWorld`
pub fn is_day(time: i64, day_start: i64, night_start: i64) -> bool {
    let t = time.rem_euclid(24_000);
    if day_start <= night_start {
        t >= day_start && t < night_start
    } else {
        t >= day_start || t < night_start
    }
}
/// Top chunks by entity count: `(world, chunk x, chunk z, count)`, most first, ties by position.
pub fn top_chunks(entities: &[(String, [f64; 3])], n: usize) -> Vec<(String, i32, i32, usize)> {
    let mut m: std::collections::HashMap<(String, i32, i32), usize> = Default::default();
    for (w, p) in entities {
        *m.entry((
            w.clone(),
            (p[0].floor() as i32) >> 4,
            (p[2].floor() as i32) >> 4,
        ))
        .or_default() += 1;
    }
    let mut v: Vec<_> = m.into_iter().map(|((w, x, z), c)| (w, x, z, c)).collect();
    v.sort_by(|a, b| {
        b.3.cmp(&a.3)
            .then(a.0.cmp(&b.0))
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    v.truncate(n);
    v
}
/// Box test of `getNearbyEntities(r, r, r)`.
pub fn in_box(c: [f64; 3], p: [f64; 3], r: f64) -> bool {
    (0..3).all(|i| (p[i] - c[i]).abs() <= r)
}
/// `/proc/stat` first line -> (busy, total) jiffies.
pub fn parse_cpu(line: &str) -> Option<(u64, u64)> {
    let v: Vec<u64> = line
        .strip_prefix("cpu")?
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    if v.len() < 4 {
        return None;
    }
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}
/// `/proc/<x>/status` `VmRSS` in MB and `/proc/meminfo` `MemTotal` in MB.
pub fn kb_field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        l.strip_prefix(key)?
            .trim_start_matches(':')
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    })
}
/// Average of the last `n` samples, one decimal like `getAverage`.
pub fn average(history: &std::collections::VecDeque<f64>, n: usize) -> String {
    if history.is_empty() {
        return "0.0".into();
    }
    let take = n.min(history.len());
    let sum: f64 = history.iter().rev().take(take).sum();
    format!("{:.1}", sum / take as f64)
}
/// The tick rate the server keeps up: `tick_stats` is (rate, ms per tick).
pub fn tps(rate: f32, mspt: f64) -> f64 {
    let r = f64::from(rate);
    if mspt > 0.0 { r.min(1000.0 / mspt) } else { r }
}
/// `DecimalFormat("#.##")`
pub fn dec2(v: f64) -> String {
    let s = format!("{:.2}", (v * 100.0).round() / 100.0);
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colours_and_hex() {
        assert_eq!(translate("&e[ClearLag] &r"), "§e[ClearLag] §r");
        assert_eq!(translate("&#ff0000x"), "§x§f§f§0§0§0§0x");
        assert_eq!(translate("<#00ff00>a</#00ff00>"), "§x§0§0§f§f§0§0a§r");
        assert_eq!(translate("a & b"), "a & b");
    }
    #[test]
    fn times() {
        assert_eq!(format_time(3723), "1h 2m 3s");
        assert_eq!(format_time(0), "0s");
        assert_eq!(format_time(-5), "0s");
        let u = |k: &str| k.to_string();
        assert_eq!(format_extended(90, &u), "1 minute 30 seconds");
        assert_eq!(format_extended(1, &u), "1 second");
        assert_eq!(format_extended(0, &u), "0 seconds");
        assert_eq!(format_extended(86_400 + 3600 * 2, &u), "1 day 2 hours");
    }
    #[test]
    fn sounds_and_types() {
        assert_eq!(
            sound_id("BLOCK_NOTE_BLOCK_PLING"),
            "minecraft:block.note_block.pling"
        );
        assert_eq!(
            sound_id("ENTITY_PLAYER_LEVELUP"),
            "minecraft:entity.player.levelup"
        );
        assert_eq!(
            sound_id("ENTITY_EXPERIENCE_ORB_PICKUP"),
            "minecraft:entity.experience_orb.pickup"
        );
        assert_eq!(type_id("NETHERITE_INGOT"), "minecraft:netherite_ingot");
    }
    #[test]
    fn hostile_and_immune() {
        assert!(
            is_hostile("minecraft:creeper")
                && !is_hostile("minecraft:cow")
                && !is_hostile("minecraft:piglin")
        );
        assert!(
            clear_immune("minecraft:armor_stand")
                && clear_immune("minecraft:text_display")
                && !clear_immune("minecraft:zombie")
        );
    }
    #[test]
    fn list_modes() {
        assert!(listed_clear(false, true) && !listed_clear(true, true));
        assert!(listed_clear(true, false) && !listed_clear(false, false));
    }
    #[test]
    fn day_window() {
        assert!(is_day(100, 0, 13_000) && !is_day(14_000, 0, 13_000) && is_day(24_100, 0, 13_000));
        assert!(
            is_day(23_000, 12_000, 2_000)
                && is_day(1_000, 12_000, 2_000)
                && !is_day(5_000, 12_000, 2_000)
        );
    }
    #[test]
    fn chunks_rank() {
        let e: Vec<(String, [f64; 3])> = vec![
            ("a".into(), [1.0, 0.0, 1.0]),
            ("a".into(), [2.0, 0.0, 3.0]),
            ("a".into(), [-1.0, 0.0, 0.0]),
            ("b".into(), [40.0, 0.0, 40.0]),
        ];
        let t = top_chunks(&e, 2);
        assert_eq!(t[0], ("a".to_string(), 0, 0, 2));
        assert_eq!(t.len(), 2);
    }
    #[test]
    fn proc_readers_and_stats() {
        assert_eq!(
            parse_cpu("cpu  100 0 50 800 50 0 0 0 0 0"),
            Some((150, 1000))
        );
        assert_eq!(kb_field("VmRSS:\t  2048 kB\n", "VmRSS"), Some(2048));
        let h: std::collections::VecDeque<f64> = [10.0, 20.0, 30.0].into_iter().collect();
        assert_eq!(average(&h, 2), "25.0");
        assert_eq!(dec2(19.996), "20");
        assert_eq!(dec2(18.5), "18.5");
        assert!((tps(20.0, 100.0) - 10.0).abs() < 1e-9 && (tps(20.0, 30.0) - 20.0).abs() < 1e-9);
        assert!(in_box([0.0; 3], [20.0, -20.0, 0.0], 20.0));
    }
}
