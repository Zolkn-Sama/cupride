#!/usr/bin/env bash
# Rend les manifestes des gestionnaires de paquets (AUR, Homebrew, winget) pour une version
# publiée, à partir de ses empreintes.
#
#   packaging/render.sh <version> <SHA256SUMS> <dossier de sortie>
#
# SHA256SUMS est le fichier de la release GitHub (« <empreinte>  <fichier> » par ligne). Une
# empreinte manquante est une erreur : un manifeste ne doit jamais pointer vers un fichier absent.
set -euo pipefail

if [[ $# -ne 3 ]]; then
  echo "usage : $0 <version> <SHA256SUMS> <dossier de sortie>" >&2
  exit 2
fi
version=$1
sums=$2
out=$3
here=$(cd "$(dirname "$0")" && pwd)

if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.+][0-9A-Za-z.-]+)?$ ]]; then
  echo "version invalide : $version" >&2
  exit 2
fi

# Empreinte d'un fichier de la release, d'après SHA256SUMS.
sum_of() {
  local file=$1 sum
  sum=$(awk -v f="$file" '{ name = $2; sub(/^\*/, "", name); if (name == f) print $1 }' "$sums")
  if [[ ! "$sum" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "empreinte absente de $sums : $file" >&2
    exit 1
  fi
  echo "$sum"
}

# Empreinte d'un fichier du dépôt (fichiers que l'AUR télécharge au tag de la version).
sum_local() {
  if command -v sha256sum > /dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

p="cupride-$version"
# Affectations simples : une empreinte absente arrête le script (set -e), ce qu'une substitution
# au milieu d'un tableau ne ferait pas.
linux_x86_64=$(sum_of "$p-x86_64-unknown-linux-gnu.tar.gz")
linux_aarch64=$(sum_of "$p-aarch64-unknown-linux-gnu.tar.gz")
dmg_x86_64=$(sum_of "$p-x86_64-apple-darwin.dmg")
dmg_aarch64=$(sum_of "$p-aarch64-apple-darwin.dmg")
windows_setup=$(sum_of "$p-x86_64-pc-windows-msvc-setup.exe")
desktop=$(sum_local "$here/linux/cupride.desktop")
icon=$(sum_local "$here/cupride.svg")

# Paires « clé valeur » (sans tableau associatif : bash 3 de macOS).
values=(
  VERSION "$version"
  SHA256_LINUX_X86_64 "$linux_x86_64"
  SHA256_LINUX_AARCH64 "$linux_aarch64"
  SHA256_DMG_X86_64 "$dmg_x86_64"
  SHA256_DMG_AARCH64 "$dmg_aarch64"
  SHA256_WINDOWS_SETUP "$windows_setup"
  SHA256_DESKTOP "$desktop"
  SHA256_ICON "$icon"
)

render() {
  local template=$1 target=$2 script=() i
  for ((i = 0; i < ${#values[@]}; i += 2)); do
    script+=(-e "s|@${values[i]}@|${values[i + 1]}|g")
  done
  mkdir -p "$(dirname "$target")"
  sed "${script[@]}" "$template" > "$target"
  if grep -n '@[A-Z0-9_]*@' "$target" >&2; then
    echo "valeur non remplacée dans $target" >&2
    exit 1
  fi
  echo "$target"
}

render "$here/linux/aur/PKGBUILD.in" "$out/aur/PKGBUILD"
render "$here/macos/homebrew/cupride.rb.in" "$out/homebrew/Casks/cupride.rb"
for t in "$here"/windows/winget/*.yaml.in; do
  name=$(basename "$t" .in)
  render "$t" "$out/winget/manifests/z/Zolkn-Sama/CuprIDE/$version/$name"
done
