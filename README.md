# OneKVM Cloud extension

`onekvm-extension-cloud` connects a OneKVM device to an official or compatible
custom OneKVM Cloud endpoint. The current milestone implements service
discovery, one-time enrollment, a device-held Ed25519 identity, isolated device
credentials, a 30-second heartbeat, read-only connection status, a second-factor
**cloud login confirmation** provider, and the full native device UI remotely.
Discovery capabilities, authentication methods, the web app URL and deployment
access requirements are published in plugin status.

After a successful enroll/heartbeat against a cloud that advertises
`device-session`, the plugin keeps an authenticated WSS to `/device/v1`. Clouds
advertising `device-ui` select the native OneKVM UI by the device's OS version.
The extension relays `/api/` and `/plugins/` requests through Core's local Unix
API socket. Cloud ownership opens the transport only: the user must manually
sign in with a device account and complete its configured MFA. Device roles and
permissions apply unchanged. No cloud owner is delegated as an administrator.

The older privileged RPC console is disabled because it cannot enforce device
login or per-user permissions. The cloud endpoint returns
`device_login_required`, and this extension rejects legacy `offer` messages,
including those from a custom cloud. Native UI video and controls use ordinary
Core APIs after device login.

When a remote session ends, including a browser refresh or a lost transport,
the extension releases held keyboard keys and both mouse button reports.
Absolute mouse release preserves the last cursor coordinates.

Under **Account → Verification plugins**, enable OneKVM Cloud and confirm setup
from the email sent to the device owner. After a password check, choose
**Send email** to request a six-digit code. Enter it on the device or open the
approval or denial link and confirm your choice. Opening a link alone never
decides a request. The first decision ends the challenge. The code and links
expire together when the countdown ends. The subject includes the code, so
anyone who can see mail notifications may see it.

When you request a sign-in email or enable verification, the selected cloud
service may receive your IP address so the device owner can recognize the
request. This can be a private network address. Core uses the connection
address or a configured trusted reverse proxy. It omits the address when the
request arrives over the cloud console's local tunnel.

The cloud declares its additional device authentication through discovery
`device_access`. Leave credentials empty for `none`. Turnstile on the web
sign-in page does not require a Service Token on devices. The device's own
zero trust setting independently controls remote viewing and MCP. Enrolled
device credentials remain required. Older clouds may omit this field.

When the official service declares Access or returns an Access challenge, obtain a Service
Token from its administrator and enter the Client ID and Secret together. The
extension reports a missing identity separately from a rejected token. It sends
`CF-Access-Client-Id` and
`CF-Access-Client-Secret` only on REST requests and the device WebSocket
handshake at the official origin for which they were saved. Cloudflare
validates that workload identity first. OneKVM Cloud independently validates
the device's `odc_…` credential. An alternate host that requires Access
cannot use the original host's token.

Virtual media, terminal, serial and OTA are accessed through the native UI's
Core APIs with device user permissions. The manifest requests outbound network
access, `auth` for login confirmation, and `hid` for releasing held input when
a native console disconnects. The extension uses `video.webrtc` for the local
Core handshake. It does not request `power`.

## Official access hosts

**OneKVM official** keeps the service address `https://cloud.onekvm.org/`,
the Cloud instance and the device binding when a connection fails. The
status page shows the actual HTTPS host. **Open OneKVM Cloud** and browser
approval still open `https://cloud.onekvm.org/app`. The browser must be able
to reach that origin for account sign-in and passkeys. The callback stays on
the original HTTPS device origin. **Custom** uses only the configured origin
and port, even if the host is also an official access host. It never queries
the official TXT record.

The extension reads `cloud-access.onekvm.org.` from the system DNS resolver.
Operators publish **one bare hostname per TXT record**. Every host must be
a strictly controlled subdomain of `onekvm.org`. Within a record the device
concatenates all character strings. ASCII case, one final dot, duplicates
and record order do not affect selection. URLs, ports, paths, wildcards,
IP addresses and the parent domain are rejected.

Each host must serve the same official Cloud instance over HTTPS and WSS on
port 443, with a valid certificate for that hostname. Do not delegate names
in this trust boundary to unrelated services. The device checks TLS and v1
discovery at each selected origin before sending device credentials. The
advertised API, web app and signaling URLs may name the current host or
the canonical host. Device traffic stays on the selected host. The official
client follows no HTTP redirects.

