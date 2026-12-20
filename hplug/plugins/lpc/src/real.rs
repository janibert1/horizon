//! Port of LPC 3.7.2 (PM2; live jar `LPC.jar`, depends on LuckPerms): chat colour rules and `/lpc reload|clear|debug`.
//! Horizon's `perms` plugin (the LuckPerms stand-in) already puts the prefix, nickname and suffix into the name every chat
//! line shows (`<[Owner] Jan> text`); LPC adds what that does not: `lpc.colorcodes` / `lpc.rgbcodes` handling of the
//! message text (`&a`, `&#rrggbb`: allowed, or stripped), the `{message-color}` meta, `/lpc clear` and `/lpc debug`.
//! NOT possible: the Paper line shape `[Owner] Jan: text` - the engine renders chat as `<name> text`
//! (`chat.type.text`), a plugin can only replace the text part (hook `chat_decorate`), see docs/lanes/lpc.md.
//! Data: `config/hplug/lpc.json` (`config`: config.yml tree, imported from `plugins/LPC/config.yml`; `/lpc reload` imports again).
use crate::logic::{self, Who};
use hplug::json::{Map, Value, json as j};
use hplug::{Args, CmdResult, Ctx, Message, Plugin};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

const DEFAULT_CONFIG: &str = include_str!("../defaults/config.yml");
/// (colorcodes, rgbcodes, message-color meta, cached `{message-color}` is wanted) per online player
static FLAGS: Mutex<Option<HashMap<u128, (bool, bool, String)>>> = Mutex::new(None);

fn defaults() -> Value {
    serde_yaml::from_str(DEFAULT_CONFIG).unwrap_or(Value::Null)
}
fn config(ctx: &Ctx) -> Value {
    let mut c = defaults();
    if let Some(Value::Object(s)) = ctx.get("config") {
        for (k, v) in s {
            c[k] = v;
        }
    }
    c
}
fn import(ctx: &mut Ctx) -> bool {
    let live = ctx
        .server_dir()
        .map(|d| d.join("plugins").join("LPC").join("config.yml"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_yaml::from_str::<Value>(&t).ok());
    let found = live.is_some();
    let _ = ctx.set("config", live.unwrap_or_else(|| Value::Object(Map::new())));
    let _ = ctx.set("imported", j!(true));
    found
}
fn ensure(ctx: &mut Ctx) {
    if ctx.get("imported").is_none() {
        let found = import(ctx);
        ctx.log(format!(
            "first start: configuration {}",
            if found {
                "imported from plugins/LPC/config.yml"
            } else {
                "created from the jar defaults"
            }
        ));
    }
}
/// `player.hasPermission(node)` for a node whose Bukkit default is false: only an explicit grant counts (ops too).
fn explicit(ctx: &Ctx, uuid: u128, name: &str, node: &str) -> bool {
    let v = hplug::read_permissions(&*ctx.host);
    let env = hplug::perm_env_for(&*ctx.host, &v, uuid);
    hplug::with_perm_env(env, || hplug::perm_verdict(&v, uuid, name, node)).unwrap_or(false)
}
fn prefix_of(ctx: &Ctx, perms: &Value, uuid: u128, name: &str) -> Option<String> {
    let env = hplug::perm_env_for(&*ctx.host, perms, uuid);
    hplug::with_perm_env(env, || hplug::player_prefix(perms, uuid, name))
}
fn refresh(ctx: &mut Ctx) {
    let cfg = config(ctx);
    let uses = cfg["chat-format"]
        .as_str()
        .is_some_and(|f| f.contains("{message-color}"))
        || cfg["group-formats"].as_object().is_some_and(|g| {
            g.values()
                .any(|v| v.as_str().is_some_and(|f| f.contains("{message-color}")))
        });
    WANTS_COLOR.store(uses, std::sync::atomic::Ordering::Relaxed);
    let mut m = HashMap::new();
    for p in ctx.online() {
        let color = explicit(ctx, p.uuid, &p.name, "lpc.colorcodes");
        let rgb = explicit(ctx, p.uuid, &p.name, "lpc.rgbcodes");
        let mc = ctx
            .perm_meta(p.uuid, &p.name, "message-color")
            .unwrap_or_default();
        m.insert(p.uuid, (color, rgb, mc));
    }
    *FLAGS.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
}
fn text(s: &str) -> Message {
    let mut out = Message::empty();
    for (run, colour) in logic::runs(s) {
        out.push(match colour {
            Some(c) => Message::colored(run, c),
            None => Message::literal(run),
        });
    }
    out
}
/// `chat_decorate`: the message text of a line, processed by the sender's colour permissions.
fn decorate(player: u128, message: &str, cfg_wants_color: bool) -> Option<Message> {
    let (color, rgb, mc) = FLAGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&player).cloned())
        .unwrap_or_default();
    let mut processed = logic::process_message(message, color, rgb);
    if cfg_wants_color && !mc.is_empty() {
        processed = format!("{}{processed}", logic::colorize(&logic::translate_hex(&mc)));
    }
    if processed == message {
        return None;
    }
    Some(text(&processed))
}

