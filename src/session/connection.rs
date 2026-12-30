//! One authenticated device connection at a time. Only the read-only
//! discovery stage may try several candidates within the same attempt.
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest, http::header, protocol::frame::coding::CloseCode, Error,
    },
    MaybeTlsStream, WebSocketStream,
};

use super::{websocket_url, SessionTarget};
use crate::{
    cloud::{gateway_failure, Client},
    endpoints::Channel,
};

pub(super) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn transport_error(error: &Error) -> bool {
    match error {
        Error::Http(response) => gateway_failure(response.status(), response.headers()),
        Error::Io(_) | Error::Tls(_) | Error::ConnectionClosed | Error::Protocol(_) => true,
        _ => false,
    }
}

pub(super) fn unavailable(code: CloseCode, lifetime: Duration) -> bool {
    match code {
        CloseCode::Away | CloseCode::Error | CloseCode::Restart | CloseCode::Again => true,
        // An edge that accepts upgrades and immediately drops them is
        // unavailable. An orderly end to an established session is normal.
        CloseCode::Normal | CloseCode::Status => lifetime < Duration::from_secs(5),
        _ => false,
    }
}

pub(super) async fn open(target: &SessionTarget) -> Result<(Socket, Option<Client>)> {
    let (url, access, route) = if let Some(service) = &target.official {
        let (client, discovery) = service.connect(Channel::Signaling).await?;
        if !discovery.supports("device-session") {
            bail!("device signaling unavailable");
        }
        let url = websocket_url(&discovery, client.transport_origin())?;
        (url, client.access_headers(), Some(client))
    } else {
        (
            target.websocket_url.clone(),
            target.access_headers.clone(),
            None,
        )
    };
    let mut request = url
        .as_str()
        .into_client_request()
        .context("build device WebSocket request")?;
    let mut bearer = header::HeaderValue::from_str(&format!("Bearer {}", target.credential))
        .context("device bearer header")?;
    bearer.set_sensitive(true);
    request.headers_mut().insert(header::AUTHORIZATION, bearer);
    access.apply(request.headers_mut());
    let handshake = connect_async(request);
    let result = if let Some(client) = &route {
        match timeout(Duration::from_secs(5), handshake).await {
            Ok(result) => result,
            Err(_) => {
                client.failed(Channel::Signaling);
                bail!("device signaling handshake timed out");
            }
        }
    } else {
        handshake.await
    };
    match result {
        Ok((socket, _)) => {
            if let Some(client) = &route {
                client.succeeded(Channel::Signaling);
            }
            Ok((socket, route))
        }
        Err(error) => {
            if let Some(client) = &route {
                if transport_error(&error) {
                    client.failed(Channel::Signaling);
                }
            }
            // Do not log handshake response bodies, cookies or headers.
            if let Error::Http(response) = error {
                bail!("device signaling returned HTTP {}", response.status());
            }
            Err(error).context("connect device signaling WebSocket")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signaling_outages_exclude_authentication_limits_and_api_errors() {
        for (status, content, outage) in [
            (401, "text/html", false),
            (403, "text/plain", false),
            (429, "application/json", false),
            (503, "Application/JSON; charset=utf-8", false),
            (502, "text/plain", true),
            (524, "text/html", true),
        ] {
            let response = http::Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, content)
                .body(None)
                .unwrap();
            assert_eq!(transport_error(&Error::Http(response)), outage);
        }
        assert!(unavailable(CloseCode::Away, Duration::from_secs(80)));
        assert!(unavailable(CloseCode::Status, Duration::ZERO));
        assert!(!unavailable(CloseCode::Normal, Duration::from_secs(80)));
        assert!(!unavailable(CloseCode::Policy, Duration::ZERO));
    }
}