HTTP and device signaling remember their last working hosts separately.
A transport outage on one leaves a healthy connection on the other intact.
A fresh nonempty TXT set replaces earlier alternatives for new connections.
To retire every alternate, publish just `cloud.onekvm.org`. Empty or failed
lookups retain working hints unless a previous update removed them. An
established WSS stays open until it disconnects. Neither record reordering
nor recovery of the original host displaces a healthy route.

On demand the worker refreshes TXT after its TTL (bounded to 1–3600 seconds).
Failed lookups back off from 10 seconds to five minutes. Lookup runs in the
background. Failover and rechecking a saved alternate wait up to 1.5 seconds
for TXT. Each discovery GET has a three-second timeout. Each round starts
up to 16 GETs within nine seconds. HTTP transport failures back off from one
to 30 seconds. WSS retries back off from one to 15 seconds and use a
five-second handshake timeout. A socket with no incoming frames for 65
seconds is closed and retried.

Connection failures and unstructured gateway outages trigger failover.
Authentication failures, invalid codes, rate limits and API errors are
reported to the caller. Discovery and a failed confirmation read may be
retried. A failed heartbeat is followed by a fresh report of current state.
An uncertain binding, approval, verification or cancellation POST is never
replayed. If manual binding cannot be confirmed, check the Cloud device
list before requesting a new code. The same code stays blocked across
restarts. If the device is listed but remains offline, verify the existing
binding with the service administrator.

## Console transport

The extension advertises `cloud-api-v2`. A v2 Core opens a data-only peer
without media tracks or native control. Only the authenticated HTTP and
WebSocket routes under `/api/` and `/plugins/` are forwarded. Media previews
keep their separate v1 handshake. Losing the signaling connection releases
its live preview, including any pending handshake. A replacement connection
can start its own preview. The browser obtains TURN credentials from Cloud
before connecting in relay-only mode or after a direct attempt fails in
automatic mode. The extension receives STUN URLs only.

In relay-only mode, the console carries authenticated video, audio and HID
WebSockets on that same data channel. Waiting a full round trip before
reading each local media frame can exhaust Core's socket buffer and time
out its writer. The extension pipelines up to 24 responses per media socket
and limits unacknowledged payload to 512 KiB for video and 64 KiB for audio.
A larger frame can travel alone. Each response still needs an acknowledgement
within 30 seconds. The transport's fragment window is unchanged.

When the window is full the extension keeps draining live media from Core.
It skips unsent audio packets and resumes a broken video reference chain at
a keyframe. It never fabricates feedback for skipped frames. HID, microphone
commands, timing replies and other control messages remain ordered. The
compatibility WSS proxy keeps its original single-response window.

A new peer on the same signaling socket can resume unacknowledged fragments
within the 25-second recovery window. Disconnecting the device or closing the
console cancels pending work.

### Online sessions

Cloud can include an optional `session_visitor_ip` on the authenticated
device socket for `api_offer`, `preview_offer` and media `ui_http` or
`ui_ws` openings. Each API peer uses the visitor address from its initial
offer across reconnect attempts. Browser frames and browser-supplied
headers cannot set the address. The extension adds a sensitive
`X-OneKVM-Session-Visitor-IP` header only when opening the corresponding
media request on a local Core socket. Core verifies the Cloud service
identity and uses this value only for its online session list. Older
Clouds and invalid or missing addresses leave only the OneKVM Cloud
label on compatible devices. Login confirmation is independent.

### Relay latency

On the authenticated `/device/v1` socket, the extension advertises
`relay_probe_v1: true`, `relay_probe_v2: true` and `relay_probe_v3: true`
in `ui_hello`. When a relay is allowed and needed, Cloud can compare the
sum of browser and device round-trip times to each relay across the
owner's eligible groups.
Direct connections and older clouds keep their existing behavior.

Cloud filters for authorized, registered, online UDP endpoints and removes
duplicates across groups. A `relay_probe` carries a `session_id` of `rtt_`
followed by 32 lowercase hexadecimal digits and an ordered `ice_servers`
array of `stun:<public IPv4>:<port>` strings (ports 1024–65535). The device
rejects the entire list for an invalid or duplicate endpoint or a mismatched
version. It never resolves hostnames or uses TURN credentials for probes.

