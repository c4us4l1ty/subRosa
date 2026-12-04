#!/usr/bin/env bash
# Build libheresy.so on-device (termux) or on a desktop with an NDK.
#
# termux:   pkg install rust clang make
# desktop:  requires ANDROID_NDK_ROOT / ANDROID_HOME
#
# This produces the native library only. Assembling an APK additionally needs a
# JDK and the Android SDK (see scripts/ci_build.sh and important.md §4.2).
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
RUST_DIR="$ROOT/rust"
API_LEVEL="${HERESY_API_LEVEL:-26}"

on_termux() {
    [ -n "${TERMUX_VERSION:-}" ] || [ -d /data/data/com.termux ]
}

jni_dir_for() {
    echo "$ROOT/android/app/src/main/jniLibs/$1"
}

build_with_ndk() {
    local ndk="$1"
    local tc="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
    [ -d "$tc" ] || { echo "FATAL: missing toolchain $tc" >&2; return 1; }

    mkdir -p "$RUST_DIR/.cargo"
    cat > "$RUST_DIR/.cargo/config.toml" <<EOF
[target.aarch64-linux-android]
linker = "$tc/aarch64-linux-android${API_LEVEL}-clang"
[target.armv7-linux-androideabi]
linker = "$tc/armv7a-linux-androideabi${API_LEVEL}-clang"
[target.x86_64-linux-android]
linker = "$tc/x86_64-linux-android${API_LEVEL}-clang"
EOF

    cd "$RUST_DIR" || return 1
    for pair in "aarch64-linux-android:arm64-v8a" \
                "armv7-linux-androideabi:armeabi-v7a" \
                "x86_64-linux-android:x86_64"; do
        local target="${pair%%:*}" abi="${pair##*:}"
        echo "== $target =="
        cargo build --release --target "$target" || return 1
        mkdir -p "$(jni_dir_for "$abi")"
        cp "target/$target/release/libheresy.so" "$(jni_dir_for "$abi")/"
    done
}

build_on_termux() {
    local arch
    arch="$(uname -m)"
    case "$arch" in
        aarch64) arch="arm64-v8a" ;;
        armv7l|armv8l) arch="armeabi-v7a" ;;
        x86_64) arch="x86_64" ;;
        i686|i386) arch="x86" ;;
        *) echo "FATAL: unsupported arch $arch" >&2; return 1 ;;
    esac

    echo "termux build for $arch"
    cd "$RUST_DIR" || return 1
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:-clang}"
    export CC_aarch64_linux_android="${CC_aarch64_linux_android:-clang}"
    export AR_aarch64_linux_android="${AR_aarch64_linux_android:-llvm-ar}"
    export CC_armv7_linux_androideabi="${CC_armv7_linux_androideabi:-clang}"
    export AR_armv7_linux_androideabi="${AR_armv7_linux_androideabi:-llvm-ar}"
    export CC_x86_64_linux_android="${CC_x86_64_linux_android:-clang}"
    export AR_x86_64_linux_android="${AR_x86_64_linux_android:-llvm-ar}"

    for target in aarch64-linux-android armv7-linux-androideabi x86_64-linux-android; do
        rustup target add "$target" >/dev/null 2>&1 || true
        echo "== $target =="
        cargo build --release --target "$target" || return 1
    done

    mkdir -p "$(jni_dir_for arm64-v8a)"
    cp target/aarch64-linux-android/release/libheresy.so "$(jni_dir_for arm64-v8a)/" 2>/dev/null || true
    cp target/armv7-linux-androideabi/release/libheresy.so "$(jni_dir_for armeabi-v7a)/" 2>/dev/null || true
    cp target/x86_64-linux-android/release/libheresy.so "$(jni_dir_for x86_64)/" 2>/dev/null || true
}

if on_termux; then
    build_on_termux
else
    NDK="${ANDROID_NDK_ROOT:-${ANDROID_NDK_HOME:-}}"
    if [ -z "$NDK" ]; then
        SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/usr/local/lib/android/sdk}}"
        NDK="$(ls -d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -1)"
    fi
    if [ -z "$NDK" ] || [ ! -d "$NDK" ]; then
        echo "FATAL: no NDK found. Set ANDROID_NDK_ROOT." >&2
        exit 3
    fi
    build_with_ndk "$NDK"
fi

rc=$?
if [ "$rc" -ne 0 ]; then
    echo "FATAL: native build failed" >&2
    exit "$rc"
fi

echo "== done =="
find "$ROOT/android/app/src/main/jniLibs" -name 'libheresy.so' -exec ls -l {} \; 2>/dev/null
