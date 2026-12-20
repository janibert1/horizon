//! Port of Maintenance 5.1.1 (eu.kennytv.maintenance, kennytv; the live server runs the Paper jar 5.1.0): a global
//! maintenance mode. Commands `/maintenance` (alias `/mt`): help, reload, on|off [mode], status, starttimer|start,
//! endtimer|end, scheduletimer|schedule, aborttimer|abort, whitelist, add, remove, setmotd, removemotd, motd,
//! setreason, update|forceupdate, dump, debug. Permissions `maintenance.command` plus one per subcommand, `.admin`
//! for all, `.bypass`, `.joinnotification` (ops pass; others through hplug's permissions.json).
//!
//! * While on: logins are refused with the `kickmessage` unless the player is whitelisted (UUID) or has
//!   `maintenance.bypass`/admin; online players are kicked when it turns on (`kick-online-players`); the server list
//!   shows the ping message (random among the mode's list, timer variant while an endtimer runs, `%TIMER% %REASON%
//!   %MODE% %ONLINE% %MAX%`), the player-count text and hover lines (`Host::set_motd`/`set_ping_extras`, engine patches);
//!   `commands-on-maintenance-enable/disable` run on the console; webhook posts (curl) for the enabled events.
//! * Timers: start/end/schedule with the broadcasts at `timer-broadcast-for-seconds`; `continue-endtimer-after-restart`.
//! * Data: `config/hplug/maintenance.json` holds `config` (config.yml's tree), `whitelist` (uuid -> name) and
//!   `language` (overrides of language-en.yml's keys); the first start imports `plugins/Maintenance/config.yml`,
//!   `WhitelistedPlayers.yml` and `language-<language>.yml` when they exist.
//! Not portable: the maintenance server icon (Horizon has one favicon per server) and the Velocity/ServerListPlus
//! hooks. See docs/lanes/maintenance.md.
mod mm;
mod yaml;

use hplug::json::{self, Map, Value, json as j};
use hplug::{Args, CmdResult, Ctx, Plugin, now_ms};
use std::sync::Mutex;

const DEFAULT_CONFIG: &str = include_str!("../defaults/config.yml");
const DEFAULT_LANG: &str = include_str!("../defaults/language-en.yml");
const MAX_TASK_SECONDS: i64 = 28 * 24 * 3600;

// ---------------- pure helpers ----------------
/// `MaintenanceCommand.toIsoDuration` + `Duration.parse`, seconds; plain digits are minutes. None when invalid.
pub fn parse_duration(time: &str) -> Option<i64> {
    if !time.is_empty() && time.bytes().all(|b| b.is_ascii_digit()) {
        return time.parse::<i64>().ok().and_then(|m| m.checked_mul(60));
    }
    let up = time.to_uppercase();
    let iso = match up.find('D') {
        None => format!("PT{up}"),
        Some(d) => {
            let (days, rest) = (&up[..=d], &up[d + 1..]);
            if rest.is_empty() {
                format!("P{days}")
            } else {
                format!("P{days}T{rest}")
            }
        }
    };
    iso_duration(&iso)
}
fn iso_duration(s: &str) -> Option<i64> {
    let s = s.strip_prefix('P')?;
    let (date, time) = match s.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let mut total = 0i64;
    let mut any = false;
    if !date.is_empty() {
        total += date
            .strip_suffix('D')?
            .parse::<i64>()
            .ok()?
            .checked_mul(86400)?;
        any = true;
    }
    if let Some(t) = time {
        if t.is_empty() {
            return None;
        }
        let mut rest = t;
        for (unit, mul) in [('H', 3600i64), ('M', 60)] {
            if let Some(p) = rest.find(unit) {
                let n: i64 = rest[..p].parse().ok()?;
                total = total.checked_add(n.checked_mul(mul)?)?;
                rest = &rest[p + 1..];
                any = true;
            }
        }
        if let Some(sec) = rest.strip_suffix('S') {
            let whole = sec.split(['.', ',']).next()?;
            total = total.checked_add(whole.parse::<i64>().ok()?)?;
            any = true;
        } else if !rest.is_empty() {
            return None;
        }
    }
    any.then_some(total)
}
/// `getFormattedTime`: "1 hour 5 minutes 30 seconds" with the language's unit words.
pub fn format_time(secs: i64, word: &dyn Fn(&str) -> String) -> String {
    let pre_hours = secs / 60; // the jar's name for the total minutes
    let (hours, minutes, seconds) = (pre_hours / 60, pre_hours % 60, secs % 60);
    let mut out = String::new();
    for (unit, n) in [("hour", hours), ("minute", minutes), ("second", seconds)] {
        if n == 0 {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        let key = if n == 1 {
            unit.to_owned()
        } else {
            format!("{unit}s")
        };
        out.push_str(&format!("{n} {}", word(&key)));
    }
    out
}
/// `SetMotdCommand`: new text of ping message `index` (1-based; `len + 1` appends) after setting `line` (1|2) to `message`.
pub fn motd_with_line(list: &[String], index: usize, line: u8, message: &str) -> String {
    let old = if index > list.len() {
        ""
    } else {
        list[index - 1].as_str()
    };
    if line == 1 {
        match old.split_once("<br>") {
            Some((_, rest)) => format!("{message}<br>{rest}"),
            None => message.to_owned(),
        }
    } else {
        match old.split_once("<br>") {
            Some((first, _)) => format!("{first}<br>{message}"),
            None => format!("{old}<br>{message}"),
        }
    }
}
pub fn is_numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn normalize_mode(m: Option<&str>) -> Option<String> {
    match m {
        None => None,
        Some(m) if m.trim().is_empty() || m.eq_ignore_ascii_case("default") => None,
        Some(m) => Some(m.to_lowercase()),
    }
}
/// `DisplayedMessages.getMessages(mode)`: the mode's list, else the default list; a single-mode table is always default.
pub fn mode_messages(section: &Value, mode: Option<&str>) -> Vec<String> {
    let list = |v: &Value| -> Vec<String> {
        match v {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect(),
            _ => vec![],
        }
    };
    let Some(obj) = section.as_object() else {
        return vec![];
    };
    let default = obj.get("default").map(list).unwrap_or_default();
    match mode {
        Some(m) if obj.len() > 1 => obj.get(m).map(list).unwrap_or(default),
        _ => default,
    }
}

// ---------------- state ----------------
#[derive(Clone)]
struct Timer {
    seconds: i64,
    enable: bool,
    mode: Option<String>,
    /// scheduletimer: how long maintenance lasts once it started
    duration: Option<i64>,
}
#[derive(Default)]
struct St {
    timer: Option<Timer>,
    orig_motd: Option<String>,
    applied: Option<(String, Option<String>, Vec<String>)>,
    started: bool,
    debug: bool,
}
static ST: Mutex<Option<St>> = Mutex::new(None);
fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    f(ST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(St::default))
}

