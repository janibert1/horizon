//! grimcompat: GrimAC's alert, log and command layer on Horizon's native anticheat.
//!
//! GrimAC (2.3.74 on prod) runs checks of its own; Horizon's server has its own (`docs/anticheat.md`,
//! `docs/lanes/grimac.md`). This plugin turns the native flags (engine hook `anticheat_flag`) into what
//! GrimAC's staff are used to: `/grim` (alerts, verbose, profile, history, reload, spectate, sendalert,
//! version), the permissions `grim.*`, alerts in GrimAC's format (`Grim » Name failed Check (xN) verbose`),
//! per-player violation counts that fall off after `remove-violations-after`, the punishment groups
//! of `punishments.yml` with their `threshold:interval` rules, a log file and a history. Its punishments
//! (`kick ...`) are off: they are written to the log as suppressed unless `execute-punishments` is set.
mod logic;

use crate::logic::{Config, Violations};
use hplug::json::{self, Map};
use hplug::{AnticheatFlag, Ctx, Plugin};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::{LazyLock, Mutex, MutexGuard};

const GRIM_VERSION: &str = "2.3.74";
const SERVER_NAME: &str = "Horizon";
const PAGE: usize = 5;

/// Where a spectating staff member goes back to.
struct Return {
    dimension: String,
    position: [f64; 3],
    game_mode: i32,
}

#[derive(Default)]
struct State {
    config: Option<Config>,
    alerts: HashSet<u128>,
    verbose: HashSet<u128>,
    brands: HashSet<u128>,
    /// `grim.exempt` holders, read at their login and at `/grim reload`.
    exempt: HashSet<u128>,
    names: HashMap<u128, String>,
    violations: HashMap<u128, Violations>,
    sessions: HashMap<u128, u64>,
    spectating: HashMap<u128, Return>,
    history: Vec<String>,
    log: Vec<String>,
    /// What the flag hook decided, delivered from the next tick task: the hook runs while the hub is
    /// taken out of the game, so `tell`, `online` and `console` only work from a tick.
    outbox: Vec<Out>,
}

enum Out {
    Alert(String),
    Verbose(String),
    Console(String),
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `config/hplug/grimcompat.json` as the plugin's settings (see `logic::Config::from_store`).
fn load_config(ctx: &Ctx) -> Config {
    let mut store = Map::new();
    for key in [
        "prefix",
        "alerts-format",
        "experimental-symbol",
        "messages",
        "punishments",
        "alerts",
        "verbose",
        "execute-punishments",
        "check-names",
        "bedrock",
    ] {
        if let Some(v) = ctx.get(key) {
            store.insert(key.to_owned(), v);
        }
    }
    Config::from_store(&store)
}

fn config(ctx: &Ctx) -> Config {
    if let Some(c) = state().config.clone() {
        return c;
    }
    let c = load_config(ctx);
    state().config = Some(c.clone());
    c
}

/// Whether `node` is granted by `permissions.json` (the op shortcut excluded): `grim.exempt` is not
/// something operators have by being operators.
fn lists_perm(ctx: &Ctx, uuid: u128, name: &str, node: &str) -> bool {
    let v = hplug::read_permissions(&*ctx.host);
    let env = hplug::perm_env_for(&*ctx.host, &v, uuid);
    hplug::with_perm_env(env, || hplug::permission_matches(&v, uuid, name, node))
}

/// The console may always; a player needs the node (ops have them all).
fn allowed(ctx: &Ctx, node: &str) -> bool {
    match ctx.try_player() {
        None => true,
        Some(p) => ctx.has_perm(p.uuid, &p.name, node),
    }
}

fn protocol_name(protocol: i32) -> String {
    match protocol {
        777 => "26.3".to_owned(),
        0 => "unknown".to_owned(),
        n => format!("protocol {n}"),
    }
}

fn history_path(ctx: &Ctx) -> Option<std::path::PathBuf> {
    ctx.host
        .config_dir()
        .ok()
        .map(|d| d.join("hplug").join("grimcompat-history.jsonl"))
}

fn append(path: &std::path::Path, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let mut text = lines.join("\n");
        text.push('\n');
        let _ = f.write_all(text.as_bytes());
    }
}

