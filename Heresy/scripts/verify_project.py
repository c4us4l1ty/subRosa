#!/usr/bin/env python3
"""Static consistency checks for Heresy v2 (rootless VpnService design).

Catches the drift that normally costs a CI cycle: JNI name mismatches, a VPN
service missing its permission/intent filter, ABI lists that disagree with the
build scripts, a datapath that reintroduces netfilter, and workflow copies that
have diverged.

Exit code 0 = all good, 1 = at least one failure.
"""

from __future__ import annotations

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
REPO = ROOT.parent

failures: list[str] = []
notes: list[str] = []


def check(condition: bool, message: str) -> None:
    if condition:
        notes.append("ok   " + message)
    else:
        failures.append(message)


def read(path: pathlib.Path) -> str:
    return path.read_text(encoding="utf-8")


JAVA = ROOT / "android/app/src/main/java/dev/heresy/app"


def test_layout() -> None:
    required = [
        "important.md",
        "README.md",
        "rust/Cargo.toml",
        "rust/src/lib.rs",
        "rust/src/hev.rs",
        "rust/src/socks.rs",
        "rust/src/logbuf.rs",
        "android/settings.gradle",
        "android/build.gradle",
        "android/app/build.gradle",
        "android/app/src/main/AndroidManifest.xml",
        "scripts/ci_build.sh",
        "scripts/ci_publish.sh",
        "scripts/termux_build.sh",
        "ci/heresy-apk.yml",
        "tests/test_logic.py",
    ]
    for rel in required:
        check((ROOT / rel).is_file(), f"exists: {rel}")

    for stale in ["rust/src/iptables.rs", "rust/src/tcp.rs", "rust/src/dns.rs", "rust/src/config.rs"]:
        check(not (ROOT / stale).exists(), f"legacy netfilter module removed: {stale}")


def test_java() -> None:
    for name in ["MainActivity", "HeresyService", "HeresyVpnService", "Native", "TorManager"]:
        check((JAVA / f"{name}.java").is_file(), f"java source: {name}.java")
    check(not (JAVA / "Prefs.java").exists(), "Prefs.java removed (settings came from tor)")

    native_java = read(JAVA / "Native.java")
    lib_rs = read(ROOT / "rust/src/lib.rs")
    java_methods = set(re.findall(r"public\s+static\s+native\s+\S+\s+(\w+)\s*\(", native_java))
    rust_symbols = set(re.findall(r"fn\s+Java_dev_heresy_app_Native_(\w+)", lib_rs))
    check(bool(java_methods), "Native.java declares native methods")
    check(
        java_methods == rust_symbols,
        f"JNI surface matches: java={sorted(java_methods)} rust={sorted(rust_symbols)}",
    )

    vpn = read(JAVA / "HeresyVpnService.java")
    check("extends VpnService" in vpn, "HeresyVpnService extends VpnService")
    check("addDisallowedApplication" in vpn, "own uid excluded from the tunnel")
    check("addDnsServer(\"198.18.0.2\")" in vpn or "VPN_DNS" in vpn, "dns points at mapdns endpoint")
    check("198.18.0.1" in vpn, "tun address set")
    check("establish()" in vpn, "tun is established")
    check("Native.tunnelStart" in vpn, "tunnel handed to the rust core")


def test_manifest() -> None:
    manifest = read(ROOT / "android/app/src/main/AndroidManifest.xml")
    check('.HeresyVpnService' in manifest, "vpn service declared")
    check('android.permission.BIND_VPN_SERVICE' in manifest, "vpn service permission present")
    check('android.net.VpnService' in manifest, "vpn service intent filter present")
    check('android.permission.FOREGROUND_SERVICE' in manifest, "foreground service permission")
    check('android.permission.INTERNET' in manifest, "internet permission")


