#!/bin/sh
# Usage: ./build.sh test | test-ui | demo | godot | desktop | android | release | install | log | version
# desktop: the app for this computer (macOS arm64, Linux x86_64, Windows x86_64 in Git Bash), packed in build/.
# android: debug APK in build/; install: also installs it. demo: renders build/demo-*.wav to listen to.
# release: signed with GODOT_ANDROID_KEYSTORE_RELEASE_PATH / _USER / _PASSWORD. The version comes from
# rust/Cargo.toml; bump it, then tag the release as v<version>. version/code is major*10000 + minor*100 + patch,
# so minor and patch must stay below 100.
# FEATURES="share voice" in the environment builds these optional features into the app, see README.md.
set -eu
cd "$(dirname "$0")"
GODOT="${GODOT:-godot}"
NDK="${ANDROID_NDK_HOME:-/opt/homebrew/share/android-commandlinetools/ndk/29.0.14206865}"
FEATURES="${FEATURES:-}"
APK=build/guitar_pal.apk
LIB=libguitar_pal_godot

# Godot extension for this computer.
build_lib() {
    case "$(uname -s)" in
        Darwin) os=macos; file=$LIB.dylib ;;
        Linux) os=linux; file=$LIB.so ;;
        MINGW* | MSYS*) os=windows; file=${LIB#lib}.dll ;;
        *) echo "unsupported OS: $(uname -s)" >&2; exit 1 ;;
    esac
    (cd rust && cargo build --release -p guitar_godot --features "$FEATURES")
    mkdir -p "godot/bin/$os"
    # A new file, not an overwrite: macOS kills a process that maps a signed library changed in place.
    rm -f "godot/bin/$os/$file"
    cp "rust/target/release/$file" "godot/bin/$os/"
    (cd godot && "$GODOT" --headless --import)
}

run_godot() {
    build_lib
    "$GODOT" --path godot
}

# Godot can report a failed export with exit code 0; packing the missing files then stops the script.
build_desktop() {
    sync_version
    build_lib
    rm -rf "build/$os"
    mkdir -p "build/$os"
    case "$os" in
        macos)
            (cd godot && "$GODOT" --headless --export-release macOS)
            # Godot's template is universal, the extension arm64 only: without this an Intel Mac starts a broken app.
            app="build/macos/Guitar Pal.app"
            exe="$app/Contents/MacOS/$(defaults read "$PWD/$app/Contents/Info" CFBundleExecutable)"
            lipo "$exe" -thin arm64 -output "$exe"
            codesign --force --sign - --preserve-metadata=identifier,entitlements,flags "$app"
            codesign --verify --deep --strict "$app"
            ditto -c -k --keepParent "$app" build/guitar_pal-macos-arm64.zip ;;
        linux)
            (cd godot && "$GODOT" --headless --export-release Linux)
            strip --strip-debug "build/linux/$file"
            tar -czf build/guitar_pal-linux-x86_64.tar.gz -C build/linux guitar_pal.x86_64 "$file" ;;
        windows)
            (cd godot && "$GODOT" --headless --export-release Windows)
            (cd build/windows && powershell -NoProfile -Command \
                "Compress-Archive -Force -ErrorAction Stop -Path guitar_pal.exe,$file -DestinationPath ../guitar_pal-windows-x86_64.zip") ;;
    esac
}

# The screens, without a window or the audio engine. A script error doesn't fail Godot, hence the look at its output.
test_ui() {
    (cd godot && "$GODOT" --headless --import > /dev/null 2>&1) || true
    out=$("$GODOT" --headless --path godot --script res://tests/ui_test.gd --quit-after 5000 2>&1) || true
    if ! echo "$out" | grep -q '^UI tests: ok$' || echo "$out" | grep -q 'SCRIPT ERROR'; then
        echo "$out" >&2
        exit 1
    fi
    echo "UI tests: ok"
}

demo() {
    mkdir -p build
    render() { (cd rust && cargo run -q --release -p fx --example render -- "$@"); }
    render ../build/demo-dry.wav --reverb_mix 0
    render ../build/demo-hall.wav --reverb_mix 0.4 --room 0.8 --decay_s 2.5
    render ../build/demo-room-echo.wav --reverb_mix 0.25 --room 0.3 --decay_s 1.0 --echo_mix 0.35 --echo_ms 420
}

version() {
    sed -n 's/^version = "\(.*\)"/\1/p' rust/Cargo.toml | head -n 1
}

# Writes the Cargo version into the export presets.
sync_version() {
    v=$(version)
    code=$(echo "$v" | awk -F. '/^[0-9]+\.[0-9]+\.[0-9]+$/ && $2 < 100 && $3 < 100 {
        code = $1 * 10000 + $2 * 100 + $3
        if (code <= 2100000000) { printf "%d\n", code; ok = 1 }
    } END { exit !ok }') || {
        echo "version $v needs the form major.minor.patch, minor and patch below 100, code at most 2100000000" >&2
        exit 1
    }
    sed -E "s/^version\/name=.*/version\/name=\"$v\"/; s/^version\/code=.*/version\/code=$code/
        s/^(application\/(short_|file_|product_)?version)=.*/\1=\"$v\"/" \
        godot/export_presets.cfg > godot/export_presets.cfg.tmp
    mv godot/export_presets.cfg.tmp godot/export_presets.cfg
}

# Android permissions only for what is built in: the network for share and voice, the camera for share's QR code.
sync_permissions() {
    internet=false camera=false
    case "$FEATURES" in *share*) internet=true camera=true ;; *voice*) internet=true ;; esac
    sed -E "s/^(permissions\/internet)=.*/\1=$internet/; s/^(permissions\/camera)=.*/\1=$camera/" \
        godot/export_presets.cfg > godot/export_presets.cfg.tmp
    mv godot/export_presets.cfg.tmp godot/export_presets.cfg
}

# Godot extension for arm64 Android, then the APK.
build_android() {
    sync_version
    sync_permissions
    export ANDROID_NDK_HOME="$NDK"
    (cd rust && cargo ndk -t arm64-v8a --platform 26 build --release -p guitar_godot --features "$FEATURES")
    mkdir -p godot/bin/android build
    out=rust/target/aarch64-linux-android/release
    # The unstripped library stays in $out, for ndk-stack.
    strip=$(ls "$NDK"/toolchains/llvm/prebuilt/*/bin/llvm-strip | head -n 1)
    "$strip" --strip-debug -o "godot/bin/android/$LIB.so" "$out/$LIB.so"
    (cd godot && "$GODOT" --headless --import && "$GODOT" --headless "--${EXPORT:-export-debug}" Android)
}

case "${1:-}" in
    test) test_ui && (cd rust && cargo test --workspace --features guitar_pal/share) ;;
    test-ui) test_ui ;;
    demo) demo ;;
    godot) run_godot ;;
    desktop) build_desktop ;;
    android) build_android ;;
    release) EXPORT=export-release build_android ;;
    version) version ;;
    # A standalone call, so `set -e` stops on a failed build instead of installing an old APK.
    install) build_android && adb install -r "$APK" ;;
    log) adb logcat -s guitar_pal godot ;;
    *) echo "usage: $0 test | test-ui | demo | godot | desktop | android | release | install | log | version" >&2; exit 1 ;;
esac
