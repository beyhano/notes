#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/../.." && pwd)"

VERSION="${1:-${APP_VERSION:-}}"
if [[ -z "$VERSION" ]]; then
  VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$REPO_ROOT/crates/notes-app/Cargo.toml" | head -n 1)"
fi
if [[ -z "$VERSION" ]]; then
  echo "error: could not determine version; pass it as an argument or set APP_VERSION" >&2
  exit 1
fi

BINARY="${2:-${NOTES_BINARY:-$REPO_ROOT/target/release/notes}}"
if [[ ! -x "$BINARY" ]]; then
  echo "error: release binary not found or not executable: $BINARY" >&2
  echo "hint: run 'cargo build --release -p notes' first or set NOTES_BINARY" >&2
  exit 1
fi

APPIMAGE_TOOL="${APPIMAGE_TOOL:-appimagetool}"
if [[ "$APPIMAGE_TOOL" == */* ]]; then
  if [[ ! -x "$APPIMAGE_TOOL" ]]; then
    echo "error: APPIMAGE_TOOL is not executable: $APPIMAGE_TOOL" >&2
    exit 1
  fi
elif ! command -v "$APPIMAGE_TOOL" >/dev/null 2>&1; then
  echo "error: appimagetool not found on PATH: $APPIMAGE_TOOL" >&2
  exit 1
fi

OUTPUT_DIR="$REPO_ROOT/dist/linux"
APPDIR="$OUTPUT_DIR/Notes.AppDir"
OUTPUT="$OUTPUT_DIR/Notes-${VERSION}-x86_64.AppImage"
DESKTOP_FILE="$REPO_ROOT/packaging/linux/notes.desktop"
ICON_FILE="$REPO_ROOT/assets/notes.png"

for required in "$DESKTOP_FILE" "$ICON_FILE"; do
  if [[ ! -f "$required" ]]; then
    echo "error: required packaging asset missing: $required" >&2
    exit 1
  fi
done

if [[ -z "$APPDIR" || "$APPDIR" == "/" ]]; then
  echo "error: refusing to clean an unsafe AppDir path: $APPDIR" >&2
  exit 1
fi

mkdir -p "$OUTPUT_DIR"
rm -rf -- "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/512x512/apps"

install -m 755 "$BINARY" "$APPDIR/usr/bin/notes"
ln -s usr/bin/notes "$APPDIR/AppRun"

install -m 644 "$DESKTOP_FILE" "$APPDIR/notes.desktop"
install -m 644 "$DESKTOP_FILE" "$APPDIR/usr/share/applications/notes.desktop"
install -m 644 "$ICON_FILE" "$APPDIR/notes.png"
install -m 644 "$ICON_FILE" "$APPDIR/usr/share/icons/hicolor/512x512/apps/notes.png"

rm -f -- "$OUTPUT"
echo "Building $OUTPUT (version $VERSION)"
ARCH=x86_64 "$APPIMAGE_TOOL" "$APPDIR" "$OUTPUT"

if [[ ! -s "$OUTPUT" ]]; then
  echo "error: AppImage was not produced or is empty: $OUTPUT" >&2
  exit 1
fi

echo "AppImage created: $OUTPUT"
