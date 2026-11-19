//! CoreProtect parameter grammar. Values are bound parameters, never interpolated SQL.
use crate::{
    config::Config,
    data::{material, world_alias},
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub table: String,
    pub code: Option<i64>,
    pub permission: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Filter {
    pub users: Vec<String>,
    pub not_users: Vec<String>,
    pub since: i64,
    pub until: i64,
    pub time_specified: bool,
    pub world: Option<String>,
    pub center: Option<[i32; 3]>,
    pub radius: Option<[i32; 3]>,
    pub selection: bool,
    pub bounds: Option<([i32; 3], [i32; 3])>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub actions: Vec<Action>,
    pub page: usize,
    pub count: bool,
    pub preview: bool,
    pub verbose: bool,
    pub global: bool,
}
impl Filter {
    pub fn new(now: i64, world: Option<&str>, center: Option<[i32; 3]>) -> Self {
        Self {
            users: vec![],
            not_users: vec![],
            since: 0,
            until: now,
            time_specified: false,
            world: world.map(|w| world_alias(w).into()),
            center,
            radius: None,
            selection: false,
            bounds: None,
            include: vec![],
            exclude: vec![],
            actions: vec![],
            page: 1,
            count: false,
            preview: false,
            verbose: true,
            global: false,
        }
    }
    pub fn parse(
        words: &[String],
        now: i64,
        world: Option<&str>,
        center: Option<[i32; 3]>,
        config: &Config,
        mutation: bool,
    ) -> Result<Self, String> {
        let mut f = Self::new(now, world, center);
        let mut i = 0;
        let mut explicit_radius = false;
        while i < words.len() {
            let word = &words[i];
            i += 1;
            let (key, value) = if let Some((k, v)) = word.split_once(':') {
                let v = if v.is_empty() {
                    let v = words.get(i).ok_or("missing parameter value")?;
                    i += 1;
                    v.as_str()
                } else {
                    v
                };
                (k.to_ascii_lowercase(), v.to_owned())
            } else {
                match word.to_ascii_lowercase().as_str() {
                    "#count" | "#sum" | "count" | "sum" => {
                        f.count = true;
                        continue;
                    }
                    "#preview" | "preview" => {
                        f.preview = true;
                        continue;
                    }
                    "#verbose" | "#v" | "verbose" | "v" => {
                        f.verbose = true;
                        continue;
                    }
                    "#silent" => {
                        f.verbose = false;
                        continue;
                    }
                    "#global" => {
                        f.global = true;
                        f.world = None;
                        f.radius = None;
                        explicit_radius = true;
                        continue;
                    }
                    x if x.parse::<usize>().is_ok() => {
                        f.page = x.parse().map_err(|_| "invalid page")?;
                        continue;
                    }
                    _ => return Err(format!("unknown parameter: {word}")),
                }
            };
            match key.as_str() {
                "u" | "user" | "users" => {
                    for user in value.split(',').filter(|v| !v.is_empty()) {
                        if let Some(user) = user.strip_prefix('!') {
                            f.not_users.push(user.into());
                        } else {
                            f.users.push(user.into());
                        }
                    }
                }
                "t" | "time" => {
                    let times = value.split('-').collect::<Vec<_>>();
                    if times.len() > 2 {
                        return Err("invalid time range".into());
                    }
                    let a = duration(times[0])?;
                    let b = if times.len() == 2 {
                        duration(times[1])?
                    } else {
                        0
                    };
                    f.since = now.saturating_sub(a.max(b));
                    f.until = now.saturating_sub(a.min(b));
                    f.time_specified = true;
                }
                "r" | "radius" => {
                    explicit_radius = true;
                    match value.to_ascii_lowercase().as_str() {
                        "#global" | "global" | "off" | "none" | "false" | "-1" => {
                            f.radius = None;
                            f.world = None;
                            f.global = true
                        }
                        "#world" | "#worldwide" => {
                            f.radius = None;
                            if f.world.is_none() {
                                return Err("world required".into());
                            }
                        }
                        "#we" | "#worldedit" => {
                            f.selection = true;
                            f.radius = None
                        }
                        x if x.starts_with('#') => {
                            f.world = Some(world_alias(&x[1..]).into());
                            f.radius = None
                        }
                        x => {
                            let values = x
                                .split('x')
                                .map(|v| v.parse::<f64>().map_err(|_| "invalid radius"))
                                .collect::<Result<Vec<_>, _>>()?;
                            if values.is_empty()
                                || values.len() > 3
                                || values
                                    .iter()
                                    .any(|v| !v.is_finite() || *v < 0.0 || *v > 30_000_000.0)
                            {
                                return Err("invalid radius".into());
                            }
                            let (rx, ry, rz) = match values.as_slice() {
                                [x] => (*x, -1.0, *x),
                                [x, y] => (*x, *y, *x),
                                [x, y, z] => (*x, *y, *z),
                                _ => unreachable!(),
                            };
                            let max = config.integer("max-radius", 100);
                            if max > 0 && rx.max(ry).max(rz) > max as f64 {
                                return Err(format!("maximum radius is {max}"));
                            }
                            f.radius = Some([rx as i32, ry as i32, rz as i32]);
                        }
                    }
                }
                "w" | "world" => f.world = Some(world_alias(&value).into()),
                "c" | "coords" | "coordinates" | "location" | "position" => {
                    let p = value
                        .split(',')
                        .map(|v| v.parse::<f64>().map_err(|_| "invalid coordinates"))
                        .collect::<Result<Vec<_>, _>>()?;
                    if !(2..=3).contains(&p.len())
                        || p.iter().any(|v| !v.is_finite() || v.abs() > 30_000_000.0)
                    {
                        return Err("invalid coordinates".into());
                    }
                    f.center = Some(if p.len() == 2 {
                        [p[0].floor() as i32, 0, p[1].floor() as i32]
                    } else {
                        [
                            p[0].floor() as i32,
                            p[1].floor() as i32,
                            p[2].floor() as i32,
                        ]
                    });
                }
                "a" | "action" => {
                    f.actions.clear();
                    for a in value.split(',') {
                        let item = action(a)?;
                        if item.permission == "inventory" {
                            f.actions.push(Action {
                                table: "container".into(),
                                code: item.code.map(|c| 1 - c),
                                permission: "inventory".into(),
                            });
                        }
                        f.actions.push(item);
                    }
                }
                "i" | "include" => f.include.extend(value.split(',').map(material)),
                "e" | "exclude" => {
                    for v in value.split(',') {
                        if let Some(v) = v.strip_prefix("u:") {
                            f.not_users.push(v.into());
                        } else {
                            f.exclude.push(material(v));
                        }
                    }
                }
                "page" | "p" => f.page = value.parse().map_err(|_| "invalid page")?,
                _ => return Err(format!("unknown parameter: {key}")),
            }
        }
        if f.page == 0 || f.page > 100000 {
            return Err("invalid page".into());
        }
        if mutation {
            if !f.time_specified {
                return Err("rollback, restore and purge require t:".into());
            }
            if !explicit_radius && !f.selection {
                let r = config.integer("default-radius", 10);
                if r > 0 {
                    f.radius = Some([r as i32, -1, r as i32]);
                } else {
                    return Err("radius required (r:<n>, r:#world, r:#global)".into());
                }
            }
        }
        if f.radius.is_some() && (f.world.is_none() || f.center.is_none()) {
            return Err("radius requires a world and coordinates".into());
        }
        if f.actions.is_empty() {
            f.actions = vec![action("block")?];
            if mutation && config.boolean("rollback-items", true) {
                f.actions.push(action("container")?);
            }
            if mutation && config.boolean("rollback-entities", true) {
                f.actions.push(action("kill")?);
            }
        }
        Ok(f)
    }
}
pub fn duration(s: &str) -> Result<i64, String> {
    let bytes = s.as_bytes();
    let mut at = 0;
    let mut total = 0f64;
    while at < bytes.len() {
        let start = at;
        while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b'.') {
            at += 1;
        }
        if start == at {
            return Err("invalid time".into());
        }
        let n = s[start..at].parse::<f64>().map_err(|_| "invalid time")?;
        let unit = if at == bytes.len() {
            1.0
        } else if s[at..].starts_with("mo") {
            at += 2;
            2592000.0
        } else {
            let u = bytes[at].to_ascii_lowercase();
            at += 1;
            match u {
                b's' => 1.0,
                b'm' => 60.0,
                b'h' => 3600.0,
                b'd' => 86400.0,
                b'w' => 604800.0,
                b'y' => 31536000.0,
                _ => return Err("invalid time unit".into()),
            }
        };
        total += n * unit;
    }
    if !total.is_finite() || total <= 0.0 || total > i64::MAX as f64 {
        return Err("invalid time".into());
    }
    Ok(total as i64)
}
pub fn action(s: &str) -> Result<Action, String> {
    let s = s.trim_start_matches('#').to_ascii_lowercase();
    let (table, code, permission) = match s.as_str() {
        "block" | "blocks" | "block-change" | "change" | "changes" => ("block", None, "block"),
        "-block" | "-blocks" | "block-" | "break" | "broke" | "remove" | "destroy"
        | "block-break" | "block-remove" => ("block", Some(0), "block"),
        "+block" | "+blocks" | "block+" | "place" | "placed" | "block-place" => {
            ("block", Some(1), "block")
        }
        "click" | "clicks" | "interact" | "interaction" | "player-interact"
        | "player-interaction" | "player-click" => ("block", Some(2), "click"),
        "kill" | "kills" | "death" | "deaths" | "entity-kill" | "entity-kills" | "entity-death"
        | "entity-deaths" => ("block", Some(3), "kill"),
        "container" | "containers" | "chest" | "transaction" | "transactions"
        | "container-change" => ("container", None, "container"),
        "+container" | "container+" | "container-add" | "add-container" => {
            ("container", Some(1), "container")
        }
        "-container" | "container-" | "remove-container" => ("container", Some(0), "container"),
        "chat" | "chats" => ("chat", None, "chat"),
        "command" | "commands" => ("command", None, "command"),
        "session" | "sessions" | "connection" | "connections" => ("session", None, "session"),
        "+session" | "session+" | "login" | "logins" | "+sessions" | "+connection"
        | "connection+" => ("session", Some(1), "session"),
        "-session" | "session-" | "logout" | "logouts" | "-sessions" | "-connection"
        | "connection-" => ("session", Some(0), "session"),
        "sign" | "signs" => ("sign", None, "sign"),
        "username" | "usernames" | "username-change" | "username-changes" | "user" | "users"
        | "name" | "names" | "uuid" | "uuids" | "name-change" | "name-changes" => {
            ("username_log", None, "username")
        }
        "inventory" | "inv" | "inventories" => ("item", None, "inventory"),
        "+inventory" | "inventory+" | "+inv" | "inv+" | "+inventories" => {
            ("item", Some(1), "inventory")
        }
        "-inventory" | "inventory-" | "-inv" | "inv-" | "-inventories" => {
            ("item", Some(0), "inventory")
        }
        "item" | "items" => ("item", None, "item"),
        "+item" | "item+" | "+items" | "items+" | "pickup" | "pickups" | "withdraw"
        | "withdraws" | "withdrew" => ("item", Some(1), "item"),
        "-item" | "item-" | "-items" | "items-" | "drop" | "drops" | "deposit" | "deposits"
        | "deposited" => ("item", Some(0), "item"),
        _ => return Err(format!("unknown action: {s}")),
    };
    Ok(Action {
        table: table.into(),
        code,
        permission: permission.into(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grammar_and_invalid_control() {
        let words = "u:Alex,#tnt t:1d2h-30m r:4x8x5 a:-block i:stone e:dirt c:-1,70,5"
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let f = Filter::parse(
            &words,
            200000,
            Some("minecraft:overworld"),
            Some([0, 0, 0]),
            &Config::default(),
            true,
        )
        .unwrap();
        assert_eq!((f.since, f.until), (106400, 198200));
        assert_eq!(f.radius, Some([4, 8, 5]));
        assert_eq!(f.center, Some([-1, 70, 5]));
        assert_eq!(f.actions[0].code, Some(0));
        assert!(
            Filter::parse(
                &["t:0d".into()],
                200000,
                Some("world"),
                Some([0; 3]),
                &Config::default(),
                true
            )
            .is_err()
        );
        assert!(
            Filter::parse(
                &["t:1d".into(), "r:101".into()],
                200000,
                Some("world"),
                Some([0; 3]),
                &Config::default(),
                true
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod inventory_tests {
    use super::*;
    #[test]
    fn inventory_addition_combines_pickups_and_container_withdrawals() {
        let words = ["a:+inventory", "t:1h", "r:#global"].map(str::to_owned);
        let filter = Filter::parse(&words, 10_000, None, None, &Config::default(), false).unwrap();
        assert_eq!(filter.actions.len(), 2);
        assert!(filter.actions.iter().all(|a| a.permission == "inventory"));
        assert!(
            filter
                .actions
                .iter()
                .any(|a| a.table == "container" && a.code == Some(0))
        );
        assert!(
            filter
                .actions
                .iter()
                .any(|a| a.table == "item" && a.code == Some(1))
        );
    }
}
