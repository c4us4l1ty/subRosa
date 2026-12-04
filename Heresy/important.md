# important.md — read this before touching Heresy

You are working on **Heresy**, a minimal Android app that turns the whole device's
TCP traffic into a transparent Tor proxy. It is a native Rust core (`libheresy.so`,
called over JNI) wrapped in a plain-framework Java UI. No AndroidX, no Kotlin, no
web assets, no analytics.

This file is the contract for every future agent. If something here conflicts with
your instincts, **this file wins**.

---

## 1. The one absolute rule: stay inside `Heresy/`

```
Heresy/                      <-- you may create, edit, move and delete anything here
../README.md                 <-- DO NOT TOUCH
../C.md, ../Python/, ../C/   <-- DO NOT TOUCH
../brokenpipe/               <-- DO NOT TOUCH
../PI/, ../Books/, ../bash/  <-- DO NOT TOUCH
```

* Every source file, script, test, asset and document you add belongs under `Heresy/`.
* Do **not** reformat, rename, "fix", update or delete anything in the rest of the
  repository. The top-level `README.md` says `DO NOT TOUCH ANYTHING!!! 😡😡` — take
  it literally.
* Never rewrite git history, never force-push, never touch other branches.
* Do not add files to the repo root for convenience.

**The single documented exception:** GitHub only reads workflows from
`.github/workflows/` at the repo root, so `../.github/workflows/heresy-apk.yml`
exists as a 40-line copy that only calls `Heresy/scripts/ci_build.sh` and
`Heresy/scripts/ci_publish.sh`. That file is the *only* thing outside `Heresy/`
that this project owns. Keep the canonical copy at `Heresy/ci/heresy-apk.yml` in
sync with it; change both or neither.

---

## 2. What the app does (and deliberately does not do)

```
app traffic
    |
    |  netfilter nat OUTPUT (installed with root)
    v
HERESY chain  --uid excluded?--> RETURN (bypass: Tor itself, terminals, LAN)
    |
    |  TCP  --> REDIRECT 127.0.0.1:9040 (transparent tcp bridge)
    |  UDP/53 -> REDIRECT 127.0.0.1:9041 (dns bridge)
    |  other UDP -> DROP (Tor cannot carry UDP)
    |  IPv6 -> REJECT in filter/OUTPUT (leak prevention)
    v
Rust bridges --SOCKS5--> Tor daemon 127.0.0.1:9050
```

* **Tor is not bundled.** Heresy attaches to an existing Tor SOCKS5 endpoint
  (Orbot by default, or `tor` inside termux). The README tells users this.
* **Root is required** (`su`) because netfilter is the only way to be transparent
  without a whole userspace TCP/IP stack. There is no VpnService mode; adding one
  is a rewrite, not a patch.
* **DNS never resolves locally.** Queries are re-framed as DNS-over-TCP and sent
  through the SOCKS5 tunnel to the configured resolver.
* No kill switch: if the process dies, the rules die with it (`stop()` removes
  them, and the next `start()` pre-cleans). Do not add persistence.
* No telemetry, no network calls other than the user's traffic and the deliberate
  `check.torproject.org` probe (TCP:80 through Tor).

---

## 3. Layout

```
Heresy/
  important.md              this file
  README.md                 user-facing documentation
  .gitignore
  rust/
    Cargo.toml              crate "heresy", cdylib+rlib, deps: jni, libc only
    src/lib.rs              JNI surface + engine state machine
    src/config.rs           key=value config parsing (golden rules live here)
    src/tcp.rs              SO_ORIGINAL_DST + socks + splice
    src/dns.rs              UDP -> DNS-over-TCP via socks
    src/socks.rs            SOCKS5 CONNECT client (no auth)
    src/iptables.rs         su, uid lookup, rule generation, cleanup
    src/logbuf.rs           bounded log ring drained by the UI
    src/stats.rs            atomic counters, JSON for the UI
  android/
    settings.gradle, build.gradle, gradle.properties
    app/build.gradle        AGP 8.5.2, minSdk 26, targetSdk 33, Java 17
    app/src/main/AndroidManifest.xml
    app/src/main/java/dev/heresy/app/Native.java       JNI declarations
    app/src/main/java/dev/heresy/app/Prefs.java        settings -> config block
    app/src/main/java/dev/heresy/app/HeresyService.java foreground service
    app/src/main/java/dev/heresy/app/MainActivity.java  programmatic UI
    app/src/main/res/...     strings, 2 vectors (launcher + notification icon)
  ci/heresy-apk.yml         canonical copy of the workflow
  scripts/ci_build.sh       ndk detection, cargo test, 3 ABI builds, gradle
  scripts/ci_publish.sh     commits dist/build.log + dist/Heresy.apk to branch
  scripts/termux_build.sh   build the .so on-device / in termux
  scripts/verify_project.py static consistency checks (run this first)
  tests/test_logic.py       python mirror of config/rules framing + golden values
  dist/                     CI output only (gitignored except by the CI commit)
```

