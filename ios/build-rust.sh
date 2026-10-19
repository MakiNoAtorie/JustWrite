#!/bin/sh
# Builds the Rust library for the platform Xcode is building. Run by the Xcode project.
set -e
export PATH="$HOME/.cargo/bin:$PATH"
# One library for each architecture Xcode asks for, joined into one file.
targets=aarch64-apple-ios
if [ "$PLATFORM_NAME" = iphonesimulator ]; then
  targets=""
  for arch in $ARCHS; do
    case "$arch" in
      x86_64) targets="$targets x86_64-apple-ios" ;;
      *) targets="$targets aarch64-apple-ios-sim" ;;
    esac
  done
fi
# The small fat-LTO build for Release only; a Debug build must be quick.
profile=dev; folder=debug
[ "$CONFIGURATION" = Release ] && profile=release && folder=release
# Xcode points SDKROOT at the iOS SDK; build scripts of crates run on the Mac and must not see it.
unset SDKROOT
cd "$SRCROOT/.."
libraries=""
for target in $targets; do
  cargo rustc --lib --profile "$profile" --target "$target" --crate-type staticlib
  libraries="$libraries target/$target/$folder/libjustwrite.a"
done
mkdir -p "$SRCROOT/build-rust"
lipo -create $libraries -output "$SRCROOT/build-rust/libjustwrite.a"
