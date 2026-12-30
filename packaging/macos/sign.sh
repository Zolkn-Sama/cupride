#!/usr/bin/env bash
# Signature et notarisation macOS.
#
#   packaging/macos/sign.sh keychain            importe le certificat dans un trousseau temporaire
#   packaging/macos/sign.sh binary <fichier>    signe un exécutable (runtime renforcé)
#   packaging/macos/sign.sh app <CuprIDE.app>   signe l'application
#   packaging/macos/sign.sh dmg <image.dmg>     signe, notarise et agrafe l'image disque
#   packaging/macos/sign.sh notarize <fichier>  notarise un exécutable (envoyé en zip)
#
# Variables (secrets de la CI, jamais dans le dépôt) :
#   MACOS_CERTIFICATE           certificat « Developer ID Application » (.p12) en base64
#   MACOS_CERTIFICATE_PASSWORD  mot de passe du .p12
#   MACOS_SIGN_IDENTITY         identité, « Developer ID Application: Nom (EQUIPE) »
#   MACOS_NOTARY_KEY            clé d'API App Store Connect (.p8) en base64
#   MACOS_NOTARY_KEY_ID         identifiant de la clé
#   MACOS_NOTARY_ISSUER         identifiant de l'émetteur
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
entitlements="$here/entitlements.plist"

require() {
  local name
  for name in "$@"; do
    if [[ -z "${!name:-}" ]]; then
      echo "variable manquante : $name" >&2
      exit 1
    fi
  done
}

codesign_file() {
  require MACOS_SIGN_IDENTITY
  codesign --force --timestamp --options runtime --entitlements "$entitlements" \
    --sign "$MACOS_SIGN_IDENTITY" "$1"
  codesign --verify --strict --verbose=2 "$1"
}

# Envoie un fichier au service de notarisation et attend le verdict ; le journal est affiché
# en cas de refus.
notarize() {
  require MACOS_NOTARY_KEY MACOS_NOTARY_KEY_ID MACOS_NOTARY_ISSUER
  local key result id status
  key=$(mktemp -t notary).p8
  trap 'rm -f "$key"' RETURN
  printf '%s' "$MACOS_NOTARY_KEY" | base64 --decode > "$key"
  result=$(xcrun notarytool submit "$1" --key "$key" --key-id "$MACOS_NOTARY_KEY_ID" \
    --issuer "$MACOS_NOTARY_ISSUER" --wait --output-format json)
  echo "$result"
  id=$(plutil -extract id raw - <<< "$result")
  status=$(plutil -extract status raw - <<< "$result")
  if [[ "$status" != "Accepted" ]]; then
    xcrun notarytool log "$id" --key "$key" --key-id "$MACOS_NOTARY_KEY_ID" \
      --issuer "$MACOS_NOTARY_ISSUER" >&2 || true
    echo "notarisation refusée : $status" >&2
    exit 1
  fi
}

case "${1:-}" in
  keychain)
    require MACOS_CERTIFICATE MACOS_CERTIFICATE_PASSWORD
    keychain="${RUNNER_TEMP:-$(mktemp -d)}/cupride-signature.keychain-db"
    password=$(openssl rand -hex 24)
    cert=$(mktemp -t cert).p12
    trap 'rm -f "$cert"' EXIT
    printf '%s' "$MACOS_CERTIFICATE" | base64 --decode > "$cert"
    security create-keychain -p "$password" "$keychain"
    security set-keychain-settings -lut 21600 "$keychain"
    security unlock-keychain -p "$password" "$keychain"
    security import "$cert" -P "$MACOS_CERTIFICATE_PASSWORD" -A -t cert -f pkcs12 -k "$keychain"
    security set-key-partition-list -S apple-tool:,apple: -k "$password" "$keychain" > /dev/null
    # Trousseau temporaire en tête de la liste de recherche, sans retirer les autres.
    # shellcheck disable=SC2046
    security list-keychains -d user -s "$keychain" $(security list-keychains -d user | tr -d '"')
    ;;
  binary)
    codesign_file "$2"
    ;;
  app)
    codesign_file "$2/Contents/MacOS/cupride"
    codesign_file "$2"
    ;;
  dmg)
    require MACOS_SIGN_IDENTITY
    codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$2"
    notarize "$2"
    # Ticket agrafé : Gatekeeper accepte l'image même hors ligne.
    xcrun stapler staple "$2"
    xcrun stapler validate "$2"
    ;;
  notarize)
    zip=$(mktemp -d)/$(basename "$2").zip
    ditto -c -k --keepParent "$2" "$zip"
    notarize "$zip"
    rm -f "$zip"
    ;;
  *)
    sed -n '2,17p' "$0" >&2
    exit 2
    ;;
esac
