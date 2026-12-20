//! Port of VillagerLogger 1.0 (nl.jdries.villagerlogger, Jan's own plugin): records every villager a player kills and
//! `/vill <player> <time>` (`villagerlogger.restore`, default op -> level 2) brings them back with their trades.
//!
//! * Death record (Paper `EntityDeathEvent`, MONITOR): id, killerName, timestamp, world, x y z yaw pitch, profession,
//!   villagerType, villagerLevel, villagerExperience, adult, customName, recipes[ingredients, result, uses, maxUses,
//!   experienceReward, priceMultiplier, specialPrice, demand, villagerExperience, ignoreDiscounts], restored. Only deaths
//!   with a player killer are recorded. The file is `deaths.json`, a pretty-printed array, same field names as the jar.
//! * Items in a record are Java-serialized Bukkit stacks (base64) in the jar's own file; they are read here
//!   (`javaser.rs`) so the 293 records of the live file restore. Records this plugin writes keep SNBT texts in the
//!   same fields and add `"nbt"`: the dying villager's whole saved data, used first when restoring.
//! * `/vill`: usage / time errors / "No unrestored ..." / "Restoring N villager(s)..." / "Restored N villager(s)
//!   killed by P in the last T." (+ failures) exactly as the jar's texts; `restored` is set when the villager exists.
//!
//! Differences (docs/lanes/villagerlogger.md): Horizon summons only into loaded chunks, so a record whose chunk is
//! empty is force-loaded (`forceload`), summoned a few ticks later and reported by a second line; the killer is the
//! player the engine names for the death (last hit), the jar's `getKiller()`.
mod javaser;

use horizon_world::nbt::{Compound, JavaString, Tag, parse_snbt};
use hplug::{Ctx, Plugin, item_from_snbt, json, now_ms};
use json::{Value, json as j};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

const RED: &str = "§c";
const YELLOW: &str = "§e";
const AQUA: &str = "§b";
const GREEN: &str = "§a";

/// Paper's world names for the three vanilla dimensions (what the jar wrote in `world`).
pub fn world_name(dim: &str) -> &str {
    match dim {
        "minecraft:the_nether" => "world_nether",
        "minecraft:the_end" => "world_the_end",
        _ => "world",
    }
}
pub fn dimension_of(world: &str) -> Option<&'static str> {
    match world {
        "world" => Some("minecraft:overworld"),
        "world_nether" => Some("minecraft:the_nether"),
        "world_the_end" => Some("minecraft:the_end"),
        _ => None,
    }
}
/// `VillagerRestoreCommand.parseTime`: `^(\d+)([smhd])$`, lowercased; milliseconds or -1.
pub fn parse_time(input: &str) -> i64 {
    let t = input.to_lowercase();
    let Some(unit) = t.chars().last() else {
        return -1;
    };
    let digits = &t[..t.len() - unit.len_utf8()];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return -1;
    }
    let Ok(n) = digits.parse::<i64>() else {
        return -1;
    };
    let mul = match unit {
        's' => 1000,
        'm' => 60_000,
        'h' => 3_600_000,
        'd' => 86_400_000,
        _ => return -1,
    };
    n.saturating_mul(mul)
}
/// `getByKillerSince`: killer equalsIgnoreCase, timestamp >= since, not restored. Indexes into `records`.
pub fn select(records: &[Value], killer: &str, since: i64) -> Vec<usize> {
    records
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r["killerName"]
                .as_str()
                .is_some_and(|k| k.eq_ignore_ascii_case(killer))
                && r["timestamp"].as_i64().unwrap_or(0) >= since
                && !r["restored"].as_bool().unwrap_or(false)
        })
        .map(|(i, _)| i)
        .collect()
}

