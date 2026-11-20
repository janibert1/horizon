//! EngineHub's two-stage signed-paste protocol, as used by installed WorldEdit.
//! No network request is made until the player invokes the sharing command.
use base64::Engine;
use serde::Deserialize;
use std::{collections::BTreeMap, io::Read, time::Duration};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedPaste {
    view_url: String,
    upload_url: String,
    headers: BTreeMap<String, String>,
}
pub fn share(endpoint: &str, bytes: &[u8], name: &str, author: &str) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .redirects(0)
        .build();
    let response = agent
        .get(endpoint)
        .set("x-paste-meta-from", "EngineHub")
        .set("x-paste-meta-name", name)
        .set("x-paste-meta-author", author)
        .set("x-paste-meta-extension", "schem")
        .call()
        .map_err(|e| format!("Schematic share request failed: {e}"))?;
    if response.status() != 200 {
        return Err(format!("Unexpected share response: {}", response.status()));
    }
    let mut json = Vec::new();
    response
        .into_reader()
        .take(1_048_577)
        .read_to_end(&mut json)
        .map_err(|e| e.to_string())?;
    if json.len() > 1_048_576 {
        return Err("Share response exceeds 1 MiB".into());
    }
    let signed: SignedPaste =
        serde_json::from_slice(&json).map_err(|e| format!("Invalid share response: {e}"))?;
    for url in [&signed.view_url, &signed.upload_url] {
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return Err("Share service returned a non-HTTP URL".into());
        }
    }
    if endpoint.starts_with("https://") && !signed.upload_url.starts_with("https://") {
        return Err("Share service returned an insecure upload URL".into());
    }
    let mut request = agent.put(&signed.upload_url);
    for (key, value) in &signed.headers {
        request = request.set(key, value);
    }
    let body = base64::engine::general_purpose::STANDARD.encode(bytes);
    let response = request
        .send_string(&body)
        .map_err(|e| format!("Schematic upload failed: {e}"))?;
    if ![200, 204].contains(&response.status()) {
        return Err(format!("Unexpected upload response: {}", response.status()));
    }
    Ok(signed.view_url)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpListener};
    #[test]
    fn signed_paste_uploads_base64_with_service_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            for stage in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                while !bytes.ends_with(b"\r\n\r\n") {
                    let mut b = [0];
                    stream.read_exact(&mut b).unwrap();
                    bytes.push(b[0]);
                }
                let head = String::from_utf8(bytes).unwrap();
                if stage == 0 {
                    assert!(head.starts_with("GET /signed HTTP/1.1"));
                    assert!(
                        head.to_ascii_lowercase()
                            .contains("x-paste-meta-name: fixture")
                    );
                    let body=serde_json::json!({"viewUrl":format!("http://{address}/view"),"uploadUrl":format!("http://{address}/upload"),"headers":{"x-signed-fixture":"yes"}}).to_string();
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                } else {
                    assert!(head.starts_with("PUT /upload HTTP/1.1"));
                    assert!(head.to_ascii_lowercase().contains("x-signed-fixture: yes"));
                    let length: usize = head
                        .lines()
                        .find_map(|line| {
                            line.split_once(':')
                                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .map(|(_, v)| v.trim().parse().unwrap())
                        })
                        .unwrap();
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).unwrap();
                    assert_eq!(body, b"AQID");
                    stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .unwrap();
                }
            }
        });
        assert_eq!(
            share(
                &format!("http://{address}/signed"),
                &[1, 2, 3],
                "fixture",
                "Tester"
            )
            .unwrap(),
            format!("http://{address}/view")
        );
        worker.join().unwrap();
    }
}
