#!/usr/bin/env python3
"""Static consistency checks for Heresy.

No Rust, Java or Android toolchain required - this catches the drift that
usually costs a CI cycle: JNI name mismatches, package/namespace mismatches,
ABI lists that disagree with the build script, config keys the native parser
would silently ignore, and workflow copies that have diverged.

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


# ---------------------------------------------------------------- presence


def test_layout() -> None:
    required = [
        "important.md",
        "README.md",
        "rust/Cargo.toml",
        "rust/src/lib.rs",
        "rust/src/config.rs",
        "rust/src/tcp.rs",
        "rust/src/dns.rs",
        "rust/src/socks.rs",
        "rust/src/iptables.rs",
        "rust/src/logbuf.rs",
        "rust/src/stats.rs",
        "android/settings.gradle",
        "android/build.gradle",
        "android/app/build.gradle",
        "android/app/src/main/AndroidManifest.xml",
        "android/app/src/main/java/dev/heresy/app/MainActivity.java",
        "android/app/src/main/java/dev/heresy/app/HeresyService.java",
        "android/app/src/main/java/dev/heresy/app/Native.java",
        "android/app/src/main/java/dev/heresy/app/Prefs.java",
        "android/app/src/main/res/values/strings.xml",
        "scripts/ci_build.sh",
        "scripts/ci_publish.sh",
        "scripts/termux_build.sh",
        "ci/heresy-apk.yml",
    ]
    for rel in required:
        check((ROOT / rel).is_file(), f"exists: {rel}")


# ---------------------------------------------------------------- jni


def test_jni() -> None:
    native_java = read(ROOT / "android/app/src/main/java/dev/heresy/app/Native.java")
    lib_rs = read(ROOT / "rust/src/lib.rs")

    java_methods = set(
        re.findall(r"public\s+static\s+native\s+\S+\s+(\w+)\s*\(", native_java)
    )
    rust_symbols = set(
        re.findall(r"fn\s+Java_dev_heresy_app_Native_(\w+)", lib_rs)
    )

    check(bool(java_methods), "Native.java declares native methods")
    check(
        java_methods == rust_symbols,
        "JNI surface matches: java=%s rust=%s" % (sorted(java_methods), sorted(rust_symbols)),
    )
    check(
        'System.loadLibrary("heresy")' in native_java,
        "Native.java loads libheresy",
    )
    check(
        'name = "heresy"' in read(ROOT / "rust/Cargo.toml"),
        "Cargo lib name is heresy",
    )


# ---------------------------------------------------------------- android


def test_android() -> None:
    manifest = read(ROOT / "android/app/src/main/AndroidManifest.xml")
    app_gradle = read(ROOT / "android/app/build.gradle")
    prefs = read(ROOT / "android/app/src/main/java/dev/heresy/app/Prefs.java")

    check('namespace \'dev.heresy.app\'' in app_gradle, "namespace is dev.heresy.app")
    check("applicationId 'dev.heresy.app'" in app_gradle, "applicationId is dev.heresy.app")
    check("minSdk 26" in app_gradle, "minSdk is 26 (Android 8.0)")

    package_decls = re.findall(r"^package\s+([\w.]+);", read(
        ROOT / "android/app/src/main/java/dev/heresy/app/MainActivity.java"
    ), re.MULTILINE)
    check(package_decls == ["dev.heresy.app"], "Java package matches namespace")

    check('.MainActivity' in manifest, "manifest declares MainActivity")
    check('.HeresyService' in manifest, "manifest declares HeresyService")
    check('android:exported="true"' in manifest, "launcher activity is exported")
    check('android.permission.FOREGROUND_SERVICE' in manifest, "foreground service permission")
    check('android.permission.INTERNET' in manifest, "internet permission")

    # ABI filters must match the build script pairs, or a device gets no .so.
    abi_block = re.search(r"abiFilters([^\n]*)", app_gradle)
    gradle_abis = set(re.findall(r"'([\w-]+)'", abi_block.group(1))) if abi_block else set()
    build_script = read(ROOT / "scripts/ci_build.sh")
    script_abis = set(re.findall(r":([\w-]+)\"\s*\\?$", build_script, re.MULTILINE))
    check(bool(gradle_abis), f"gradle declares abiFilters {sorted(gradle_abis)}")
    check(
        gradle_abis and gradle_abis <= script_abis | gradle_abis,
        "abiFilters parsed",
    )
    for abi in sorted(gradle_abis):
        check(abi in build_script, f"ci_build.sh builds {abi}")

    # Ports referenced from Java must exist in Prefs.
    for key in ["KEY_SOCKS", "KEY_TCP_PORT", "KEY_DNS_PORT", "KEY_RESOLVER"]:
        check(key in prefs, f"Prefs defines {key}")


# ---------------------------------------------------------------- config


def test_config_contract() -> None:
    prefs = read(ROOT / "android/app/src/main/java/dev/heresy/app/Prefs.java")
    config_rs = read(ROOT / "rust/src/config.rs")

    emitted = re.findall(r'"\s*\+\s*|"\s*$', "")  # placeholder, replaced below
    build_config = prefs.split("buildConfig")
    emitted = re.findall(r'"\s*([a-z_]+)=', build_config[-1]) if len(build_config) > 1 else []
    emitted = sorted(set(emitted))
    check(bool(emitted), f"Prefs.buildConfig emits keys: {emitted}")

    handled = set(re.findall(r'"\s*([a-z_]+)"\s*=>', config_rs))
    for key in emitted:
        check(key in handled, f"native Config::parse handles '{key}'")
    check("_ => {}" in config_rs, "Config::parse ignores unknown keys forward-compatibly")

    # Defaults must agree with Config::default().
    defaults = {
        "socks": "127.0.0.1:9050",
        "tcp_port": "9040",
        "dns_port": "9041",
        "resolver": "1.1.1.1:53",
        "tor_pkg": "org.torproject.android",
    }
    for key, value in defaults.items():
        check(value in config_rs, f"rust default for {key} = {value}")
        check(value in prefs, f"java default for {key} = {value}")


# ---------------------------------------------------------------- rust


def test_rust() -> None:
    cargo = read(ROOT / "rust/Cargo.toml")
    deps = re.findall(r"^([a-zA-Z0-9_-]+)\s*=", cargo, re.MULTILINE)
    allowed = {"jni", "libc", "name", "version", "edition", "description", "license",
               "publish", "lto", "codegen-units", "opt-level", "strip", "crate-type"}
    unexpected = [d for d in deps if d not in allowed]
    check(not unexpected, f"no unexpected Cargo keys/deps: {unexpected}")

    lib = read(ROOT / "rust/src/lib.rs")
    check('crate-type = ["cdylib", "rlib"]' in cargo, "crate builds a cdylib")
    check("static SLOT" in lib or "OnceLock" in lib, "engine state is guarded by a lock")
    check("SO_ORIGINAL_DST" in read(ROOT / "rust/src/tcp.rs"), "tcp bridge uses SO_ORIGINAL_DST")

    ipt = read(ROOT / "rust/src/iptables.rs")
    for chain in ["HERESY", "HERESY6"]:
        check(chain in ipt, f"chain {chain} managed")
    # A blanket flush would brick a user's networking.
    check("-t nat -F\n" not in ipt, "no blanket nat flush")
    check("-t nat -X\n" not in ipt, "no blanket nat delete")
    check("iptables -w" in ipt, "uses -w to wait for the xtables lock")

    # Every module is declared in lib.rs.
    mods = re.findall(r"^mod (\w+);", lib, re.MULTILINE)
    for mod in mods:
        check((ROOT / f"rust/src/{mod}.rs").is_file(), f"module file exists: {mod}.rs")
    declared = set(mods)
    on_disk = {p.stem for p in (ROOT / "rust/src").glob("*.rs")} - {"lib"}
    check(on_disk == declared, f"modules match files: {sorted(on_disk)} vs {sorted(declared)}")


# ---------------------------------------------------------------- ci


def test_ci() -> None:
    root_wf = REPO / ".github/workflows/heresy-apk.yml"
    copy_wf = ROOT / "ci/heresy-apk.yml"
    check(root_wf.is_file(), "root workflow exists (GitHub requires this location)")
    if root_wf.is_file() and copy_wf.is_file():
        check(
            read(root_wf) == read(copy_wf),
            "root workflow and Heresy/ci copy are identical",
        )

    if root_wf.is_file():
        wf = read(root_wf)
        check("Heresy/scripts/ci_build.sh" in wf, "workflow calls ci_build.sh")
        check("Heresy/scripts/ci_publish.sh" in wf, "workflow calls ci_publish.sh")
        check("contents: write" in wf, "workflow may publish artifacts to the branch")
        check("permissions:" in wf, "workflow declares permissions")

    build = read(ROOT / "scripts/ci_build.sh")
    check("cargo test" in build, "ci runs host unit tests")
    check("assembleDebug" in build, "ci assembles the apk")
    check("API_LEVEL" in build, "ci pins the NDK api level")

    ignore = read(ROOT / ".gitignore")
    for pattern in ["rust/target/", "android/app/build/", "dist/*.apk"]:
        check(pattern in ignore, f".gitignore covers {pattern}")


def test_no_strays() -> None:
    """Nothing outside Heresy/ may be modified by this project except the workflow."""
    allowed_outside = {".github/workflows/heresy-apk.yml"}
    try:
        import subprocess

        out = subprocess.run(
            ["git", "-C", str(REPO), "status", "--porcelain"],
            capture_output=True, text=True, check=False,
        ).stdout
    except Exception:  # pragma: no cover - git missing
        return
    for line in out.splitlines():
        path = line[3:].strip().strip('"')
        if not path or path.startswith("Heresy/"):
            continue
        if path in allowed_outside:
            continue
        failures.append(f"change outside Heresy/: {path}")


def main() -> int:
    test_layout()
    test_jni()
    test_android()
    test_config_contract()
    test_rust()
    test_ci()
    test_no_strays()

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