| Distinct endpoints | Field on both request and reply | STUN Binding schedule |
| --- | --- | --- |
| 2–4 (v1) | Omitted | Three independent requests per endpoint at 0, 50 and 100 ms, each with a 600 ms timeout and an overall limit of 800 ms. |
| 5–32 (v2) | `relay_probe_v2: true` | Up to eight concurrent requests, 450 ms each. Complete one pass over all endpoints before retrying, up to three passes within 2200 ms. |
| More than 32 (v3) | `relay_probe_v3: true`, `relay_probe_run` and `relay_probe_batch` | Sequential batches of up to 32 endpoints, each with the v2 schedule. The final batch can have just one endpoint. |

Cloud uses each version only when the browser and device both support it. If the
required capability is missing, Cloud can use the existing load policy
over all eligible routes without truncating the list.

The device enforces a five-second cooldown after each challenge, including
across reconnects. Only the next v3 batch on the same socket can proceed
during that interval. The run ID equals the first challenge ID. Batch
numbers start at one and increase by one, with a new challenge ID each
time. A batch with fewer than 32 endpoints ends the run. The device echoes
all three v3 fields and accepts new batches for at most 20 seconds per run.
Disconnecting cancels outstanding requests. The `relay_rtt` reply carries
the same `session_id` and an ordered `relay_rtt_ms` array of median valid
samples in whole milliseconds. Zero means no valid sample.
The device never reports the mapped address from a Binding response.

## Security model

- Production endpoints must be clean HTTPS origins.
- Custom discovery URLs and redirects must stay on the configured origin.
- The Ed25519 seed and device credentials are atomically stored with mode
  `0600` below `$ONEKVM_EXTENSION_DATA`.
- Credentials are selected by logical HTTPS origin and Cloud `instance_id`.
  Official transport selection never migrates another service's credentials.
- Enrollment codes and device credentials are never passed in command-line
  arguments or written to logs.
- The Cloudflare Access secret is stored as a host-managed secret, marked
  sensitive in HTTP headers, and never included in status or diagnostics.
- Access credentials are applied only to the built-in official origin when
  configured; whether they are required depends on the deployment.
  They are not sent when the extension is switched to a custom endpoint.
- No option disables certificate validation.
- The cloud plugin never sends a device administrator identity or grants
  permission from cloud ownership. Only manually issued device session/MFA
  cookies pass through the UI relay. Cloud cookies and private delegation headers
  never reach Core; device cookies are isolated by device and cloud session.
- Native logout invalidates the device session. Reopening a console requires
  manual login; cloud sessions never restore a saved device password.

**OneKVM official** uses `https://cloud.onekvm.org` on both new and upgraded
devices. Before upgrading a device that uses cloud sign-in confirmation,
make sure you have a recovery code or another working verification method.
If you used an earlier official service, bind the device again when public
sign-in opens. Its binding codes, device credentials and Access tokens stay
scoped to the original service. **Custom** keeps your own HTTPS endpoint.

For either endpoint, open **Add device → Manual binding** in the same cloud
service, generate a one-time binding code, and save it in the device plugin.
Changing the service clears the code. The built-in endpoint also offers
**Connect with OneKVM Cloud** for browser approval.

Connection failures show localized explanations and recovery steps in English,
Simplified Chinese and Traditional Chinese. Raw errors stay in collapsed
diagnostic details. Runtime status includes an optional `error_code`; older
status files remain readable and the page can interpret legacy text-only errors.
Scheduled retries keep the last failure visible until a successful cycle;
routine heartbeats keep the online state stable. **Check connection status**
reads the worker status; the worker retries cloud requests automatically.

## Development

```sh
make test
```

Local-login confirmation uses `onekvm-extension-cloud --confirm` / `--cancel`.
The cloud instance must advertise `device-login-confirm`. If it also advertises
`device-login-code`, the extension supports the standard `begin`, `poll` and
`verify` steps with the remaining device challenge lifetime (up to 120 seconds).
Enrollment, older clients and link-only services keep the single-call flow.
If discovery also lists `device-login-ip`, the extension includes Core's
optional `client_ip` string only in `POST /device/v1/login-confirms`. This
capability is independent of `device-login-code`. Missing or invalid addresses
are omitted. The extension never substitutes the device's outbound address.
The service limits confirmation emails to five per device in 15 minutes and
denies the request after five incorrect codes.

For a one-cycle discovery/enrollment/heartbeat test, provide the same runtime
environment as the extension host and run:

```sh
cargo run -- --once
```

The deployable IPK must be built by `onekvm-distro` through its kas/OpenEmbedded
entrypoint; a host `cargo build` is not a device deployment artifact.
