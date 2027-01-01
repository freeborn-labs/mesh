#!/bin/sh
set -eu

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH= cd -- "$SCRIPT_DIR/../../.." && pwd)"
UDL_FILE="$SCRIPT_DIR/weave_ffi.udl"
MODE="${1:-all}"

OUT_SWIFT="$SCRIPT_DIR/out/swift"
OUT_KOTLIN="$SCRIPT_DIR/out/kotlin"

generate_swift() {
  mkdir -p "$OUT_SWIFT"
  echo "Generating Swift bindings from $UDL_FILE..."
  uniffi-bindgen generate "$UDL_FILE" --language swift --out-dir "$OUT_SWIFT"

  echo "Building iOS static libraries (aarch64-apple-ios, aarch64-apple-ios-sim)..."
  (
    cd "$REPO_ROOT"
    cargo build --release -p weave-ffi --target aarch64-apple-ios
    cargo build --release -p weave-ffi --target aarch64-apple-ios-sim
  )

  if command -v xcodebuild >/dev/null 2>&1; then
    xcodebuild -create-xcframework \
      -library "$REPO_ROOT/target/aarch64-apple-ios/release/libweave_ffi.a" \
      -headers "$OUT_SWIFT" \
      -library "$REPO_ROOT/target/aarch64-apple-ios-sim/release/libweave_ffi.a" \
      -headers "$OUT_SWIFT" \
      -output "$OUT_SWIFT/WeaveFfi.xcframework"
  else
    echo "xcodebuild not found; skipping XCFramework bundling." >&2
  fi
}

generate_android() {
  mkdir -p "$OUT_KOTLIN"
  echo "Generating Kotlin bindings from $UDL_FILE..."
  uniffi-bindgen generate "$UDL_FILE" --language kotlin --out-dir "$OUT_KOTLIN"

  echo "Building Android JNI libraries (aarch64-linux-android, x86_64-linux-android)..."
  if command -v cargo-ndk >/dev/null 2>&1; then
    (
      cd "$REPO_ROOT"
      cargo ndk \
        -t arm64-v8a \
        -t x86_64 \
        -o "$OUT_KOTLIN/jniLibs" \
        build --release -p weave-ffi
    )
  else
    (
      cd "$REPO_ROOT"
      cargo build --release -p weave-ffi --target aarch64-linux-android
      cargo build --release -p weave-ffi --target x86_64-linux-android
    )
  fi
}

if ! command -v uniffi-bindgen >/dev/null 2>&1; then
  echo "error: uniffi-bindgen is not installed on PATH." >&2
  exit 1
fi

case "$MODE" in
  swift|ios)
    generate_swift
    ;;
  kotlin|android)
    generate_android
    ;;
  all)
    generate_swift
    generate_android
    ;;
  *)
    echo "usage: $0 [ios|android|all]" >&2
    exit 1
    ;;
esac
