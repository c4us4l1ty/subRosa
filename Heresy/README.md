# Heresy

A minimal Android GUI for a **transparent Tor proxy**. Flip one switch and every
TCP connection the device makes is redirected into Tor by netfilter, with DNS
carried inside the tunnel instead of leaking to the local resolver.

```
apps ──► iptables nat OUTPUT ──► Heresy bridges (Rust) ──SOCKS5──► Tor ──► internet
```

* Android 8.0+ (API 26), `arm64-v8a`, `armeabi-v7a`, `x86_64`
* Root required (`su`) — netfilter is the only way to be transparent without a
  userspace TCP/IP stack
* Tor is **not** bundled. Heresy attaches to a Tor SOCKS5 port; [Orbot] is the
  easiest source, termux `tor` works too
* No telemetry, no accounts, no background cloud anything

[Orbot]: https://guardianproject.info/apps/org.torproject.android/

---

## Install

Grab `Heresy.apk` (published by CI to `Heresy/dist/Heresy.apk`) and sideload it:

* `versionName` 0.1.0, `minSdk` 26, `targetSdk` 33
* `sha256 39468dfb1d3d33b0628dcb8af41dfb1dbd9f5e0af3ce7378cc4bccdfc50392f2`


```bash
adb install -r Heresy.apk
```

The APK is debug-signed so it installs directly. Enable "install unknown apps"
if you are copying it to the phone manually.

## Use

1. Install Orbot, open it, and **start Tor** (its SOCKS port must be 9050,
   *Settings → Tor → SOCKS port*).
2. Open Heresy, grant the `su` prompt.
3. Tap **ENABLE**. The status turns `RUNNING` and a notification appears.
4. Tap **TEST TOR**: Heresy dials `check.torproject.org` through the SOCKS
   endpoint and reports the HTTP status. Success means the whole chain works.
5. Tap **DISABLE** when you are done. Rules are removed and traffic is direct
   again.

Long-press **ENABLE** to force-flush leftover rules if a previous crash left the
device pointing at dead ports.

### Settings

| Field | Default | Meaning |
| --- | --- | --- |
| tor socks | `127.0.0.1:9050` | SOCKS5 endpoint of the Tor daemon |
| transparent tcp port | `9040` | where redirected TCP lands |
| transparent dns port | `9041` | where redirected UDP/53 lands |
| dns resolver | `1.1.1.1:53` | reached **over TCP through Tor** |
| tor app package | `org.torproject.android` | its UID is excluded so Tor's own circuits are not captured |
| extra excluded packages | `com.termux` | more UIDs that bypass the tunnel |
| drop non-DNS UDP | on | Tor cannot carry UDP; dropping beats leaking |
| block IPv6 egress | on | prevents v6 apps from escaping the tunnel |
| keep LAN/private direct | on | RFC1918 / link-local / CGNAT bypass the tunnel |

Settings apply on the next start.

## What it actually does to your device

* Creates two chains only: `HERESY` (`nat`, IPv4) and `HERESY6` (`filter`, IPv6),
  and inserts one jump each into `OUTPUT`.
* Redirects TCP to `127.0.0.1:9040`, UDP/53 to `127.0.0.1:9041`.
* Drops other UDP (configurable) and rejects non-loopback IPv6.
* On stop, timeout, or crash recovery it flushes and **deletes only those chains**.
  No global table flushes, ever.

Nothing is persisted across reboots: reboot the phone and you are direct again.

## Limitations, stated plainly

* **No Tor daemon = no anonymity.** Heresy does not start or bundle Tor.
* **UDP is not tunnelled.** QUIC, WireGuard, plain UDP game traffic: dropped.
  Many apps fall back to TCP; some do not.
* **IPv6 is blocked, not tunnelled.**
* Rooted devices only. Nothing here uses `VpnService`, so a non-root user gets an
  error, not a degraded mode.
* If `su` is revoked while running, rules stay until the next start/stop/cleanup.
* Devices that ship **nftables only** (no `iptables` binary) are not supported yet;
  the app reports `iptables not found` instead of silently doing nothing.
* Android's `nat` table is only consulted for the first packet of a flow, so
  long-lived connections opened before ENABLE keep going direct until they close.
* Debug signing — build your own release before distributing.

## Build

CI does it (`.github/workflows/heresy-apk.yml` → `Heresy/scripts/ci_build.sh`).
Locally, with an Android SDK + NDK + JDK 17:

```bash
bash Heresy/scripts/ci_build.sh
# → Heresy/android/app/build/outputs/apk/debug/app-debug.apk
```

On-device / termux, native library only:

```bash
bash Heresy/scripts/termux_build.sh
```

See [important.md](important.md) for the architecture and the rules future
contributors must follow.

## Legal

For use on devices you own or are authorised to administer. Transparently routing
your own traffic through Tor is legal in most places and illegal in some; you are
responsible for where you point this. The app collects nothing and sends nothing
anywhere except the traffic you generate plus one deliberate probe to
`check.torproject.org`.
