#!/usr/bin/env bash
# Builds the feasibility app without an Xcode project. See README.md for the required tools.
#
# It makes three copies in build/:
#   simulator/           For the iPhone simulator, with an ad hoc signature.
#   iphone/              For an iPhone, unsigned. It can't be installed until it's signed.
#   iphone-interpreter/  The same, with no compiler in it, to show how much smaller that is.
set -euo pipefail

MIN_IOS="16.0"
APP_NAME="HabitatFeasibility"

HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$HERE/build"

command -v xcrun >/dev/null || { echo "xcrun not found. Install Xcode." >&2; exit 1; }
for sdk in iphonesimulator iphoneos; do
    xcrun --sdk "$sdk" --show-sdk-path >/dev/null || { echo "Missing the $sdk SDK. See README.md." >&2; exit 1; }
done

# Rust's default is older than this, and the linker warns when the two differ.
export IPHONEOS_DEPLOYMENT_TARGET="$MIN_IOS"

# build_app <name> <Rust target> <SDK> <Swift target> <platform> [cargo arguments]
build_app() {
    local name="$1" rust_target="$2" sdk="$3" swift_target="$4" platform="$5"
    shift 5
    local app="$OUT/$name/$APP_NAME.app"

    echo "==> Building the Rust library for $rust_target ($name)"
    cargo build --release --locked --lib --target "$rust_target" --manifest-path "$HERE/rust/Cargo.toml" "$@"

    echo "==> Compiling the Swift app"
    rm -rf "$OUT/$name"
    mkdir -p "$app"
    xcrun --sdk "$sdk" swiftc -O -target "$swift_target" \
        -import-objc-header "$HERE/app/Bridge.h" "$HERE/app/main.swift" \
        -L "$HERE/rust/target/$rust_target/release" -lhabitat_feasibility \
        -o "$app/$APP_NAME"
    xcrun strip -x "$app/$APP_NAME"
    sed -e "s/@PLATFORM@/$platform/" -e "s/@MIN_IOS@/$MIN_IOS/" "$HERE/app/Info.plist" > "$app/Info.plist"
    # Keeps a copy of the library, as the next build for this target replaces it.
    cp "$HERE/rust/target/$rust_target/release/libhabitat_feasibility.a" "$OUT/$name/"
}

build_app simulator aarch64-apple-ios-sim iphonesimulator "arm64-apple-ios${MIN_IOS}-simulator" iPhoneSimulator
# The simulator accepts an ad hoc signature, which needs no developer account.
codesign --force --sign - "$OUT/simulator/$APP_NAME.app"

build_app iphone aarch64-apple-ios iphoneos "arm64-apple-ios${MIN_IOS}" iPhoneOS
build_app iphone-interpreter aarch64-apple-ios iphoneos "arm64-apple-ios${MIN_IOS}" iPhoneOS --no-default-features

echo "==> Built $OUT"
ls -l "$OUT"/*/"$APP_NAME.app/$APP_NAME"
