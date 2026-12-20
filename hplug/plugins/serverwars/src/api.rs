//! The serverwars.net "sunset" API the Java plugin talks to (`<backend.url>/sunset/v1`): request bodies, response
//! parsing, error codes, and a `curl` transport (the same way the other plugins call outside services: no TLS
//! stack in the engine). SSE streams (`/queue/<uuid>`, `/matches/<uuid>/status`) are read line by line.
use crate::state::{GameType, Participant, ServerInfo};
use hplug::json::{self, Value, json};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub const DEFAULT_BACKEND: &str = "https://serverwars.net";
/// `plugin.properties` `serverwars.minecraft.server.ip`: the hostname players are transferred to.
pub const DEFAULT_MC_HOST: &str = "serverwars.net";

pub fn base(backend: &str) -> String {
    format!("{}/sunset/v1", backend.trim_end_matches('/'))
}

/// `ApiException`: the HTTP status plus the `{errorCode, message}` body, or `UNKNOWN_ERROR` for another shape.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiErr {
    pub status: u16,
    pub code: String,
    pub message: String,
}

pub fn dashed(u: u128) -> String {
    hplug::uuid_dashed(u)
}

/// Turns a finished HTTP exchange into `Ok(body)` or the error the Java `parse` would throw.
pub fn check(status: u16, body: &str) -> Result<String, ApiErr> {
    if (200..300).contains(&status) {
        return Ok(body.to_owned());
    }
    match json::from_str::<Value>(body) {
        Ok(v) if v.get("errorCode").is_some() => Err(ApiErr {
            status,
            code: v["errorCode"]
                .as_str()
                .unwrap_or("UNKNOWN_ERROR")
                .to_owned(),
            message: v["message"].as_str().unwrap_or("").to_owned(),
        }),
        _ => Err(ApiErr {
            status,
            code: "UNKNOWN_ERROR".into(),
            message: "The server returned an unexpected error format.".into(),
        }),
    }
}

fn unexpected() -> ApiErr {
    ApiErr {
        status: 200,
        code: "UNEXPECTED_FORMAT".into(),
        message: "Success status but could not parse response object.".into(),
    }
}

