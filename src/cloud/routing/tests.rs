use http::{HeaderMap, StatusCode};

use super::*;
use crate::{cloud::api_error, session::SessionTarget};

const ALTERNATE: &str = "edge.onekvm.org";

fn config(mode: &str) -> Config {
    serde_json::from_value(serde_json::json!({
        "service_enabled": true,
        "endpoint_mode": mode,
        "custom_endpoint": OFFICIAL_ENDPOINT,
        "cloudflare_access_origin": OFFICIAL_ENDPOINT,
        "cloudflare_access_client_id": "test.access",
        "cloudflare_access_client_secret": "test-secret",
        "enrollment_code": "",
        "heartbeat_seconds": 30,
    }))
    .unwrap()
}

fn configured(mode: &str) -> Client {
    Client::configured(
        &config(mode),
        &CredentialStore::default(),
        Path::new("/unused"),
    )
    .unwrap()
}

fn alternate() -> Client {
    let mut client = configured("official");
    client.endpoint.set_host(Some(ALTERNATE)).unwrap();
    client.route.as_mut().unwrap().host = Host::parse(ALTERNATE).unwrap();
    client
}

fn document(host: &str) -> Discovery {
    serde_json::from_value(serde_json::json!({
        "protocol": "onekvm-cloud", "api_version": 1, "instance_id": "test",
        "name": "Cloud", "edition": "official",
        "api_base": format!("https://{host}/api/v1"),
        "web_app_url": format!("https://{host}/app"),
        "websocket_url": format!("wss://{host}/device/v1"),
        "capabilities": ["device-enrollment", "device-heartbeat", "device-session"],
    }))
    .unwrap()
}

#[test]
fn official_urls_may_mix_current_and_canonical_but_browser_and_device_routes_are_distinct() {
    let route = alternate().route.unwrap();
    for host in ["cloud.onekvm.org", ALTERNATE, "EDGE.ONEKVM.ORG:443"] {
        let mut service = document(host);
        service.web_app_url.push('/');
        route.validate(&mut service).unwrap();
        assert_eq!(service.api_base, "https://edge.onekvm.org/api/v1");
        assert_eq!(service.web_app_url, "https://cloud.onekvm.org/app");
        assert_eq!(service.websocket_url, "wss://edge.onekvm.org/device/v1");
    }
    let mut mixed = document(ALTERNATE);
    mixed.websocket_url = "wss://cloud.onekvm.org/device/v1".into();
    route.validate(&mut mixed).unwrap();
    assert_eq!(mixed.websocket_url, "wss://edge.onekvm.org/device/v1");
    let mut legacy = document("cloud.onekvm.org");
    legacy.web_app_url.clear();
    legacy.websocket_url.clear();
    legacy.edition = None;
    route.validate(&mut legacy).unwrap();
    assert_eq!(legacy.websocket_url, "wss://edge.onekvm.org/device/v1");
}

#[test]
fn discovery_cannot_introduce_a_third_origin_credentials_downgrade_or_another_path() {
    let route = alternate().route.unwrap();
    for raw in [
        "https://other.onekvm.org/api/v1",
        "https://edge.onekvm.org.invalid/api/v1",
        "https://edge.onekvm.org:444/api/v1",
        "https://user@edge.onekvm.org/api/v1",
        "https://@edge.onekvm.org/api/v1",
        "https://%65dge.onekvm.org/api/v1",
        "https://edge.onekvm.org/api/v1?",
        "https://edge.onekvm.org/api/v1#",
        "https://edge.onekvm.org/API/V1",
        "https://edge.onekvm.org/a/../api/v1",
        "https://edge.onekvm.org\\api\\v1",
        "http://edge.onekvm.org/api/v1",
        "wss://edge.onekvm.org/api/v1",
        "https://edge.onekvm.org/api/v2",
    ] {
        let mut service = document(ALTERNATE);
        service.api_base = raw.into();
        assert!(route.validate(&mut service).is_err(), "accepted {raw}");
    }
    for raw in [
        "ws://edge.onekvm.org/device/v1",
        "wss://other.onekvm.org/device/v1",
        "wss://edge.onekvm.org:8443/device/v1",
        "wss://user@cloud.onekvm.org/device/v1",
        "wss://edge.onekvm.org/device/v1?auth",
    ] {
        let mut service = document(ALTERNATE);
        service.websocket_url = raw.into();
        assert!(route.validate(&mut service).is_err(), "accepted {raw}");
    }
    let mut bad = document(ALTERNATE);
    bad.web_app_url = "https://third.example/app".into();
    assert!(route.validate(&mut bad).is_err());
    let mut custom = document(ALTERNATE);
    custom.edition = Some("community".into());
    assert!(route.validate(&mut custom).is_err());
    let mut unsupported = document(ALTERNATE);
    unsupported.capabilities.clear();
    assert!(route.validate(&mut unsupported).is_err());
}