/// Write the history and the log lines waiting.
fn flush(ctx: &Ctx) {
    let (history, log) = {
        let mut s = state();
        (std::mem::take(&mut s.history), std::mem::take(&mut s.log))
    };
    if let Some(path) = history_path(ctx) {
        append(&path, &history);
    }
    if let Some(dir) = ctx.server_dir() {
        append(&dir.join("logs").join("grimcompat.log"), &log);
    }
}

/// Tell every staff member with alerts on (and the console, when asked) one line.
fn alert_staff(ctx: &mut Ctx, line: &str, console: bool) {
    let staff: Vec<u128> = {
        let s = state();
        ctx.online()
            .iter()
            .filter(|p| s.alerts.contains(&p.uuid))
            .map(|p| p.uuid)
            .collect()
    };
    for uuid in staff {
        ctx.tell(uuid, line);
    }
    if console {
        println!("{}", logic::plain(line));
    }
}

/// Deliver what the flag hook queued (from a tick, where players can be told).
fn deliver(ctx: &mut Ctx) {
    let out = std::mem::take(&mut state().outbox);
    if out.is_empty() {
        return;
    }
    let online = ctx.online();
    for item in out {
        let (line, to_alerts) = match item {
            Out::Alert(line) => (line, true),
            Out::Verbose(line) => (line, false),
            Out::Console(command) => {
                ctx.console(command);
                continue;
            }
        };
        let staff: Vec<u128> = {
            let s = state();
            let set = if to_alerts { &s.alerts } else { &s.verbose };
            online
                .iter()
                .filter(|p| set.contains(&p.uuid))
                .map(|p| p.uuid)
                .collect()
        };
        for uuid in staff {
            ctx.tell(uuid, &line);
        }
    }
}

/// One flag of the native anticheat, GrimAC's way: count it, tell the staff, run the group's rules.
fn flagged(ctx: &mut Ctx, f: &AnticheatFlag) {
    // The engine forgave this player (its own Bedrock exemption).
    if f.action == "exempt" {
        return;
    }
    let cfg = config(ctx);
    let display = cfg.display(f.check);
    if cfg.bedrock_exempt(f.name, f.check, &display) || state().exempt.contains(&f.player) {
        return;
    }
    let now = hplug::now_ms();
    let bedrock = cfg.is_bedrock(f.name);
    let group = logic::group_of(&cfg.groups, &display).cloned();
    let (check_vl, group_vl, session) = {
        let mut s = state();
        let v = s.violations.entry(f.player).or_default();
        v.add(&display, now, &cfg.groups);
        let window = group.as_ref().map_or(300, |g| g.remove_after_secs);
        let check_vl = v.of_check(&display, now, window);
        let group_vl = group.as_ref().map_or(0, |g| v.of_group(g, now));
        let session = s.sessions.get(&f.player).copied().unwrap_or(0);
        (check_vl, group_vl, session)
    };
    let verbose = if bedrock && cfg.bedrock.tag_alerts {
        format!("{} [Bedrock]", f.detail)
    } else {
        f.detail.to_owned()
    };
    // Every flag goes to the history, as GrimAC's database holds them all.
    state().history.push(logic::history_flag(
        now, f.player, f.name, session, &display, check_vl, &verbose,
    ));
    let vl = check_vl.to_string();
    let line = cfg.render(
        &cfg.alerts_format,
        &[
            ("player", f.name),
            ("check_name", &display),
            ("experimental", ""),
            ("vl", &vl),
            ("verbose", &verbose),
            ("description", ""),
        ],
    );
    // /grim verbose shows every flag, without buffers.
    if cfg.print_verbose_to_console {
        println!("{}", logic::plain(&line));
    }
    state().outbox.push(Out::Verbose(line.clone()));
    let Some(group) = group else { return };
    for rule in group.rules.iter().filter(|r| r.fires(group_vl)) {
        match rule.command.as_str() {
            "[alert]" => {
                if cfg.print_alerts_to_console {
                    println!("{}", logic::plain(&line));
                }
                state().outbox.push(Out::Alert(line.clone()));
            }
            "[log]" => state()
                .log
                .push(logic::log_line(now, f.name, &display, check_vl, &verbose)),
            // Discord webhooks and proxy alerts have no counterpart here (GrimAC's own are off on prod).
            "[webhook]" | "[proxy]" => {}
            command => {
                let command = command
                    .replace("%player%", f.name)
                    .replace("%check_name%", &display)
                    .replace("%vl%", &vl)
                    .replace("%verbose%", &verbose);
                if cfg.execute_punishments {
                    state().log.push(logic::log_line(
                        now,
                        f.name,
                        &display,
                        check_vl,
                        &format!("punishment run: {command}"),
                    ));
                    state().outbox.push(Out::Console(command));
                } else {
                    state().log.push(logic::log_line(
                        now,
                        f.name,
                        &display,
                        check_vl,
                        &format!("punishment suppressed (monitor mode): {command}"),
                    ));
                }
            }
        }
    }
}

