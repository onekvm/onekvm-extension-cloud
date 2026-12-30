//! Pick the video codec Core is already encoding.
//!
//! The extension asks for that codec. It does not transcode and it does not
//! switch the live encoder. An unknown encoder prefers H.264 when the offer
//! has it, matching devices that have not started a stream yet.

use std::{path::Path, time::Duration};

use anyhow::{bail, Result};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

pub(crate) fn choose_video_codec(probed: Option<&str>, sdp: &str) -> Result<&'static str> {
    match probed {
        Some("h265") if sdp_has_codec(sdp, "h265") => Ok("h265"),
        Some("h264") if sdp_has_codec(sdp, "h264") => Ok("h264"),
        Some("h265" | "h264") => {
            bail!("remote WebRTC offer does not support the active video codec")
        }
        _ if sdp_has_codec(sdp, "h264") => Ok("h264"),
        _ if sdp_has_codec(sdp, "h265") => Ok("h265"),
        _ => bail!("remote WebRTC offer does not support the active video codec"),
    }
}

pub(crate) fn sdp_has_codec(sdp: &str, codec: &str) -> bool {
    let needles: &[&str] = match codec {
        "h265" => &["H265/90000", "HEVC/90000"],
        "h264" => &["H264/90000"],
        _ => return false,
    };
    sdp.lines().any(|line| {
        let line = line.trim();
        if !line.to_ascii_lowercase().starts_with("a=rtpmap:") {
            return false;
        }
        let upper = line.to_ascii_uppercase();
        needles.iter().any(|needle| upper.contains(needle))
    })
}

pub(crate) async fn probe_video_codec() -> Option<&'static str> {
    let extension_id = std::env::var("ONEKVM_EXTENSION_ID").ok()?;
    let credentials = std::env::var("CREDENTIALS_DIRECTORY").ok()?;
    let token = std::fs::read_to_string(Path::new(&credentials).join("onekvm-token")).ok()?;
    let token = token.trim();
    if extension_id.is_empty() || token.is_empty() {
        return None;
    }
    let socket = std::env::var("ONEKVM_EXTENSION_MEDIA_SOCKET")
        .unwrap_or_else(|_| "/run/onekvm/extension-media.sock".into());
    let probe = async {
        let mut stream = UnixStream::connect(&socket).await?;
        let mut request = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "extension_id": extension_id,
            "token": token,
            "video": "info",
            "client_transport": "onekvm-cloud",
        }))?;
        request.push(b'\n');
        stream.write_all(&request).await?;
        let mut header = [0_u8; 40];
        stream.read_exact(&mut header).await?;
        anyhow::Ok(header)
    };
    let header = tokio::time::timeout(Duration::from_secs(3), probe)
        .await
        .ok()?
        .ok()?;
    if &header[..4] != b"OKVF" || header[4] != 1 {
        return None;
    }
    match header[5] {
        1 => Some("h264"),
        2 => Some("h265"),
        _ => None,
    }
}

pub(crate) async fn selected_video_codec(sdp: &str) -> Result<&'static str> {
    let probed = probe_video_codec().await;
    let codec = choose_video_codec(probed, sdp)?;
    eprintln!("onekvm-extension-cloud: selected video codec {codec}");
    Ok(codec)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUAL: &str = "v=0\r\na=rtpmap:102 H264/90000\r\na=rtpmap:116 H265/90000\r\n";

    #[test]
    fn live_h265_uses_the_offer_when_it_includes_h265() {
        assert_eq!(choose_video_codec(Some("h265"), DUAL).unwrap(), "h265");
    }

    #[test]
    fn live_h264_stays_on_h264_when_the_offer_also_has_h265() {
        assert_eq!(choose_video_codec(Some("h264"), DUAL).unwrap(), "h264");
    }

    #[test]
    fn unknown_encoder_prefers_h264() {
        assert_eq!(choose_video_codec(None, DUAL).unwrap(), "h264");
    }

    #[test]
    fn h265_only_offer_is_used_when_the_encoder_is_unknown() {
        let sdp = "v=0\r\na=rtpmap:116 HEVC/90000\r\n";
        assert_eq!(choose_video_codec(None, sdp).unwrap(), "h265");
    }

    #[test]
    fn mismatched_offer_is_rejected() {
        let sdp = "v=0\r\na=rtpmap:102 H264/90000\r\n";
        assert!(choose_video_codec(Some("h265"), sdp).is_err());
    }
}
