# OneKVM Cloud extension

English | [简体中文](README.zh-CN.md)

Link your device to [OneKVM Cloud](https://cloud.onekvm.org/app) or a compatible
self-hosted service to open the OneKVM console from your device list.
The console still requires a **local device account** and uses that account’s
permissions and two-factor authentication settings.

## Connect a device

Sign in to the device over HTTPS. Under **Advanced settings → Cloud services**,
install **OneKVM Cloud** if needed. Click **Start this service**, then **Open**.

Only one cloud service can run at a time. Switching disconnects the current
session, so make sure you can sign in over your LAN or VPN first. If you use
email verification, keep a recovery code or another sign-in method available.

### Browser approval (official service only)

Choose **OneKVM official** and save any changes. Click **Connect with OneKVM Cloud**,
sign in and choose **Connect device**. The browser returns to your device.

### Binding code (official or self-hosted service)

1. Choose **OneKVM official** or **Custom**. For a custom service, enter just
   the HTTPS origin, such as `https://cloud.example.com`. Include the port if
   needed. Leave out paths, query strings, fragments and sign-in details.
2. In the same cloud service, choose **Add device → Manual binding → Create binding code**.
3. On the device, paste the one-time code into **Binding code** and click
   **Save settings**.

To switch an enrolled device to another service, click **Change cloud service**.
Changing the endpoint clears the code.

## Open the console

When the extension shows **Device enrolled** and **Online**, click
**Open OneKVM Cloud**. Select the device and sign in with your local account.
On a shared computer, sign out of both the device and OneKVM Cloud when done.

## Cloud permissions

These permissions are independent and off by default. They take effect
without a console login.

| Setting | What it allows |
| --- | --- |
| **Allow cloud screenshots** | Let the cloud service request a screenshot for the device list. |
| **Allow a read-only cloud view** | Show live video without keyboard or mouse control. |
| **Allow cloud access to the MCP plugin** | With the MCP plugin installed and enabled, clients you authorize can capture the screen even when cloud screenshots are off. They can also use the keyboard, mouse and available power controls. |

Turn on **Zero trust** and click **Save settings** to disable all three.
The console still works over WebRTC. To restore any permission, turn off
**Zero trust**, select the permissions you want and save again.

## Confirm device sign-ins by email

On the device, open **Account → Account settings → Verification plugins** and
enable **OneKVM Cloud**. The device owner must open the email link and confirm
setup on the page.

At sign-in, enter your device password, choose **OneKVM Cloud** and click
**Send email**. Before the countdown ends, enter the six-digit code from the
email subject or have the owner follow the approval link and confirm.
To reject an unexpected request, follow the denial link and confirm.
Opening a link alone has no effect.

The device may share your IP address, including a private address, with the
cloud service for these emails. Lock screen notifications may show the code.

## Troubleshooting

| Problem | What to do |
| --- | --- |
| Online install unavailable | Upload a signed `.ipks` bundle for your device and OS version under **Advanced settings → Plugins**. |
| Binding code invalid or expired | Generate a new code and save it on the device. |
| Could not confirm device enrollment | Request a new code only if the device is missing from the cloud device list. If it’s listed but stays offline, ask the service administrator to check the binding. |
| Device offline | The device retries automatically. Check its network, DNS and clock. Open **Diagnostic details** for the error. |
| Console won’t open with zero trust on | Sign in over your LAN or VPN and check WebRTC and TURN connectivity. Zero trust disables the cloud HTTP proxy fallback. |

## Development

Run `make test` for the Rust and web tests. Build the `onekvm-extension-cloud`
IPK through `onekvm-distro`.

[Connection and authentication](docs/connection.md) · [GPL-3.0-only](LICENSE)