const HELP: [&str; 13] = [
    "&7======================",
    "/grim alerts &f- &7Toggle alerts",
    "/grim brands &f- &7Toggle brands",
    "/grim profile <player> &f- &7View player info",
    "/grim help &f- &7View this help message",
    "/grim debug <player> &f- &7Developer Prediction output",
    "/grim perf &f- &7Developer ms/prediction",
    "/grim reload &f- &7Reloads the config",
    "/grim spectate <player> &f- &7Spectate a player",
    "/grim verbose &f- &7Shows every flag to you, without buffers",
    "/grim log [0-255] &f- &7Uploads a debug log for prediction flags",
    "/grim history <player> [page] &f- &7Shows previous alerts for the player",
    "&7======================",
];

fn deny(ctx: &mut Ctx, cfg: &Config) {
    ctx.reply(cfg.say("no-permission", &[]));
}

fn toggle(set: &mut HashSet<u128>, uuid: u128) -> bool {
    if !set.remove(&uuid) {
        set.insert(uuid);
        return true;
    }
    false
}

fn grim(ctx: &mut Ctx, sub: Option<&str>, rest: &str) -> Result<(), String> {
    let cfg = config(ctx);
    let me = ctx.try_player().map(|p| (p.uuid, p.name.clone()));
    let words: Vec<&str> = rest.split_whitespace().collect();
    match sub.map(str::to_lowercase).as_deref() {
        None | Some("help") => {
            for line in HELP {
                ctx.reply(cfg.render(line, &[]));
            }
        }
        Some(s @ ("alerts" | "verbose" | "brands")) => {
            let node = match s {
                "alerts" => "grim.alerts",
                "verbose" => "grim.verbose",
                _ => "grim.brand",
            };
            if !allowed(ctx, node) {
                return Ok(deny(ctx, &cfg));
            }
            let Some((uuid, _)) = me else {
                return Ok(ctx.reply(cfg.say("run-as-player", &[])));
            };
            let on = {
                let mut st = state();
                let set = match s {
                    "alerts" => &mut st.alerts,
                    "verbose" => &mut st.verbose,
                    _ => &mut st.brands,
                };
                toggle(set, uuid)
            };
            let key = format!("{s}-{}", if on { "enabled" } else { "disabled" });
            ctx.reply(cfg.say(&key, &[]));
        }
        Some("profile") => {
            if !allowed(ctx, "grim.profile") {
                return Ok(deny(ctx, &cfg));
            }
            let Some(target) = words.first().and_then(|n| ctx.find_online(n)) else {
                return Ok(ctx.reply(if words.is_empty() && me.is_none() {
                    cfg.say("console-specify-target", &[])
                } else {
                    cfg.say("player-not-found", &[])
                }));
            };
            let ping = target.latency.to_string();
            let version = protocol_name(target.protocol);
            let bedrock = cfg.is_bedrock(&target.name);
            let brand = if bedrock {
                "Bedrock (Floodgate)"
            } else {
                "unknown (Horizon native: no brand)"
            };
            let subs = [
                ("player", target.name.as_str()),
                ("ping", &ping),
                ("version", &version),
                ("brand", brand),
                ("h_sensitivity", "n/a"),
                ("v_sensitivity", "n/a"),
                ("fast_math", "n/a"),
            ];
            for line in [
                "&7======================",
                "%prefix% &bProfile for &f%player%",
                "&bPing: &f%ping%",
                "&bVersion: &f%version%",
                "&bClient Brand: &f%brand%",
                "&bHorizontal Sensitivity: &f%h_sensitivity%",
                "&bVertical Sensitivity: &f%v_sensitivity%",
                "&bFastMath Enabled: &f%fast_math%",
                "&7======================",
            ] {
                ctx.reply(cfg.render(line, &subs));
            }
        }
        Some("reload") => {
            if !allowed(ctx, "grim.reload") {
                return Ok(deny(ctx, &cfg));
            }
            ctx.reply(cfg.say("reloading", &[]));
            let fresh = load_config(ctx);
            let exempt: HashSet<u128> = ctx
                .online()
                .iter()
                .filter(|p| lists_perm(ctx, p.uuid, &p.name, "grim.exempt"))
                .map(|p| p.uuid)
                .collect();
            let mut st = state();
            st.config = Some(fresh.clone());
            st.exempt = exempt;
            drop(st);
            ctx.reply(fresh.say("reloaded", &[]));
        }
        Some("spectate") => {
            if !allowed(ctx, "grim.spectate") {
                return Ok(deny(ctx, &cfg));
            }
            let Some(player) = ctx.try_player().cloned() else {
                return Ok(ctx.reply(cfg.say("run-as-player", &[])));
            };
            let Some(target) = words.first().and_then(|n| ctx.find_online(n)) else {
                return Ok(ctx.reply(cfg.say("player-not-found", &[])));
            };
            if target.uuid == player.uuid {
                return Ok(ctx.reply(cfg.say("cannot-run-on-self", &[])));
            }
            // The first spectate remembers where to come back to; moving on to another target keeps it.
            state().spectating.entry(player.uuid).or_insert(Return {
                dimension: player.dimension.clone(),
                position: player.position,
                game_mode: player.game_mode,
            });
            ctx.console(format!("gamemode spectator {}", player.name));
            ctx.console(format!("tp {} {}", player.name, target.name));
            ctx.reply(cfg.say("spectate-return", &[]));
        }
        Some("stopspectating") => {
            let Some(player) = ctx.try_player().cloned() else {
                return Ok(ctx.reply(cfg.say("run-as-player", &[])));
            };
            let Some(back) = state().spectating.remove(&player.uuid) else {
                return Ok(ctx.reply(cfg.say("cannot-spectate-return", &[])));
            };
            let [x, y, z] = back.position;
            ctx.console(format!(
                "execute in {} run tp {} {x} {y} {z}",
                back.dimension, player.name
            ));
            let mode = ["survival", "creative", "adventure", "spectator"]
                .get(back.game_mode as usize)
                .copied()
                .unwrap_or("survival");
            ctx.console(format!("gamemode {mode} {}", player.name));
        }
        Some("sendalert") => {
            if !allowed(ctx, "grim.sendalert") {
                return Ok(deny(ctx, &cfg));
            }
            if rest.trim().is_empty() {
                return Err("Usage: /grim sendalert <message>".into());
            }
            let line = cfg.render(&format!("%prefix% &f{rest}"), &[]);
            alert_staff(ctx, &line, true);
        }
        Some("version") => {
            if !allowed(ctx, "grim.version") {
                return Ok(deny(ctx, &cfg));
            }
            ctx.reply(cfg.render(
                &format!("%prefix% &fGrimAC {GRIM_VERSION} compatible layer on Horizon's native anticheat"),
                &[],
            ));
        }
        Some("history") => {
            if !allowed(ctx, "grim.history") {
                return Ok(deny(ctx, &cfg));
            }
            history(ctx, &cfg, &words);
        }
        Some("debug" | "perf" | "log") => {
            if !allowed(ctx, "grim.debug") {
                return Ok(deny(ctx, &cfg));
            }
            ctx.reply(cfg.render(
                "%prefix% &cNot available: Horizon's native anticheat has no prediction debug output (see its logs/anticheat.log)",
                &[],
            ));
        }
        Some(_) => ctx.reply(cfg.render("%prefix% &cUnknown subcommand. Try /grim help", &[])),
    }
    Ok(())
}

