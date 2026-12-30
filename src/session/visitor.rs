//! Only device signaling can supply display metadata. Browser data-channel
//! records decode as plain Envelope and never construct a Visitor.
use std::net::IpAddr;

use http::{HeaderMap, HeaderValue};
use serde::Deserialize;

use super::Envelope;

pub(crate) const HEADER: &str = "x-onekvm-session-visitor-ip";

#[derive(Deserialize)]
pub(super) struct DeviceMessage {
    #[serde(default)]
    pub session_visitor_ip: Visitor,
    #[serde(flatten)]
    pub envelope: Envelope,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Visitor(Option<IpAddr>);

impl<'de> Deserialize<'de> for Visitor {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        // Invalid or absent metadata must not interrupt signaling.
        let value = serde_json::Value::deserialize(de)?;
        let ip = value
            .as_str()
            .and_then(|s| s.parse::<IpAddr>().ok())
            .map(|ip| ip.to_canonical())
            .filter(|ip| {
                !ip.is_unspecified()
                    && !ip.is_loopback()
                    && !ip.is_multicast()
                    && match ip {
                        IpAddr::V4(v4) => !v4.is_link_local() && !v4.is_broadcast(),
                        IpAddr::V6(v6) => !v6.is_unicast_link_local(),
                    }
            });
        Ok(Self(ip))
    }
}

impl Visitor {
    pub(crate) fn attach(self, headers: &mut HeaderMap) {
        if let Some(ip) = self.0 {
            if let Ok(mut value) = HeaderValue::from_str(&ip.to_string()) {
                value.set_sensitive(true);
                headers.insert(HEADER, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn optional_addresses_never_appear_in_frames_or_debug_headers() {
        for (input, expected) in [
            (json!("::ffff:192.0.2.8"), Some("192.0.2.8")),
            (json!("2001:0db8::f"), Some("2001:db8::f")),
            (json!("127.0.0.1"), None),
            (json!("::ffff:127.0.0.2"), None),
            (json!("0.0.0.0"), None),
            (json!("ff02::1"), None),
            (json!("fe80::1"), None),
            (json!("192.0.2.1:20"), None),
            (json!("192.0.2.1\r\nx: y"), None),
            (json!(null), None),
            (json!(123), None),
        ] {
            let raw = json!({"type":"ui_ws","tunnel_id":"one","session_visitor_ip":input});
            let device: DeviceMessage = serde_json::from_value(raw.clone()).unwrap();
            let mut headers = HeaderMap::new();
            device.session_visitor_ip.attach(&mut headers);
            assert_eq!(headers.get(HEADER).map(|v| v.to_str().unwrap()), expected);
            if let Some(ip) = expected {
                assert!(!format!("{headers:?}").contains(ip));
            }
            let browser: Envelope = serde_json::from_value(raw).unwrap();
            for msg in [browser, device.envelope] {
                assert_eq!(msg.ui.tunnel_id, "one");
                assert!(serde_json::to_value(msg)
                    .unwrap()
                    .get("session_visitor_ip")
                    .is_none());
            }
        }
    }
}