fn paths(ctx: &Ctx) -> Option<(PathBuf, PathBuf)> {
    let dir = ctx
        .host
        .config_dir()
        .ok()?
        .join("hplug")
        .join("villagerlogger");
    let legacy = ctx
        .server_dir()?
        .join("plugins")
        .join("VillagerLogger")
        .join("deaths.json");
    Some((dir.join("deaths.json"), legacy))
}
static RECORDS: Mutex<Option<Vec<Value>>> = Mutex::new(None);
fn with_records<R>(ctx: &Ctx, f: impl FnOnce(&mut Vec<Value>) -> R) -> R {
    let mut g = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(load(ctx));
    }
    f(g.as_mut().unwrap())
}
fn load(ctx: &Ctx) -> Vec<Value> {
    let Some((file, legacy)) = paths(ctx) else {
        return vec![];
    };
    for p in [&file, &legacy] {
        if let Ok(t) = std::fs::read_to_string(p)
            && let Ok(Value::Array(a)) = hplug::json::from_str::<Value>(&t)
        {
            ctx.log(format!(
                "VillagerLogger enabled - {} records loaded ({}).",
                a.len(),
                p.display()
            ));
            return a;
        }
    }
    ctx.log("VillagerLogger enabled - 0 records loaded.");
    vec![]
}
fn save(ctx: &Ctx, records: &[Value]) {
    let Some((file, _)) = paths(ctx) else { return };
    let _ = std::fs::create_dir_all(file.parent().unwrap());
    match hplug::json::to_string_pretty(records) {
        Ok(t) => {
            // write-then-rename: a crash never leaves half a 1.7 MB file
            let tmp = file.with_extension("json.tmp");
            if std::fs::write(&tmp, t)
                .and_then(|_| std::fs::rename(&tmp, &file))
                .is_err()
            {
                ctx.log("Failed to save villager records");
            }
        }
        Err(e) => ctx.log(format!("Failed to save villager records: {e}")),
    }
}

// ---- reading a dying villager ----
fn get<'a>(c: &'a Compound, k: &str) -> Option<&'a Tag> {
    c.get(&JavaString::from(k))
}
fn num(t: Option<&Tag>) -> f64 {
    match t {
        Some(Tag::Byte(v)) => *v as f64,
        Some(Tag::Short(v)) => *v as f64,
        Some(Tag::Int(v)) => *v as f64,
        Some(Tag::Long(v)) => *v as f64,
        Some(Tag::Float(b)) => f32::from_bits(*b) as f64,
        Some(Tag::Double(b)) => f64::from_bits(*b),
        _ => 0.0,
    }
}
fn string(t: Option<&Tag>) -> Option<String> {
    match t {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}
fn list_f(t: Option<&Tag>) -> Vec<f64> {
    match t {
        Some(Tag::List(l)) => l.iter().map(|x| num(Some(x))).collect(),
        _ => vec![],
    }
}
fn short_name(id: &str) -> String {
    id.rsplit(':').next().unwrap_or(id).to_uppercase()
}
fn item_text(c: &Compound) -> String {
    // an offer's stack compound as the same SNBT item_to_snbt writes
    horizon_world::snbt_text::to_snbt(&Tag::Compound(c.clone()))
}
fn custom_name_json(t: &Tag) -> String {
    match t {
        Tag::String(s) => s.to_string_lossy(),
        other => horizon_world::snbt_text::to_snbt(other),
    }
}

/// The record the jar would write for this villager's saved data. `nbt_text` keeps the whole data for restoring.
pub fn record_from_nbt(
    nbt: &Compound,
    killer: &str,
    dim: &str,
    id: &str,
    now: u64,
    full: Option<String>,
) -> Value {
    let pos = list_f(get(nbt, "Pos"));
    let rot = list_f(get(nbt, "Rotation"));
    let vd = match get(nbt, "VillagerData") {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    };
    let prof = vd
        .and_then(|c| string(get(c, "profession")))
        .map(|p| short_name(&p))
        .unwrap_or_else(|| "NONE".into());
    let ty = vd
        .and_then(|c| string(get(c, "type")))
        .map(|p| short_name(&p))
        .unwrap_or_else(|| "PLAINS".into());
    let level = vd.map(|c| num(get(c, "level")) as i64).unwrap_or(1);
    let mut recipes = vec![];
    if let Some(Tag::Compound(o)) = get(nbt, "Offers")
        && let Some(Tag::List(rs)) = get(o, "Recipes")
    {
        for r in rs {
            let Tag::Compound(r) = r else { continue };
            let mut ingredients = vec![];
            for k in ["buy", "buyB"] {
                if let Some(Tag::Compound(b)) = get(r, k)
                    && string(get(b, "id")).is_some_and(|i| i != "minecraft:air")
                {
                    ingredients.push(item_text(b));
                }
            }
            let Some(Tag::Compound(sell)) = get(r, "sell") else {
                continue;
            };
            recipes.push(j!({
                "ingredients": ingredients,
                "result": item_text(sell),
                "uses": num(get(r, "uses")) as i64,
                "maxUses": num(get(r, "maxUses")) as i64,
                "experienceReward": num(get(r, "rewardExp")) != 0.0,
                "priceMultiplier": num(get(r, "priceMultiplier")),
                "specialPrice": num(get(r, "specialPrice")) as i64,
                "demand": num(get(r, "demand")) as i64,
                "villagerExperience": num(get(r, "xp")) as i64,
                "ignoreDiscounts": false,
            }));
        }
    }
    let mut rec = j!({
        "id": id,
        "killerName": killer,
        "timestamp": now,
        "world": world_name(dim),
        "x": pos.first().copied().unwrap_or(0.0),
        "y": pos.get(1).copied().unwrap_or(0.0),
        "z": pos.get(2).copied().unwrap_or(0.0),
        "yaw": rot.first().copied().unwrap_or(0.0),
        "pitch": rot.get(1).copied().unwrap_or(0.0),
        "profession": prof,
        "villagerType": ty,
        "villagerLevel": level,
        "villagerExperience": num(get(nbt, "Xp")) as i64,
        "adult": num(get(nbt, "Age")) >= 0.0,
        "recipes": recipes,
        "restored": false,
    });
    let m = rec.as_object_mut().unwrap();
    if let Some(n) = get(nbt, "CustomName") {
        m.insert("customName".into(), Value::String(custom_name_json(n)));
    }
    if let Some(f) = full {
        m.insert("nbt".into(), Value::String(f));
    }
    rec
}

fn new_id(ctx: &Ctx) -> String {
    // Java: UUID.randomUUID(); version-4 shaped id from the clock and a counter (no rand dependency)
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut x = now_ms() as u128 * 0x9e37_79b9_7f4a_7c15
        + n as u128 * 0x1234_5678_9abc_def1
        + ctx.tick() as u128;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd_u128 | 1);
    x ^= x >> 29;
    let mut b = x.to_be_bytes();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    hplug::uuid_dashed(u128::from_be_bytes(b))
}

