//! The pure half of grimcompat: GrimAC's punishment groups, violation counting, message templates and
//! history, with no server in sight (unit-tested in this file). The prod values (GrimAC 2.3.74, read
//! from fedora's `config.yml`, `messages.yml` and `punishments.yml` on 19/11/2026) are the defaults.
use hplug::json::{self, Map, Value};
use std::collections::BTreeMap;

/// `messages.yml`'s prefix. `»` is the double arrow.
pub const PREFIX: &str = "&bGrim &8\u{bb}";
pub const ALERTS_FORMAT: &str =
    "%prefix% &f%player% &bfailed &f%check_name%%experimental% &f(x&c%vl%&f) &7%verbose%";

/// A line of a group's `commands:`: `"<threshold>:<interval> <command>"`. It runs when the group's
/// violations reach the threshold, then every `interval` more (0: once).
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub threshold: u32,
    pub interval: u32,
    pub command: String,
}

impl Rule {
    pub fn parse(line: &str) -> Option<Rule> {
        let (when, command) = line.trim().split_once(' ')?;
        let (threshold, interval) = when.split_once(':')?;
        Some(Rule {
            threshold: threshold.parse().ok()?,
            interval: interval.parse().ok()?,
            command: command.trim().to_owned(),
        })
    }

    /// Whether the group's `count` of violations, just risen to this value, runs the rule.
    pub fn fires(&self, count: u32) -> bool {
        count >= self.threshold
            && if self.interval == 0 {
                count == self.threshold
            } else {
                (count - self.threshold) % self.interval == 0
            }
    }
}

/// An entry of `punishments.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub remove_after_secs: u64,
    /// Check names; a check belongs when its name starts with one (case-insensitive), as `BadPackets`
    /// takes `BadPacketsA`.
    pub checks: Vec<String>,
    pub rules: Vec<Rule>,
}

impl Group {
    pub fn matches(&self, check: &str) -> bool {
        let check = check.to_lowercase();
        self.checks
            .iter()
            .any(|c| check.starts_with(&c.to_lowercase()))
    }
}

/// Bedrock players (the Floodgate prefix) get their own settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Bedrock {
    /// A name starting with this is a Bedrock player; empty: none is.
    pub prefix: String,
    /// Checks (a display name prefix or a native check name) that don't count against them.
    pub exempt: Vec<String>,
    /// Their alerts say so.
    pub tag_alerts: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub prefix: String,
    pub alerts_format: String,
    pub experimental_symbol: String,
    pub messages: BTreeMap<String, String>,
    pub groups: Vec<Group>,
    pub print_alerts_to_console: bool,
    pub print_verbose_to_console: bool,
    /// Run the groups' non-special commands (`kick %player% ...`): off, the prod config's kicks are
    /// only written to the log as suppressed.
    pub execute_punishments: bool,
    /// Native check name to the GrimAC check name shown.
    pub check_names: BTreeMap<String, String>,
    pub bedrock: Bedrock,
}

fn rules(lines: &[&str]) -> Vec<Rule> {
    lines.iter().filter_map(|l| Rule::parse(l)).collect()
}

fn group(name: &str, checks: &[&str], lines: &[&str]) -> Group {
    Group {
        name: name.to_owned(),
        remove_after_secs: 300,
        checks: checks.iter().map(|c| (*c).to_owned()).collect(),
        rules: rules(lines),
    }
}

