//! A data-only peer belongs to one authenticated signaling socket. A new
//! offer on that socket can replace ICE without rerunning local HTTP calls.
use crate::api_wire::{self, Wire};
use std::collections::VecDeque;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::{net::UnixStream, sync::mpsc};
use tokio_tungstenite::{
    client_async,
    tungstenite::{client::IntoClientRequest, Message},
};

use crate::session::{empty_envelope, visitor::Visitor, Envelope};
use crate::ui_tunnel::Tunnels;

const API_LABEL: &str = "onekvm.api";

pub(crate) struct CoreVideo {
    pub socket: tokio_tungstenite::WebSocketStream<UnixStream>,
    pub answer: String,
}

pub(crate) async fn open_core_video(
    sdp: &str,
    ice_servers: &[String],
    visitor: Visitor,
) -> Result<CoreVideo> {
    let codec = crate::video_codec::selected_video_codec(sdp).await?;
    open_core(sdp, ice_servers, Some((codec, visitor))).await
}

async fn open_core(
    sdp: &str,
    ice_servers: &[String],
    video: Option<(&str, Visitor)>,
) -> Result<CoreVideo> {
    let version = if video.is_some() { 1 } else { 2 };
    let socket_path = control_socket();
    let stream = UnixStream::connect(&socket_path)
        .await
        .with_context(|| format!("connect {socket_path}"))?;
    let mut request = "ws://localhost/api/webrtc/session"
        .into_client_request()
        .context("build Core WebRTC request")?;
    request.headers_mut().insert(
        "x-onekvm-extension",
        crate::control::Identity::load()?
            .extension_id
            .parse()
            .context("extension id header")?,
    );
    if let Some((_, visitor)) = video {
        visitor.attach(request.headers_mut());
    }
    let (mut socket, _) = client_async(request, stream)
        .await
        .context("Core WebRTC handshake")?;
    let open = serde_json::to_string(&Open {
        kind: "open",
        version,
        sdp,
        ice_servers,
        video_codec: video.map(|(codec, _)| codec).unwrap_or_default(),
        audio: false,
    })
    .context("encode Core WebRTC open")?;
    socket
        .send(Message::Text(open.into()))
        .await
        .context("send Core WebRTC open")?;
    let answer = next_text(&mut socket)
        .await
        .context("read Core WebRTC answer")?;
    let kind = answer
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let sdp = answer
        .get("sdp")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    if kind != "answer"
        || answer.get("version").and_then(|value| value.as_u64()) != Some(u64::from(version))
        || sdp.is_empty()
    {
        let error = answer
            .get("error")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .unwrap_or("rejected");
        bail!("Core rejected WebRTC request: {error}");
    }
    Ok(CoreVideo {
        socket,
        answer: sdp.to_string(),
    })
}