// ---- restoring ----
fn item_of(text: &str) -> Option<String> {
    // a Java-serialized stack (the jar's file) or an SNBT item (ours)
    if text.starts_with("rO0AB") {
        javaser::item_snbt(text).ok()
    } else if item_from_snbt(text).is_some() {
        Some(text.to_owned())
    } else {
        None
    }
}
/// The villager's data as SNBT, from a record: its saved `nbt` when present, else rebuilt from the fields.
pub fn villager_snbt(r: &Value, log: &mut Vec<String>) -> String {
    if let Some(n) = r["nbt"].as_str() {
        return n.to_owned();
    }
    let rid = r["id"].as_str().unwrap_or("?");
    let prof = match r["profession"].as_str().unwrap_or("NONE") {
        p if hplug_profession(p) => p.to_lowercase(),
        p => {
            log.push(format!("Unknown profession '{p}', defaulting to NONE."));
            "none".into()
        }
    };
    let ty = match r["villagerType"].as_str().unwrap_or("PLAINS") {
        t if [
            "desert", "jungle", "plains", "savanna", "snow", "swamp", "taiga",
        ]
        .contains(&t.to_lowercase().as_str()) =>
        {
            t.to_lowercase()
        }
        t => {
            log.push(format!(
                "Unknown villager type '{t}', defaulting to PLAINS."
            ));
            "plains".into()
        }
    };
    let level = r["villagerLevel"].as_i64().unwrap_or(1).clamp(1, 5);
    let mut s = format!(
        "{{VillagerData:{{profession:\"minecraft:{prof}\",type:\"minecraft:{ty}\",level:{level}}},Xp:{},Age:{},Rotation:[{}f,{}f]",
        r["villagerExperience"].as_i64().unwrap_or(0),
        if r["adult"].as_bool().unwrap_or(true) {
            0
        } else {
            -24000
        },
        r["yaw"].as_f64().unwrap_or(0.0),
        r["pitch"].as_f64().unwrap_or(0.0),
    );
    if let Some(cn) = r["customName"].as_str() {
        // the jar stored Gson component JSON; a plain-text or JSON string component is valid NBT as is
        let escaped = cn.replace('\\', "\\\\").replace('\'', "\\'");
        s.push_str(&format!(",CustomName:'{escaped}',CustomNameVisible:1b"));
    }
    let mut recipes = vec![];
    for rec in r["recipes"].as_array().into_iter().flatten() {
        let ing: Vec<String> = rec["ingredients"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str())
            .filter_map(item_of)
            .collect();
        let Some(res) = rec["result"].as_str().and_then(item_of) else {
            log.push(format!(
                "Skipping recipe for villager {rid}: unreadable result"
            ));
            continue;
        };
        if ing.is_empty() {
            log.push(format!("Skipping recipe for villager {rid}: no ingredient"));
            continue;
        }
        let mut t = format!("{{buy:{}", ing[0]);
        if let Some(b) = ing.get(1) {
            t.push_str(&format!(",buyB:{b}"));
        }
        t.push_str(&format!(
            ",sell:{res},uses:{},maxUses:{},rewardExp:{}b,specialPrice:{},demand:{},priceMultiplier:{}f,xp:{}}}",
            rec["uses"].as_i64().unwrap_or(0),
            rec["maxUses"].as_i64().unwrap_or(12),
            rec["experienceReward"].as_bool().unwrap_or(true) as i8,
            rec["specialPrice"].as_i64().unwrap_or(0),
            rec["demand"].as_i64().unwrap_or(0),
            rec["priceMultiplier"].as_f64().unwrap_or(0.0),
            rec["villagerExperience"].as_i64().unwrap_or(0),
        ));
        recipes.push(t);
    }
    if !recipes.is_empty() {
        s.push_str(&format!(",Offers:{{Recipes:[{}]}}", recipes.join(",")));
    }
    s.push('}');
    s
}
fn hplug_profession(p: &str) -> bool {
    [
        "NONE",
        "ARMORER",
        "BUTCHER",
        "CARTOGRAPHER",
        "CLERIC",
        "FARMER",
        "FISHERMAN",
        "FLETCHER",
        "LEATHERWORKER",
        "LIBRARIAN",
        "MASON",
        "NITWIT",
        "SHEPHERD",
        "TOOLSMITH",
        "WEAPONSMITH",
    ]
    .contains(&p.to_uppercase().as_str())
}
/// Compound for `Host::summon`: the villager's data without identity/position keys, with the spawn position and a
/// tag so a re-run can tell restored villagers.
pub fn summon_compound(snbt: &str) -> Option<Compound> {
    let (Tag::Compound(mut c), _) = parse_snbt(snbt).ok()? else {
        return None;
    };
    // identity and the state of dying: a villager saved at its death is brought back alive
    for k in [
        "UUID",
        "Pos",
        "Motion",
        "id",
        "Brain",
        "DeathTime",
        "HurtTime",
        "HurtByTimestamp",
        "Fire",
        "FallDistance",
        "active_effects",
        "AbsorptionAmount",
    ] {
        c.remove(&JavaString::from(k));
    }
    c.insert(JavaString::from("Health"), Tag::Float(20.0f32.to_bits()));
    Some(c)
}

