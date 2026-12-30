use std::time::Duration;

use anyhow::{Context, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::net::UnixStream;

use crate::config::{mcp_allowed, Config};
use crate::session::{empty_envelope, Envelope};

const MAX_RESPONSE: usize = 1 << 20;
const MCP_SOCKET: &str = "\0onekvm-mcp-local-v1";

pub async fn answer(request_id: &str, body: &str) -> Envelope {
    let Ok(config) = Config::load_runtime() else {
        return failed(request_id, "permission_denied");
    };
    if !mcp_allowed(&config) {
        return failed(request_id, "permission_denied");
    }
    let body = body.trim();
    if body.is_empty() || body.len() > 64 * 1024 {
        return failed(request_id, "invalid");
    }
    match forward(body).await {
        Ok((status, payload)) => Envelope {
            kind: "mcp_response".into(),
            session_id: request_id.into(),
            ui: crate::ui_tunnel::Fields {
                data: payload,
                status,
                ..Default::default()
            },
            ..empty_envelope()
        },
        Err(_) => failed(request_id, "unavailable"),
    }
}

fn failed(request_id: &str, error: &str) -> Envelope {
    Envelope {
        kind: "mcp_response".into(),
        session_id: request_id.into(),
        error: error.into(),
        ..empty_envelope()
    }
}

async fn forward(body: &str) -> Result<(u16, String)> {
    let passwd = std::fs::read_to_string("/etc/passwd").context("read MCP account")?;
    let uid = mcp_uid(&passwd).context("MCP dedicated account is unavailable")?;
    let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(MCP_SOCKET))
        .await
        .context("MCP socket timed out")?
        .context("connect MCP socket")?;
    anyhow::ensure!(stream.peer_cred()?.uid() == uid, "unexpected MCP socket peer");
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .context("MCP HTTP handshake")?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let request = http::Request::builder()
        .method(http::Method::POST)
        .uri("http://unix/plugins/mcp")
        .header(http::header::HOST, "unix")
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(body.to_string())))
        .context("build MCP request")?;
    let response = tokio::time::timeout(Duration::from_secs(18), sender.send_request(request))
        .await
        .context("MCP request timed out")?
        .context("send MCP request")?;
    let status = response.status().as_u16();
    let payload = response
        .into_body()
        .collect()
        .await
        .context("read MCP response")?
        .to_bytes();
    if payload.len() > MAX_RESPONSE {
        anyhow::bail!("MCP response exceeds 1 MiB");
    }
    let text = String::from_utf8(payload.to_vec()).context("MCP response is not UTF-8")?;
    Ok((status, text))
}

fn mcp_uid(passwd: &str) -> Option<u32> {
    let digest = format!("{:x}", Sha256::digest(b"mcp"));
    let account = format!("okv-{}", &digest[..27]);
    passwd.lines().find_map(|line| {
        let fields: Vec<_> = line.split(':').collect();
        let [name, _, uid, gid, comment, _, _] = fields.as_slice() else {
            return None;
        };
        if *name != account || uid != gid || *comment != "OneKVM extension mcp" {
            return None;
        }
        uid.parse::<u32>().ok().filter(|uid| *uid != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_mcp_account_is_a_valid_peer() {
        let name = "okv-10182ab855ff772753c05b2fea3";
        assert_eq!(
            mcp_uid(&format!("{name}:x:698:698:OneKVM extension mcp:/nonexistent:/sbin/nologin")),
            Some(698)
        );
        assert_eq!(mcp_uid("onekvm-extension:x:498:498::/:/sbin/nologin"), None);
        assert_eq!(mcp_uid(&format!("{name}:x:0:0:OneKVM extension mcp:/:/sbin/nologin")), None);
    }
}
