# Distribution

Comment CuprIDE est livré sur les trois OS : binaires, paquets par OS et manifestes des
gestionnaires de paquets. Tout est produit par le workflow
[`release.yml`](../.github/workflows/release.yml) à partir des fichiers de
[`packaging/`](../packaging).

## Ce que contient une release

Au tag `vX.Y.Z` (égal à la version du `Cargo.toml`), la release GitHub contient :

| Système | Fichier | Usage |
|---|---|---|
| Linux x86_64 / aarch64 | `cupride-X.Y.Z-<cible>.tar.gz` | Archive brute (binaire, licences) |
| Linux x86_64 / aarch64 | `cupride-X.Y.Z-<cible>.AppImage` | Format universel, un seul fichier exécutable |
| macOS Intel / Apple Silicon | `cupride-X.Y.Z-<cible>.tar.gz` | Archive brute |
| macOS Intel / Apple Silicon | `cupride-X.Y.Z-<cible>.dmg` | Image disque avec `CuprIDE.app` |
| Windows x86_64 | `cupride-X.Y.Z-x86_64-pc-windows-msvc.zip` | Archive brute |
| Windows x86_64 | `cupride-X.Y.Z-x86_64-pc-windows-msvc-setup.exe` | Installateur |
| — | `cupride-X.Y.Z-manifests.tar.gz` | Manifestes AUR, Homebrew et winget rendus pour cette version |
| — | `SHA256SUMS` | Empreintes de tous les fichiers ci-dessus |

Hors tag, le workflow tourne aussi quand `release.yml` ou `packaging/` changent, et à la
demande : tout est construit et gardé en artefacts, sans publication. Les paquets et les
manifestes sont donc vérifiés à chaque modification.

## Installer

| Système | Gestionnaire | Commande |
|---|---|---|
| Arch Linux | AUR (`cupride-bin`) | `paru -S cupride-bin` ou `yay -S cupride-bin` |
| Linux (toutes distributions) | AppImage | `chmod +x cupride-*.AppImage && ./cupride-*.AppImage` |
| macOS | Homebrew | `brew install --cask cupride` (depuis le tap, voir plus bas) |
| macOS | Image disque | ouvrir le `.dmg`, glisser `CuprIDE.app` dans Applications |
| Windows | winget | `winget install Zolkn-Sama.CuprIDE` |
| Windows | Installateur | lancer `cupride-X.Y.Z-x86_64-pc-windows-msvc-setup.exe` |

### Commande `cupride` dans le PATH

| Installation | Comment |
|---|---|
| AUR | binaire installé dans `/usr/bin/cupride` |
| Homebrew | `binary` du cask : lien `cupride` dans le préfixe de Homebrew (`/opt/homebrew/bin`, `/usr/local/bin`) |
| Image disque | à faire une fois : `sudo ln -s /Applications/CuprIDE.app/Contents/MacOS/cupride /usr/local/bin/cupride` |
| AppImage | déplacer le fichier dans un dossier du PATH sous le nom `cupride` (`~/.local/bin/cupride`) |
| Installateur Windows et winget | tâche « Ajouter la commande cupride au PATH », cochée par défaut ; le dossier d'installation est retiré du PATH à la désinstallation |

L'installateur Windows installe par utilisateur (`%LOCALAPPDATA%\Programs\CuprIDE`), sans droits
administrateur ; il propose l'installation pour tous les utilisateurs, qui modifie alors le PATH
du système.

### Mises à jour

CuprIDE vérifie une fois par jour si une nouvelle version est publiée (désactivable :
`[updates] check = false`, sans aucune télémétrie) et indique la commande du gestionnaire de
paquets qui l'a installé ; il ne se met jamais à jour lui-même, pour ne pas contourner ce
gestionnaire. Voir [la configuration](configuration.md#updates).

## Choix du format universel Linux : AppImage

CuprIDE est livré en **AppImage** plutôt qu'en Flatpak :

- un IDE lance les outils de l'hôte (compilateurs, serveurs de langage, adaptateurs de
  débogage, Git, shell du terminal intégré). Le bac à sable de Flatpak les cache : il faudrait
  `flatpak-spawn --host` partout, ou des permissions qui annulent l'isolation ;
- l'AppImage n'est qu'un fichier, sans dépôt ni runtime à installer, et se construit dans la CI
  à partir du binaire de release, sans recompiler ;
- l'AUR couvre déjà Arch avec une intégration au système.

Le binaire n'embarque pas les bibliothèques graphiques : l'AppImage suppose, comme l'archive,
`libxkbcommon`, `fontconfig` et Wayland ou X11, présents sur un bureau habituel.

## Fichiers de `packaging/`

| Fichier | Rôle |
|---|---|
| `cupride.svg` | Icône de l'application |
| `linux/cupride.desktop` | Entrée du menu des applications |
| `linux/appimage.sh` | Construit l'AppImage à partir du binaire (appimagetool) |
| `linux/aur/PKGBUILD.in` | Modèle du paquet AUR `cupride-bin` |
| `macos/Info.plist.in` | Description de `CuprIDE.app` |
| `macos/bundle.sh` | Construit `CuprIDE.app` et l'image disque (`hdiutil`) |
| `macos/homebrew/cupride.rb.in` | Modèle du cask Homebrew |
| `windows/cupride.iss` | Script de l'installateur (Inno Setup 6) |
| `windows/winget/*.yaml.in` | Modèles des manifestes winget (version, description, installateur) |
| `render.sh` | Remplit les modèles avec la version et les empreintes de `SHA256SUMS` |

