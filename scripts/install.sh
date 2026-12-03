#!/usr/bin/env bash
# Build Dictate.app + the `dictate` CLI and install them.
#   scripts/install.sh              install to ~/Applications and launch
#   scripts/install.sh --no-launch  install only
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="${DICTATE_INSTALL_DIR:-$HOME/Applications}"
IDENTITY="${DICTATE_SIGN_IDENTITY:-Dictate Local Signing}"
SUPPORT="$HOME/Library/Application Support/Dictate"
LAUNCH=1
[[ "${1:-}" == "--no-launch" ]] && LAUNCH=0

step() { printf '\033[1m==> %s\033[0m\n' "$*"; }
die()  { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }

[[ "$(uname -s)" == Darwin ]] || die "Dictate only runs on macOS"
[[ "$(uname -m)" == arm64 ]]  || die "Dictate needs Apple Silicon (it uses MLX)"
command -v cargo >/dev/null   || die "Rust is required: https://rustup.rs"
command -v uv >/dev/null      || die "uv is required: https://docs.astral.sh/uv/"

step "Building"
cargo build --release --manifest-path "$ROOT/app/Cargo.toml"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/app/Cargo.toml" | head -1)"

step "Assembling Dictate.app"
BUILD="$ROOT/app/target/Dictate.app"
rm -rf "$BUILD"
mkdir -p "$BUILD/Contents/MacOS" "$BUILD/Contents/Resources/service"
cp "$ROOT/app/target/release/dictate-app" "$BUILD/Contents/MacOS/Dictate"
sed "s/__VERSION__/$VERSION/g" "$ROOT/app/macos/Info.plist" > "$BUILD/Contents/Info.plist"
cp "$ROOT/service/"{dictate.py,pyproject.toml,uv.lock,.python-version} "$BUILD/Contents/Resources/service/"
cp "$ROOT/app/macos/AppIcon.icns" "$BUILD/Contents/Resources/"

step "Signing"
if security find-identity -p codesigning 2>/dev/null | grep -q "\"$IDENTITY\""; then
  codesign --force --sign "$IDENTITY" "$BUILD"
  echo "signed with \"$IDENTITY\""
else
  codesign --force --sign - "$BUILD"
  echo "signed ad-hoc. macOS may ask for permissions again after every rebuild;"
  echo "run scripts/create-signing-identity.sh once to avoid that."
fi

step "Installing to $DEST"
if pgrep -qf "Dictate.app/Contents/MacOS/Dictate"; then
  pkill -TERM -f "Dictate.app/Contents/MacOS/Dictate" || true
  for _ in {1..50}; do pgrep -qf "Dictate.app/Contents/MacOS/Dictate" || break; sleep 0.1; done
  sleep 1
fi
mkdir -p "$DEST"
rm -rf "$DEST/Dictate.app"
ditto "$BUILD" "$DEST/Dictate.app"
touch "$DEST/Dictate.app"  # refresh the Finder icon

step "Installing Python dependencies (first time takes a minute)"
UV_PROJECT_ENVIRONMENT="$SUPPORT/venv" uv sync --frozen --quiet --project "$DEST/Dictate.app/Contents/Resources/service"

step "Installing the dictate CLI"
cargo install --quiet --locked --path "$ROOT/app" --bin dictate --force

if [[ $LAUNCH == 1 ]]; then
  step "Launching"
  open "$DEST/Dictate.app"
fi

cat <<MSG

Dictate is installed. Look for the microphone in your menu bar.
First run: allow Dictate.app in System Settings → Privacy & Security →
Accessibility and Input Monitoring, then choose Restart from its menu
(or run \`dictate restart\`). macOS asks for the microphone on first use.
MSG