/// `/grim history <player> [page]` and `/grim history <player> session <n>`.
fn history(ctx: &mut Ctx, cfg: &Config, words: &[&str]) {
    let Some(name) = words.first() else {
        return ctx.reply(cfg.say("console-specify-target", &[]));
    };
    let Some((uuid, name)) = ctx.uuid_for_name(name) else {
        return ctx.reply(cfg.say("grim-history-unknown-player", &[("player", name)]));
    };
    // What waits in memory is part of the history too.
    flush(ctx);
    let text = history_path(ctx)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let sessions = logic::sessions(&text, uuid);
    if sessions.is_empty() {
        return ctx.reply(cfg.say("grim-history-no-sessions", &[("player", &name)]));
    }
    let now = hplug::now_ms();
    let online_session = state().sessions.get(&uuid).copied();
    let summary = |s: &logic::SessionSummary, ordinal: usize| -> Vec<(String, String)> {
        let unique: HashSet<&str> = s.flags.iter().map(|f| f.1.as_str()).collect();
        let end = s.ended.unwrap_or(now);
        let crashed = s.ended.is_none() && online_session != Some(s.id);
        vec![
            ("player".into(), name.clone()),
            ("ordinal".into(), ordinal.to_string()),
            ("grim_version".into(), GRIM_VERSION.into()),
            ("server_name".into(), SERVER_NAME.into()),
            ("client_version".into(), protocol_name(s.protocol as i32)),
            ("client_brand".into(), "unknown".into()),
            (
                "duration".into(),
                logic::duration(end.saturating_sub(s.started)),
            ),
            (
                "timeago".into(),
                logic::time_ago(now.saturating_sub(s.started)),
            ),
            ("violations".into(), s.flags.len().to_string()),
            ("unique_checks".into(), unique.len().to_string()),
            (
                "crashed_marker".into(),
                if crashed {
                    cfg.render(&cfg.message("grim-history-crashed-marker"), &[])
                } else {
                    String::new()
                },
            ),
        ]
    };
    let refs = |v: &[(String, String)]| -> Vec<(String, String)> { v.to_vec() };
    if words.get(1) == Some(&"session") {
        let Some(n) = words.get(2).and_then(|n| n.parse::<usize>().ok()) else {
            return ctx.reply("§cUsage: /grim history <player> session <n>");
        };
        let Some(s) = n.checked_sub(1).and_then(|i| sessions.get(i)) else {
            return ctx.reply(cfg.say(
                "grim-history-session-not-found",
                &[("player", &name), ("ordinal", &n.to_string())],
            ));
        };
        let subs = summary(s, n);
        let sub_refs: Vec<(&str, &str)> =
            subs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for key in [
            "grim-history-detail-header",
            "grim-history-detail-meta1",
            "grim-history-detail-meta2",
            "grim-history-detail-violations-header",
        ] {
            ctx.reply(cfg.say(key, &sub_refs));
        }
        if s.flags.is_empty() {
            ctx.reply(cfg.say("grim-history-detail-empty", &[]));
        }
        for (t, check, vl, verbose) in s.flags.iter().take(50) {
            let offset = logic::duration(t.saturating_sub(s.started));
            let vl = vl.to_string();
            ctx.reply(cfg.say(
                "grim-history-detail-entry",
                &[
                    ("check", check),
                    ("offset", &offset),
                    ("vl", &vl),
                    ("verbose", verbose),
                ],
            ));
        }
        return;
    }
    let pages = sessions.len().div_ceil(PAGE);
    let page = words
        .get(1)
        .and_then(|p| p.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, pages);
    let (p, m) = (page.to_string(), pages.to_string());
    ctx.reply(cfg.say(
        "grim-history-header",
        &[("player", &name), ("page", &p), ("maxPages", &m)],
    ));
    for (i, s) in sessions
        .iter()
        .enumerate()
        .skip((page - 1) * PAGE)
        .take(PAGE)
    {
        let subs = refs(&summary(s, i + 1));
        let sub_refs: Vec<(&str, &str)> =
            subs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        ctx.reply(cfg.say("grim-history-session", &sub_refs));
    }
}

