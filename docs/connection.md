# Device connections and authentication

English | [简体中文](connection.zh-CN.md) · [Device setup](../README.md)

## Service discovery

The extension reads `/.well-known/onekvm-cloud` over HTTPS and checks for
`protocol` set to `onekvm-cloud`, `api_version` set to `1`, a nonempty
`instance_id` and support for
`device-enrollment` and `device-heartbeat`. Certificate validation is mandatory.

| Mode | Browser and device traffic | Heartbeat |
| --- | --- | --- |
| OneKVM official | The browser uses [cloud.onekvm.org/app](https://cloud.onekvm.org/app) for sign-in, passkeys and approval. Approval returns to the original HTTPS device address. The device can use verified alternate hosts. | The service sets the interval. The default is 30 seconds. |
| Custom | API, web app, redirects and signaling must use the configured host and port. The extension skips official host discovery. | Set 15–300 seconds on the device. |

The extension stores the Ed25519 identity and device credentials in
`$ONEKVM_EXTENSION_DATA` using atomic writes and mode `0600`. Credentials
belong to an HTTPS origin and an `instance_id`. When migrating from an
earlier official service, bind the device again at the new address.

If the official service requests Cloudflare Access, obtain a Service Token
from its administrator and enter both the Client ID and Client Secret.
A browser Turnstile check alone requires no token. The extension sends the
pair only to the original official host on HTTPS requests and the WebSocket
handshake. Alternate hosts and custom services never receive it. The extension
host stores the secret and omits it from status and diagnostics.

To run one discovery, enrollment and heartbeat cycle in the extension host’s
runtime environment, use `cargo run -- --once`. This can consume a saved
binding code and write credentials.

## Official host failover

At `cloud-access.onekvm.org.`, publish one bare hostname per TXT record.
Use only subdomains of `onekvm.org` under the operator’s control. Each must
serve the same Cloud instance over HTTPS and WSS on port 443 with a valid
certificate for that name. The device checks TLS and discovery before
sending its device credential. Official requests do not follow redirects.

HTTPS requests and signaling each keep their last working host.
**Active endpoint** shows the HTTPS host. A new nonempty TXT set replaces previous
alternates for new connections. Empty or failed lookups preserve existing
hints. To retire all alternates, publish only `cloud.onekvm.org`. An open
signaling connection stays on its current host until it disconnects.

| Operation | Timing |
| --- | --- |
| TXT lookup | Refresh on demand after the TTL, bounded to 1–3600 seconds. Retry after 10 seconds to 5 minutes. Failover waits up to 1.5 seconds for DNS. |
| Discovery | Start up to 16 requests within 9 seconds. Each has a 3-second timeout. |
| HTTP transport failure | Retry after 1–30 seconds with a fresh heartbeat. |
| Signaling | Allow 5 seconds for the handshake. Reconnect after 65 seconds without an incoming frame. Retry after 1–15 seconds. |

Transport failures and unstructured gateway errors trigger failover.
Authentication errors, invalid codes, rate limits and API errors go back to
the caller. The official client can retry discovery and read a pending
confirmation again. It never repeats a binding, approval, verification or
cancellation POST whose outcome is unknown. An uncertain binding code stays
blocked across restarts.

## Console and previews

After a successful heartbeat, `device-session` enables authenticated signaling
at `/device/v1`. With `device-ui`, Cloud selects the OneKVM interface for the
device’s OS version. The extension forwards only `/api/` and `/plugins/` to
Core. Device login and MFA cookies authorize the session. Cloud identity
headers and legacy privileged console offers are rejected. When the console
disconnects, the extension releases held keys and mouse buttons.

- With `cloud-api-v2`, the **console** sends [binary records](../src/api_wire.rs)
  over a WebRTC data channel between the browser and Core. A replacement peer
  on the same signaling connection has 25 seconds to resume unacknowledged
  fragments. Closing the console cancels pending work.
- Each **live media** socket on the data channel can have up to 24
  outstanding responses, capped at 512 KiB for video or 64 KiB for audio.
  A larger frame can travel alone. Acknowledgements are due within 30 seconds.
  Under load, the extension drops unsent audio and resumes video at a
  keyframe. Controls stay ordered. The compatibility proxy allows one
  outstanding response per socket.
- **Live previews** use a separate handshake. Losing signaling
  cancels pending and active previews on that connection.
- For **relayed connections**, the browser obtains TURN credentials. The
  device [probes authorized relays](../src/session/relay_probe.rs) with STUN
  in batches of up to 32 endpoints and returns median round-trip times.

Direct network connections to the MCP plugin still require its access token,
regardless of the cloud permissions.

## Login confirmation and IP addresses

The host calls `--confirm` and `--cancel` when the service advertises
`device-login-confirm`. Setup and older services use email links.
`device-login-code` adds a six-digit code for sign-in. The first confirmed
decision wins. Code and links expire together after at most 120 seconds.
Five wrong codes deny the request. The service allows five emails per
device in 15 minutes.

| Field | Source and use |
| --- | --- |
| `client_ip` | With `device-login-ip`, the extension sends Core’s client address only when creating a login confirmation. Core omits it for logins through the cloud console tunnel. |
| `session_visitor_ip` | Cloud can supply the visitor address over authenticated signaling for the online session list. Browser headers cannot set it. It grants no permissions. |