// ---------------- config / language ----------------
fn ensure_imported(ctx: &mut Ctx) {
    if ctx.get("imported").is_some() {
        return;
    }
    let base = ctx
        .server_dir()
        .map(|d| d.join("plugins").join("Maintenance"));
    let read = |name: &str| {
        base.as_ref()
            .and_then(|b| std::fs::read_to_string(b.join(name)).ok())
    };
    let (config, from_live) = match read("config.yml") {
        Some(t) => (yaml::parse(&t), true),
        None => (yaml::parse(DEFAULT_CONFIG), false),
    };
    let lang_code = config["language"].as_str().unwrap_or("en").to_owned();
    let language = read(&format!("language-{lang_code}.yml"))
        .map(|t| yaml::parse(&t))
        .unwrap_or(Value::Object(Map::new()));
    let whitelist = read("WhitelistedPlayers.yml")
        .map(|t| yaml::parse(&t))
        .unwrap_or(Value::Object(Map::new()));
    let _ = ctx.set("config", config);
    let _ = ctx.set("language", language);
    let _ = ctx.set("whitelist", whitelist);
    let _ = ctx.set(
        "imported",
        j!(if from_live {
            "plugins/Maintenance"
        } else {
            "defaults"
        }),
    );
    ctx.log(format!(
        "first start: configuration {} (language {lang_code})",
        if from_live {
            "imported from plugins/Maintenance"
        } else {
            "created from the defaults"
        }
    ));
}
fn config(ctx: &Ctx) -> Value {
    ctx.get("config")
        .unwrap_or_else(|| yaml::parse(DEFAULT_CONFIG))
}
fn set_config(ctx: &mut Ctx, c: Value) {
    let _ = ctx.set("config", c);
}
fn cfg_bool(c: &Value, key: &str, default: bool) -> bool {
    c[key].as_bool().unwrap_or(default)
}
fn lang_raw(ctx: &Ctx, key: &str) -> Option<String> {
    if let Some(Value::Object(o)) = ctx.get("language")
        && let Some(s) = o.get(key).and_then(|v| v.as_str())
    {
        return Some(s.to_owned());
    }
    static DEFAULT: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    DEFAULT.get_or_init(|| yaml::parse(DEFAULT_LANG))[key]
        .as_str()
        .map(str::to_owned)
}
/// `getLanguageString`: replacements, `<br>`, `<prefix>`; MiniMessage left in.
fn lang(ctx: &Ctx, key: &str, repl: &[(&str, &str)]) -> String {
    let mut s = lang_raw(ctx, key).unwrap_or_else(|| key.to_owned());
    for (k, v) in repl {
        s = s.replace(k, v);
    }
    let prefix = lang_raw(ctx, "prefix").unwrap_or_default();
    s.replace("<prefix>", &prefix)
}
/// A language message ready for chat.
fn msg(ctx: &Ctx, key: &str, repl: &[(&str, &str)]) -> String {
    mm::to_legacy(&lang(ctx, key, repl), false)
}
fn word<'a>(ctx: &'a Ctx<'_>) -> impl Fn(&str) -> String + 'a {
    move |k| lang_raw(ctx, k).unwrap_or_else(|| k.to_owned())
}