#[test]
fn only_the_builtin_origin_gets_access_even_when_custom_uses_the_same_address() {
    let builtin = configured("official");
    let alternate = alternate();
    let custom = configured("custom");
    assert!(builtin.is_official());
    assert!(!custom.is_official());
    assert_eq!(builtin.origin(), alternate.origin());
    assert_ne!(builtin.transport_origin(), alternate.transport_origin());
    for (client, count) in [(&builtin, 2), (&alternate, 0), (&custom, 0)] {
        let mut headers = HeaderMap::new();
        client.access_headers().apply(&mut headers);
        assert_eq!(headers.len(), count);
        let request = client
            .request_builder(http::Method::GET, client.endpoint.clone())
            .build()
            .unwrap();
        assert_eq!(
            request.headers().contains_key("cf-access-client-secret"),
            count == 2
        );
    }
}

#[test]
fn only_transport_outages_can_trigger_failover() {
    for error in [
        Error::AccessDenied,
        Error::AccessRequired,
        Error::BrowserChallenge,
        Error::InvalidDiscovery("unsupported".into()),
        api_error(StatusCode::UNAUTHORIZED, b""),
        api_error(StatusCode::FORBIDDEN, b""),
        api_error(StatusCode::TOO_MANY_REQUESTS, b""),
        api_error(
            StatusCode::BAD_REQUEST,
            br#"{"error":{"code":"invalid_code"}}"#,
        ),
        api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            br#"{"error":{"code":"read_only"}}"#,
        ),
        api_error(StatusCode::TEMPORARY_REDIRECT, b""),
    ] {
        assert!(!error.transport_failed(), "{error}");
    }
    assert!(api_error(StatusCode::GATEWAY_TIMEOUT, b"timeout").transport_failed());
    assert!(api_error(StatusCode::BAD_GATEWAY, b"<html>").transport_failed());
}

#[test]
fn only_explicit_rejection_allows_reuse_of_an_issued_enrollment_code() {
    assert!(api_error(StatusCode::BAD_REQUEST, b"").enrollment_rejected_or_unsent());
    for status in [408, 499, 502, 503, 504, 307] {
        let error = api_error(StatusCode::from_u16(status).unwrap(), b"");
        assert!(!error.enrollment_rejected_or_unsent());
    }
}

#[test]
fn changing_only_the_http_route_keeps_the_same_device_socket() {
    let target = |client: Client, credential: &str| SessionTarget {
        websocket_url: format!("wss://{}/device/v1", client.endpoint.host_str().unwrap()),
        credential: credential.into(),
        access_headers: client.access_headers(),
        official: client.is_official().then_some(client),
    };
    let primary = target(configured("official"), "one");
    assert_eq!(primary.key(), target(alternate(), "one").key());
    assert_ne!(primary.key(), target(alternate(), "two").key());
    assert_ne!(primary.key(), target(configured("custom"), "one").key());
}
