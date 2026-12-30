#!/usr/bin/env bash
# Application macOS (CuprIDE.app) et image disque.
#
#   packaging/macos/bundle.sh <binaire cupride> <version> <cible> <dossier de sortie>
#
# Produit <sortie>/cupride-<version>-<cible>.dmg, qui contient CuprIDE.app, un raccourci vers
# /Applications et les licences. Si MACOS_SIGN_IDENTITY est défini, l'application est signée, puis
# l'image signée, notarisée et agrafée (sign.sh, docs/distribution.md#signature).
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
root=$(cd "$here/../.." && pwd)

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
app="$staging/CuprIDE.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/cupride"
chmod 755 "$app/Contents/MacOS/cupride"
sed "s|@VERSION@|$version|g" "$here/Info.plist.in" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"
cp "$root/LICENSE" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$staging/"
ln -s /Applications "$staging/Applications"

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  "$here/sign.sh" app "$app"
fi

mkdir -p "$out"
dmg="$out/cupride-$version-$target.dmg"
hdiutil create -quiet -volname "CuprIDE $version" -srcfolder "$staging" -ov -format UDZO "$dmg"

if [[ -n "${MACOS_SIGN_IDENTITY:-}" ]]; then
  "$here/sign.sh" dmg "$dmg"
fi

echo "$dmg"
