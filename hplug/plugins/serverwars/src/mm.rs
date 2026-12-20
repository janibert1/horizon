//! The part of Adventure's MiniMessage the Serverwars language files use, turned into a vanilla JSON text
//! component (26.x `click_event` / `hover_event` shapes), plus `java.text.MessageFormat`'s `{n}` and quote rules.
use hplug::json::{Map, Value, json};

#[derive(Clone, Default, PartialEq, Debug)]
struct Style {
    color: Option<String>,
    bold: bool,
    italic: Option<bool>,
    underlined: bool,
    click: Option<(String, String)>,
    hover: Option<String>,
}

fn named(name: &str) -> Option<&'static str> {
    Some(match name {
        "black" => "black",
        "dark_blue" => "dark_blue",
        "dark_green" => "dark_green",
        "dark_aqua" => "dark_aqua",
        "dark_red" => "dark_red",
        "dark_purple" => "dark_purple",
        "gold" => "gold",
        "gray" | "grey" => "gray",
        "dark_gray" | "dark_grey" => "dark_gray",
        "blue" => "blue",
        "green" => "green",
        "aqua" => "aqua",
        "red" => "red",
        "light_purple" => "light_purple",
        "yellow" => "yellow",
        "white" => "white",
        _ => return None,
    })
}

/// `{0}` arguments and quotes as `MessageFormat.format` does: `''` is a quote, `'...'` is literal text (the
/// quotes drop out), `{n}` is argument n. Only called when the message has arguments, as the Java code does.
pub fn message_format(pattern: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    quoted = !quoted;
                }
            }
            '{' if !quoted => {
                let mut num = String::new();
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                    num.push(d);
                }
                match num.trim().parse::<usize>().ok().and_then(|n| args.get(n)) {
                    Some(a) => out.push_str(a),
                    None => {
                        out.push('{');
                        out.push_str(&num);
                        out.push('}');
                    }
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn split_args(inner: &str) -> Vec<String> {
    let (mut parts, mut cur, mut quote) = (Vec::new(), String::new(), None::<char>);
    for c in inner.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, ':') => parts.push(std::mem::take(&mut cur)),
            (None, c) => cur.push(c),
        }
    }
    parts.push(cur);
    parts
}

fn canonical(name: &str) -> String {
    match name {
        "b" => "bold",
        "i" | "em" => "italic",
        "u" => "underlined",
        "colour" | "c" => "color",
        "br" => "newline",
        other => other,
    }
    .to_owned()
}

fn emit(out: &mut Vec<Value>, text: &str, st: &Style) {
    if text.is_empty() {
        return;
    }
    let mut o = Map::new();
    o.insert("text".into(), json!(text));
    if let Some(c) = &st.color {
        o.insert("color".into(), json!(c));
    }
    if st.bold {
        o.insert("bold".into(), json!(true));
    }
    if let Some(i) = st.italic {
        o.insert("italic".into(), json!(i));
    }
    if st.underlined {
        o.insert("underlined".into(), json!(true));
    }
    if let Some((action, value)) = &st.click {
        let key = match action.as_str() {
            "open_url" => "url",
            "run_command" | "suggest_command" => "command",
            "copy_to_clipboard" => "value",
            _ => "value",
        };
        o.insert("click_event".into(), json!({"action": action, key: value}));
    }
    if let Some(h) = &st.hover {
        o.insert(
            "hover_event".into(),
            json!({"action": "show_text", "value": parse(h)}),
        );
    }
    out.push(Value::Object(o));
}

