#!/usr/bin/env bash
# AppImage de CuprIDE.
#
#   packaging/linux/appimage.sh <binaire cupride> <version> <cible> <dossier de sortie>
#
# Produit <sortie>/cupride-<version>-<cible>.AppImage avec appimagetool (téléchargé s'il n'est
# pas dans le PATH).
set -euo pipefail

if [[ $# -ne 4 ]]; then
  echo "usage : $0 <binaire> <version> <cible> <dossier de sortie>" >&2
  exit 2
fi
binary=$1
version=$2
target=$3
out=$4
here=$(cd "$(dirname "$0")" && pwd)
arch=${target%%-*}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
appdir="$work/CuprIDE.AppDir"
install -Dm755 "$binary" "$appdir/usr/bin/cupride"
install -Dm644 "$here/cupride.desktop" "$appdir/usr/share/applications/cupride.desktop"
install -Dm644 "$here/../cupride.svg" "$appdir/usr/share/icons/hicolor/scalable/apps/cupride.svg"
cp "$here/cupride.desktop" "$appdir/cupride.desktop"
cp "$here/../cupride.svg" "$appdir/cupride.svg"
ln -s usr/bin/cupride "$appdir/AppRun"

tool=$(command -v appimagetool || true)
if [[ -z "$tool" ]]; then
  tool="$work/appimagetool"
  curl -fsSL -o "$tool" \
    "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
  chmod +x "$tool"
fi

mkdir -p "$out"
image="$out/cupride-$version-$target.AppImage"
# Sans FUSE (CI, conteneurs) : appimagetool s'extrait puis s'exécute.
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$arch VERSION=$version "$tool" --no-appstream "$appdir" "$image"
echo "$image"