pub fn plugin() -> Plugin {
    Plugin::new("grimcompat")
        // plugin.yml: command grim (alias grimac); each subcommand has its own grim.* node, checked inside.
        .command("grim [sub:word] [rest:text]", 0, |ctx, args| {
            let sub = args.get(0).cloned();
            // `text` arrives split into words: the rest of the line is those words joined.
            let rest = args.rest(1);
            grim(ctx, sub.as_deref(), &rest)
        })
        .alias("grimac")
        .on_join(|ctx| {
            let Some(p) = ctx.try_player().cloned() else { return };
            let now = hplug::now_ms();
            let exempt = lists_perm(ctx, p.uuid, &p.name, "grim.exempt");
            // Operators and holders of grim.alerts.enable-on-join start with alerts on.
            let alerts = ctx.has_perm(p.uuid, &p.name, "grim.alerts.enable-on-join");
            {
                let mut s = state();
                s.names.insert(p.uuid, p.name.clone());
                s.sessions.insert(p.uuid, now);
                if exempt {
                    s.exempt.insert(p.uuid);
                }
                if alerts {
                    s.alerts.insert(p.uuid);
                }
                s.history.push(
                    json::json!({"e": "join", "t": now, "u": format!("{:032x}", p.uuid), "n": p.name, "s": now, "p": p.protocol})
                        .to_string(),
                );
            }
        })
        .on_quit(|ctx| {
            let Some(uuid) = ctx.player_uuid() else { return };
            let now = hplug::now_ms();
            let mut s = state();
            let name = s.names.remove(&uuid).unwrap_or_default();
            if let Some(session) = s.sessions.remove(&uuid) {
                s.history.push(
                    json::json!({"e": "quit", "t": now, "u": format!("{uuid:032x}"), "n": name, "s": session}).to_string(),
                );
            }
            s.alerts.remove(&uuid);
            s.verbose.remove(&uuid);
            s.brands.remove(&uuid);
            s.exempt.remove(&uuid);
            s.violations.remove(&uuid);
            s.spectating.remove(&uuid);
        })
        .on_anticheat_flag(flagged)
        .every(1, deliver)
        .every(20, |ctx| flush(ctx))
        .on_stop(|ctx| flush(ctx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_flips_membership() {
        let mut set = HashSet::new();
        assert!(toggle(&mut set, 1));
        assert!(!toggle(&mut set, 1));
        assert!(set.is_empty());
    }

    #[test]
    fn protocol_names() {
        assert_eq!(protocol_name(777), "26.3");
        assert_eq!(protocol_name(0), "unknown");
        assert_eq!(protocol_name(774), "protocol 774");
    }

    #[test]
    fn the_help_has_the_prod_commands() {
        let help = HELP.join("\n");
        for sub in [
            "alerts", "brands", "profile", "reload", "spectate", "verbose", "history",
        ] {
            assert!(help.contains(&format!("/grim {sub}")), "{sub}");
        }
    }
}