// ---------------- commands ----------------
fn can(ctx: &Ctx, node: &str) -> bool {
    match ctx.try_player() {
        None => true,
        Some(p) => p.permission >= 2 || explicit(ctx, p.uuid, &p.name, node),
    }
}
fn say(ctx: &mut Ctx, s: &str) {
    ctx.reply(logic::colorize(s));
}
/// groups of the player with inheritance, for the `debug` listing
fn group_chain(perms: &Value, uuid: u128, name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut stack = hplug::player_groups(perms, uuid, name);
    while let Some(g) = stack.pop() {
        if out.contains(&g) || out.len() > 64 {
            continue;
        }
        if let Some(inh) = perms["groups"][&g]["inherit"].as_array() {
            stack.extend(inh.iter().filter_map(|x| x.as_str().map(str::to_owned)));
        }
        out.push(g);
    }
    out
}
fn by_weight(
    perms: &Value,
    groups: &[String],
    key: &str,
) -> BTreeMap<std::cmp::Reverse<i64>, String> {
    let mut m = BTreeMap::new();
    for g in groups {
        let gv = &perms["groups"][g];
        if let Some(p) = gv[key].as_str() {
            m.insert(
                std::cmp::Reverse(gv["weight"].as_i64().unwrap_or(0)),
                p.to_owned(),
            );
        }
    }
    m
}
fn run(ctx: &mut Ctx, args: &Args) -> CmdResult {
    ensure(ctx);
    let line = args.0.join(" ");
    let a: Vec<&str> = line.split_whitespace().collect();
    match (a.first().copied(), a.len()) {
        (Some("reload"), 1) if can(ctx, "lpc.reload") => {
            import(ctx);
            say(ctx, "&aLPC has been reloaded.");
        }
        (Some("clear"), 1) if can(ctx, "lpc.clearchat") => {
            let msg = config(ctx)["clear-chat-message"]
                .as_str()
                .unwrap_or("&7Chat has been cleared by a staff member.")
                .to_owned();
            for p in ctx.online() {
                for _ in 0..100 {
                    ctx.tell(p.uuid, " ");
                }
            }
            ctx.broadcast(logic::colorize(&msg));
        }
        (Some("debug"), 2) if can(ctx, "lpc.debug") => {
            let Some(t) = ctx.find_online(a[1]) else {
                say(ctx, "&cPlayer not found.");
                return Ok(());
            };
            let perms = hplug::read_permissions(&*ctx.host);
            let groups = group_chain(&perms, t.uuid, &t.name);
            let primary = hplug::player_groups(&perms, t.uuid, &t.name)
                .first()
                .cloned()
                .unwrap_or_else(|| "default".into());
            let prefixes = by_weight(&perms, &groups, "prefix");
            let suffixes = by_weight(&perms, &groups, "suffix");
            let own_prefix = ctx.perm_meta(t.uuid, &t.name, "prefix");
            let prefix = prefix_of(ctx, &perms, t.uuid, &t.name).or(own_prefix);
            let suffix = ctx.perm_meta(t.uuid, &t.name, "suffix");
            let uc = ctx.perm_meta(t.uuid, &t.name, "username-color");
            let mc = ctx.perm_meta(t.uuid, &t.name, "message-color");
            let none = "&cnone".to_owned();
            say(ctx, &format!("&6&lLPC Debug: &f{}", t.name));
            say(ctx, &format!("&7Primary Group: &f{primary}"));
            say(
                ctx,
                &format!("&7Prefix: &f{}", prefix.unwrap_or_else(|| none.clone())),
            );
            say(
                ctx,
                &format!("&7Suffix: &f{}", suffix.unwrap_or_else(|| none.clone())),
            );
            say(ctx, "&7All Prefixes (by weight):");
            for (w, p) in &prefixes {
                say(ctx, &format!("  &7[{}] &f{p}", w.0));
            }
            say(ctx, "&7All Suffixes (by weight):");
            for (w, p) in &suffixes {
                say(ctx, &format!("  &7[{}] &f{p}", w.0));
            }
            say(
                ctx,
                &format!("&7Username-color: &f{}", uc.unwrap_or_else(|| none.clone())),
            );
            say(ctx, &format!("&7Message-color: &f{}", mc.unwrap_or(none)));
            let cfg = config(ctx);
            let gf = cfg["group-formats"][&primary].is_string();
            say(
                ctx,
                &format!(
                    "&7Group format: &f{}",
                    if gf {
                        format!("group-formats.{primary}")
                    } else {
                        "chat-format (default)".into()
                    }
                ),
            );
            let who = Who {
                prefix: prefix_of(ctx, &perms, t.uuid, &t.name).unwrap_or_default(),
                suffix: ctx.perm_meta(t.uuid, &t.name, "suffix").unwrap_or_default(),
                name: t.name.clone(),
                displayname: t.name.clone(),
                world: t.dimension.clone(),
                ..Default::default()
            };
            ctx.reply(format!(
                "§7Paper format would show: §f{}",
                logic::pick_format_render(&cfg, &primary, &who)
            ));
            say(ctx, "&7PAPI: &cnot found");
            let (c1, c2) = (
                explicit(ctx, t.uuid, &t.name, "lpc.colorcodes"),
                explicit(ctx, t.uuid, &t.name, "lpc.rgbcodes"),
            );
            say(ctx, &format!("&7Has lpc.colorcodes: &f{c1}"));
            say(ctx, &format!("&7Has lpc.rgbcodes: &f{c2}"));
        }
        _ => return Err("Usage: /lpc <reload|clear|debug>".into()),
    }
    Ok(())
}
pub fn plugin() -> Plugin {
    Plugin::new("lpc")
        .command("lpc [args:text]", 0, run)
        .on_join(|ctx| {
            ensure(ctx);
            refresh(ctx);
        })
        .every(20, refresh)
        .on_chat_decorate(|c| {
            // `{message-color}` only matters when the configured format uses it; the cache cannot read the config (no Host)
            decorate(
                c.player,
                c.message,
                WANTS_COLOR.load(std::sync::atomic::Ordering::Relaxed),
            )
        })
}
static WANTS_COLOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
