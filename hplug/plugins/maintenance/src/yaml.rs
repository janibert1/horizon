//! A reader for the YAML subset Maintenance's own files use (config.yml, language-xx.yml, WhitelistedPlayers.yml):
//! nested maps by indentation, `- item` lists (also at the key's own indent), quoted and plain scalars, `[]`, inline
//! `[a, b]` lists, booleans, numbers and `#` comments. Anything fancier (anchors, multi-line blocks) is not supported.
use hplug::json::{Map, Value};

struct Line {
    indent: usize,
    text: String,
}

pub fn parse(src: &str) -> Value {
    let mut lines = vec![];
    for raw in src.lines() {
        let trimmed = raw.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        lines.push(Line {
            indent: raw.len() - trimmed.len(),
            text: strip_comment(trimmed).trim_end().to_owned(),
        });
    }
    let mut i = 0;
    if lines.is_empty() {
        return Value::Object(Map::new());
    }
    block(&lines, &mut i, lines[0].indent)
}

/// Removes ` # comment` outside quotes.
fn strip_comment(s: &str) -> &str {
    let (mut q, mut prev) = (None::<char>, ' ');
    for (i, c) in s.char_indices() {
        match (q, c) {
            (None, '\'' | '"')
                if prev == ' ' || prev == ':' || prev == '-' || prev == '[' || prev == ',' =>
            {
                q = Some(c)
            }
            (Some(k), c) if c == k => q = None,
            (None, '#') if prev == ' ' => return &s[..i],
            _ => {}
        }
        prev = c;
    }
    s
}

fn block(lines: &[Line], i: &mut usize, indent: usize) -> Value {
    if lines[*i].text.starts_with("- ") || lines[*i].text == "-" {
        let mut list = vec![];
        while *i < lines.len()
            && lines[*i].indent == indent
            && (lines[*i].text.starts_with("- ") || lines[*i].text == "-")
        {
            let item = lines[*i].text[1..].trim_start().to_owned();
            *i += 1;
            list.push(scalar(&item));
        }
        return Value::Array(list);
    }
    let mut map = Map::new();
    while *i < lines.len() && lines[*i].indent == indent {
        let text = lines[*i].text.clone();
        let Some((key, rest)) = split_key(&text) else {
            *i += 1;
            continue;
        };
        *i += 1;
        let rest = rest.trim();
        if !rest.is_empty() {
            map.insert(key, scalar(rest));
        } else if *i < lines.len()
            && (lines[*i].indent > indent
                || (lines[*i].indent == indent && lines[*i].text.starts_with("- ")))
        {
            let child = lines[*i].indent;
            map.insert(key, block(lines, i, child));
        } else {
            map.insert(key, Value::Null);
        }
    }
    Value::Object(map)
}

fn split_key(text: &str) -> Option<(String, &str)> {
    if let Some(q) = text.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let end = text[1..].find(q)? + 1;
        let key = text[1..end].to_owned();
        let rest = text[end + 1..].strip_prefix(':')?;
        return Some((key, rest));
    }
    let mut at = 0;
    while let Some(p) = text[at..].find(':') {
        let p = at + p;
        if p + 1 == text.len() || text.as_bytes()[p + 1] == b' ' {
            return Some((text[..p].to_owned(), &text[p + 1..]));
        }
        at = p + 1;
    }
    None
}

fn scalar(s: &str) -> Value {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        let mut out = String::new();
        let mut it = inner.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(o) => out.push(o),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        return Value::String(out);
    }
    if let Some(inner) = s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        return Value::String(inner.replace("''", "'"));
    }
    if s.starts_with('[') && s.ends_with(']') {
        let inner = s[1..s.len() - 1].trim();
        if inner.is_empty() {
            return Value::Array(vec![]);
        }
        return Value::Array(inner.split(',').map(scalar).collect());
    }
    match s {
        "true" | "True" => return Value::Bool(true),
        "false" | "False" => return Value::Bool(false),
        "null" | "~" => return Value::Null,
        _ => {}
    }
    if let Ok(n) = s.parse::<i64>() {
        return Value::from(n);
    }
    if let Ok(f) = s.parse::<f64>()
        && s.contains('.')
    {
        return Value::from(f);
    }
    Value::String(s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_the_live_config() {
        let v = parse(include_str!("../testdata/live-config.yml"));
        assert_eq!(v["maintenance-enabled"], false);
        assert_eq!(v["language"], "en");
        assert_eq!(v["active-reason"], "");
        assert_eq!(v["config-version"], 12);
        assert_eq!(v["ping-message"]["enabled"], true);
        assert_eq!(
            v["ping-message"]["messages"]["default"][0],
            "<red>Currently under maintenance<br><gradient:#fbffc2:#0fffff>We will be back soon!"
        );
        assert_eq!(
            v["player-count-message"]["messages"]["default"],
            "<dark_red>Maintenance"
        );
        assert_eq!(
            v["commands-on-maintenance-enable"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert_eq!(v["timer-broadcast-for-seconds"][0], 1200);
        assert_eq!(
            v["timer-broadcast-for-seconds"].as_array().unwrap().len(),
            14
        );
        assert_eq!(v["webhook"]["enabled-events"][1], "starttimer_started");
        assert_eq!(v["webhook"]["username"], "Maintenance");
        assert_eq!(v["continue-endtimer-after-restart"]["end"], 0);
    }
    #[test]
    fn parses_whitelist_and_language() {
        let w = parse(include_str!("../testdata/live-whitelist.yml"));
        assert_eq!(w["02dc4746-8134-3e9c-bb10-07856054e475"], "fierythefury");
        let l = parse(include_str!("../defaults/language-en.yml"));
        assert_eq!(l["second"], "second");
        assert!(
            l["kickmessage"]
                .as_str()
                .unwrap()
                .starts_with("<red>The server is currently under maintenance!")
        );
        assert_eq!(l["motdTimer"], "%HOURS%:%MINUTES%:%SECONDS%");
    }
    #[test]
    fn comments_quotes_and_inline_lists() {
        let v =
            parse("a: 'it''s' # c\nb: \"x # y\"\nc: []\nd: [1, two]\ne:\n- p\n- q\nf:\n  g: 1.5\n");
        assert_eq!(v["a"], "it's");
        assert_eq!(v["b"], "x # y");
        assert_eq!(v["c"].as_array().unwrap().len(), 0);
        assert_eq!(v["d"][1], "two");
        assert_eq!(v["e"][1], "q");
        assert_eq!(v["f"]["g"], 1.5);
    }
}