pub fn parse_game_types(body: &str) -> Result<Vec<GameType>, ApiErr> {
    let v: Value = json::from_str(body).map_err(|_| unexpected())?;
    let list = v["gameServerTypes"].as_array().ok_or_else(unexpected)?;
    list.iter()
        .map(|g| {
            Ok(GameType {
                name: g["name"].as_str().ok_or_else(unexpected)?.to_owned(),
                material: g["material"].as_str().unwrap_or("STONE").to_owned(),
                description: g["description"]
                    .as_array()
                    .map(|d| {
                        d.iter()
                            .filter_map(|s| s.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect()
}

pub fn parse_server(body: &str) -> Result<ServerInfo, ApiErr> {
    let v: Value = json::from_str(body).map_err(|_| unexpected())?;
    Ok(ServerInfo {
        uuid: v["serverUuid"].as_str().ok_or_else(unexpected)?.to_owned(),
        slug: v["slug"].as_str().ok_or_else(unexpected)?.to_owned(),
    })
}

/// `QueueEntryCreateDto` as `QueueEntryCreateMapper.fromLobby` fills it. `transfer_ip` is `ip:port` when the server
/// accepts transfers and an IP is known, else null (the serialiser writes the null).
pub fn queue_entry_body(
    secret: &str,
    players: &[Participant],
    game: &str,
    transfer_ip: Option<&str>,
) -> Value {
    json!({
        "serverSecret": secret,
        "players": players.iter().map(|p| json!({"name": p.name, "playerUuid": dashed(p.uuid)})).collect::<Vec<_>>(),
        "gameType": game,
        "transferIP": transfer_ip,
    })
}

pub fn parse_queue_uuid(body: &str) -> Result<String, ApiErr> {
    let v: Value = json::from_str(body).map_err(|_| unexpected())?;
    v["queueEntryUuid"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(unexpected)
}

/// `totalNumberOfElements > 0` of `GET /matches?filter_server_uuid=..&filter_in_session=true`.
pub fn parse_match_count(body: &str) -> Result<u64, ApiErr> {
    let v: Value = json::from_str(body).map_err(|_| unexpected())?;
    Ok(v["pagination"]["totalNumberOfElements"]
        .as_u64()
        .unwrap_or(0))
}

#[derive(Clone, Debug, PartialEq)]
pub enum QueueStatus {
    MatchFound(String),
    NoMatchFound,
    LeftQueue,
    Error(String),
    TournamentCancelled,
}

/// One `data:` payload of the queue stream; "Keep alive" and malformed lines are None. The Java side first rewrites
/// the string `"null"` to a JSON null.
pub fn parse_queue_event(data: &str) -> Option<QueueStatus> {
    if data == "Keep alive" {
        return None;
    }
    let v: Value = json::from_str(&data.replace("\"null\"", "null")).ok()?;
    Some(match v["status"].as_str()? {
        "match_found" => QueueStatus::MatchFound(v["matchUuid"].as_str()?.to_owned()),
        "no_match_found" => QueueStatus::NoMatchFound,
        "error_not_in_queue" => QueueStatus::LeftQueue,
        "error" => QueueStatus::Error(v["errorMessage"].as_str().unwrap_or("").to_owned()),
        "tournament_cancelled" => QueueStatus::TournamentCancelled,
        _ => return None,
    })
}

/// The match status stream: `"open"` is the one the plugin acts on; other statuses are logged.
pub fn parse_match_event(data: &str) -> Option<String> {
    if data == "Keep alive" {
        return None;
    }
    let v: Value = json::from_str(&data.replace("\"null\"", "null")).ok()?;
    v["status"].as_str().map(str::to_owned)
}

// ---------------------------------------------------------------------------------------------------------------
// transport

pub trait Http: Send + Sync {
    /// `(status, body)`; `Err` when the request could not be made at all.
    fn request(&self, method: &str, url: &str, body: Option<&str>)
    -> Result<(u16, String), String>;
}

pub struct Curl;

impl Http for Curl {
    fn request(
        &self,
        method: &str,
        url: &str,
        body: Option<&str>,
    ) -> Result<(u16, String), String> {
        use std::io::Write;
        let mut cmd = Command::new("curl");
        cmd.args([
            "-s",
            "-m",
            "20",
            "-X",
            method,
            "-H",
            "Accept: application/json",
            "-H",
            "User-Agent: Serverwars-Horizon",
        ]);
        if body.is_some() {
            cmd.args([
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ]);
        }
        cmd.args(["-w", "\n%{http_code}", url])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("curl missing? {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            if let Some(b) = body {
                let _ = stdin.write_all(b.as_bytes());
            }
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let (body, code) = text.rsplit_once('\n').ok_or("no response")?;
        let status: u16 = code
            .trim()
            .parse()
            .map_err(|_| "no HTTP status (connection failed)".to_owned())?;
        Ok((status, body.to_owned()))
    }
}

/// One `text/event-stream` read: calls `on_data` for each event's data until the stream ends, `on_data` returns
/// false, or no line arrives for `idle` (the Java flow timeout). `Err` says why it stopped abnormally.
pub fn sse(url: &str, idle: Duration, mut on_data: impl FnMut(&str) -> bool) -> Result<(), String> {
    let mut child = Command::new("curl")
        .args([
            "-s",
            "-N",
            "-H",
            "Accept: text/event-stream",
            "-H",
            "User-Agent: Serverwars-Horizon",
            url,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("curl missing? {e}"))?;
    let out = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            match line {
                Ok(l) => {
                    if tx.send(Some(l)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(None);
    });
    let mut data = String::new();
    let result = loop {
        match rx.recv_timeout(idle) {
            Ok(Some(line)) => {
                if let Some(d) = line.strip_prefix("data:") {
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(d.strip_prefix(' ').unwrap_or(d));
                } else if line.is_empty() && !data.is_empty() {
                    let d = std::mem::take(&mut data);
                    if !on_data(&d) {
                        break Ok(());
                    }
                }
            }
            Ok(None) => break Ok(()),
            Err(_) => break Err(format!("Timeout - no events for {}s", idle.as_secs())),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_the_live_api_returns() {
        // verbatim from GET https://serverwars.net/sunset/v1/gameServerTypes on 2026-11-19
        let body = r#"{"gameServerTypes":[{"name":"race","material":"LEATHER_BOOTS","description":["Reach the finish as fast as you can."]},{"name":"islands","material":"GRASS_BLOCK","description":["Bedwars but with withers instead of beds."]},{"name":"pvp","material":"IRON_SWORD","description":["Compete in duels against players of the other server, then fight as a team."]}],"sort":"random","pagination":{"pageNumber":1,"pageSize":3,"totalNumberOfElements":3,"totalNumberOfPages":1}}"#;
        let g = parse_game_types(body).unwrap();
        assert_eq!(
            g.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            ["race", "islands", "pvp"]
        );
        assert_eq!(g[2].material, "IRON_SWORD");
        assert_eq!(g[0].description, ["Reach the finish as fast as you can."]);
        assert_eq!(
            parse_game_types("{}").unwrap_err().code,
            "UNEXPECTED_FORMAT"
        );
    }

    #[test]
    fn errors_and_server_and_queue_bodies() {
        let e = check(
            404,
            r#"{"errorCode":"SERVER_SECRET_SECRET_NOT_FOUND","message":"nope"}"#,
        )
        .unwrap_err();
        assert_eq!(
            (e.status, e.code.as_str(), e.message.as_str()),
            (404, "SERVER_SECRET_SECRET_NOT_FOUND", "nope")
        );
        assert_eq!(check(502, "<html>").unwrap_err().code, "UNKNOWN_ERROR");
        assert_eq!(check(200, "{}").unwrap(), "{}");
        let s = parse_server(r#"{"serverUuid":"u-1","slug":"my-smp"}"#).unwrap();
        assert_eq!((s.uuid.as_str(), s.slug.as_str()), ("u-1", "my-smp"));
        let b = queue_entry_body(
            "SECRET",
            &[Participant {
                uuid: 0x1234,
                name: "A".into(),
            }],
            "pvp",
            Some("mc.example.org:25565"),
        );
        assert_eq!(
            b["players"][0]["playerUuid"],
            "00000000-0000-0000-0000-000000001234"
        );
        assert_eq!(b["transferIP"], "mc.example.org:25565");
        assert!(queue_entry_body("S", &[], "pvp", None)["transferIP"].is_null());
        assert_eq!(
            parse_queue_uuid(r#"{"queueEntryUuid":"q-1"}"#).unwrap(),
            "q-1"
        );
        assert_eq!(
            parse_match_count(r#"{"matches":[],"pagination":{"totalNumberOfElements":2}}"#)
                .unwrap(),
            2
        );
    }

    #[test]
    fn queue_and_match_events() {
        assert_eq!(parse_queue_event("Keep alive"), None);
        assert_eq!(
            parse_queue_event(
                r#"{"status":"match_found","matchUuid":"m-1","errorMessage":"null"}"#
            ),
            Some(QueueStatus::MatchFound("m-1".into()))
        );
        assert_eq!(
            parse_queue_event(r#"{"status":"error_not_in_queue"}"#),
            Some(QueueStatus::LeftQueue)
        );
        assert_eq!(
            parse_queue_event(r#"{"status":"error","errorMessage":"boom"}"#),
            Some(QueueStatus::Error("boom".into()))
        );
        assert_eq!(
            parse_queue_event(r#"{"status":"tournament_cancelled"}"#),
            Some(QueueStatus::TournamentCancelled)
        );
        assert_eq!(
            parse_queue_event(r#"{"status":"no_match_found","timeInQueue":3}"#),
            Some(QueueStatus::NoMatchFound)
        );
        assert_eq!(parse_queue_event("{garbage"), None);
        assert_eq!(
            parse_match_event(r#"{"matchUuid":"m","status":"open"}"#).as_deref(),
            Some("open")
        );
        assert_eq!(base("https://x.y/"), "https://x.y/sunset/v1");
    }
}