fn whitelist(ctx: &Ctx) -> Map<String, Value> {
    ctx.get("whitelist")
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}
fn is_whitelisted(ctx: &Ctx, uuid: u128) -> bool {
    whitelist(ctx).contains_key(&hplug::uuid_dashed(uuid))
}
fn is_maintenance(ctx: &Ctx) -> bool {
    cfg_bool(&config(ctx), "maintenance-enabled", false)
}
fn mode_of(ctx: &Ctx) -> Option<String> {
    normalize_mode(config(ctx)["active-mode"].as_str())
}
fn reason_of(ctx: &Ctx) -> String {
    config(ctx)["active-reason"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

// ---------------- permissions ----------------
fn has_perm(ctx: &Ctx, perm: Option<&str>) -> bool {
    let Some(uuid) = ctx.player_uuid().filter(|_| ctx.is_player()) else {
        return true;
    };
    let name = ctx.try_player().map(|p| p.name.clone()).unwrap_or_default();
    let Some(perm) = perm else { return true };
    ctx.has_perm(uuid, &name, "maintenance.admin")
        || ctx.has_perm(uuid, &name, &format!("maintenance.{perm}"))
}
fn uuid_has(ctx: &Ctx, uuid: u128, name: &str, perm: &str) -> bool {
    ctx.has_perm(uuid, name, "maintenance.admin")
        || ctx.has_perm(uuid, name, &format!("maintenance.{perm}"))
}

// ---------------- ping / motd ----------------
fn replace_ping_vars(ctx: &Ctx, text: &str, mode: Option<&str>) -> String {
    let mut s = text.to_owned();
    if s.contains("%TIMER%") {
        s = s.replace("%TIMER%", &timer_message(ctx));
    }
    s = s.replace("%REASON%", &reason_of(ctx));
    s = s.replace("%MODE%", mode.unwrap_or("default"));
    s = s.replace("%ONLINE%", &ctx.online().len().to_string());
    s.replace(
        "%MAX%",
        &ctx.host
            .max_players()
            .map(|m| m.to_string())
            .unwrap_or_default(),
    )
}
fn timer_message(ctx: &Ctx) -> String {
    match st(|s| s.timer.clone()) {
        None => lang(ctx, "motdTimerNotRunning", &[]),
        Some(t) => {
            let m = t.seconds / 60;
            lang(
                ctx,
                "motdTimer",
                &[
                    ("%HOURS%", &format!("{:02}", m / 60)),
                    ("%MINUTES%", &format!("{:02}", m % 60)),
                    ("%SECONDS%", &format!("{:02}", t.seconds % 60)),
                ],
            )
        }
    }
}
fn endtimer_running(ctx: &Ctx) -> bool {
    let _ = ctx;
    st(|s| s.timer.as_ref().is_some_and(|t| !t.enable))
}
/// What the list ping shows now: (motd, version text, hover lines). `pick` chooses among several ping messages.
fn ping_view(ctx: &Ctx, pick: usize) -> (String, Option<String>, Vec<String>) {
    let c = config(ctx);
    let mode = mode_of(ctx);
    let mode = mode.as_deref();
    let timer = endtimer_running(ctx);
    let mut motd = String::new();
    if cfg_bool(&c["ping-message"], "enabled", true) {
        let timer_specific =
            timer && cfg_bool(&c["ping-message"], "enable-timer-specific-messages", false);
        let section = if timer_specific {
            &c["ping-message"]["timer-messages"]
        } else {
            &c["ping-message"]["messages"]
        };
        let list = mode_messages(section, mode);
        if !list.is_empty() {
            let entry = &list[pick % list.len()];
            motd = mm::to_legacy(
                &replace_ping_vars(ctx, &entry.replace("<br>", "<br>"), mode),
                true,
            );
        }
    }
    let mut version = None;
    let pcm = &c["player-count-message"];
    if cfg_bool(pcm, "enabled", false) {
        let timer_specific = timer && cfg_bool(pcm, "enable-timer-specific-message", false);
        let section = if timer_specific {
            &pcm["timer-messages"]
        } else {
            &pcm["messages"]
        };
        if let Some(e) = mode_messages(section, mode).first() {
            version = Some(mm::to_legacy(&replace_ping_vars(ctx, e, mode), true));
        }
    }
    let mut hover = vec![];
    let phm = &c["player-list-hover-message"];
    if cfg_bool(phm, "enabled", false) {
        let timer_specific = timer && cfg_bool(phm, "enable-timer-specific-message", false);
        let section = if timer_specific {
            &phm["timer-messages"]
        } else {
            &phm["messages"]
        };
        for e in mode_messages(section, mode) {
            for line in e.split("<br>") {
                hover.push(mm::to_legacy(&replace_ping_vars(ctx, line, mode), true));
            }
        }
    }
    (motd, version, hover)
}
/// Keeps the server list in step: maintenance on -> the ping view, off -> the saved motd back.
fn sync_ping(ctx: &mut Ctx) {
    if is_maintenance(ctx) {
        let pick = (ctx.tick() / 200) as usize;
        let (motd, version, hover) = ping_view(ctx, pick);
        let view = (motd.clone(), version.clone(), hover.clone());
        if st(|s| s.applied.as_ref() == Some(&view)) {
            return;
        }
        if st(|s| s.orig_motd.is_none()) {
            let o = ctx.host.motd();
            st(|s| s.orig_motd = Some(o));
        }
        if !motd.is_empty() {
            ctx.host.set_motd(&motd);
        } else if let Some(o) = st(|s| s.orig_motd.clone()) {
            ctx.host.set_motd(&o);
        }
        ctx.host.set_ping_extras(version.as_deref(), &hover);
        st(|s| s.applied = Some(view));
    } else if st(|s| s.applied.is_some() || s.orig_motd.is_some()) {
        if let Some(o) = st(|s| s.orig_motd.take()) {
            ctx.host.set_motd(&o);
        }
        ctx.host.set_ping_extras(None, &[]);
        st(|s| s.applied = None);
    }
}

// ---------------- actions ----------------
fn kick_message(ctx: &Ctx) -> String {
    mm::to_legacy(
        &replace_ping_vars(ctx, &lang(ctx, "kickmessage", &[]), mode_of(ctx).as_deref()),
        true,
    )
}
fn webhook(ctx: &Ctx, key: &str, event: &str, repl: &[(&str, &str)]) {
    let c = config(ctx);
    let w = &c["webhook"];
    if !cfg_bool(w, "enabled", false)
        || !w["enabled-events"]
            .as_array()
            .is_some_and(|a| a.iter().any(|e| e.as_str() == Some(event)))
    {
        return;
    }
    let url = w["url"].as_str().unwrap_or("").to_owned();
    if url.is_empty() {
        return;
    }
    let content = lang(ctx, key, repl);
    let body = j!({"content": content, "username": w["username"].as_str().unwrap_or("Maintenance"),
        "avatar_url": w["avatar-url"].as_str().unwrap_or("")})
    .to_string();
    std::thread::spawn(move || {
        use std::io::Write;
        let child = std::process::Command::new("curl")
            .args([
                "-s",
                "-m",
                "10",
                "-o",
                "/dev/null",
                "-X",
                "POST",
                &url,
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ])
            .stdin(std::process::Stdio::piped())
            .spawn();
        if let Ok(mut c) = child {
            let _ = c.stdin.take().map(|mut s| s.write_all(body.as_bytes()));
            let _ = c.wait();
        } else {
            eprintln!("[maintenance] could not send the Discord webhook (curl missing?)");
        }
    });
}
fn set_maintenance(ctx: &mut Ctx, on: bool, mode: Option<&str>) {
    let mut c = config(ctx);
    if cfg_bool(&c, "maintenance-enabled", false) != on {
        c["maintenance-enabled"] = Value::Bool(on);
        c["active-mode"] = Value::String(normalize_mode(mode).unwrap_or_else(|| "default".into()));
        set_config(ctx, c);
    }
    server_actions(ctx, on);
}
fn server_actions(ctx: &mut Ctx, on: bool) {
    if st(|s| s.timer.is_some()) {
        cancel_timer(ctx);
    }
    let m = msg(
        ctx,
        if on {
            "maintenanceActivated"
        } else {
            "maintenanceDeactivated"
        },
        &[],
    );
    ctx.broadcast(m);
    if on && cfg_bool(&config(ctx), "kick-online-players", true) {
        let reason = kick_message(ctx);
        for p in ctx.online() {
            if !uuid_has(ctx, p.uuid, &p.name, "bypass") && !is_whitelisted(ctx, p.uuid) {
                ctx.kick(&p.name, &reason);
            }
        }
    }
    sync_ping(ctx);
    webhook(
        ctx,
        if on {
            "webhookMaintenanceActivated"
        } else {
            "webhookMaintenanceDeactivated"
        },
        "maintenance_status",
        &[],
    );
    let key = if on {
        "commands-on-maintenance-enable"
    } else {
        "commands-on-maintenance-disable"
    };
    for cmd in config(ctx)[key].as_array().cloned().unwrap_or_default() {
        if let Some(cmd) = cmd.as_str() {
            ctx.console(cmd.trim_start_matches('/').to_owned());
        }
    }
}
fn save_endtimer(ctx: &mut Ctx, at_ms: u64) {
    let mut c = config(ctx);
    if cfg_bool(&c["continue-endtimer-after-restart"], "enabled", false) {
        c["continue-endtimer-after-restart"]["end"] = j!(at_ms);
        set_config(ctx, c);
    }
}
fn start_timer(
    ctx: &mut Ctx,
    seconds: i64,
    enable: bool,
    mode: Option<String>,
    duration: Option<i64>,
) {
    st(|s| {
        s.timer = Some(Timer {
            seconds,
            enable,
            mode,
            duration,
        })
    });
    if !enable {
        save_endtimer(ctx, now_ms() + seconds as u64 * 1000);
    }
}
fn cancel_timer(ctx: &mut Ctx) {
    let was_end = st(|s| s.timer.as_ref().is_some_and(|t| !t.enable));
    st(|s| s.timer = None);
    if was_end {
        save_endtimer(ctx, 0);
    }
}
fn tick_timer(ctx: &mut Ctx) {
    let Some(t) = st(|s| s.timer.clone()) else {
        return;
    };
    if t.seconds == 0 {
        // finish(): maintenance on/off, a scheduled one then starts its end timer
        set_maintenance(ctx, t.enable, t.mode.as_deref());
        if let Some(d) = t.duration {
            start_timer(ctx, d, false, None, None);
        }
        return;
    }
    let intervals: Vec<i64> = config(ctx)["timer-broadcast-for-seconds"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    if intervals.contains(&t.seconds) {
        let time = format_time(t.seconds, &word(ctx));
        let m = match (t.enable, t.duration) {
            (true, Some(d)) => msg(
                ctx,
                "scheduletimerBroadcast",
                &[
                    ("%TIME%", &time),
                    ("%DURATION%", &format_time(d, &word(ctx))),
                ],
            ),
            (true, None) => msg(ctx, "starttimerBroadcast", &[("%TIME%", &time)]),
            (false, _) => msg(ctx, "endtimerBroadcast", &[("%TIME%", &time)]),
        };
        ctx.broadcast(m);
    }
    st(|s| {
        if let Some(t) = s.timer.as_mut() {
            t.seconds -= 1;
        }
    });
}
fn continue_endtimer(ctx: &mut Ctx) {
    let c = config(ctx);
    let w = &c["continue-endtimer-after-restart"];
    let end = w["end"].as_u64().unwrap_or(0);
    if !cfg_bool(w, "enabled", false) || end == 0 {
        return;
    }
    ctx.log("Found interrupted endtimer from last uptime...");
    let now = now_ms();
    if !is_maintenance(ctx) {
        ctx.log("Maintenance has already been disabled, thus the timer has been cancelled.");
        save_endtimer(ctx, 0);
    } else if end < now {
        ctx.log("The endtimer has already expired, maintenance has been disabled.");
        set_maintenance(ctx, false, None);
        save_endtimer(ctx, 0);
    } else {
        start_timer(ctx, ((end - now) / 1000) as i64, false, None, None);
        ctx.log(format!(
            "The timer has been continued - maintenance will be disabled in: {}",
            timer_message(ctx)
        ));
    }
}

// ---------------- offline players ----------------
fn usercache(ctx: &Ctx) -> Vec<(u128, String)> {
    let Some(dir) = ctx.server_dir() else {
        return vec![];
    };
    let Ok(t) = std::fs::read_to_string(dir.join("usercache.json")) else {
        return vec![];
    };
    let Ok(Value::Array(a)) = json::from_str::<Value>(&t) else {
        return vec![];
    };
    a.iter()
        .filter_map(|e| {
            Some((
                hplug::parse_uuid(e["uuid"].as_str()?)?,
                e["name"].as_str()?.to_owned(),
            ))
        })
        .collect()
}
fn player_by_name(ctx: &Ctx, name: &str) -> Option<(u128, String)> {
    if let Some(p) = ctx.find_online(name) {
        return Some((p.uuid, p.name));
    }
    ctx.uuid_for_name(name).or_else(|| {
        usercache(ctx)
            .into_iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(name))
    })
}
fn player_by_uuid(ctx: &Ctx, uuid: u128) -> Option<(u128, String)> {
    if let Some(p) = ctx.online().into_iter().find(|p| p.uuid == uuid) {
        return Some((p.uuid, p.name));
    }
    usercache(ctx).into_iter().find(|(u, _)| *u == uuid)
}
fn check_uuid(ctx: &mut Ctx, s: &str) -> Option<u128> {
    let ok = s.len() == 36 && hplug::parse_uuid(s).is_some();
    if ok {
        hplug::parse_uuid(s)
    } else {
        let m = msg(ctx, "invalidUuid", &[]);
        ctx.reply(m);
        None
    }
}

// ---------------- commands ----------------
struct Sub {
    names: &'static [&'static str],
    perm: Option<&'static str>,
    help: &'static str,
    visible: bool,
}
const SUBS: &[Sub] = &[
    Sub {
        names: &["help"],
        perm: None,
        help: "helpHelp",
        visible: true,
    },
    Sub {
        names: &["reload"],
        perm: Some("reload"),
        help: "helpReload",
        visible: true,
    },
    Sub {
        names: &["on", "off"],
        perm: Some("toggle"),
        help: "helpToggle",
        visible: true,
    },
    Sub {
        names: &["status"],
        perm: Some("status"),
        help: "helpGlobalStatus",
        visible: true,
    },
    Sub {
        names: &["starttimer", "start"],
        perm: Some("timer"),
        help: "helpStarttimer",
        visible: true,
    },
    Sub {
        names: &["endtimer", "end"],
        perm: Some("timer"),
        help: "helpEndtimer",
        visible: true,
    },
    Sub {
        names: &["scheduletimer", "schedule"],
        perm: Some("timer"),
        help: "helpScheduleTimer",
        visible: true,
    },
    Sub {
        names: &["aborttimer", "abort"],
        perm: Some("timer"),
        help: "helpAbortTimer",
        visible: true,
    },
    Sub {
        names: &["whitelist"],
        perm: Some("whitelist.list"),
        help: "helpWhitelist",
        visible: true,
    },
    Sub {
        names: &["add"],
        perm: Some("whitelist.add"),
        help: "helpWhitelistAdd",
        visible: true,
    },
    Sub {
        names: &["remove"],
        perm: Some("whitelist.remove"),
        help: "helpWhitelistRemove",
        visible: true,
    },
    Sub {
        names: &["setmotd"],
        perm: Some("setmotd"),
        help: "helpSetMotd",
        visible: true,
    },
    Sub {
        names: &["removemotd"],
        perm: Some("setmotd"),
        help: "helpRemoveMotd",
        visible: true,
    },
    Sub {
        names: &["motd"],
        perm: Some("motd"),
        help: "helpMotd",
        visible: true,
    },
    Sub {
        names: &["setreason"],
        perm: Some("setreason"),
        help: "helpSetReason",
        visible: true,
    },
    Sub {
        names: &["update", "forceupdate"],
        perm: Some("update"),
        help: "helpUpdate",
        visible: true,
    },
    Sub {
        names: &["dump"],
        perm: Some("dump"),
        help: "helpDump",
        visible: true,
    },
    Sub {
        names: &["debug"],
        perm: Some("debug"),
        help: "helpDebug",
        visible: false,
    },
];

fn send_usage(ctx: &mut Ctx, page: usize) {
    let lines: Vec<String> = SUBS
        .iter()
        .filter(|s| s.visible && has_perm(ctx, s.perm))
        .map(|s| msg(ctx, s.help, &[]))
        .collect();
    if (page - 1) * 8 >= lines.len() {
        let m = msg(ctx, "helpPageNotFound", &[]);
        ctx.reply(m);
        return;
    }
    let pad = if lines.len() % 8 > 0 {
        8 - lines.len() % 8
    } else {
        0
    };
    let header = msg(
        ctx,
        "helpHeader",
        &[
            ("%NAME%", "MaintenanceHorizon"),
            ("%PAGE%", &page.to_string()),
            ("%MAX%", &((lines.len() + pad) / 8).to_string()),
        ],
    );
    ctx.reply("");
    ctx.reply(header.clone());
    for l in &lines[(page - 1) * 8..lines.len().min(page * 8)] {
        ctx.reply(l.clone());
    }
    if page * 8 < lines.len() {
        let m = msg(ctx, "helpNextPage", &[("%PAGE%", &(page + 1).to_string())]);
        ctx.reply(m);
    } else {
        ctx.reply("§8\u{d7} §eVersion: 5.1.1 (Horizon port) §7by §bkennytv");
    }
    ctx.reply(header);
    ctx.reply("");
}

/// `parseDurationAndCheckTask`: Some(seconds) or an error line already sent.
fn duration_arg(ctx: &mut Ctx, time: &str, task_check: bool) -> Option<i64> {
    let secs = parse_duration(time)?;
    if task_check && st(|s| s.timer.is_some()) {
        let m = msg(ctx, "timerAlreadyRunning", &[]);
        ctx.reply(m);
        return None;
    }
    if secs > MAX_TASK_SECONDS {
        let m = msg(ctx, "timerTooLong", &[]);
        ctx.reply(m);
        return None;
    }
    if secs < 1 {
        ctx.reply("§8§o[kennytv whispers to you] §7Think about running a timer for a negative amount of minutes. Doesn't work §lthat §7well.");
        return None;
    }
    Some(secs)
}

fn run(ctx: &mut Ctx, args: &Args) -> CmdResult {
    ensure_imported(ctx);
    // the text argument arrives split into words, as typed
    let words: Vec<String> = args
        .0
        .iter()
        .flat_map(|a| a.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .collect();
    if !has_perm(ctx, Some("command")) {
        let m = msg(ctx, "noPermission", &[]);
        ctx.reply(m);
        return Ok(());
    }
    let Some(first) = words.first().map(|w| w.to_lowercase()) else {
        send_usage(ctx, 1);
        return Ok(());
    };
    let Some(sub) = SUBS.iter().find(|s| s.names.contains(&first.as_str())) else {
        send_usage(ctx, 1);
        return Ok(());
    };
    if !has_perm(ctx, sub.perm) {
        let m = msg(ctx, "noPermission", &[]);
        ctx.reply(m);
        return Ok(());
    }
    let a: Vec<&str> = words.iter().map(String::as_str).collect();
    let help = |ctx: &mut Ctx| {
        let m = msg(ctx, sub.help, &[]);
        ctx.reply(m);
    };
    let reply_key = |ctx: &mut Ctx, key: &str, repl: &[(&str, &str)]| {
        let m = msg(ctx, key, repl);
        ctx.reply(m);
    };
    match first.as_str() {
        "help" => {
            if a.len() > 2 {
                help(ctx);
            } else if a.len() == 1 {
                send_usage(ctx, 1);
            } else if !is_numeric(a[1]) {
                help(ctx);
            } else {
                let p: usize = a[1].parse().unwrap_or(1);
                send_usage(ctx, if p == 0 { 1 } else { p });
            }
        }
        "reload" => {
            if a.len() != 1 {
                help(ctx);
            } else {
                reload(ctx);
                reply_key(ctx, "reload", &[]);
            }
        }
        "on" | "off" => {
            if a.is_empty() || a.len() > 2 {
                help(ctx);
                return Ok(());
            }
            let on = first == "on";
            let mode = if on && a.len() == 2 {
                Some(a[1].to_lowercase())
            } else {
                None
            };
            if !on && a.len() != 1 {
                help(ctx);
                return Ok(());
            }
            if on == is_maintenance(ctx) {
                if let Some(m) = mode {
                    let mut c = config(ctx);
                    c["active-mode"] =
                        Value::String(normalize_mode(Some(&m)).unwrap_or_else(|| "default".into()));
                    set_config(ctx, c);
                    sync_ping(ctx);
                    return Ok(());
                }
                reply_key(
                    ctx,
                    if on {
                        "alreadyEnabled"
                    } else {
                        "alreadyDisabled"
                    },
                    &[],
                );
                return Ok(());
            }
            set_maintenance(ctx, on, mode.as_deref());
        }
        "status" => match st(|s| s.timer.clone()) {
            Some(t) => {
                let time = format_time(t.seconds, &word(ctx));
                reply_key(
                    ctx,
                    if t.enable {
                        "maintenanceStatusOffWithStartTimer"
                    } else {
                        "maintenanceStatusOnWithEndTimer"
                    },
                    &[("%TIME%", &time)],
                );
            }
            None => reply_key(
                ctx,
                if is_maintenance(ctx) {
                    "maintenanceStatusOn"
                } else {
                    "maintenanceStatusOff"
                },
                &[],
            ),
        },
        "starttimer" | "start" => {
            if a.len() != 2 {
                help(ctx);
                return Ok(());
            }
            let Some(secs) = duration_arg(ctx, a[1], true).or_else(|| {
                // an invalid format shows the help; a rejected one already said why
                if parse_duration(a[1]).is_none() {
                    Some(-1)
                } else {
                    None
                }
            }) else {
                return Ok(());
            };
            if secs == -1 {
                help(ctx);
                return Ok(());
            }
            if is_maintenance(ctx) {
                reply_key(ctx, "alreadyEnabled", &[]);
                return Ok(());
            }
            start_timer(ctx, secs, true, None, None);
            let time = format_time(secs, &word(ctx));
            reply_key(ctx, "starttimerStarted", &[("%TIME%", &time)]);
            webhook(
                ctx,
                "webhookStarttimerStarted",
                "starttimer_started",
                &[
                    ("%TIME%", &time),
                    (
                        "%TIMESTAMP%",
                        &((now_ms() / 1000 + secs as u64).to_string()),
                    ),
                ],
            );
        }
        "endtimer" | "end" => {
            if a.len() != 2 {
                help(ctx);
                return Ok(());
            }
            let Some(secs) = duration_arg(ctx, a[1], true).or_else(|| {
                if parse_duration(a[1]).is_none() {
                    Some(-1)
                } else {
                    None
                }
            }) else {
                return Ok(());
            };
            if secs == -1 {
                help(ctx);
                return Ok(());
            }
            if !is_maintenance(ctx) {
                reply_key(ctx, "alreadyDisabled", &[]);
                return Ok(());
            }
            start_timer(ctx, secs, false, None, None);
            let time = format_time(secs, &word(ctx));
            reply_key(ctx, "endtimerStarted", &[("%TIME%", &time)]);
            webhook(
                ctx,
                "webhookEndtimerStarted",
                "endtimer_started",
                &[
                    ("%TIME%", &time),
                    (
                        "%TIMESTAMP%",
                        &((now_ms() / 1000 + secs as u64).to_string()),
                    ),
                ],
            );
        }
        "scheduletimer" | "schedule" => {
            if a.len() != 3 {
                help(ctx);
                return Ok(());
            }
            let enable_in = duration_arg(ctx, a[1], true).or_else(|| {
                if parse_duration(a[1]).is_none() {
                    Some(-1)
                } else {
                    None
                }
            });
            let Some(enable_in) = enable_in else {
                return Ok(());
            };
            let dur = duration_arg(ctx, a[2], false).or_else(|| {
                if parse_duration(a[2]).is_none() {
                    Some(-1)
                } else {
                    None
                }
            });
            let Some(dur) = dur else { return Ok(()) };
            if enable_in == -1 || dur == -1 {
                help(ctx);
                return Ok(());
            }
            if is_maintenance(ctx) {
                reply_key(ctx, "alreadyEnabled", &[]);
                return Ok(());
            }
            start_timer(ctx, enable_in, true, None, Some(dur));
            let (t1, t2) = (
                format_time(enable_in, &word(ctx)),
                format_time(dur, &word(ctx)),
            );
            reply_key(
                ctx,
                "scheduletimerStarted",
                &[("%TIME%", &t1), ("%DURATION%", &t2)],
            );
        }
        "aborttimer" | "abort" => {
            if a.len() != 1 {
                help(ctx);
            } else if st(|s| s.timer.is_none()) {
                reply_key(ctx, "timerNotRunning", &[]);
            } else {
                cancel_timer(ctx);
                reply_key(ctx, "timerCancelled", &[]);
            }
        }
        "whitelist" => {
            if a.len() != 1 {
                help(ctx);
                return Ok(());
            }
            let w = whitelist(ctx);
            if w.is_empty() {
                reply_key(ctx, "whitelistEmpty", &[]);
                return Ok(());
            }
            reply_key(ctx, "whitelistedPlayers", &[]);
            for (u, n) in &w {
                reply_key(
                    ctx,
                    "whitelistedPlayersFormat",
                    &[("%NAME%", n.as_str().unwrap_or("")), ("%UUID%", u)],
                );
            }
            ctx.reply("");
        }
        "add" => {
            let target: Option<(u128, String)> = match a.len() {
                2 if a[1].len() == 36 => {
                    let Some(u) = check_uuid(ctx, a[1]) else {
                        return Ok(());
                    };
                    match player_by_uuid(ctx, u) {
                        Some(p) => Some(p),
                        None => {
                            reply_key(ctx, "playerNotFoundUuid", &[]);
                            return Ok(());
                        }
                    }
                }
                2 => match player_by_name(ctx, a[1]) {
                    Some(p) => Some(p),
                    None => {
                        reply_key(ctx, "playerNotOnline", &[]);
                        return Ok(());
                    }
                },
                3 if a[1].len() == 36 => check_uuid(ctx, a[1]).map(|u| (u, a[2].to_owned())),
                _ => None,
            };
            let Some((u, n)) = target else {
                help(ctx);
                return Ok(());
            };
            let mut w = whitelist(ctx);
            let key = hplug::uuid_dashed(u);
            if w.contains_key(&key) {
                reply_key(ctx, "whitelistAlreadyAdded", &[("%PLAYER%", &n)]);
            } else {
                w.insert(key, Value::String(n.clone()));
                let _ = ctx.set("whitelist", Value::Object(w));
                reply_key(ctx, "whitelistAdded", &[("%PLAYER%", &n)]);
            }
        }
        "remove" => {
            if a.len() != 2 {
                help(ctx);
                return Ok(());
            }
            let mut w = whitelist(ctx);
            let (key, shown) = if a[1].len() == 36 {
                let Some(u) = check_uuid(ctx, a[1]) else {
                    return Ok(());
                };
                let shown = player_by_uuid(ctx, u)
                    .map(|p| p.1)
                    .unwrap_or_else(|| a[1].to_owned());
                (Some(hplug::uuid_dashed(u)), shown)
            } else {
                let by_list = w
                    .iter()
                    .find(|(_, n)| n.as_str().is_some_and(|n| n.eq_ignore_ascii_case(a[1])))
                    .map(|(u, _)| u.clone());
                let key = player_by_name(ctx, a[1])
                    .map(|(u, _)| hplug::uuid_dashed(u))
                    .filter(|k| w.contains_key(k))
                    .or(by_list);
                (key, a[1].to_owned())
            };
            match key.and_then(|k| w.remove(&k)) {
                Some(_) => {
                    let _ = ctx.set("whitelist", Value::Object(w));
                    reply_key(ctx, "whitelistRemoved", &[("%PLAYER%", &shown)]);
                }
                None => reply_key(ctx, "whitelistNotFound", &[]),
            }
        }
        "motd" => motd_list(ctx, &a, sub.help),
        "setmotd" => set_motd_cmd(ctx, &a, sub.help),
        "removemotd" => remove_motd_cmd(ctx, &a, sub.help),
        "setreason" => {
            if a.len() < 2 {
                help(ctx);
                return Ok(());
            }
            let value = a[1..].join(" ");
            let reason = if value.eq_ignore_ascii_case("none")
                || value.eq_ignore_ascii_case("clear")
                || value == "-"
            {
                String::new()
            } else {
                value
            };
            let mut c = config(ctx);
            c["active-reason"] = Value::String(reason.clone());
            set_config(ctx, c);
            reply_key(
                ctx,
                "setReason",
                &[("%REASON%", if reason.is_empty() { "-" } else { &reason })],
            );
            sync_ping(ctx);
        }
        "update" | "forceupdate" => {
            // the jar downloads a new jar from GitHub; there is no jar to replace here
            reply_key(ctx, "updateFailed", &[]);
        }
        "dump" => {
            let c = config(ctx);
            ctx.reply("§7Maintenance dump (Horizon port, nothing is uploaded):");
            ctx.reply(format!(
                "§7maintenance: {}, mode: {}, reason: '{}'",
                is_maintenance(ctx),
                mode_of(ctx).unwrap_or_else(|| "default".into()),
                reason_of(ctx)
            ));
            ctx.reply(format!(
                "§7whitelisted: {}, timer: {}, language: {}",
                whitelist(ctx).len(),
                st(|s| s.timer.is_some()),
                c["language"].as_str().unwrap_or("en")
            ));
            ctx.reply(format!(
                "§7ping message: {}, player-count: {}, hover: {}",
                cfg_bool(&c["ping-message"], "enabled", true),
                cfg_bool(&c["player-count-message"], "enabled", false),
                cfg_bool(&c["player-list-hover-message"], "enabled", false)
            ));
        }
        "debug" => {
            if a.len() != 1 {
                help(ctx);
                return Ok(());
            }
            let on = st(|s| {
                s.debug = !s.debug;
                s.debug
            });
            ctx.reply(format!(
                "§8[§eMaintenance§8] §7Debug mode is now {}",
                if on { "§aenabled" } else { "§cdisabled" }
            ));
            if on {
                ctx.reply(format!("§7server list motd now: {}", ctx.host.motd()));
            }
        }
        _ => send_usage(ctx, 1),
    }
    Ok(())
}

/// `reloadConfigs`: take the data file's current text (edited by hand) into the running state.
fn reload(ctx: &mut Ctx) {
    let Ok(dir) = ctx.host.config_dir() else {
        return;
    };
    let Ok(t) = std::fs::read_to_string(dir.join("hplug").join("maintenance.json")) else {
        return;
    };
    let Ok(Value::Object(o)) = json::from_str::<Value>(&t) else {
        return;
    };
    for (k, v) in o {
        let _ = ctx.set(&k, v);
    }
    sync_ping(ctx);
}

fn ping_section<'a>(c: &'a mut Value, timer: bool) -> &'a mut Value {
    &mut c["ping-message"][if timer { "timer-messages" } else { "messages" }]
}
fn mode_list(section: &Value, mode: &str) -> Vec<String> {
    match section.get(mode) {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        _ => vec![],
    }
}
fn motd_list(ctx: &mut Ctx, a: &[&str], _help: &str) {
    let mut off = 1;
    let mut timer = false;
    if a.len() > off && a[off].eq_ignore_ascii_case("timer") {
        if !cfg_bool(
            &config(ctx)["ping-message"],
            "enable-timer-specific-messages",
            false,
        ) {
            let m = msg(ctx, "timerMotdDisabled", &[]);
            ctx.reply(m);
            return;
        }
        timer = true;
        off += 1;
    }
    if a.len() > off + 1 {
        let m = msg(ctx, "helpMotd", &[]);
        ctx.reply(m);
        return;
    }
    let mode = if a.len() == off + 1 {
        a[off].to_lowercase()
    } else {
        "default".into()
    };
    let mut c = config(ctx);
    let list = mode_list(ping_section(&mut c, timer), &mode);
    if list.is_empty() {
        let m = msg(ctx, "motdListEmpty", &[]);
        ctx.reply(m);
        return;
    }
    let m = msg(ctx, "motdList", &[]);
    ctx.reply(m);
    for (i, e) in list.iter().enumerate() {
        ctx.reply(mm::to_legacy(
            &format!("<aqua>{}<dark_gray><st>---------", i + 1),
            false,
        ));
        ctx.reply(mm::to_legacy(e, false));
    }
    ctx.reply("§8----------");
}
fn set_motd_cmd(ctx: &mut Ctx, a: &[&str], _help: &str) {
    let help = |ctx: &mut Ctx| {
        let m = msg(ctx, "helpSetMotd", &[]);
        ctx.reply(m);
    };
    let mut off = 1;
    let mut timer = false;
    if a.len() > off && a[off].eq_ignore_ascii_case("timer") {
        if !cfg_bool(
            &config(ctx)["ping-message"],
            "enable-timer-specific-messages",
            false,
        ) {
            let m = msg(ctx, "timerMotdDisabled", &[]);
            ctx.reply(m);
            return;
        }
        off += 1;
        timer = true;
    }
    if a.len() <= off + 2 {
        help(ctx);
        return;
    }
    let mut mode = "default".to_owned();
    if !is_numeric(a[off]) {
        mode = a[off].to_lowercase();
        off += 1;
    }
    if a.len() <= off + 2 || !is_numeric(a[off]) {
        help(ctx);
        return;
    }
    let mut c = config(ctx);
    let mut list = mode_list(ping_section(&mut c, timer), &mode);
    let index: usize = a[off].parse().unwrap_or(0);
    if index == 0 || index > list.len() + 1 {
        let m = msg(
            ctx,
            "setMotdIndexError",
            &[
                ("%MOTDS%", &list.len().to_string()),
                ("%NEWAMOUNT%", &(list.len() + 1).to_string()),
            ],
        );
        ctx.reply(m);
        return;
    }
    let line: u8 = match a[off + 1].parse() {
        Ok(l @ (1 | 2)) if is_numeric(a[off + 1]) => l,
        _ => {
            let m = msg(ctx, "setMotdLineError", &[]);
            ctx.reply(m);
            return;
        }
    };
    let message = a[off + 2..].join(" ");
    let new = motd_with_line(&list, index, line, &message);
    if index > list.len() {
        list.push(new.clone());
    } else {
        list[index - 1] = new.clone();
    }
    ping_section(&mut c, timer)[mode.as_str()] = j!(list);
    set_config(ctx, c);
    sync_ping(ctx);
    let m = msg(
        ctx,
        "setMotd",
        &[
            ("%LINE%", &line.to_string()),
            ("%INDEX%", &index.to_string()),
            ("%MOTD%", &new.replace("<br>", "\n")),
        ],
    );
    ctx.reply(m);
}
fn remove_motd_cmd(ctx: &mut Ctx, a: &[&str], _help: &str) {
    let help = |ctx: &mut Ctx| {
        let m = msg(ctx, "helpRemoveMotd", &[]);
        ctx.reply(m);
    };
    let mut off = 1;
    let mut timer = false;
    if a.len() > off && a[off].eq_ignore_ascii_case("timer") {
        if !cfg_bool(
            &config(ctx)["ping-message"],
            "enable-timer-specific-messages",
            false,
        ) {
            let m = msg(ctx, "timerMotdDisabled", &[]);
            ctx.reply(m);
            return;
        }
        off += 1;
        timer = true;
    }
    if a.len() <= off {
        help(ctx);
        return;
    }
    let mut mode = "default".to_owned();
    if !is_numeric(a[off]) {
        mode = a[off].to_lowercase();
        off += 1;
    }
    if a.len() != off + 1 || !is_numeric(a[off]) {
        help(ctx);
        return;
    }
    let mut c = config(ctx);
    let mut list = mode_list(ping_section(&mut c, timer), &mode);
    if list.is_empty() {
        let m = msg(ctx, "motdListEmpty", &[]);
        ctx.reply(m);
        return;
    }
    if mode == "default" && list.len() < 2 {
        let m = msg(ctx, "removeMotdError", &[]);
        ctx.reply(m);
        return;
    }
    let index: usize = a[off].parse().unwrap_or(0);
    if index == 0 || index > list.len() {
        let m = msg(
            ctx,
            "setMotdIndexError",
            &[
                ("%MOTDS%", &list.len().to_string()),
                ("%NEWAMOUNT%", &list.len().to_string()),
            ],
        );
        ctx.reply(m);
        return;
    }
    list.remove(index - 1);
    let section = ping_section(&mut c, timer);
    if list.is_empty() {
        if let Some(o) = section.as_object_mut() {
            o.remove(mode.as_str());
        }
    } else {
        section[mode.as_str()] = j!(list);
    }
    set_config(ctx, c);
    sync_ping(ctx);
    let m = msg(ctx, "removedMotd", &[("%INDEX%", &index.to_string())]);
    ctx.reply(m);
}