pub struct Session {
    offers: mpsc::Sender<Envelope>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Session {
    pub fn new(cloud: mpsc::Sender<Envelope>, visitor: Visitor) -> Self {
        let (offers, rx) = mpsc::channel(2);
        Self {
            offers,
            task: tokio::spawn(serve(rx, cloud, visitor)),
        }
    }

    pub fn offer(&self, offer: Envelope) -> bool {
        self.offers.try_send(offer).is_ok()
    }

    pub fn finished(&self) -> bool {
        self.task.is_finished()
    }
}

async fn serve(
    mut offers: mpsc::Receiver<Envelope>,
    cloud: mpsc::Sender<Envelope>,
    visitor: Visitor,
) {
    let (tx, mut output) = mpsc::channel(32);
    let (input, mut rx) = mpsc::channel(64);
    let mut tunnels = Tunnels::data_channel(tx);
    let mut wire = Wire::default();
    let mut parts = VecDeque::new();
    // Keep consuming relay responses even when an input acknowledgement waits
    // for queue space. Dropping either future cancels every local request.
    let relay = async {
        while let Some(message) = rx.recv().await {
            // Every tunnel, including resumed work, belongs to the initial
            // authenticated signal. Browser records cannot replace its IP.
            tunnels.handle(message, visitor).await;
        }
    };
    let transport = async {
        let mut attempt = 0;
        let mut pending = None;
        loop {
            let offer = match pending.take() {
                Some(offer) => offer,
                None => match tokio::time::timeout(Duration::from_secs(25), offers.recv()).await {
                    Ok(Some(offer)) => offer,
                    _ => break,
                },
            };
            let mut reply = Envelope {
                kind: "api_answer".into(),
                session_id: offer.session_id,
                attempt: offer.attempt,
                purpose: "api-v2".into(),
                ..empty_envelope()
            };
            let resume = offer.purpose == "api-resume";
            if resume != (attempt != 0) || offer.attempt != Some(attempt + 1) {
                reply.error = "expired".into();
                let _ = cloud.send(reply).await;
                break;
            }
            attempt += 1;
            let servers = stun_servers(&offer.ice_servers);
            let Ok(CoreVideo { socket, answer }) = open_core(&offer.sdp, &servers, None).await
            else {
                reply.error = "unavailable".into();
                let _ = cloud.send(reply).await;
                continue;
            };
            reply.sdp = answer;
            if cloud.send(reply).await.is_err() {
                break;
            }
            let peer = pump(socket, &input, &mut output, &mut wire, &mut parts);
            // A re-offer can precede the local ICE failure notification.
            tokio::select! {
                _ = peer => {},
                next = offers.recv() => {
                    let Some(next) = next else { break };
                    // Process it immediately, without losing a buffered record.
                    pending = Some(next);
                }
            }
        }
    };
    tokio::select! { _ = relay => {}, _ = transport => {} }
}

type CoreSocket = tokio_tungstenite::WebSocketStream<UnixStream>;

async fn send(socket: &mut CoreSocket, data: &[u8]) -> Result<()> {
    let frame = serde_json::json!({
        "type": "data-channel-message", "label": API_LABEL, "is_string": false,
        "data": STANDARD.encode(data),
    });
    socket.send(Message::Text(frame.to_string().into())).await?;
    Ok(())
}

async fn pump(
    mut socket: CoreSocket,
    input: &mpsc::Sender<Envelope>,
    output: &mut mpsc::Receiver<Envelope>,
    wire: &mut Wire,
    parts: &mut VecDeque<Vec<u8>>,
) -> Result<()> {
    let mut opened = false;
    loop {
        tokio::select! {
            next = socket.next() => {
                let Some(next) = next else { break };
                let Message::Text(text) = next? else { continue };
                let value: serde_json::Value = serde_json::from_str(&text)?;
                let label = value["label"].as_str();
                match value["type"].as_str() {
                    Some("data-channel-open") if label == Some(API_LABEL) => {
                        if opened { bail!("duplicate channel"); }
                        opened = true;
                        for frame in &wire.pending { send(&mut socket, frame).await?; }
                    }
                    Some("data-channel-message") if opened && label == Some(API_LABEL) => {
                        let bytes = STANDARD.decode(value["data"].as_str().context("missing data")?)?;
                        // Reserve before advancing the receive cursor. A re-offer can
                        // interrupt this task while the HTTP queue is full.
                        let permit = input.reserve().await?;
                        let (ack, message) = wire.receive(&bytes)?;
                        if let Some(message) = message { permit.send(message); }
                        if let Some(ack) = ack { send(&mut socket, &ack).await?; }
                    }
                    Some("error" | "closed" | "data-channel-close") => break,
                    _ => {}
                }
            }
            message = output.recv(), if opened && parts.is_empty() => {
                let Some(message) = message else { break };
                *parts = api_wire::record(message)?;
            }
            _ = std::future::ready(()), if opened && !parts.is_empty() && wire.pending.len() < api_wire::WINDOW => {
                let part = parts.pop_front().unwrap();
                send(&mut socket, wire.send(&part, parts.is_empty())?).await?;
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Open<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    version: u8,
    sdp: &'a str,
    ice_servers: &'a [String],
    video_codec: &'a str,
    audio: bool,
}

fn control_socket() -> String {
    std::env::var("ONEKVM_CONTROL_SOCKET")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| crate::control::DEFAULT_CONTROL_SOCKET.into())
}

fn stun_servers(values: &[String]) -> Vec<String> {
    values
        .iter()
        .filter(|value| {
            value.len() <= 512 && (value.starts_with("stun:") || value.starts_with("stuns:"))
        })
        .take(16)
        .cloned()
        .collect()
}

async fn next_text(
    socket: &mut tokio_tungstenite::WebSocketStream<UnixStream>,
) -> Result<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            bail!("Core WebRTC answer timed out");
        }
        let message = tokio::time::timeout(remaining, socket.next())
            .await
            .context("Core WebRTC answer timed out")?
            .context("Core WebRTC closed before an answer")?
            .context("read Core WebRTC answer")?;
        match message {
            Message::Text(text) => {
                return serde_json::from_str(&text).context("decode Core WebRTC answer");
            }
            Message::Ping(payload) => {
                socket
                    .send(Message::Pong(payload))
                    .await
                    .context("answer Core WebRTC ping")?;
            }
            Message::Close(_) => bail!("Core WebRTC closed before an answer"),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stun_list_drops_turn_and_limits_length() {
        let servers = stun_servers(&[
            "turn:example.test:3478".into(),
            "stun:stun.cloudflare.com:3478".into(),
            "stuns:stun.example.test:5349".into(),
            "x".repeat(513),
        ]);
        assert_eq!(
            servers,
            vec![
                "stun:stun.cloudflare.com:3478".to_string(),
                "stuns:stun.example.test:5349".to_string(),
            ]
        );
    }
}
