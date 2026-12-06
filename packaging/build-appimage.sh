#!/bin/sh
# Builds LuminaHub as a single portable AppImage.
#
#   ./packaging/build-appimage.sh
#
# Needs a release build first (cargo build --release) and appimagetool, either
# on PATH or pointed at with APPIMAGETOOL=/path/to/appimagetool.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
# A static (musl) build is preferred: it runs on any distribution, whatever its C library.
binary="target/x86_64-unknown-linux-musl/release/luminahub"
[ -x "$binary" ] || binary="target/release/luminahub"
[ -x "$binary" ] || { echo "build the binary first: cargo build --release" >&2; exit 1; }

appdir=${APPDIR:-/tmp/LuminaHub.AppDir}
output=${OUTPUT:-"$root/../LuminaHub-$version-x86_64.AppImage"}

rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" \
         "$appdir/usr/share/applications" \
         "$appdir/usr/share/icons/hicolor/scalable/apps"

install -m 0755 "$binary" "$appdir/usr/bin/luminahub"
install -m 0755 packaging/luminahub-window "$appdir/usr/bin/luminahub-window"

cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
export PATH="$here/usr/bin:$PATH"
exec "$here/usr/bin/luminahub" serve --open "$@"
EOF
chmod 0755 "$appdir/AppRun"

# Inside an AppImage the launcher is on PATH, so the entry point is `luminahub`.
sed 's/^Exec=.*/Exec=luminahub/' packaging/LuminaHub.desktop \
    > "$appdir/luminahub.desktop"
install -m 0644 "$appdir/luminahub.desktop" "$appdir/usr/share/applications/luminahub.desktop"
install -m 0644 packaging/luminahub.svg "$appdir/luminahub.svg"
install -m 0644 packaging/luminahub.svg "$appdir/usr/share/icons/hicolor/scalable/apps/luminahub.svg"
cp "$appdir/luminahub.svg" "$appdir/.DirIcon"

tool=${APPIMAGETOOL:-appimagetool}
ARCH=x86_64 "$tool" --no-appstream "$appdir" "$output"
echo "built $output"