fn restore(ctx: &mut Ctx, args: &hplug::Args) -> hplug::CmdResult {
    let sender = ctx.player_uuid();
    let say = |ctx: &mut Ctx, m: String| ctx.reply(m);
    if args.len() < 2 {
        say(
            ctx,
            format!("{RED}Usage: /vill <player> <time>  (e.g. /vill Azer001 1h)"),
        );
        return Ok(());
    }
    let (player, time) = (args.get(0).unwrap().clone(), args.get(1).unwrap().clone());
    let millis = parse_time(&time);
    if millis < 0 {
        say(
            ctx,
            format!("{RED}Invalid time format. Use: 30s, 5m, 2h, 1d"),
        );
        return Ok(());
    }
    let since = now_ms() as i64 - millis;
    let picked: Vec<(String, Value)> = with_records(ctx, |rs| {
        select(rs, &player, since)
            .into_iter()
            .map(|i| (rs[i]["id"].as_str().unwrap_or("").to_owned(), rs[i].clone()))
            .collect()
    });
    if picked.is_empty() {
        say(
            ctx,
            format!("{YELLOW}No unrestored villager kills found for {player} in the last {time}."),
        );
        return Ok(());
    }
    say(
        ctx,
        format!("{AQUA}Restoring {} villager(s)...", picked.len()),
    );
    let (mut restored, mut failed, mut queued) = (0, 0, 0);
    for (id, rec) in picked {
        let Some(dim) = dimension_of(rec["world"].as_str().unwrap_or("")) else {
            ctx.log(format!(
                "Cannot restore villager {id}: world '{}' not loaded.",
                rec["world"].as_str().unwrap_or("")
            ));
            failed += 1;
            continue;
        };
        let mut notes = vec![];
        let snbt = villager_snbt(&rec, &mut notes);
        for n in notes {
            ctx.log(n);
        }
        let Some(mut nbt) = summon_compound(&snbt) else {
            ctx.log(format!("Failed to spawn villager {id}: unreadable data"));
            failed += 1;
            continue;
        };
        let (x, y, z) = (
            rec["x"].as_f64().unwrap_or(0.0),
            rec["y"].as_f64().unwrap_or(0.0),
            rec["z"].as_f64().unwrap_or(0.0),
        );
        let rot = Tag::List(vec![
            Tag::Float((rec["yaw"].as_f64().unwrap_or(0.0) as f32).to_bits()),
            Tag::Float((rec["pitch"].as_f64().unwrap_or(0.0) as f32).to_bits()),
        ]);
        nbt.insert(JavaString::from("Rotation"), rot);
        if ctx
            .host
            .summon(dim, "minecraft:villager", [x, y, z], nbt.clone())
            .is_some()
        {
            mark_restored(ctx, &id);
            restored += 1;
            continue;
        }
        // the chunk is not loaded: Paper's `loc.getChunk().load(true)`. Force-load it, summon a few ticks later.
        let (cx, cz) = ((x.floor() as i32) >> 4, (z.floor() as i32) >> 4);
        ctx.console(format!(
            "execute in {dim} run forceload add {} {}",
            cx * 16,
            cz * 16
        ));
        queued += 1;
        let (id2, dim2) = (id.clone(), dim.to_owned());
        ctx.run_later(10, move |c| {
            let ok = c
                .host
                .summon(&dim2, "minecraft:villager", [x, y, z], nbt.clone())
                .is_some();
            if ok {
                mark_restored(c, &id2);
                c.log(format!("restored villager {id2} (chunk was force-loaded)"));
            } else {
                c.log(format!(
                    "Failed to spawn villager {id2}: chunk {cx},{cz} would not load"
                ));
            }
            if let Some(s) = sender {
                c.tell(
                    s,
                    format!(
                        "{}{} villager {id2} {}",
                        if ok { GREEN } else { RED },
                        if ok { "Restored" } else { "Failed:" },
                        if ok { "(late)" } else { "- check console" }
                    ),
                );
            }
            c.console(format!(
                "execute in {dim2} run forceload remove {} {}",
                cx * 16,
                cz * 16
            ));
        });
    }
    let mut msg = format!("Restored {restored} villager(s) killed by {player} in the last {time}.");
    if queued > 0 {
        msg.push_str(&format!(" ({queued} more in unloaded chunks, loading)"));
    }
    if failed > 0 {
        msg.push_str(&format!(" ({failed} failed \u{2014} check console)"));
    }
    say(
        ctx,
        format!(
            "{}{msg}",
            if restored > 0 || queued > 0 {
                GREEN
            } else {
                RED
            }
        ),
    );
    Ok(())
}
fn mark_restored(ctx: &mut Ctx, id: &str) {
    with_records(ctx, |rs| {
        if let Some(r) = rs.iter_mut().find(|r| r["id"].as_str() == Some(id)) {
            r["restored"] = Value::Bool(true);
        }
    });
    flush(ctx);
}
fn flush(ctx: &Ctx) {
    let snapshot = with_records(ctx, |rs| rs.clone());
    save(ctx, &snapshot);
}

