#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BUILD_DIR="$SCRIPT_DIR/build"
APP_BUNDLE="$BUILD_DIR/CKK.app"
INSTALL_DIR="$HOME/Library/Input Methods"
BIN_INSTALL_DIR="$HOME/.local/bin"

DO_INSTALL=0
DO_TEST=0
SKIP_RUST=0
INSTALL_LAUNCHD=0

for arg in "$@"; do
    case "$arg" in
        --install) DO_INSTALL=1 ;;
        --test) DO_TEST=1 ;;
        --skip-rust) SKIP_RUST=1 ;;
        --launchd) INSTALL_LAUNCHD=1 ;;
        -h|--help)
            cat <<EOF
Usage: $0 [options]
  --install     Install CKK.app to ~/Library/Input Methods/ and CLI binaries to ~/.local/bin/
  --launchd     Install and load LaunchAgent (~/Library/LaunchAgents/net.uneu.ckkd.plist)
  --test        Build and run Swift unit + ckkd integration tests
  --skip-rust   Skip cargo build (reuse existing target/release binaries)
EOF
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

ARCH="$(uname -m)"
if [[ "$ARCH" == "arm64" ]]; then
    SWIFT_TARGET="arm64-apple-macosx13.0"
else
    SWIFT_TARGET="x86_64-apple-macosx13.0"
fi

if [[ "$SKIP_RUST" -eq 0 ]]; then
    echo "==> Building Rust workspace (release)..."
    (cd "$REPO_ROOT" && cargo build --release --workspace)
fi

CKKD_BIN="$REPO_ROOT/target/release/ckkd"
CKK_CLI_BIN="$REPO_ROOT/target/release/ckk-cli"
if [[ ! -x "$CKKD_BIN" ]]; then
    echo "Error: $CKKD_BIN not found. Run without --skip-rust first." >&2
    exit 1
fi

echo "==> Assembling $APP_BUNDLE..."
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$SCRIPT_DIR/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
cp -R "$SCRIPT_DIR/Resources/"* "$APP_BUNDLE/Contents/Resources/"
cp "$CKKD_BIN" "$APP_BUNDLE/Contents/MacOS/ckkd"

echo "==> Generating app & menu bar mode icons..."
swift "$SCRIPT_DIR/generate_icons.swift" "$APP_BUNDLE/Contents/Resources" "$REPO_ROOT/assets/ckk-icon.svg"

echo "==> Compiling CKK InputMethodKit binary ($SWIFT_TARGET)..."
swiftc \
    -O \
    -target "$SWIFT_TARGET" \
    -framework AppKit \
    -framework Carbon \
    -framework Foundation \
    -framework InputMethodKit \
    -o "$APP_BUNDLE/Contents/MacOS/CKK" \
    "$SCRIPT_DIR/Sources/CkkTypes.swift" \
    "$SCRIPT_DIR/Sources/CkkClient.swift" \
    "$SCRIPT_DIR/Sources/CandidatePanel.swift" \
    "$SCRIPT_DIR/Sources/CKKInputController.swift" \
    "$SCRIPT_DIR/Sources/main.swift"

echo "==> Ad-hoc code signing CKK.app..."
codesign --force --deep --sign - "$APP_BUNDLE"

if [[ "$DO_TEST" -eq 1 ]]; then
    echo "==> Compiling & running macOS Swift tests..."
    TEST_BIN="$BUILD_DIR/CkkMacTests"
    swiftc \
        -target "$SWIFT_TARGET" \
        -framework Carbon \
        -framework Foundation \
        -o "$TEST_BIN" \
        "$SCRIPT_DIR/Sources/CkkTypes.swift" \
        "$SCRIPT_DIR/Sources/CkkClient.swift" \
        "$SCRIPT_DIR/Tests/CkkMacTests.swift"
    CKKD_TEST_BIN="$CKKD_BIN" "$TEST_BIN"
fi

if [[ "$DO_INSTALL" -eq 1 ]]; then
    echo "==> Stopping existing CKK / ckkd processes (if any)..."
    pkill -x CKK 2>/dev/null || true
    pkill -TERM -x ckkd 2>/dev/null || true
    sleep 0.3

    echo "==> Installing CKK.app to $INSTALL_DIR/CKK.app..."
    mkdir -p "$INSTALL_DIR"
    rm -rf "$INSTALL_DIR/CKK.app"
    cp -R "$APP_BUNDLE" "$INSTALL_DIR/CKK.app"
    codesign --force --deep --sign - "$INSTALL_DIR/CKK.app"

    echo "==> Installing ckkd & ckk-cli to $BIN_INSTALL_DIR..."
    mkdir -p "$BIN_INSTALL_DIR"
    cp "$CKKD_BIN" "$BIN_INSTALL_DIR/ckkd"
    if [[ -x "$CKK_CLI_BIN" ]]; then
        cp "$CKK_CLI_BIN" "$BIN_INSTALL_DIR/ckk-cli"
    fi

    echo "==> Registering input source with macOS TIS..."
    swift - "$INSTALL_DIR/CKK.app" <<'SWIFT'
import Carbon
import Foundation
let url = URL(fileURLWithPath: CommandLine.arguments[1]) as CFURL
let status = TISRegisterInputSource(url)
if status == noErr {
    print("Registered CKK.app with Text Input Sources (noErr)")
} else {
    print("TISRegisterInputSource returned status \(status) (log out/in if CKK does not appear in System Settings)")
}
SWIFT

    if [[ "$INSTALL_LAUNCHD" -eq 1 ]]; then
        PLIST_DST="$HOME/Library/LaunchAgents/net.uneu.ckkd.plist"
        mkdir -p "$HOME/Library/LaunchAgents"
        sed \
            -e "s|@CKKD_BIN@|$INSTALL_DIR/CKK.app/Contents/MacOS/ckkd|g" \
            -e "s|@HOME@|$HOME|g" \
            "$REPO_ROOT/launchd/net.uneu.ckkd.plist.in" > "$PLIST_DST"
        launchctl bootout "gui/$(id -u)" "$PLIST_DST" 2>/dev/null || true
        launchctl bootstrap "gui/$(id -u)" "$PLIST_DST"
        echo "==> Loaded LaunchAgent: $PLIST_DST"
    fi

    cat <<EOF

Installation complete!
Next steps:
  1. Download the Zenz model (if not yet installed):
       $BIN_INSTALL_DIR/ckk-cli download-model --variant small
  2. Open System Settings -> Keyboard -> Text Input -> Edit... -> '+' -> Japanese -> CKK
     (If CKK does not appear yet, log out and log back in once.)
  3. Select "ひらがな (CKK)" from the menu bar Input Menu and try typing:
       ;kyou<Space>haii;tenki<Space>desune.
EOF
fi

echo "==> Done: $APP_BUNDLE"