The JNI contract is exact: `Java_dev_heresy_app_Native_<name>` in `lib.rs` must
match a `native` declaration in `Native.java`. `scripts/verify_project.py` checks
this, so run it before pushing.

---

## 4. Building

### 4.1 CI is the compiler (primary path)

`.github/workflows/heresy-apk.yml` runs when Rust/Android/script/CI sources
change on an `arena/**` branch (documentation and `dist/` are excluded from the
trigger), or via `workflow_dispatch`. It:

1. installs JDK 17, Rust stable + the three Android targets, Gradle 8.7;
2. runs `cargo test` on the host (logic must be green before cross builds);
3. builds `libheresy.so` for `arm64-v8a`, `armeabi-v7a`, `x86_64` with the NDK
   clang wrappers pinned to API 26;
4. runs `gradle assembleDebug`;
5. commits `Heresy/dist/build.log` and, on success, `Heresy/dist/Heresy.apk`
   back onto the same branch.

That last step exists because the sandbox that drives this project can read
`github.com`/`api.github.com` but **not** the Actions log or artifact hosts. Do
not remove it, and do not "clean up" the `dist/` commits unless you have another
way to retrieve the APK. To read a build failure: `git pull`, open
`Heresy/dist/build.log`, fix, push again.

The APK is debug-signed on purpose so it can be sideloaded. Replacing the signing
config with a real keystore is a release decision, not a refactor.

### 4.2 Termux / on-device

```bash
pkg install rust clang make
# Android SDK is not packaged for termux; build the native part only:
bash Heresy/scripts/termux_build.sh
```

It writes `libheresy.so` into `android/app/src/main/jniLibs/<abi>/`. To assemble
an APK you still need a JDK + Android SDK (`gradle assembleDebug`), which in
practice means a desktop or CI.

### 4.3 Local sanity without a toolchain

```bash
python3 Heresy/scripts/verify_project.py     # structure + JNI/package consistency
python3 -m unittest discover -s Heresy/tests # logic golden values
```

---

## 5. Coding conventions

* **Rust**: std + `libc` + `jni` only. No async runtime, no tokio, no heavy crates;
  this ships inside an APK. Every module keeps its tests in-file and every pure
  function (config parse, request framing, rule generation) must stay testable
  without a device.
* **Java**: framework APIs only (`android.*`, `org.json`). Do not add AndroidX or
  Kotlin "for convenience"; the app is 4 source files and stays that way. UI is
  built programmatically — no layout XML.
* **Shell**: `#!/usr/bin/env bash`, `set -uo pipefail`, and fail loudly with a
  distinct exit code. CI relies on those exit codes.
* **Ports**: 9040 TCP bridge, 9041 DNS bridge, 9050 Tor SOCKS. Change them in
  `Prefs.java` defaults *and* `Config::default()` together.
* **Logging**: `logbuf::log` only, with short lowercase lines. The UI caps at 12k
  chars, buffer at 400 lines.
* **Strings**: app strings live in `res/values/strings.xml` when they are user
  facing chrome; incidental log text may be inline.

---

## 6. Hard rules (do not do these)

1. Never modify anything outside `Heresy/` (the workflow copy is the only exception).
2. Never add network endpoints, telemetry, crash reporting or auto-update.
3. Never `iptables -F` or `-X` a table, never touch chains other than `HERESY`
   and `HERESY6`. Teardown must be chain-scoped; a blanket flush on a user's
   phone is a bricked network.
