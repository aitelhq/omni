#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mode=${1:-all}
cargo build --locked -p omni-capture --lib --bin capture-bindgen --features bindings
case "$(uname)" in
 Darwin) lib=target/debug/libomni_capture.dylib;;
 Linux) lib=target/debug/libomni_capture.so;;
esac
gen=target/mobile
mkdir -p "$gen"
target/debug/capture-bindgen generate --no-format --language swift --language kotlin --out-dir "$gen" "$lib"
if [[ $mode == ios || $mode == all ]]; then
  export IPHONEOS_DEPLOYMENT_TARGET=17.0
  export CFLAGS_aarch64_apple_ios="-miphoneos-version-min=17.0"
  export CFLAGS_aarch64_apple_ios_sim="-mios-simulator-version-min=17.0"
  for arch in aarch64-apple-ios aarch64-apple-ios-sim; do
    cargo build --locked --release --target "$arch" -p omni-capture --lib
  done
  mkdir -p "$gen/headers"
  cp "$gen/omni_captureFFI.h" "$gen/headers/"
  cp "$gen/omni_captureFFI.modulemap" "$gen/headers/module.modulemap"
  rm -rf "$gen/OmniCapture.xcframework"
  xcodebuild -create-xcframework -library target/aarch64-apple-ios/release/libomni_capture.a -headers "$gen/headers" -library target/aarch64-apple-ios-sim/release/libomni_capture.a -headers "$gen/headers" -output "$gen/OmniCapture.xcframework"
  (cd apps/ios && xcodegen generate)
fi
if [[ $mode == android || $mode == all ]]; then
  : "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to an installed Android NDK}"
  case "$(uname)" in
    Darwin) host=darwin-x86_64;;
    Linux) host=linux-x86_64;;
  esac
  tools="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host/bin"
  for arch in aarch64 x86_64; do
    abi=arm64-v8a
    [[ $arch != x86_64 ]] || abi=x86_64
    triple="$arch-linux-android"
    cc="$tools/${triple}26-clang"
    var=$(echo "$triple" | tr 'a-z-' 'A-Z_')
    env RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" "CARGO_TARGET_${var}_LINKER=$cc" "CC_${triple//-/_}=$cc" "AR_${triple//-/_}=$tools/llvm-ar" cargo build --locked --release --target "$triple" -p omni-capture --lib
    mkdir -p "$gen/jniLibs/$abi"
    cp "target/$triple/release/libomni_capture.so" "$gen/jniLibs/$abi/"
  done
fi