def test_gradle() -> None:
    app = read(ROOT / "android/app/build.gradle")
    props = read(ROOT / "android/gradle.properties")
    check("minSdk 26" in app, "minSdk is 26 (Android 8.0)")
    check("info.guardianproject:tor-android" in app, "bundled tor dependency declared")
    check("androidx.localbroadcastmanager" in app, "tor-android runtime dep declared")
    check("android.useAndroidX=true" in props, "androidx enabled for tor-android")

    abi_block = re.search(r"abiFilters([^\n]*)", app)
    gradle_abis = set(re.findall(r"'([\w-]+)'", abi_block.group(1))) if abi_block else set()
    build_script = read(ROOT / "scripts/ci_build.sh")
    check(bool(gradle_abis), f"abiFilters declared: {sorted(gradle_abis)}")
    for abi in sorted(gradle_abis):
        check(abi in build_script, f"ci_build.sh builds {abi}")


def test_native() -> None:
    cargo = read(ROOT / "rust/Cargo.toml")
    check('crate-type = ["cdylib", "rlib"]' in cargo, "crate builds a cdylib")

    hev = read(ROOT / "rust/src/hev.rs")
    check("hev_socks5_tunnel_main_from_file" in hev, "hev entry point used")
    check("hev_socks5_tunnel_quit" in hev, "hev shutdown handled")
    check("mapdns:" in hev and "198.18.0.2" in hev, "mapdns configured (Tor has no UDP)")
    check("address: 127.0.0.1" in hev, "socks target is loopback tor")
    check("dlopen" in hev, "engine loaded at runtime")

    lib = read(ROOT / "rust/src/lib.rs")
    for forbidden, why in [
        ("iptables", "no netfilter without root"),
        ("su ", "no root escalation"),
        ("SO_ORIGINAL_DST", "no transparent socket tricks"),
    ]:
        check(forbidden not in lib.lower(), f"rust core free of {why}")

    mods = set(re.findall(r"^mod (\w+);", lib, re.MULTILINE))
    on_disk = {p.stem for p in (ROOT / "rust/src").glob("*.rs")} - {"lib"}
    check(mods == on_disk, f"modules match files: {sorted(mods)} vs {sorted(on_disk)}")


def test_ci() -> None:
    root_wf = REPO / ".github/workflows/heresy-apk.yml"
    copy_wf = ROOT / "ci/heresy-apk.yml"
    check(root_wf.is_file(), "root workflow exists (GitHub requires this location)")
    if root_wf.is_file() and copy_wf.is_file():
        check(read(root_wf) == read(copy_wf), "root workflow and Heresy/ci copy identical")

    build = read(ROOT / "scripts/ci_build.sh")
    check("cargo test" in build, "ci runs host unit tests")
    check("hev-socks5-tunnel" in build, "ci builds the hev engine")
    check("ndk-build" in build, "ci uses the ndk for hev")
    check("assembleDebug" in build, "ci assembles the apk")

    ignore = read(ROOT / ".gitignore")
    for pattern in ["rust/target/", "android/app/build/", "dist/*.apk"]:
        check(pattern in ignore, f".gitignore covers {pattern}")


def test_outside_scope() -> None:
    allowed_outside = {".github/workflows/heresy-apk.yml"}
    try:
        import subprocess

        out = subprocess.run(
            ["git", "-C", str(REPO), "status", "--porcelain"],
            capture_output=True, text=True, check=False,
        ).stdout
    except Exception:  # pragma: no cover
        return
    for line in out.splitlines():
        path = line[3:].strip().strip('"')
        if not path or path.startswith("Heresy/") or path in allowed_outside:
            continue
        failures.append(f"change outside Heresy/: {path}")