4. Never install rules for IPv6 unless you also handle removing them; `HERESY6`
   is a `filter` chain with a single `REJECT` - keep it that way.
5. Never claim UDP support. Tor has no `UDP ASSOCIATE`; the only honest options
   are drop (default) or bypass (opt-in, leaks).
6. Never lower `minSdk` below 26 or assume a VpnService-based design.
7. Never commit `libheresy.so`, `*.apk`, keystores, `rust/target/`, or `dist/`
   by hand — `dist/` is written only by CI.
8. Never silently change the config key names; `Prefs.buildConfig` and
   `Config::parse` must stay in lockstep (add a test when you add a key).
9. Do not rename the package `dev.heresy.app`; the JNI symbol prefix depends on it.
10. Do not promise Tor connectivity without a running Tor daemon. Say it plainly.

---

## 7. Debugging checklist (in order)

1. `python3 Heresy/scripts/verify_project.py` — catches drift without a compiler.
2. `cargo test` in `Heresy/rust` — logic only, no device needed.
3. CI run → `git pull` → read `Heresy/dist/build.log`.
4. On device: `adb logcat -s Heresy` (native logs go to the ring buffer and the UI
   log pane; `adb shell su -c 'iptables -t nat -L HERESY -n -v'` shows rules).
5. Tor reachability: the `TEST TOR` button runs `Native.probe`, which dials
   `check.torproject.org:80` through the SOCKS endpoint.
6. Stuck after a crash: long-press the toggle in the app, or
   `adb shell su -c 'iptables -t nat -D OUTPUT -j HERESY'` then restart the app.

---

## 8. Current status

Snapshot: 2026-12-04, branch `arena/73adbbe4-subrosa`, APK built by CI (run
green) and published to `Heresy/dist/Heresy.apk`
(`sha256 fe8efa149231dcae0010f2f14f037b85699570006b19e51dd8c66c2569547771`,
1.3 MB, debug-signed v2, `minSdk 26` / `targetSdk 33`).

Verified so far:

* **Build**: `cargo test` + three Android cross builds + `gradle assembleDebug`
  all green in CI (Ubuntu, NDK 27.3, Gradle 8.7, JDK 17).
* **APK contents**: `lib/{arm64-v8a,armeabi-v7a,x86_64}/libheresy.so`, correct ELF
  machine types, `classes.dex`, v2 signature present.
* **JNI wiring**: all nine `Java_dev_heresy_app_Native_*` symbols are exported
  from the shipped `.so` and match `Native.java` one for one.
* **Logic**: 24 Rust unit tests (config parsing, port/collision validation, SOCKS5
  request framing, DNS length framing, rule generation, chain-scoped cleanup,
  log ring, stats JSON) plus loopback integration tests that drive the real
  SOCKS5 client and DNS bridge against fake servers over sockets.
* **Static contract**: `scripts/verify_project.py` (95 checks) proves JNI names,
  package/namespace, ABI lists, config-key parity between `Prefs.java` and
  `Config::parse`, workflow copies and `.gitignore` all agree.
* **Bug found by CI and fixed**: `SO_ORIGINAL_DST` on a non-DNATed socket returns
  the socket's own destination, so a direct hit on the bridge port would have
  looped forever. `handle()` now refuses loopback destinations.

**Not** verified here: behaviour on real hardware. No emulator or device was
available, so treat the first install as a test: start Tor, confirm `TEST TOR`,
load an HTTP page, then check DNS. Expect to tune the bridge ports if the ROM
already uses 9040/9041.
* Known gaps (honest list): no bundled Tor, no kill switch across reboot, no
  automatic rule recovery after `su` revocation, IPv6 exclusion is coarse
  (`REJECT` except loopback/excluded UIDs), debug signing, no nftables-only
  device support (Android builds that ship `nft` without `iptables` fail with a
  clear error rather than a fallback).
* Tests: `cargo test` includes loopback integration tests for the SOCKS5 client
  and the DNS bridge (real sockets, no netfilter), plus a negative test proving
  `SO_ORIGINAL_DST` degrades to `None` on non-redirected sockets.
