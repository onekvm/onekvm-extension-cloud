use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{future::BoxFuture, StreamExt};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

use crate::api_webrtc::CoreVideo;
use crate::config::{media_allowed, Config};
use crate::session::{empty_envelope, visitor::Visitor, Envelope};

const FRAME_HEADER: usize = 40;

static LAST_CAPTURE: Mutex<Option<(String, Instant, Vec<u8>)>> = Mutex::new(None);

const PREVIEW_STUN: &str = "stun:stun.cloudflare.com:3478";

pub async fn answer(request_id: &str, purpose: &str) -> Envelope {
    let purpose = if purpose == "stream" { "stream" } else if purpose == "snapshot" { "snapshot" } else { "" };
    if purpose.is_empty() {
        return denied(request_id, "permission_denied");
    }
    let Ok(config) = Config::load_runtime() else {
        return denied(request_id, "permission_denied");
    };
    if !media_allowed(&config, purpose) {
        return denied(request_id, "permission_denied");
    }
    match capture(purpose).await {
        Ok(jpeg) => Envelope {
            kind: "preview".into(),
            session_id: request_id.into(),
            ui: crate::ui_tunnel::Fields {
                data: STANDARD.encode(&jpeg),
                status: 200,
                ..Default::default()
            },
            ..empty_envelope()
        },
        Err(_) => denied(request_id, "unavailable"),
    }
}

fn denied(request_id: &str, error: &str) -> Envelope {
    Envelope {
        kind: "preview".into(),
        session_id: request_id.into(),
        error: error.into(),
        ..empty_envelope()
    }
}

async fn capture(purpose: &str) -> anyhow::Result<Vec<u8>> {
    if let Ok(cached) = LAST_CAPTURE.lock() {
        if let Some((cached_purpose, at, jpeg)) = cached.as_ref() {
            if cached_purpose == purpose && at.elapsed() < Duration::from_millis(900) {
                return Ok(jpeg.clone());
            }
        }
    }
    let jpeg = media_jpeg(purpose).await?;
    if let Ok(mut cached) = LAST_CAPTURE.lock() {
        *cached = Some((purpose.to_string(), Instant::now(), jpeg.clone()));
    }
    Ok(jpeg)
}

/// One JPEG from the extension media socket. `video: "mjpeg"` with `fps: 0`
/// is the still-image API. A read-only view follows the encoder Core is
/// already using and does not switch it.
async fn media_jpeg(_purpose: &str) -> Result<Vec<u8>> {
    let mut stream = connect_media().await?;
    let mut request = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "extension_id": extension_id()?,
        "token": extension_token()?,
        "video": "mjpeg",
        "fps": 0,
        "quality_factor": 0.6,
        "timeout_ms": 800,
    }))?;
    request.push(b'\n');
    stream.write_all(&request).await.context("request media")?;
    let (codec, _key, _pts, _width, _height, payload) = read_media_frame(&mut stream).await?;
    if codec != 3 || !payload.starts_with(&[0xff, 0xd8]) {
        bail!("media response was not a JPEG");
    }
    Ok(payload)
}

// The signaling connection owns both the in-flight handshake and the Core
// socket. Dropping it cannot close a preview on a replacement connection.
#[derive(Default)]
pub(crate) enum LivePreview {
    #[default]
    Idle,
    Opening(BoxFuture<'static, Result<CoreVideo>>),
    Active(Box<tokio_tungstenite::WebSocketStream<UnixStream>>),
}

impl LivePreview {
    pub(crate) fn replace(&mut self, offer: Option<(String, Visitor)>) -> Option<Envelope> {
        let pending = matches!(self, Self::Opening(_));
        *self = match offer {
            Some((sdp, visitor)) => Self::Opening(Box::pin(open_preview(sdp, visitor))),
            None => Self::Idle,
        };
        // Cloud matches v1 answers by order. Even a cancelled pending offer
        // needs one reply before another viewer's answer on the same socket.
        pending.then(stream_end)
    }

    pub(crate) async fn next(&mut self) -> Option<Envelope> {
        match self {
            Self::Idle => std::future::pending().await,
            Self::Opening(open) => match open.await {
                Ok(video) => {
                    *self = Self::Active(Box::new(video.socket));
                    Some(Envelope {
                        kind: "preview_answer".into(),
                        session_id: "preview".into(),
                        sdp: video.answer,
                        ..empty_envelope()
                    })
                }
                Err(_) => {
                    *self = Self::Idle;
                    Some(stream_end())
                }
            },
            Self::Active(socket) => {
                if !matches!(socket.next().await, Some(Ok(msg)) if !msg.is_close()) {
                    *self = Self::Idle;
                }
                None
            }
        }
    }
}

fn stream_end() -> Envelope {
    Envelope {
        kind: "stream_end".into(),
        error: "unavailable".into(),
        ..empty_envelope()
    }
}

async fn open_preview(sdp: String, visitor: Visitor) -> Result<CoreVideo> {
    let Ok(config) = Config::load_runtime() else {
        bail!("cloud settings are unavailable");
    };
    if !media_allowed(&config, "stream") {
        bail!("read-only stream is disabled");
    }
    crate::api_webrtc::open_core_video(&sdp, &[PREVIEW_STUN.into()], visitor).await
}

fn extension_id() -> Result<String> {
    std::env::var("ONEKVM_EXTENSION_ID").context("extension id")
}

fn extension_token() -> Result<String> {
    let credentials = std::env::var("CREDENTIALS_DIRECTORY").context("extension credentials")?;
    let token = std::fs::read_to_string(std::path::Path::new(&credentials).join("onekvm-token"))
        .context("extension token")?;
    Ok(token.trim().to_string())
}

async fn connect_media() -> Result<UnixStream> {
    let socket = std::env::var("ONEKVM_EXTENSION_MEDIA_SOCKET")
        .unwrap_or_else(|_| "/run/onekvm/extension-media.sock".into());
    UnixStream::connect(socket).await.context("connect media socket")
}

async fn read_media_frame(stream: &mut UnixStream) -> Result<(u8, bool, i64, u16, u16, Vec<u8>)> {
    let mut first = [0_u8; 1];
    stream.read_exact(&mut first).await.context("read media response")?;
    if first[0] == b'{' {
        bail!("media socket refused the request");
    }
    let mut header = [0_u8; FRAME_HEADER];
    header[0] = first[0];
    stream.read_exact(&mut header[1..]).await.context("read media header")?;
    if &header[..4] != b"OKVF" || header[4] != 1 {
        bail!("media response was not a frame");
    }
    let length = u32::from_be_bytes(header[32..36].try_into().expect("4 bytes")) as usize;
    if length > 8 << 20 {
        bail!("media frame is too large");
    }
    let mut payload = vec![0_u8; length];
    stream.read_exact(&mut payload).await.context("read media payload")?;
    Ok((
        header[5],
        header[6] & 1 != 0,
        i64::from_be_bytes(header[16..24].try_into().expect("8 bytes")),
        u16::from_be_bytes(header[28..30].try_into().expect("2 bytes")),
        u16::from_be_bytes(header[30..32].try_into().expect("2 bytes")),
        payload,
    ))
}

#[cfg(test)]
mod tests {
    use super::FRAME_HEADER;

    #[test]
    fn jpeg_header_layout_matches_the_media_frame() {
        let mut header = [0_u8; FRAME_HEADER];
        header[..4].copy_from_slice(b"OKVF");
        header[4] = 1;
        header[5] = 3;
        header[32..36].copy_from_slice(&8_u32.to_be_bytes());
        assert_eq!(u32::from_be_bytes(header[32..36].try_into().unwrap()), 8);
    }
}
