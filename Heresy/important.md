# important.md — read this before touching Heresy

Heresy is a **rootless Android app that routes the whole device through Tor**:
one tap to connect, Tor is bundled, nothing else to install. Native core is Rust;
the packet datapath is the MIT-licensed `hev-socks5-tunnel` engine (C/lwIP); the
shell is plain-framework Java. No AndroidX UI, no Kotlin, no analytics.

Version 1 was a **root** transparent proxy driven by netfilter. It is gone — see
§9. Do not reintroduce `su` or `iptables`.

If anything here conflicts with your instincts, **this file wins**.

---

## 1. The one absolute rule: stay inside `Heresy/`

```
Heresy/                      <-- you may create, edit, move and delete anything here
../README.md, ../C.md, ../C/ <-- DO NOT TOUCH
../Python/, ../brokenpipe/   <-- DO NOT TOUCH
../PI/, ../Books/, ../bash/  <-- DO NOT TOUCH
```

The top-level `README.md` says `DO NOT TOUCH ANYTHING!!! 😡😡`; take it literally.
Never rewrite history, never force-push, never touch other branches.

**Single documented exception:** GitHub only reads workflows from
`.github/workflows/`, so `../.github/workflows/heresy-apk.yml` exists. It only
calls `Heresy/scripts/ci_build.sh` and `ci_publish.sh`. Keep it byte-identical to
`Heresy/ci/heresy-apk.yml` (`scripts/verify_project.py` enforces this).

---

## 2. Architecture (rootless)

```
            ┌───────────────────────── app process (uid = Heresy) ─────────────────────────┐
 apps ──►   │  VpnService  ──tun fd──►  hev-socks5-tunnel (lwIP)  ──SOCKS5──►  tor (AAR)   │  ──► internet
 (other     │  198.18.0.1/24              Rust: dlopen + thread         127.0.0.1:9050     │
  apps)     │  DNS 198.18.0.2                                                                 │
            └─────────────────────────────────────────────────────────────────────────────────┘
                       ▲
                       └── Heresy's own uid is *disallowed* from the tunnel, otherwise Tor's
                           circuits would be routed back into the tunnel (instant loop).
```

Key decisions, and why they are not negotiable:

* **Tor is bundled** (`info.guardianproject:tor-android`), started in-process by
  `TorManager`. No Orbot, no termux, no root, no second app.