Rendre les manifestes à la main, pour une release existante :

```sh
gh release download vX.Y.Z -p SHA256SUMS
packaging/render.sh X.Y.Z SHA256SUMS manifests
```

Une empreinte absente de `SHA256SUMS` est une erreur : aucun manifeste ne peut pointer vers un
fichier qui n'a pas été publié.

## Publier dans les gestionnaires de paquets

Les manifestes sont rendus par la CI ; leur envoi dans les dépôts tiers se fait par un
mainteneur, avec ses propres comptes (aucun jeton dans ce dépôt) :

- **AUR** : cloner `ssh://aur@aur.archlinux.org/cupride-bin.git`, y copier `aur/PKGBUILD`,
  `makepkg --printsrcinfo > .SRCINFO`, vérifier avec `makepkg -si`, committer et pousser.
- **Homebrew** : copier `homebrew/Casks/cupride.rb` dans le tap `Zolkn-Sama/homebrew-cupride`
  (`brew tap zolkn-sama/cupride` côté utilisateur), vérifier avec
  `brew audit --cask --strict cupride` et `brew install --cask cupride`.
- **winget** : copier `winget/manifests/…` dans un fork de `microsoft/winget-pkgs`, vérifier avec
  `winget validate` et `winget install --manifest <dossier>`, puis ouvrir la pull request.

## Signature

Les binaires sont signés par la CI pour que macOS (Gatekeeper) et Windows (SmartScreen) ne les
bloquent pas. Les certificats sont des **secrets du dépôt GitHub** (Settings → Secrets and
variables → Actions) : aucun certificat, clé ni mot de passe n'est dans le dépôt. Sans ces
secrets (forks, dépôt pas encore configuré), le workflow produit des binaires non signés et le
signale par un avertissement.

### macOS : signature et notarisation

Ce qui est signé ([`packaging/macos/sign.sh`](../packaging/macos/sign.sh)) :

1. le binaire `cupride`, avec le runtime renforcé et les droits de
   [`entitlements.plist`](../packaging/macos/entitlements.plist) (compilation à la volée des
   plugins WebAssembly), puis notarisé : l'archive `.tar.gz` contient ce binaire ;
2. `CuprIDE.app`, puis l'image disque, notarisée puis agrafée (`stapler`) : Gatekeeper
   l'accepte même hors ligne.

Préparer les secrets, une fois par certificat (compte Apple Developer requis) :

1. Créer un certificat **Developer ID Application** (Xcode → Settings → Accounts, ou
   developer.apple.com), l'exporter depuis le Trousseau en `.p12` avec un mot de passe.
2. Créer une clé d'API **App Store Connect** (Users and Access → Integrations → Keys, rôle
   Developer) et télécharger le `.p8`.
3. Renseigner les secrets :

| Secret | Valeur |
|---|---|
| `MACOS_CERTIFICATE` | `base64 -i certificat.p12` |
| `MACOS_CERTIFICATE_PASSWORD` | mot de passe du `.p12` |
| `MACOS_SIGN_IDENTITY` | `Developer ID Application: Nom (EQUIPE)` (`security find-identity -v -p codesigning`) |
| `MACOS_NOTARY_KEY` | `base64 -i AuthKey_XXXX.p8` |
| `MACOS_NOTARY_KEY_ID` | identifiant de la clé (`XXXX`) |
| `MACOS_NOTARY_ISSUER` | identifiant de l'émetteur (UUID affiché au-dessus des clés) |

```sh
gh secret set MACOS_CERTIFICATE < <(base64 -i certificat.p12)
```

Le certificat est importé dans un trousseau temporaire du runner, détruit avec lui.

### Windows : signature du code

Ce qui est signé ([`packaging/windows/sign.ps1`](../packaging/windows/sign.ps1)) : `cupride.exe`
(dans l'archive et dans l'installateur), l'installateur et son programme de désinstallation
(Inno Setup, directive `SignTool`). Les signatures sont horodatées (RFC 3161) : elles restent
valables après l'expiration du certificat.

Préparer les secrets : un certificat de signature de code (OV ou EV) exporté en `.pfx` avec sa
clé privée.

| Secret | Valeur |
|---|---|
| `WINDOWS_CERTIFICATE` | `[Convert]::ToBase64String([IO.File]::ReadAllBytes("certificat.pfx"))` |
| `WINDOWS_CERTIFICATE_PASSWORD` | mot de passe du `.pfx` |

Un certificat EV sur jeton matériel ou un service de signature en ligne (Azure Trusted
Signing…) ne s'exporte pas en `.pfx` : il faut alors remplacer `sign.ps1 import` par la
connexion à ce service, `sign.ps1 sign` restant l'unique point d'appel.

### Vérifier une signature

```sh
# macOS
codesign --verify --strict --verbose=2 /Applications/CuprIDE.app
spctl --assess --type execute --verbose /Applications/CuprIDE.app   # « source=Notarized Developer ID »
xcrun stapler validate cupride-X.Y.Z-aarch64-apple-darwin.dmg
```

```powershell
# Windows
Get-AuthenticodeSignature .\cupride.exe | Format-List Status, SignerCertificate
```

### Renouveler ou révoquer

- Certificat expiré : en créer un nouveau et remplacer les secrets ; les binaires déjà publiés
  restent valides grâce à l'horodatage.
- Certificat compromis : le révoquer chez l'émetteur (Apple, autorité de certification), supprimer
  les secrets, puis publier une nouvelle version signée avec un nouveau certificat.
