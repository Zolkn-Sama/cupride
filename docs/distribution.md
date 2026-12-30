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