* **The datapath is hev, not us.** A VPN must answer packets for *arbitrary*
  destination IPs. smoltcp cannot listen on wildcard addresses/ports (upstream
  PR #1203 is unmerged), so a hand-written Rust stack is not viable. hev is MIT,
  lwIP-based, takes the TUN fd directly in-process, and is what Orbot-class apps
  use in practice.
* **DNS is mapped, never forwarded.** Tor's SOCKS has no `UDP ASSOCIATE`; any
  UDP:53 that reaches the proxy fails. hev's `mapdns` intercepts queries for
  `198.18.0.2:53`, hands out fake IPs from `198.19.0.0/16`, and defers the actual
  resolution to `SOCKS5 CONNECT <hostname>` so **Tor** resolves the name. That is
  the only correct DNS path; never advertise a real resolver as VPN DNS.
* **No UDP.** Tor carries TCP only. Non-DNS UDP dies; apps fall back to TCP or
  break. Say this plainly in docs instead of pretending otherwise.

---

## 3. Layout

```
Heresy/
  important.md                 this file
  README.md                    user-facing docs
  rust/
    Cargo.toml                 crate "heresy", cdylib+rlib, deps: jni only
    src/lib.rs                 JNI surface, tunnel lifecycle, tor probe, stats
    src/hev.rs                 dlopen driver + config yaml (mapdns contract)
    src/socks.rs               SOCKS5 CONNECT client (used by the probe)
    src/logbuf.rs              bounded log ring drained by the UI
  android/
    settings.gradle, build.gradle, gradle.properties
    app/build.gradle           AGP 8.5.2, minSdk 26, targetSdk 33, JDK 21 toolchain
    app/src/main/AndroidManifest.xml
    .../java/dev/heresy/app/
      MainActivity.java        one screen: CONNECT, TEST TOR, RESET, log
      HeresyService.java       foreground orchestrator: tor -> probe -> vpn
      HeresyVpnService.java    VpnService: tun, mapdns dns, disallowed app, fd -> Rust
      TorManager.java          bundled TorService wrapper
      Native.java              JNI declarations (must match lib.rs)
  ci/heresy-apk.yml            canonical workflow copy
  scripts/ci_build.sh          hosts hev (ndk-build), cargo, gradle assembly
  scripts/ci_publish.sh        commits dist/build.log + dist/Heresy.apk to the branch
  scripts/termux_build.sh      native build for termux/desktop
  scripts/verify_project.py    static checks (JNI, manifest, mapdns, ABIs, CI)
  tests/test_logic.py          python mirror of the VPN/mapdns contract
  dist/                        CI output (gitignored; CI force-adds)
```

JNI contract: every `Java_dev_heresy_app_Native_*` symbol in `lib.rs` must match a
`public static native` in `Native.java`. `verify_project.py` compares the sets.

---

## 4. Build

### 4.1 CI is the compiler

`.github/workflows/heresy-apk.yml` → `scripts/ci_build.sh`, on any change under
`Heresy/{rust,android,scripts,ci}` (docs and `dist/` do not trigger). It:

1. installs **JDK 21** (required: `tor-android` 0.4.8.21.1 ships Java 21
   bytecode, class v65; JDK 17 fails with "class file has wrong version 65.0"),
   Rust + three Android targets, Gradle 8.7;
2. clones **hev-socks5-tunnel** (MIT) and cross-compiles it with `ndk-build` for
   `arm64-v8a`, `armeabi-v7a`, `x86_64` into `jniLibs`;
3. `cargo test` on the host, then builds `libheresy.so` for the same ABIs;
4. `gradle assembleDebug`, then commits `Heresy/dist/build.log` and on success
   `Heresy/dist/Heresy.apk` back onto the branch.

That last step exists because the driving sandbox cannot read Actions logs or
artifact zips. Read failures with `git pull` → `Heresy/dist/build.log`.
CI's own commits use `GITHUB_TOKEN` and never re-trigger the workflow.

### 4.2 Termux / local

```bash
pkg install rust clang make          # native lib only
bash Heresy/scripts/termux_build.sh
```

APK assembly still needs a JDK 21 + Android SDK (CI does this).

### 4.3 Without a toolchain

```bash
python3 Heresy/scripts/verify_project.py     # structure, JNI, manifest, mapdns
python3 -m unittest discover -s Heresy/tests # contract golden values
```

---

## 5. Coding conventions

* **Rust**: std + `jni` only (dlopen comes straight from libdl). No async runtime, no new crates without a
  written reason. Pure functions (`config_yaml`, framing) stay testable on host.
* **Java**: framework APIs only. No AndroidX *UI*, no Kotlin. The only AndroidX
  artifact is `localbroadcastmanager`, which `tor-android` requires at runtime.
  UI is built programmatically; no layout XML.
* **Threading**: `HeresyService` does the slow work (tor bootstrap) off the main
  thread; `hev` runs on its own Rust thread; the UI polls at 800 ms.
* **Ports/addresses**: tun `198.18.0.1/24`, mapdns `198.18.0.2:53`, fake IP range
  `198.19.0.0/16`, Tor SOCKS on loopback (port comes from `TorService.socksPort`,
  do not hardcode 9050 anywhere except defaults).
* **Logging**: `logbuf::log` from Rust; `Log.i(TAG, ...)` from Java. The UI pane
  caps at 12k chars.

---

## 6. Hard rules (do not do these)

1. Never modify anything outside `Heresy/` (the workflow copy is the exception).
2. Never add `su`, `iptables`, `VpnService.protect`-free root paths, or any
   privileged requirement. Rootless is the product.
3. Never point VPN DNS at a real resolver — Tor cannot carry the UDP query, and
   the tunnel will look connected while nothing resolves.
4. Never add telemetry, remote config, crash reporting or auto-update.
5. Never bump `tor-android` past 0.4.8.x without checking bytecode level and that
   `TorService.socksPort` / `getTorrc` still exist (0.4.9.13+ removed
   `EXTRA_PACKAGE_NAME`; some 0.4.9.x builds are Java 24 bytecode).
6. Never lower the CI JDK below 21, or the tor AAR stops compiling.
7. Never keep the app's own uid inside the tunnel (`addDisallowedApplication`) —
   Tor's circuits would loop back through the VPN.
8. Never claim UDP support. Non-DNS UDP is not tunnelled.
9. Never commit `libheresy.so`, `libhev-socks5-tunnel.so`, `*.apk`, `dist/`, or
   `rust/target/` by hand.
10. Do not rename package `dev.heresy.app`; JNI symbol prefixes depend on it.

---

## 7. Debugging checklist

1. `python3 Heresy/scripts/verify_project.py` — catches drift without a compiler.
2. `cargo test` in `Heresy/rust` — config/probe/framing logic.
3. CI → `git pull` → `Heresy/dist/build.log`.
4. Device: `adb logcat -s HeresyVpn HeresyService HeresyTor Heresy`,
   `adb shell dumpsys connectivity | grep -i tun`, `adb shell ip rule`.
5. Tor state: `TorManager.socksPort()` must be > 0; then `Native.probe` (TEST TOR)
   must return `OK HTTP/...`. A listening port without a circuit is not success.
6. Nothing resolves but TCP works: check the mapdns address matches
   `addDnsServer` in `HeresyVpnService` and `mapdns.address` in `hev.rs`.
7. RESET button / `adb shell am force-stop dev.heresy.app` clears everything.

---

## 8. Current status

Snapshot: 2026-12-05, branch `arena/73adbbe4-subrosa`, **v2.0.3** —
`dist/Heresy.apk`, 29 MB, sha256 `dc0ede8280984e6d612578a525c531125d94571735df176b27e914bf5f1e3556`.

Verified by CI + static checks (not by a device — none was available):

* **Toolchain**: JDK 21 → hev cross-compiled with `ndk-build` for three ABIs →
  `cargo test` → `gradle assembleDebug` → APK published (≈29 MB: tor ~9 MB/ABI,
  hev ~0.35 MB, rust ~0.4 MB).
* **APK contents**: `lib/{arm64-v8a,armeabi-v7a,x86_64}/{libtor.so,
  libhev-socks5-tunnel.so, libheresy.so}`, `TorService` merged into the manifest,
  `HeresyVpnService` declared with `BIND_VPN_SERVICE`.
* **JNI parity**: 9 `Java_dev_heresy_app_Native_*` symbols exported by
  `libheresy.so` and matched to `Native.java`.
* **Config contract**: `config_yaml` is unit-tested to emit top-level `tunnel:`,
  `socks5:`, `mapdns:`, `misc:` sections with 2-space children. Every key was
  checked against `src/hev-config.c` (`tunnel.{name,mtu,ipv4,ipv6}`,
  `socks5.{address,port,udp}`, `mapdns.{address,port,network,netmask,cache-size}`,
  `misc.{log-level,connect-timeout,read-write-timeout}`) and all exist.
* **Datapath validated against hev source**: the tun netif is registered with
  `NETIF_FLAG_PRETEND_TCP|PRETEND_UDP` (so DNS sent to `198.18.0.2` is accepted
  even though the interface is `198.18.0.1`), UDP to `mapdns.address:53` is
  intercepted in `udp_recv_handler`, and fake IPs are converted back to
  hostnames by `hev_mapped_dns_lookup` inside `hev_socks5_addr_from_lwip`;
  i.e. the SOCKS5 CONNECT carries a domain name and Tor resolves it.
* **Tests**: 16 Rust unit tests, 18 Python contract tests, 88 static checks, all
  executed by CI before the build (they used to be decoration).
* **Bugs caught before release** (both would have produced a dead app):
  1. `format!` line continuations flattened the YAML, nesting `socks5`/`mapdns`
     inside `tunnel:` — hev would fall back to `127.0.0.1:1080`. Fixed and pinned
     by `top_level_sections_are_not_nested`.
  2. IPv6 was left un-routed, which lets v6-capable apps bypass Tor entirely.
     `HeresyVpnService` now claims `fc00::1/64` and black-holes `::/0`.
  3. `isRunning`/`stats` reported the tunnel as up whenever a slot existed, even
     after the engine died. Liveness is now `ENGINE_ALIVE` + a generation
     counter, so a late-finishing predecessor cannot mark its successor dead.
  4. `tunnelStart` returned success even when `libhev-socks5-tunnel.so` could not
     be loaded (`hev::validate()` now fails first), and a second start could run
     concurrently with the previous engine, which owns process-global lwIP state
     (`retire()` now unwinds and joins it first).
  5. `hev_socks5_tunnel_quit` only sets a global stop flag; issuing it with no
     engine alive poisons the *next* start, which exits immediately. Quit is now
     only issued while our engine thread is known alive.
  6. `HeresyVpnService.onDestroy` left the engine and the tun fd running when the
     system destroyed the service; teardown is now unconditional and idempotent.
  7. `TorService.socksPort` keeps its last value after Tor stops, so a reconnect
     raced against a dead port and reported a tunnel carrying nothing.
     `TorManager.isListening()` now gates both the bootstrap and the VPN start.
  8. `HeresyService` could run two bootstraps at once and claimed "connected"
     if either half (VPN or engine) was up; it now requires both and tears down
     otherwise.
  9. **There was no way to cancel.** The button only turned into DISCONNECT once
     the tunnel was fully up, so during the 10-150 s bootstrap (or after a failed
     attempt) the screen sat on CONNECT with nothing to press. The service now
     publishes an explicit state (idle/connecting/connected/stopping) and the
     button reads it: CONNECT → CANCEL → DISCONNECT → STOPPING.
 10. RESET called native teardown on the UI thread, which can block for seconds
     while the engine unwinds; it now goes through the same background path as
     DISCONNECT.
 11. **The engine was not pinned.** `ci_build.sh` cloned hev's default branch, and
     it demonstrably drifted between two of our own builds (`2442a20…` then
     `3648d5f…`) with no review or record. Now pinned, the checkout is asserted
     against the pin, and the three symbols we dlopen are verified with `nm -D`
     at build time instead of failing silently on a phone.
 12. **CI never ran the checks.** 88 static checks and 18 contract tests existed
     but only ran by hand. Both now run before the build, so drift fails the run.
 13. **No watchdog.** Once CONNECTED nothing watched the tunnel: a dead engine or
     a revoked VPN left the other half running and silently black-holed all
     traffic. A 2 s watchdog now tears the stack down and says so.
 14. The Python config mirror had drifted from the Rust generator (no `ipv6`), so
     the contract tests asserted a config the app never emitted; they now compare
     the two line by line. The stats test still described the v1 JSON blob.

**Not verified — the honest gap:** the datapath has never run on hardware.
tun → hev → tor → page load is designed from documented behaviour, not observed.
First install is the acceptance test; expect to debug from `adb logcat -s
HeresyVpn HeresyService HeresyTor` plus the in-app log.

## 9. Version history

* **v1** (`../` history): root + netfilter transparent proxy, `SO_ORIGINAL_DST`
  splices, iptables `HERESY`/`HERESY6` chains. Worked in CI, never run on device.
  Removed because it required `su` and a separately installed Tor (Orbot/termux).
* **v2** (this): rootless VpnService + bundled Tor + hev engine. One app, one tap.