static PENDING: Mutex<Option<HashMap<u32, (Compound, String)>>> = Mutex::new(None);

pub fn plugin() -> Plugin {
    Plugin::new("villagerlogger")
        .command("vill [player:word] [time:word]", 2, restore)
        // EntityDeathEvent: a villager dies with a player killer. The hook comes before the loot: read the saved data
        // now. A death with no killer named is parked for `on_loot` (the engine names the last attacker there).
        .on_mob_death(|ctx, d| {
            if d.kind != "minecraft:villager" {
                return false;
            }
            let Some(e) = ctx.host.entity(d.entity) else {
                return false;
            };
            let Some(nbt) = e.nbt(ctx.host) else {
                return false;
            };
            let full = horizon_world::snbt_text::to_snbt(&Tag::Compound(nbt.clone()));
            if let Some(k) = d
                .attacker_player
                .and_then(|k| ctx.online().into_iter().find(|p| p.uuid == k))
            {
                finish(ctx, &nbt, &k.name, &k.dimension, full);
            } else {
                let mut g = PENDING.lock().unwrap_or_else(|x| x.into_inner());
                g.get_or_insert_with(HashMap::new)
                    .insert(d.entity, (nbt, full));
            }
            false
        })
        .on_loot(|ctx, l, _drops| {
            let Some((id, "minecraft:villager")) = l.entity.as_ref().map(|(i, k)| (*i, k.as_str()))
            else {
                return;
            };
            let parked = PENDING
                .lock()
                .unwrap_or_else(|x| x.into_inner())
                .as_mut()
                .and_then(|m| m.remove(&id));
            let (Some((nbt, full)), Some(p)) = (parked, l.player) else {
                return;
            };
            let Some(k) = ctx.online().into_iter().find(|o| o.uuid == p) else {
                return;
            };
            finish(ctx, &nbt, &k.name, &l.dimension, full);
        })
        .every(200, |_| {
            // parked deaths nobody claimed (no player killer): the jar drops them too
            PENDING.lock().unwrap_or_else(|x| x.into_inner()).take();
        })
}