/// MiniMessage `src` as a JSON text component.
pub fn parse(src: &str) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let mut stack: Vec<(String, Style)> = Vec::new();
    let mut style = Style::default();
    let mut text = String::new();
    let rest: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == '<' {
            // find the closing '>' outside quotes
            let mut j = i + 1;
            let mut quote = None::<char>;
            let mut end = None;
            while j < rest.len() {
                match (quote, rest[j]) {
                    (Some(q), c) if c == q => quote = None,
                    (None, '\'' | '"') => quote = Some(rest[j]),
                    (None, '>') => {
                        end = Some(j);
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            if let Some(e) = end {
                let inner: String = rest[i + 1..e].iter().collect();
                let closing = inner.starts_with('/');
                let body = inner.trim_start_matches('/');
                let args = split_args(body);
                let name = canonical(&args[0].to_lowercase());
                let known = matches!(
                    name.as_str(),
                    "color"
                        | "bold"
                        | "italic"
                        | "underlined"
                        | "newline"
                        | "click"
                        | "hover"
                        | "shadow"
                        | "reset"
                        | "strikethrough"
                        | "obfuscated"
                ) || named(&name).is_some()
                    || (name.starts_with('#') && name.len() == 7);
                if known {
                    emit(&mut out, &text, &style);
                    text.clear();
                    if closing {
                        if let Some(p) = stack.iter().rposition(|(n, _)| *n == name) {
                            style = stack[p].1.clone();
                            stack.truncate(p);
                        }
                    } else if name == "newline" {
                        emit(&mut out, "\n", &style);
                    } else if name == "reset" {
                        stack.clear();
                        style = Style::default();
                    } else {
                        stack.push((name.clone(), style.clone()));
                        match name.as_str() {
                            "color" => {
                                if let Some(a) = args.get(1) {
                                    style.color =
                                        named(&a.to_lowercase()).map(str::to_owned).or_else(|| {
                                            (a.starts_with('#') && a.len() == 7)
                                                .then(|| a.to_lowercase())
                                        });
                                }
                            }
                            "bold" => style.bold = true,
                            "italic" => style.italic = Some(true),
                            "underlined" => style.underlined = true,
                            "click" if args.len() >= 3 => {
                                style.click = Some((args[1].clone(), args[2..].join(":")));
                            }
                            "hover" if args.len() >= 3 && args[1] == "show_text" => {
                                style.hover = Some(args[2..].join(":"));
                            }
                            n if named(n).is_some() => style.color = named(n).map(str::to_owned),
                            n if n.starts_with('#') => style.color = Some(n.to_owned()),
                            _ => {}
                        }
                    }
                    i = e + 1;
                    continue;
                }
            }
        }
        text.push(rest[i]);
        i += 1;
    }
    emit(&mut out, &text, &style);
    match out.len() {
        0 => json!({"text": ""}),
        _ => json!({"text": "", "extra": out}),
    }
}

/// The plain characters of a parsed component (for logs and tests).
pub fn plain(v: &Value) -> String {
    let mut s = v
        .get("text")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_owned();
    for e in v
        .get("extra")
        .and_then(|e| e.as_array())
        .into_iter()
        .flatten()
    {
        s.push_str(&plain(e));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_format_quotes_and_args() {
        assert_eq!(
            message_format("a {0} b '{1}' c ''d''", &["X".into(), "Y".into()]),
            "a X b {1} c 'd'"
        );
        assert_eq!(
            message_format(
                "<click:run_command:'/sw lobby join'>[{0}]</click>",
                &["here".into()]
            ),
            "<click:run_command:/sw lobby join>[here]</click>"
        );
    }

    #[test]
    fn click_hover_and_colors() {
        let v = parse(
            "Click <click:run_command:'/serverwars lobby join'><hover:show_text:'Click to join!'><color:yellow>[here]</color></hover></click> to join!",
        );
        assert_eq!(plain(&v), "Click [here] to join!");
        let extra = v["extra"].as_array().unwrap();
        assert_eq!(extra[1]["text"], "[here]");
        assert_eq!(extra[1]["color"], "yellow");
        assert_eq!(extra[1]["click_event"]["action"], "run_command");
        assert_eq!(extra[1]["click_event"]["command"], "/serverwars lobby join");
        assert_eq!(plain(&extra[1]["hover_event"]["value"]), "Click to join!");
        // the run after the closing tags carries no style
        assert!(extra[2].get("click_event").is_none() && extra[2].get("color").is_none());
    }

    #[test]
    fn prefix_shadow_and_hex() {
        let v = parse(
            "<bold><color:#FFAA00><shadow:#A35700:0.75>Serverwars</color></bold><shadow:#A35700:0.75> x<newline>y",
        );
        assert_eq!(plain(&v), "Serverwars x\ny");
        let e = v["extra"].as_array().unwrap();
        assert_eq!(e[0]["color"], "#ffaa00");
        assert_eq!(e[0]["bold"], true);
        assert!(e[1].get("color").is_none() && e[1].get("bold").is_none());
    }

    #[test]
    fn unknown_tags_stay_literal_and_url_click() {
        assert_eq!(plain(&parse("a <foo> b < c")), "a <foo> b < c");
        let v = parse(
            "<click:open_url:'https://serverwars.net/tournaments/list'><u><white>the website</white></u></click>",
        );
        let e = &v["extra"][0];
        assert_eq!(
            e["click_event"]["url"],
            "https://serverwars.net/tournaments/list"
        );
        assert_eq!(e["underlined"], true);
        assert_eq!(e["color"], "white");
    }
}