impl Default for Config {
    fn default() -> Self {
        let messages = [
            ("alerts-enabled", "%prefix% &fAlerts enabled"),
            ("alerts-disabled", "%prefix% &fAlerts disabled"),
            ("verbose-enabled", "%prefix% &fVerbose enabled"),
            ("verbose-disabled", "%prefix% &fVerbose disabled"),
            ("brands-enabled", "%prefix% &fBrands enabled"),
            ("brands-disabled", "%prefix% &fBrands disabled"),
            ("console-specify-target", "%prefix% &cYou must specify a target as the console!"),
            ("reloading", "%prefix% &7Reloading config..."),
            ("reloaded", "%prefix% &fConfig has been reloaded."),
            ("reload-failed", "%prefix% &cFailed to reload config."),
            ("player-not-found", "%prefix% &cPlayer is exempt or offline!"),
            ("sender-not-found", "%prefix% &cYou cannot be exempt to use this command!"),
            ("spectate-return", "%prefix% &fRun /grim stopspectating to return to your previous location"),
            ("cannot-spectate-return", "%prefix% &cYou can only do this after spectating a player"),
            ("cannot-run-on-self", "%prefix% &cYou cannot run this command on yourself!"),
            ("run-as-player", "%prefix% &cThis command can only be used by players!"),
            ("no-permission", "%prefix% &cYou do not have permission to do that."),
            ("grim-history-disabled", "%prefix% &cHistory subsystem is disabled!"),
            ("grim-history-unknown-player", "%prefix% &cUnknown player: &f%player%"),
            ("grim-history-no-sessions", "%prefix% &7No session history for &f%player%&7."),
            ("grim-history-session-not-found", "%prefix% &cSession &f%ordinal%&c not found for &f%player%&c."),
            ("grim-history-header", "%prefix% &bShowing logs for &f%player% (&f%page%&b/&f%maxPages%&f)"),
            ("grim-history-session", "%prefix% &8[&b%grim_version%&8] &8[&b%server_name%&8] &8[&b%client_version%&8] &bSession &f%ordinal%&b duration &f%duration%&b with &c%violations%&b violations &8[&c%unique_checks%&8]%crashed_marker% &8(&7%timeago% ago&8)"),
            ("grim-history-crashed-marker", " &8(&ccrashed&8)"),
            ("grim-history-detail-header", "%prefix% &bShowing &f%player%&b's session &f%ordinal%&b details:"),
            ("grim-history-detail-meta1", "%prefix% &bGrim: &f%grim_version%&b, Server: &f%server_name%&b, Duration: &f%duration%&b, Date: &7%timeago% ago"),
            ("grim-history-detail-meta2", "%prefix% &bClient: &f%client_version%&b, Brand: &f%client_brand%"),
            ("grim-history-detail-violations-header", "%prefix% &bViolations: &8(%violations% total, %unique_checks% unique)"),
            ("grim-history-detail-empty", "%prefix% &7- (none)"),
            ("grim-history-detail-entry", "%prefix% &7- &f%check% &8(&b%offset%&8)&7 %verbose%"),
            ("grim-history-check-count", "&f%check_name%&7 x&c%count%"),
            ("grim-history-detail-group", "%prefix% &7- %checks_list% &8(&b%offset%&8)"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        // punishments.yml of prod, group by group. The `kick` lines are kept: they are what the
        // prod config would do, and run only when `execute-punishments` is on.
        let groups = vec![
            group(
                "Simulation",
                &["Simulation", "GroundSpoof", "Timer", "TimerLimit", "NoFall"],
                &[
                    "50:20 [alert]",
                    "50:20 [log]",
                    "150:0 kick %player% Unexpected movement detected. Please reconnect.",
                ],
            ),
            group(
                "Knockback",
                &["Knockback", "Explosion"],
                &["5:5 [alert]", "5:5 [log]"],
            ),
            group("Post", &["Post"], &["20:20 [alert]", "20:20 [log]"]),
            group(
                "BadPackets",
                &["BadPackets", "PacketOrder", "Crash"],
                &[
                    "20:20 [alert]",
                    "20:20 [log]",
                    "40:0 kick %player% Connection error. Please reconnect.",
                ],
            ),
            group(
                "Reach",
                &["Reach"],
                &[
                    "1:1 [alert]",
                    "1:1 [log]",
                    "10:0 kick %player% Connection error. Please reconnect.",
                ],
            ),
            group("Hitboxes", &["Hitboxes"], &["5:3 [alert]", "5:3 [log]"]),
            group(
                "Misc",
                &[
                    "Vehicle",
                    "Sprint",
                    "MultiActions",
                    "Place",
                    "Baritone",
                    "Break",
                    "TransactionOrder",
                    "Elytra",
                    "Chat",
                    "Exploit",
                ],
                &[
                    "10:5 [alert]",
                    "10:5 [log]",
                    "40:0 kick %player% Connection error. Please reconnect.",
                ],
            ),
            group("NoSlow", &["NoSlow"], &["10:5 [alert]", "10:5 [log]"]),
            group(
                "Combat",
                &["Interact", "Aim"],
                &["20:40 [alert]", "20:40 [log]"],
            ),
            group(
                "Autoclicker",
                &["Autoclicker"],
                &["20:40 [alert]", "20:40 [log]"],
            ),
        ];
        let check_names = [
            ("timer", "Timer"),
            ("ground", "GroundSpoof"),
            ("prediction", "Simulation"),
            ("combat", "MultiActions"),
            ("reach", "Reach"),
            ("hitbox", "Hitboxes"),
            ("aim", "AimGcd"),
            ("autoclicker", "Autoclicker"),
            ("place", "PlaceRate"),
            ("badpackets", "BadPacketsPitch"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        Config {
            prefix: PREFIX.to_owned(),
            alerts_format: ALERTS_FORMAT.to_owned(),
            experimental_symbol: "*".to_owned(),
            messages,
            groups,
            print_alerts_to_console: true,
            print_verbose_to_console: false,
            execute_punishments: false,
            check_names,
            bedrock: Bedrock {
                prefix: ".".to_owned(),
                exempt: [
                    "Timer",
                    "MultiActions",
                    "Hitboxes",
                    "Autoclicker",
                    "AimGcd",
                    "PlaceRate",
                ]
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
                tag_alerts: true,
            },
        }
    }
}

fn strings(v: &Value) -> Option<Vec<String>> {
    Some(
        v.as_array()?
            .iter()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect(),
    )
}

impl Config {
    /// The defaults with what `store` (the plugin's `config/hplug/grimcompat.json`) overrides:
    /// `prefix`, `alerts-format`, `experimental-symbol`, `messages` (an object), `punishments` (group
    /// name to `{remove-violations-after, checks, commands}`), `alerts.print-to-console`,
    /// `verbose.print-to-console`, `execute-punishments`, `check-names` and `bedrock`
    /// (`{prefix, exempt-checks, tag-alerts}`).
    pub fn from_store(store: &Map<String, Value>) -> Config {
        let mut c = Config::default();
        if let Some(s) = store.get("prefix").and_then(Value::as_str) {
            c.prefix = s.to_owned();
        }
        if let Some(s) = store.get("alerts-format").and_then(Value::as_str) {
            c.alerts_format = s.to_owned();
        }
        if let Some(s) = store.get("experimental-symbol").and_then(Value::as_str) {
            c.experimental_symbol = s.to_owned();
        }
        if let Some(m) = store.get("messages").and_then(Value::as_object) {
            for (k, v) in m {
                if let Some(v) = v.as_str() {
                    c.messages.insert(k.clone(), v.to_owned());
                }
            }
        }
        if let Some(m) = store.get("check-names").and_then(Value::as_object) {
            for (k, v) in m {
                if let Some(v) = v.as_str() {
                    c.check_names.insert(k.clone(), v.to_owned());
                }
            }
        }
        if let Some(p) = store.get("punishments").and_then(Value::as_object) {
            // A configured table replaces the defaults whole, as editing punishments.yml does.
            c.groups = p
                .iter()
                .map(|(name, g)| Group {
                    name: name.clone(),
                    remove_after_secs: g
                        .get("remove-violations-after")
                        .and_then(Value::as_u64)
                        .unwrap_or(300),
                    checks: g.get("checks").and_then(strings).unwrap_or_default(),
                    rules: g
                        .get("commands")
                        .and_then(strings)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|l| Rule::parse(l))
                        .collect(),
                })
                .collect();
        }
        if let Some(b) = store
            .get("alerts")
            .and_then(|a| a.get("print-to-console"))
            .and_then(Value::as_bool)
        {
            c.print_alerts_to_console = b;
        }
        if let Some(b) = store
            .get("verbose")
            .and_then(|a| a.get("print-to-console"))
            .and_then(Value::as_bool)
        {
            c.print_verbose_to_console = b;
        }
        if let Some(b) = store.get("execute-punishments").and_then(Value::as_bool) {
            c.execute_punishments = b;
        }
        if let Some(b) = store.get("bedrock").and_then(Value::as_object) {
            if let Some(s) = b.get("prefix").and_then(Value::as_str) {
                c.bedrock.prefix = s.to_owned();
            }
            if let Some(l) = b.get("exempt-checks").and_then(strings) {
                c.bedrock.exempt = l;
            }
            if let Some(t) = b.get("tag-alerts").and_then(Value::as_bool) {
                c.bedrock.tag_alerts = t;
            }
        }
        c
    }

    /// The GrimAC name of a native check (`prediction` is `Simulation`).
    pub fn display(&self, native: &str) -> String {
        self.check_names
            .get(native)
            .cloned()
            .unwrap_or_else(|| native.to_owned())
    }

    pub fn is_bedrock(&self, name: &str) -> bool {
        !self.bedrock.prefix.is_empty() && name.starts_with(&self.bedrock.prefix)
    }

    /// Whether a flag of `native` (shown as `display`) by `name` is forgiven for being Bedrock.
    pub fn bedrock_exempt(&self, name: &str, native: &str, display: &str) -> bool {
        self.is_bedrock(name)
            && self.bedrock.exempt.iter().any(|e| {
                e.eq_ignore_ascii_case(native)
                    || display.to_lowercase().starts_with(&e.to_lowercase())
            })
    }

    pub fn message(&self, key: &str) -> String {
        self.messages.get(key).cloned().unwrap_or_default()
    }

    /// A message with `%prefix%` and the `(key, value)` placeholders put in, colour codes `&` turned
    /// into `§`.
    pub fn render(&self, template: &str, subs: &[(&str, &str)]) -> String {
        let mut s = template.replace("%prefix%", &self.prefix);
        for (k, v) in subs {
            s = s.replace(&format!("%{k}%"), v);
        }
        color(&s)
    }

    pub fn say(&self, key: &str, subs: &[(&str, &str)]) -> String {
        self.render(&self.message(key), subs)
    }
}

/// `&` colour codes to `§` (`&&` stays one `&`).
pub fn color(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            match chars.peek() {
                Some('&') => {
                    chars.next();
                    out.push('&');
                }
                Some(n) if n.is_ascii_hexdigit() || "klmnor".contains(*n) => out.push('\u{a7}'),
                _ => out.push('&'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A line without its colour codes (`§x` and `&x`), for the console and the log file.
pub fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{a7}' || c == '&' {
            if c == '&'
                && !chars
                    .clone()
                    .next()
                    .is_some_and(|n| n.is_ascii_hexdigit() || "klmnor".contains(n))
            {
                out.push(c);
                continue;
            }
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// One flag a player's violations remember.
#[derive(Clone, Debug, PartialEq)]
pub struct Flag {
    pub check: String,
    pub at_ms: u64,
}

/// A player's recent flags, from which the checks' and groups' violation counts come.
#[derive(Clone, Debug, Default)]
pub struct Violations {
    flags: Vec<Flag>,
}

impl Violations {
    /// Record a flag of `check` at `now` and forget what no group's window holds any more.
    pub fn add(&mut self, check: &str, now: u64, groups: &[Group]) {
        let longest = groups
            .iter()
            .map(|g| g.remove_after_secs)
            .max()
            .unwrap_or(300)
            * 1000;
        self.flags
            .retain(|f| now.saturating_sub(f.at_ms) <= longest);
        self.flags.push(Flag {
            check: check.to_owned(),
            at_ms: now,
        });
    }

    /// The check's own violations in `window_secs`.
    pub fn of_check(&self, check: &str, now: u64, window_secs: u64) -> u32 {
        self.flags
            .iter()
            .filter(|f| f.check == check && now.saturating_sub(f.at_ms) <= window_secs * 1000)
            .count() as u32
    }

    /// The group's violations in its window.
    pub fn of_group(&self, group: &Group, now: u64) -> u32 {
        self.flags
            .iter()
            .filter(|f| {
                group.matches(&f.check)
                    && now.saturating_sub(f.at_ms) <= group.remove_after_secs * 1000
            })
            .count() as u32
    }
}

/// The group a check belongs to: the first that names it.
pub fn group_of<'a>(groups: &'a [Group], check: &str) -> Option<&'a Group> {
    groups.iter().find(|g| g.matches(check))
}

/// `1h 5m 3s` of a duration in milliseconds.
pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m {s}s"),
        _ => format!("{h}h {m}m {s}s"),
    }
}

/// `3 hours`, `5 minutes`, `2 days`.
pub fn time_ago(ms: u64) -> String {
    let s = ms / 1000;
    let (n, unit) = if s >= 86_400 {
        (s / 86_400, "day")
    } else if s >= 3600 {
        (s / 3600, "hour")
    } else if s >= 60 {
        (s / 60, "minute")
    } else {
        (s, "second")
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// `YYYY-MM-DD HH:MM:SS` (UTC) of epoch milliseconds.
pub fn timestamp(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// The log file's line for an alert: `[time] Name failed Check (xN) verbose`, no colours.
pub fn log_line(now: u64, player: &str, check: &str, vl: u32, verbose: &str) -> String {
    format!(
        "[{}] {player} failed {check} (x{vl}) {verbose}",
        timestamp(now)
    )
}

/// The history file's lines are one JSON object each.
pub fn history_flag(
    now: u64,
    uuid: u128,
    name: &str,
    session: u64,
    check: &str,
    vl: u32,
    verbose: &str,
) -> String {
    json::json!({"e": "flag", "t": now, "u": format!("{uuid:032x}"), "n": name, "s": session, "c": check, "vl": vl, "v": verbose}).to_string()
}

/// One login, as the history shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub id: u64,
    pub protocol: i64,
    pub started: u64,
    pub ended: Option<u64>,
    pub flags: Vec<(u64, String, u32, String)>,
}

/// The sessions of `uuid` in a history file's text, newest first.
pub fn sessions(text: &str, uuid: u128) -> Vec<SessionSummary> {
    let key = format!("{uuid:032x}");
    let mut by_id: BTreeMap<u64, SessionSummary> = BTreeMap::new();
    for line in text.lines() {
        let Ok(v) = json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("u").and_then(Value::as_str) != Some(&key) {
            continue;
        }
        let (Some(s), Some(t)) = (
            v.get("s").and_then(Value::as_u64),
            v.get("t").and_then(Value::as_u64),
        ) else {
            continue;
        };
        let entry = by_id.entry(s).or_insert(SessionSummary {
            id: s,
            protocol: 0,
            started: s,
            ended: None,
            flags: Vec::new(),
        });
        match v.get("e").and_then(Value::as_str) {
            Some("join") => entry.protocol = v.get("p").and_then(Value::as_i64).unwrap_or(0),
            Some("quit") => entry.ended = Some(t),
            Some("flag") => entry.flags.push((
                t,
                v.get("c").and_then(Value::as_str).unwrap_or("").to_owned(),
                v.get("vl").and_then(Value::as_u64).unwrap_or(0) as u32,
                v.get("v").and_then(Value::as_str).unwrap_or("").to_owned(),
            )),
            _ => {}
        }
    }
    let mut all: Vec<SessionSummary> = by_id.into_values().collect();
    all.reverse();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_fire_at_the_threshold_then_every_interval() {
        let r = Rule::parse("50:20 [alert]").unwrap();
        assert_eq!(
            (r.threshold, r.interval, r.command.as_str()),
            (50, 20, "[alert]")
        );
        let fired: Vec<u32> = (0..=100).filter(|&n| r.fires(n)).collect();
        // The prod log shows Simulation alerts at x50, x70 and x90.
        assert_eq!(fired, vec![50, 70, 90]);
        let once =
            Rule::parse("150:0 kick %player% Unexpected movement detected. Please reconnect.")
                .unwrap();
        assert_eq!(
            (0..=400).filter(|&n| once.fires(n)).collect::<Vec<_>>(),
            vec![150]
        );
        assert_eq!(
            once.command,
            "kick %player% Unexpected movement detected. Please reconnect."
        );
        assert!((0..20).all(|n| !Rule::parse("1:1 [alert]").unwrap().fires(n) || n >= 1));
        assert!(Rule::parse("bogus").is_none() && Rule::parse("x:1 y").is_none());
    }

    #[test]
    fn the_prod_punishments_are_the_default() {
        let c = Config::default();
        assert_eq!(c.groups.len(), 10);
        let sim = group_of(&c.groups, "Simulation").unwrap();
        assert_eq!(sim.name, "Simulation");
        assert_eq!(sim.remove_after_secs, 300);
        assert_eq!(
            group_of(&c.groups, "GroundSpoof").unwrap().name,
            "Simulation"
        );
        assert_eq!(
            group_of(&c.groups, "BadPacketsN").unwrap().name,
            "BadPackets"
        );
        assert_eq!(
            group_of(&c.groups, "Reach").unwrap().rules[0],
            Rule {
                threshold: 1,
                interval: 1,
                command: "[alert]".into()
            }
        );
        assert_eq!(group_of(&c.groups, "AimModulo360").unwrap().name, "Combat");
        assert_eq!(group_of(&c.groups, "MultiActionsC").unwrap().name, "Misc");
        assert!(group_of(&c.groups, "FastBreak").is_none());
        assert!(!c.execute_punishments);
    }

    #[test]
    fn alert_lines_look_like_grims() {
        let c = Config::default();
        let line = c.render(
            &c.alerts_format,
            &[
                ("player", "Steve"),
                ("check_name", "Simulation"),
                ("experimental", ""),
                ("vl", "50"),
                ("verbose", ".018745 /gl 59"),
            ],
        );
        assert_eq!(
            plain(&line),
            "Grim \u{bb} Steve failed Simulation (x50) .018745 /gl 59"
        );
        assert!(line.starts_with("\u{a7}bGrim \u{a7}8\u{bb} \u{a7}fSteve \u{a7}bfailed"));
        assert_eq!(
            c.say("alerts-enabled", &[]),
            "\u{a7}bGrim \u{a7}8\u{bb} \u{a7}fAlerts enabled"
        );
    }

    #[test]
    fn violations_count_inside_the_window_only() {
        let c = Config::default();
        let mut v = Violations::default();
        let sim = group_of(&c.groups, "Simulation").unwrap();
        for i in 0..5 {
            v.add("Simulation", i * 1000, &c.groups);
        }
        v.add("GroundSpoof", 5000, &c.groups);
        assert_eq!(v.of_check("Simulation", 6000, 300), 5);
        assert_eq!(v.of_group(sim, 6000), 6);
        // 301 seconds after the first flags, only the later ones remain.
        assert_eq!(v.of_group(sim, 304_500), 1);
        assert_eq!(v.of_check("Simulation", 400_000, 300), 0);
        v.add("Simulation", 400_000, &c.groups);
        assert_eq!(v.flags.len(), 1);
    }

    #[test]
    fn store_overrides_the_defaults() {
        let store = json::json!({
            "prefix": "&7[Grim]",
            "messages": {"alerts-enabled": "%prefix% on"},
            "punishments": {"Only": {"remove-violations-after": 60, "checks": ["Reach"], "commands": ["2:2 [alert]", "bad"]}},
            "alerts": {"print-to-console": false},
            "execute-punishments": true,
            "bedrock": {"prefix": "*", "exempt-checks": ["Reach"], "tag-alerts": false},
            "check-names": {"aim": "AimModulo360"}
        });
        let c = Config::from_store(store.as_object().unwrap());
        assert_eq!(c.say("alerts-enabled", &[]), "\u{a7}7[Grim] on");
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.groups[0].remove_after_secs, 60);
        assert_eq!(c.groups[0].rules.len(), 1);
        assert!(!c.print_alerts_to_console && c.execute_punishments);
        assert!(c.is_bedrock("*Steve") && !c.is_bedrock(".Steve"));
        assert_eq!(c.display("aim"), "AimModulo360");
        // What isn't overridden keeps the prod value.
        assert_eq!(c.alerts_format, ALERTS_FORMAT);
    }

    #[test]
    fn bedrock_players_are_forgiven_the_listed_checks() {
        let c = Config::default();
        assert!(c.bedrock_exempt(".Steve", "autoclicker", "Autoclicker"));
        assert!(c.bedrock_exempt(".Steve", "combat", "MultiActions"));
        assert!(!c.bedrock_exempt(".Steve", "prediction", "Simulation"));
        assert!(!c.bedrock_exempt("Steve", "autoclicker", "Autoclicker"));
    }

    #[test]
    fn colour_codes_and_dates() {
        assert_eq!(color("&aHi &&x &zz"), "\u{a7}aHi &x &zz");
        assert_eq!(
            plain("\u{a7}bGrim \u{a7}8\u{bb} &fok & done"),
            "Grim \u{bb} ok & done"
        );
        // 2026-11-19 14:33:33 UTC.
        assert_eq!(timestamp(1_795_098_813_000), "2026-11-19 14:33:33");
        assert_eq!(timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(duration(3_723_000), "1h 2m 3s");
        assert_eq!(duration(59_000), "59s");
        assert_eq!(time_ago(7_300_000), "2 hours");
        assert_eq!(time_ago(1000), "1 second");
        assert_eq!(
            log_line(0, "Steve", "Reach", 3, "x"),
            "[1970-01-01 00:00:00] Steve failed Reach (x3) x"
        );
    }

    #[test]
    fn history_groups_flags_into_sessions_newest_first() {
        let uuid = 0x0123_4567_89ab_cdef_0123_4567_89ab_cdef_u128;
        let other = 7_u128;
        let text = [
            json::json!({"e":"join","t":1000,"u":format!("{uuid:032x}"),"n":"Steve","s":1000,"p":777}).to_string(),
            history_flag(1500, uuid, "Steve", 1000, "Simulation", 1, "a"),
            history_flag(1600, other, "Alex", 1000, "Reach", 1, "no"),
            history_flag(1700, uuid, "Steve", 1000, "Reach", 1, "b"),
            json::json!({"e":"quit","t":2000,"u":format!("{uuid:032x}"),"n":"Steve","s":1000}).to_string(),
            json::json!({"e":"join","t":9000,"u":format!("{uuid:032x}"),"n":"Steve","s":9000,"p":777}).to_string(),
            "not json".to_owned(),
        ]
        .join("\n");
        let s = sessions(&text, uuid);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].id, s[0].flags.len(), s[0].ended), (9000, 0, None));
        assert_eq!(
            (s[1].id, s[1].flags.len(), s[1].ended, s[1].protocol),
            (1000, 2, Some(2000), 777)
        );
        assert_eq!(s[1].flags[1].1, "Reach");
    }
}
