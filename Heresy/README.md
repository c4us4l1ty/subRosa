# Heresy

One tap, everything through Tor. **No root. No Orbot. No second app.** Tor ships
inside Heresy, so there is nothing to install and nothing to configure.

```
other apps ──► VpnService (tun) ──► hev engine ──SOCKS5──► bundled tor ──► internet
```

* Android 8.0+ (API 26), `arm64-v8a`, `armeabi-v7a`, `x86_64`
* Bundled Tor daemon (`tor-android`, BSD-3) — starts and stops with the app
* Rootless VPN datapath (`hev-socks5-tunnel`, MIT) — Android's standard `VpnService`
* DNS is resolved **inside** the Tor circuit; the phone's resolver is never used
* No accounts, no telemetry, no remote config

## Install

Sideload `Heresy.apk` (CI publishes it to `Heresy/dist/Heresy.apk`):

```bash
adb install -r Heresy.apk
```

`versionName` 2.0.3 · `minSdk` 26 · debug-signed (replace the keystore for release).

APK: 29 MB, sha256 `dc0ede8280984e6d612578a525c531125d94571735df176b27e914bf5f1e3556`

## Use

1. Open Heresy.
2. Tap **CONNECT**. Android asks once for VPN permission — allow it.
3. The status walks `OFF → bootstrapping tor → CONNECTED`, with a key icon in the
   status bar while the tunnel is up. First connect often takes 10–40 s: Tor has
   to build its first circuit. Heresy keeps retrying for up to 150 s before
   giving up, instead of shutting Tor down after a few early failed probes.
4. Tap **TEST TOR** any time to prove the circuit works (it fetches
   `check.torproject.org` through Tor and reports the HTTP status). Note that
   this proves *Tor* works, not that other apps' traffic is entering the
   tunnel - Heresy excludes its own UID from the VPN.
5. Watch the two counters under the status line while you browse:
   `apps to tor` (packets the system handed to the tunnel) and `tor to apps`
   (packets Tor sent back). Both must move; if the first stays at 0 the OS is
   not routing into the tunnel, and if only the first moves nothing is coming
   back from Tor.
6. Tap **DISCONNECT** when done. Tor stops, the VPN closes, traffic is direct.
   While connected a watchdog re-checks both halves every 2 s: if the engine or
   the VPN dies, Heresy tears the rest down rather than black-holing traffic.

**RESET** stops Tor and the tunnel if something got stuck (e.g. Tor died mid-
session, or Android revoked the VPN).

## Why it works without root

* Android's `VpnService` gives the app a TUN file descriptor; no privileges needed
  beyond the one-time user consent.
* `hev-socks5-tunnel` (lwIP, in-process via JNI) turns the IP packets into SOCKS5
  streams pointed at `127.0.0.1:<tor socks>`.
* Heresy's own UID is excluded from the tunnel, so Tor's traffic takes the normal
  route instead of looping back into the VPN.
* **DNS:** Tor cannot carry UDP, so sending UDP:53 through the proxy would fail
  silently. Instead the VPN advertises a synthetic resolver (`198.18.0.2`), hev
  maps each name to a fake IP (`198.19.0.0/16`) and defers resolution to
  `SOCKS5 CONNECT <hostname>` — Tor resolves it at the exit node. No DNS leak.

## Limitations, stated plainly

* **UDP is not tunnelled.** Tor is TCP-only. QUIC/WebRTC/game traffic fails and
  apps fall back to TCP or break. There is no way around this without a second
  transport.
* **IPv6 is black-holed, not tunnelled.** The VPN claims `fc00::1/64` and the
  default v6 route so v6 traffic cannot slip around Tor, but there is no v6
  datapath: v6-only destinations simply fail.
* Some apps detect an active VPN and refuse to run. Nothing to do about it.
* Battery: Tor is a real daemon; expect noticeable drain while connected.
* No per-app split tunnelling yet, no auto-start on boot, no bridges/pluggable
  transports (censored networks that block Tor need bridges — not supported).
* First connect can be slow on poor networks; if `TEST TOR` never returns `OK`,
  the network is probably blocking Tor.

## Build

CI does it: `.github/workflows/heresy-apk.yml` → `scripts/ci_build.sh`
(JDK 21, NDK, Rust, clones and builds hev, then Gradle). Result:
`Heresy/android/app/build/outputs/apk/debug/app-debug.apk`.

Locally you need JDK 21, Android SDK 34, NDK (26+), Rust with the three Android
targets, and network access for Maven + the hev clone:

```bash
bash Heresy/scripts/ci_build.sh
```

Native library only (termux/desktop): `bash Heresy/scripts/termux_build.sh`.

Architecture and the rules future contributors must follow: [important.md](important.md).

## Credits

* Tor via [guardianproject/tor-android](https://github.com/guardianproject/tor-android) (BSD-3)
* Datapath via [heiher/hev-socks5-tunnel](https://github.com/heiher/hev-socks5-tunnel) (MIT, lwIP), pinned to commit `3648d5fa5c45f4a7591f9604d15621269e443479` and built from source by CI

## Legal

Use on devices you own or are authorised to administer. Routing your own traffic
through Tor is legal in most places and illegal in some. Heresy collects nothing
and talks to nothing except the network you route plus one deliberate probe to
`check.torproject.org`.
