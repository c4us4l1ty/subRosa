#!/usr/bin/env bash
# Commit the build log and (on success) the APK back onto the branch.
#
# The sandbox that drives this project cannot read Actions logs or artifact
# zips, so the runner publishes through git instead. Runs with `if: always()`.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
REPO="$(cd "$ROOT/.." && pwd)"
DIST="$ROOT/dist"
BRANCH="${GITHUB_REF_NAME:-$(git -C "$REPO" rev-parse --abbrev-ref HEAD)}"
LOG_SRC="${HERESY_BUILD_LOG:-/tmp/heresy-build.log}"
RC="${BUILD_RC:-99}"

STAGE="$(mktemp -d)"
mkdir -p "$STAGE"
cp "$LOG_SRC" "$STAGE/build.log" 2>/dev/null || echo "no build log captured" > "$STAGE/build.log"

APK_SRC=""
if [ -f /tmp/heresy-apk-path ]; then
    APK_SRC="$(cat /tmp/heresy-apk-path)"
fi
if [ "$RC" = "0" ] && [ -n "$APK_SRC" ] && [ -f "$APK_SRC" ]; then
    cp "$APK_SRC" "$STAGE/Heresy.apk"
    echo "staging apk: $APK_SRC"
else
    echo "build rc=$RC - not staging an apk"
fi

cd "$REPO" || exit 1
git config user.name "heresy-ci"
git config user.email "ci@heresy.local"

for attempt in 1 2 3; do
    git fetch --quiet origin "$BRANCH" || true
    git reset --hard --quiet "origin/$BRANCH" || true

    mkdir -p "$DIST"
    cp -f "$STAGE/build.log" "$DIST/build.log" 2>/dev/null || true
    if [ -f "$STAGE/Heresy.apk" ]; then
        cp -f "$STAGE/Heresy.apk" "$DIST/Heresy.apk"
    fi
    git add -f "$DIST"
    if git diff --cached --quiet; then
        echo "nothing to publish"
        exit 0
    fi
    git commit --quiet -m "ci: build artifacts rc=$RC"
    if git push --quiet origin "HEAD:$BRANCH"; then
        echo "published artifacts (attempt $attempt)"
        exit 0
    fi
    sleep $((attempt * 4))
done

echo "WARN: could not publish artifacts" >&2
exit 0
