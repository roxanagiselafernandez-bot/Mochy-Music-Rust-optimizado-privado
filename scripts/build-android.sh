#!/usr/bin/env bash
# builds the rust app as an arm64 android apk (com.mochy.rust.gena), which installs beside the kotlin Mochy Music and never over it
# usage: scripts/build-android.sh [--release]; without --release it's the quicker optimised dev build, stripped
# runs on linux, a mac, or git bash on windows; needs the android sdk, its ndk and a jdk

set -euo pipefail

# windows' own programs want C:/ paths, which bash takes too
native_path() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi; }
REPO_ROOT="$(native_path "$(cd "$(dirname "$0")/.." && pwd)")"
HOME_DIR="$(native_path "$HOME")"
cd "$REPO_ROOT"

PROFILE_FLAG=()
PROFILE_DIR=debug
if [ "${1:-}" = "--release" ]; then
  PROFILE_FLAG=(--release)
  PROFILE_DIR=release
fi

SDK="$(native_path "${ANDROID_HOME:-$HOME/Library/Android/sdk}")"
NDK="$(native_path "${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* | sort -V | tail -1)}")"
TOOLS="$(ls -d "$NDK"/toolchains/llvm/prebuilt/*/bin | head -1)"
BUILD_TOOLS="$SDK/build-tools/$(ls "$SDK/build-tools" | sort -V | tail -1)"
PLATFORM="$(ls "$SDK"/platforms/android-3[4-9]*/android.jar | sort -V | tail -1)"
CMD="" EXE=""
case "$(uname -s)" in MINGW* | MSYS*) CMD=.cmd EXE=.exe ;; esac
# aaudio, which the sound output uses, arrived in android 8 (api 26)
API=26
TARGET=aarch64-linux-android

# the release workflow passes the tag's version, otherwise it's the one in native/Cargo.toml
VERSION="${MOCHY_VERSION:-$(grep -m1 '^version' native/Cargo.toml | cut -d'"' -f2)}"
IFS=. read -r MAJOR MINOR PATCH <<<"${VERSION%%-*}"
# android only installs an update whose code is higher, so the fork's own number (1.0.8-gena.11) counts too
FORK=0
case "$VERSION" in *-*.*) FORK="${VERSION##*.}" ;; esac
VERSION_CODE=$(((MAJOR * 10000 + MINOR * 100 + PATCH) * 1000 + FORK))

# a key of its own kept outside the repo; an update only installs over an app signed with the same one, so losing it ends the updates
KEYSTORE="${MOCHY_ANDROID_KEYSTORE:-$HOME_DIR/.android/mochy-rust.keystore}"
KEY_PASS_FILE="${MOCHY_ANDROID_KEY_PASS_FILE:-$HOME_DIR/.android/mochy-rust.pass}"
if [ ! -f "$KEYSTORE" ]; then
  mkdir -p "$(dirname "$KEYSTORE")"
  (umask 077 && od -An -N24 -tx1 /dev/urandom | tr -d ' \n' >"$KEY_PASS_FILE")
  keytool -genkeypair -keystore "$KEYSTORE" -alias mochy-rust -keyalg RSA -keysize 3072 -validity 20000 \
    -storepass:file "$KEY_PASS_FILE" -keypass:file "$KEY_PASS_FILE" -dname "CN=Mochy Rust" >/dev/null
fi

# the ndk's clang links the library and builds the bits of c some crates carry (ring, for https)
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLS/$TARGET$API-clang$CMD"
export "CC_aarch64_linux_android=$TOOLS/$TARGET$API-clang$CMD"
export "CXX_aarch64_linux_android=$TOOLS/$TARGET$API-clang++$CMD"
export "AR_aarch64_linux_android=$TOOLS/llvm-ar$EXE"
# newer phones load libraries in 16 kb pages, and the builder's own folder has no business inside the app
REMAP="$HOME_DIR"
[ -n "$EXE" ] && REMAP="${HOME_DIR//\//\\}"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="--remap-path-prefix=$REMAP=. -C link-arg=-Wl,-z,max-page-size=16384"

# same keys as the desktop builds when they're around; never printed
if [ -f "$HOME/.mochy-keys.env" ]; then
  set -a
  # shellcheck disable=SC1091
  . "$HOME/.mochy-keys.env"
  set +a
fi

echo "Building the library for $TARGET ($PROFILE_DIR)..."
(cd native && cargo rustc --lib --crate-type cdylib --target "$TARGET" ${PROFILE_FLAG[@]+"${PROFILE_FLAG[@]}"})
LIB="${CARGO_TARGET_DIR:-native/target}/$TARGET/$PROFILE_DIR/libmochy_native.so"

STAGE="$(native_path "$(mktemp -d)")"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/res/mipmap-xxxhdpi" "$STAGE/apk/lib/arm64-v8a" "$STAGE/classes"
cp "native/assets/app-icons/128x128@2x.png" "$STAGE/res/mipmap-xxxhdpi/ic_launcher.png"
"$TOOLS/llvm-strip$EXE" --strip-unneeded -o "$STAGE/apk/lib/arm64-v8a/libmochy_native.so" "$LIB"

echo "Packaging the apk..."
javac -nowarn -Xlint:-options -source 11 -target 11 -classpath "$PLATFORM" -d "$STAGE/classes" native/android/src/com/mochy/rust/*.java
jar cfM "$STAGE/classes.jar" -C "$STAGE/classes" .
java -cp "$BUILD_TOOLS/lib/d8.jar" com.android.tools.r8.D8 --release --min-api "$API" --lib "$PLATFORM" --output "$STAGE/apk" "$STAGE/classes.jar"
"$BUILD_TOOLS/aapt2$EXE" compile --dir "$STAGE/res" -o "$STAGE/res.zip"
"$BUILD_TOOLS/aapt2$EXE" link -o "$STAGE/base.apk" -I "$PLATFORM" --manifest native/android/AndroidManifest.xml \
  -R "$STAGE/res.zip" --version-code "$VERSION_CODE" --version-name "$VERSION"
jar ufM "$STAGE/base.apk" -C "$STAGE/apk" .
"$BUILD_TOOLS/zipalign$EXE" -p -f 4 "$STAGE/base.apk" "$STAGE/aligned.apk"

mkdir -p dist
# the app looks for "android-arm64" in the name when it updates itself
OUT="dist/Mochy-Music-$VERSION-android-arm64.apk"
java -jar "$BUILD_TOOLS/lib/apksigner.jar" sign --ks "$KEYSTORE" --ks-pass "file:$KEY_PASS_FILE" --v4-signing-enabled false --out "$OUT" "$STAGE/aligned.apk"
java -jar "$BUILD_TOOLS/lib/apksigner.jar" verify "$OUT"
echo "Done: $OUT (version code $VERSION_CODE)"