fn finish(ctx: &mut Ctx, nbt: &Compound, killer: &str, dim: &str, full: String) {
    let id = new_id(ctx);
    let rec = record_from_nbt(nbt, killer, dim, &id, now_ms(), Some(full));
    with_records(ctx, |rs| rs.push(rec));
    flush(ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_time_is_the_jars_pattern() {
        assert_eq!(parse_time("30s"), 30_000);
        assert_eq!(parse_time("5m"), 300_000);
        assert_eq!(parse_time("2H"), 7_200_000);
        assert_eq!(parse_time("1d"), 86_400_000);
        for bad in ["", "h", "1", "1w", "-1h", "1.5h", "1 h", "1hh", "h1"] {
            assert_eq!(parse_time(bad), -1, "{bad}");
        }
    }
    #[test]
    fn select_filters_killer_time_and_restored() {
        let rs = vec![
            j!({"killerName":"Azer001","timestamp":1000,"restored":false}),
            j!({"killerName":"azer001","timestamp":500,"restored":false}),
            j!({"killerName":"azer001","timestamp":2000,"restored":true}),
            j!({"killerName":"Other","timestamp":2000,"restored":false}),
        ];
        assert_eq!(select(&rs, "AZER001", 900), vec![0]);
        assert_eq!(select(&rs, "azer001", 0), vec![0, 1]);
    }
    #[test]
    fn rebuilds_a_toolsmith_from_the_live_file_shape() {
        // the record shape and the item strings are the live file's (a Cartographer with two trades, shortened)
        let paper = "rO0ABXNyABpvcmcuYnVra2l0LnV0aWwuaW8uV3JhcHBlcvJQR+zxEm8FAgABTAADbWFwdAAPTGphdmEvdXRpbC9NYXA7eHBzcgA1Y29tLmdvb2dsZS5jb21tb24uY29sbGVjdC5JbW11dGFibGVNYXAkU2VyaWFsaXplZEZvcm0AAAAAAAAAAAIAAkwABGtleXN0ABJMamF2YS9sYW5nL09iamVjdDtMAAZ2YWx1ZXNxAH4ABHhwdXIAE1tMamF2YS5sYW5nLk9iamVjdDuQzlifEHMpbAIAAHhwAAAABXQAAj09dAALRGF0YVZlcnNpb250AAJpZHQABWNvdW50dAAOc2NoZW1hX3ZlcnNpb251cQB+AAYAAAAFdAAeb3JnLmJ1a2tpdC5pbnZlbnRvcnkuSXRlbVN0YWNrc3IAEWphdmEubGFuZy5JbnRlZ2VyEuKgpPeBhzgCAAFJAAV2YWx1ZXhyABBqYXZhLmxhbmcuTnVtYmVyhqyVHQuU4IsCAAB4cAAAErZ0AA9taW5lY3JhZnQ6cGFwZXJzcQB+AA8AAAAYc3EAfgAPAAAAAQ==";
        let rec = j!({"id":"x","killerName":"k","timestamp":1,"world":"world","x":1.5,"y":64.0,"z":-3.5,"yaw":372.5,"pitch":0.0,
            "profession":"CARTOGRAPHER","villagerType":"DESERT","villagerLevel":9,"villagerExperience":7,"adult":false,
            "recipes":[{"ingredients":[paper],"result":paper,"uses":2,"maxUses":12,"experienceReward":true,
            "priceMultiplier":0.05,"specialPrice":0,"demand":1,"villagerExperience":2,"ignoreDiscounts":false}],"restored":false});
        let mut notes = vec![];
        let s = villager_snbt(&rec, &mut notes);
        assert!(notes.is_empty());
        assert!(
            s.contains(r#"profession:"minecraft:cartographer",type:"minecraft:desert",level:5"#),
            "{s}"
        ); // level clamped 1..5
        assert!(s.contains("Age:-24000"));
        assert!(s.contains(r#"buy:{id:"minecraft:paper",count:24}"#));
        assert!(s.contains("uses:2,maxUses:12,rewardExp:1b,specialPrice:0,demand:1"));
        let c = summon_compound(&s).expect("valid SNBT");
        assert!(c.contains_key(&JavaString::from("Offers")));
    }
    #[test]
    fn unknown_profession_falls_back_to_none() {
        let mut notes = vec![];
        let s = villager_snbt(
            &j!({"profession":"WIZARD","villagerType":"MARS","recipes":[]}),
            &mut notes,
        );
        assert!(s.contains(r#"profession:"minecraft:none",type:"minecraft:plains""#));
        assert_eq!(notes.len(), 2);
    }
    #[test]
    fn record_reads_villager_data() {
        let (Tag::Compound(c), _) = parse_snbt(
            r#"{Pos:[1.5d,64.0d,-3.5d],Rotation:[10.0f,5.0f],Xp:12,Age:0,VillagerData:{profession:"minecraft:librarian",type:"minecraft:snow",level:3},
            Offers:{Recipes:[{buy:{id:"minecraft:emerald",count:5},sell:{id:"minecraft:bookshelf",count:1},uses:1,maxUses:12,xp:5,priceMultiplier:0.05f,specialPrice:0,demand:2,rewardExp:1b}]}}"#,
        )
        .unwrap() else {
            panic!()
        };
        let r = record_from_nbt(&c, "Steve", "minecraft:the_nether", "id1", 99, None);
        assert_eq!(r["world"], "world_nether");
        assert_eq!(r["profession"], "LIBRARIAN");
        assert_eq!(r["villagerType"], "SNOW");
        assert_eq!(r["villagerLevel"], 3);
        assert_eq!(r["adult"], true);
        assert_eq!(r["recipes"][0]["maxUses"], 12);
        assert_eq!(r["recipes"][0]["villagerExperience"], 5);
        assert_eq!(r["recipes"][0]["experienceReward"], true);
        assert!(
            r["recipes"][0]["ingredients"][0]
                .as_str()
                .unwrap()
                .contains("minecraft:emerald")
        );
        assert_eq!(r["killerName"], "Steve");
        assert!(r.get("nbt").is_none());
    }

    /// Every item of a real deaths.json decodes and parses as an item (VL_LIVE_DEATHS=<path>, not run in CI).
    #[test]
    #[ignore]
    fn live_file_items_all_decode() {
        let Ok(path) = std::env::var("VL_LIVE_DEATHS") else {
            return;
        };
        let records: Vec<Value> =
            hplug::json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut n, mut bad) = (0, 0);
        for r in &records {
            let mut notes = vec![];
            let s = villager_snbt(r, &mut notes);
            assert!(summon_compound(&s).is_some(), "unparsable villager {s}");
            bad += notes.len();
            n += 1;
        }
        println!("{n} records, {bad} notes");
        assert_eq!(bad, 0);
    }
}
