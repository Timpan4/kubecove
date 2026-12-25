//! Gzip for the row lists of large clusters. A list of 10,000 Pods is megabytes of repetitive
//! JSON, which takes seconds on a slow link.
//!
//! Only `list_*` commands are compressed. They return summaries and never a Secret's value, so
//! a compressed length cannot reveal one.
use axum::{
    http::{HeaderMap, HeaderValue, header},
    response::{IntoResponse, Response},
};
use flate2::{Compression, write::GzEncoder};
use std::io::Write as _;

/// What a new connection sends before its first round trip: ten 1,460-byte segments (RFC 6928).
/// A smaller body arrives no sooner when compressed.
const MIN_BYTES: usize = 14_600;

/// The JSON response of `command`, compressed when that saves a round trip and the client
/// accepts it.
pub async fn json_response(command: &str, request: &HeaderMap, body: Vec<u8>) -> Response {
    let compress = body.len() > MIN_BYTES && command.starts_with("list_") && accepts_gzip(request);
    if !compress {
        return json(body);
    }
    // Compressing megabytes takes milliseconds, which would hold up a runtime worker.
    let compressed = tokio::task::spawn_blocking(move || match gzip(&body) {
        Ok(compressed) => Ok(compressed),
        Err(_) => Err(body),
    })
    .await
    .expect("gzip does not panic");
    match compressed {
        Ok(compressed) => {
            let mut response = json(compressed);
            response
                .headers_mut()
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            response
        }
        Err(body) => json(body),
    }
}

fn json(body: Vec<u8>) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

fn gzip(body: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(body.len() / 8), Compression::fast());
    encoder.write_all(body)?;
    encoder.finish()
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let mut wildcard = false;
    for item in headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
    {
        let (name, parameters) = item.split_once(';').unwrap_or((item, ""));
        let accepted = !parameters
            .trim()
            .split_once('=')
            .filter(|(key, _)| key.trim().eq_ignore_ascii_case("q"))
            .map(|(_, quality)| quality)
            .is_some_and(|quality| quality.trim().parse::<f32>().is_ok_and(|q| q <= 0.0));
        match name.trim() {
            name if name.eq_ignore_ascii_case("gzip") => return accepted,
            "*" => wildcard = accepted,
            _ => {}
        }
    }
    wildcard
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use std::io::Read as _;

    // Failure modes: a client that cannot decode gzip gets it, a command that can return a
    // Secret's value is compressed, or the bytes change.
    #[tokio::test]
    async fn only_large_lists_for_clients_that_accept_gzip_are_compressed() {
        let large = serde_json::to_vec(&vec!["profile-pod"; 10_000]).unwrap();
        let small = b"[]".to_vec();
        for (command, accept, body, compressed) in [
            (
                "list_resource_scope",
                "gzip, deflate, br, zstd",
                &large,
                true,
            ),
            ("list_resource_scope", "br, *;q=0.5", &large, true),
            ("list_resource_scope", "GZIP;q=0.5", &large, true),
            ("list_resource_scope", "gzip;q=0, *", &large, false),
            ("list_resource_scope", "*, GZip;Q=0.000", &large, false),
            ("list_resource_scope", "*;Q=0", &large, false),
            ("list_resource_scope", "br", &large, false),
            ("list_resource_scope", "", &large, false),
            ("list_resource_scope", "gzip", &small, false),
            ("get_resource_yaml", "gzip", &large, false),
            ("reveal_secret_data_value", "gzip", &large, false),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, accept.parse().unwrap());
            let response = json_response(command, &headers, body.clone()).await;
            let encoding = response.headers().get(header::CONTENT_ENCODING).cloned();
            assert_eq!(encoding.is_some(), compressed, "{command} {accept:?}");
            assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
            let sent = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let mut decoded = Vec::new();
            if compressed {
                flate2::read::GzDecoder::new(&sent[..])
                    .read_to_end(&mut decoded)
                    .unwrap();
            } else {
                decoded.extend_from_slice(&sent);
            }
            assert_eq!(&decoded, body, "{command} {accept:?}");
        }
    }
}