def test_lifecycle() -> None:
    """Invariants that only bite at runtime, so nothing else would catch them."""
    lib = read(ROOT / "rust/src/lib.rs")
    hev = read(ROOT / "rust/src/hev.rs")
    vpn = read(JAVA / "HeresyVpnService.java")
    tor = read(JAVA / "TorManager.java")
    svc = read(JAVA / "HeresyService.java")

    # A published SOCKS port outlives the daemon; it must be probed, not trusted.
    check("isListening" in tor, "TorManager probes the socks port before use")
    check("TorManager.isListening(port)" in svc, "bootstrap waits for a listening port")
    check("TorManager.isListening(socksPort)" in vpn, "vpn service refuses a dead socks port")
    check("TorService.socksPort = -1" in tor and "currentPort > 0 && isListening(currentPort)" in tor,
          "stale Tor SOCKS port is cleared unless its listener is live")
    check("while (!stopping && System.currentTimeMillis() < deadline)" in svc
          and "attempt < 3" not in svc and "Duration::from_secs(8)" in lib,
          "Tor circuit probes retry through the bootstrap budget with bounded attempts")

    # Teardown must release the engine and the tun even without an explicit STOP.
    check("tearDown()" in vpn.split("onDestroy")[1] if "onDestroy" in vpn else False,
          "HeresyVpnService.onDestroy tears down the tunnel")
    check("tornDown" in vpn, "teardown is idempotent")

    # The engine may die on its own; "running" must reflect reality.
    check("ENGINE_ALIVE" in lib, "lib.rs tracks engine liveness, not just a slot")
    check("running_inner" in lib and "ENGINE_ALIVE.load" in lib,
          "isRunning consults the engine liveness flag")

    # A stale quit flag poisons the next start; only quit a live engine.
    check("fn retire" in lib, "engine retirement is centralised")
    check("hev::validate()" in lib, "start fails loudly when the engine cannot load")
    check("pub fn validate" in hev, "hev exposes a load-time validation")

    # The toggle must follow an explicit state machine, not guess from side
    # effects: guessing is what left the screen stuck on CONNECT with no cancel.
    activity = read(JAVA / "MainActivity.java")
    check("HeresyService.state()" in activity, "the UI reads the service state")
    check('"CANCEL"' in activity, "an in-flight bootstrap can be cancelled")
    check("HeresyVpnService.ACTION_STOP" in activity,
          "the UI can tear the tunnel down directly")
    check("Native.tunnelStop()" not in activity,
          "no native teardown from the UI thread (ANR guard)")

    # CI must actually run the checks, otherwise they are decoration.
    workflow = read(REPO / ".github/workflows/heresy-apk.yml")
    check("verify_project.py" in workflow, "CI runs the static checks")
    check("unittest discover" in workflow, "CI runs the contract tests")

    # The engine is third-party code inside a privacy app: it must be pinned,
    # and its exported API verified at build time rather than at runtime.
    build = read(ROOT / "scripts/ci_build.sh")
    pin = re.search(r'^HEV_PIN="([0-9a-f]{40})"', build, re.M)
    check(bool(pin), "hev engine is pinned to a full commit sha")
    check('"$HEV_HEAD" != "$HEV_REF"' in build, "the checked-out hev commit is verified")
    check("hev_socks5_tunnel_stats" in build and "-D --defined-only" in build,
          "engine symbols are verified at build time")

    # A connected tunnel needs a watchdog, or a dead engine black-holes traffic.
    check("watchTunnel" in svc, "HeresyService watches a live tunnel")

    # The UI must expose the counters, or 'is my traffic going through tor?'
    # is unanswerable on the device.
    check("tx_packets" in activity and "rx_packets" in activity,
          "the UI reports engine packet counters")

    # Versions must agree or the UI lies about which build is installed.
    cargo = read(ROOT / "rust/Cargo.toml")
    m = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M)
    gradle = read(ROOT / "android/app/build.gradle")
    g = re.search(r"versionName\s+'([^']+)'", gradle)
    check(bool(m and g and m.group(1) == g.group(1)),
          "rust and android versions agree (%s vs %s)"
          % (m.group(1) if m else "?", g.group(1) if g else "?"))


def main() -> int:
    test_layout()
    test_java()
    test_manifest()
    test_gradle()
    test_native()
    test_ci()
    test_outside_scope()
    test_lifecycle()

    for line in notes:
        print(line)
    if failures:
        print("\nFAILURES:")
        for line in failures:
            print("  FAIL " + line)
        print(f"\n{len(failures)} failure(s)")
        return 1
    print(f"\nall {len(notes)} checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
