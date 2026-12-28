use std::time::Duration;

use reqwest::Client;

use crate::services::steam_manifest::{decode_manifest, DecodedManifest};

const CHUNK_IDLE: Duration = Duration::from_secs(15);
const CHUNK_TOTAL: Duration = Duration::from_secs(300);
const CDN_HTTP_TIMEOUT: Duration = Duration::from_secs(60);

pub async fn fetch_decoded_manifest(
    client: &Client,
    host: &str,
    depot_id: u32,
    manifest_id: u64,
    request_code: u64,
    auth_token: Option<&str>,
    depot_key: &[u8; 32],
    use_https: bool,
) -> Result<DecodedManifest, String> {
    let scheme = if use_https { "https" } else { "http" };
    let mut url = format!(
        "{}://{}/depot/{}/manifest/{}/5/{}",
        scheme, host, depot_id, manifest_id, request_code
    );
    if let Some(token) = auth_token {
        if !token.is_empty() {
            url.push_str(token);
        }
    }

    let bytes = client
        .get(&url)
        .timeout(CDN_HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("manifest CDN request failed: {}", crate::services::net::describe(&e)))?
        .error_for_status()
        .map_err(|e| format!("manifest CDN returned HTTP error: {}", crate::services::net::describe(&e)))?
        .bytes()
        .await
        .map_err(|e| format!("manifest CDN body read failed: {}", e))?;

    decode_manifest(&bytes, depot_key)
}

pub async fn fetch_encrypted_chunk(
    client: &Client,
    host: &str,
    depot_id: u32,
    chunk_sha1_hex: &str,
    auth_token: Option<&str>,
    use_https: bool,
    stats: &super::transfer_stats::TransferStats,
) -> Result<Vec<u8>, String> {
    let scheme = if use_https { "https" } else { "http" };
    let mut url = format!("{}://{}/depot/{}/chunk/{}", scheme, host, depot_id, chunk_sha1_hex);
    if let Some(token) = auth_token {
        if !token.is_empty() {
            url.push_str(token);
        }
    }
    let request = stats.request();
    let pending = client.get(&url).timeout(CHUNK_TOTAL).send();
    let response = tokio::time::timeout(CHUNK_IDLE, pending)
        .await
        .map_err(|_| {
            request.timeout();
            "chunk CDN request timed out".to_string()
        })?
        .map_err(|e| {
            if e.is_timeout() { request.timeout(); }
            format!("chunk CDN request failed: {}", super::net::describe(&e))
        })?
        .error_for_status()
        .map_err(|e| format!("chunk CDN returned HTTP error: {}", super::net::describe(&e)))?;
    read_chunk(response, &request, CHUNK_IDLE).await
}

async fn read_chunk(
    mut response: reqwest::Response,
    request: &super::transfer_stats::Request<'_>,
    idle: Duration,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(response.content_length().unwrap_or(0).min(2 * 1024 * 1024) as usize);
    loop {
        let next = tokio::time::timeout(idle, response.chunk())
            .await
            .map_err(|_| {
                request.timeout();
                "chunk CDN body read timed out".to_string()
            })?
            .map_err(|e| {
                if e.is_timeout() { request.timeout(); }
                format!("chunk CDN body read failed: {}", super::net::describe(&e))
            })?;
        let Some(part) = next else { return Ok(bytes) };
        request.received(part.len());
        bytes.extend_from_slice(&part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{diag, transfer_stats::TransferStats};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn response(gap: Duration) -> reqwest::Response {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut input = [0; 1024];
            socket.read(&mut input).await.unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\na").await.unwrap();
            for byte in b"bcde" {
                tokio::time::sleep(gap).await;
                if socket.write_all(&[*byte]).await.is_err() { break; }
            }
        });
        Client::builder().no_proxy().build().unwrap().get(format!("http://{addr}/")).send().await.unwrap()
    }

    #[tokio::test]
    async fn partial_reads_extend_the_idle_deadline() {
        let stats = TransferStats::default();
        stats.begin(0);
        let body = response(Duration::from_millis(100)).await;
        let result = read_chunk(body, &stats.request(), Duration::from_millis(300)).await.unwrap();
        assert_eq!(result, b"abcde");
        assert_eq!(stats.depot_bytes(), 5);
    }

    #[tokio::test]
    async fn a_frozen_body_times_out_without_returning_a_partial_chunk() {
        let stats = TransferStats::default();
        stats.begin(0);
        let body = response(Duration::from_secs(5)).await;
        let error = read_chunk(body, &stats.request(), Duration::from_millis(100)).await.unwrap_err();
        assert_eq!(diag::classify_pipeline_error(&error), (diag::Stage::Chunk, diag::TIMEOUT));
        let mut props = serde_json::json!({});
        stats.append(&mut props);
        assert_eq!(props["chunk_timeouts"], "1");
        assert_eq!(props["depot_progress"], "0");
    }
}