pub fn plugin() -> Plugin {
    Plugin::new("maintenance")
        // plugin.yml: maintenance, aliases [mt], permission maintenance.command (checked inside: ops, then permissions.json)
        .command("maintenance [sub:word] [args:text]", 0, run)
        .alias("mt")
        // PlayerLoginEvent: refuse unless whitelisted / bypass
        .on_login(|ctx, uuid, name| {
            ensure_imported(ctx);
            if !is_maintenance(ctx)
                || uuid_has(ctx, uuid, name, "bypass")
                || is_whitelisted(ctx, uuid)
            {
                return None;
            }
            webhook(
                ctx,
                "webhookJoinNotification",
                "blocked_join",
                &[("%PLAYER%", name)],
            );
            if cfg_bool(&config(ctx), "send-join-notification", false) {
                let note = msg(ctx, "joinNotification", &[("%PLAYER%", name)]);
                for p in ctx.online() {
                    if uuid_has(ctx, p.uuid, &p.name, "joinnotification") {
                        ctx.tell(p.uuid, note.clone());
                    }
                }
            }
            Some(kick_message(ctx))
        })
        // the countdown, once a second; the server list follows
        .every(20, |ctx| {
            ensure_imported(ctx);
            if !st(|s| std::mem::replace(&mut s.started, true)) {
                continue_endtimer(ctx);
            }
            tick_timer(ctx);
            sync_ping(ctx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_follow_the_jars_parser() {
        assert_eq!(parse_duration("5"), Some(300)); // plain digits are minutes
        assert_eq!(parse_duration("30s"), Some(30));
        assert_eq!(parse_duration("1h5m"), Some(3900));
        assert_eq!(parse_duration("1H5M30S"), Some(3930));
        assert_eq!(parse_duration("2d"), Some(172_800));
        assert_eq!(parse_duration("1d2h"), Some(86_400 + 7200));
        assert_eq!(parse_duration("90m"), Some(5400));
        assert_eq!(parse_duration("-5m"), Some(-300)); // Java accepts it; the command then whispers
        for bad in ["", "abc", "1x", "h", "5m1h", "1.5h"] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
    }
    #[test]
    fn formatted_time_names_units() {
        let w = |k: &str| k.to_owned();
        assert_eq!(format_time(3661, &w), "1 hour 1 minute 1 second");
        assert_eq!(format_time(7200, &w), "2 hours");
        assert_eq!(format_time(59, &w), "59 seconds");
        assert_eq!(format_time(0, &w), "");
    }
    #[test]
    fn motd_lines() {
        let l = vec!["first<br>second".to_owned()];
        assert_eq!(motd_with_line(&l, 1, 1, "NEW"), "NEW<br>second");
        assert_eq!(motd_with_line(&l, 1, 2, "NEW"), "first<br>NEW");
        assert_eq!(motd_with_line(&l, 2, 1, "A"), "A");
        assert_eq!(motd_with_line(&l, 2, 2, "B"), "<br>B");
        assert_eq!(motd_with_line(&["only".to_owned()], 1, 2, "x"), "only<br>x");
    }
    #[test]
    fn mode_tables() {
        let s = yaml::parse("default:\n- a\n- b\nrelease: c\n");
        assert_eq!(mode_messages(&s, None), vec!["a", "b"]);
        assert_eq!(mode_messages(&s, Some("release")), vec!["c"]);
        assert_eq!(mode_messages(&s, Some("nope")), vec!["a", "b"]);
        let single = yaml::parse("default: x\n");
        assert_eq!(mode_messages(&single, Some("release")), vec!["x"]);
        assert_eq!(normalize_mode(Some("Default")), None);
        assert_eq!(normalize_mode(Some("Release")), Some("release".into()));
    }
}
