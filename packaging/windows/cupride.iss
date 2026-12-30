; Installateur Windows de CuprIDE (Inno Setup 6).
;
; iscc /DVersion=X.Y.Z /DSourceDir=<dossier de l'archive> /DOutputDir=<sortie> cupride.iss
;
; Signature (DIST-04) : ajouter /DSign "/Scupride=<commande signtool> $f" ; l'installateur et
; son programme de désinstallation sont alors signés.
;
; Installation par utilisateur (sans droits administrateur), dossier ajouté au PATH de
; l'utilisateur pour la commande `cupride`, retiré à la désinstallation.

#ifndef Version
  #error "Version manquante : /DVersion=X.Y.Z"
#endif
#ifndef SourceDir
  #error "Dossier source manquant : /DSourceDir=..."
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

[Setup]
AppId={{6C1F2B7E-4A0D-4E2B-9C1A-5D2E8F0B9A31}
AppName=CuprIDE
AppVersion={#Version}
AppVerName=CuprIDE {#Version}
AppPublisher=CuprIDE
AppPublisherURL=https://github.com/Zolkn-Sama/cupride
AppSupportURL=https://github.com/Zolkn-Sama/cupride/issues
DefaultDirName={autopf}\CuprIDE
DefaultGroupName=CuprIDE
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ChangesEnvironment=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=cupride-{#Version}-x86_64-pc-windows-msvc-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
LicenseFile={#SourceDir}\LICENSE
UninstallDisplayIcon={app}\cupride.exe
#ifdef Sign
SignTool=cupride
SignedUninstaller=yes
#endif

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "addtopath"; Description: "Ajouter la commande cupride au PATH"; Flags: checkedonce
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\cupride.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\CuprIDE"; Filename: "{app}\cupride.exe"
Name: "{autodesktop}\CuprIDE"; Filename: "{app}\cupride.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\cupride.exe"; Description: "{cm:LaunchProgram,CuprIDE}"; Flags: nowait postinstall skipifsilent

[Code]
// PATH de l'utilisateur (ou du système en installation pour tous).
function EnvRoot: Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function EnvKey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function PathContains(Paths, Dir: String): Boolean;
begin
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Paths) + ';') > 0;
end;

procedure AddToPath(Dir: String);
var
  Paths: String;
begin
  if not RegQueryStringValue(EnvRoot, EnvKey, 'Path', Paths) then
    Paths := '';
  if PathContains(Paths, Dir) then
    exit;
  if (Paths <> '') and (Copy(Paths, Length(Paths), 1) <> ';') then
    Paths := Paths + ';';
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Paths + Dir);
end;

procedure RemoveFromPath(Dir: String);
var
  Paths: String;
  P: Integer;
begin
  if not RegQueryStringValue(EnvRoot, EnvKey, 'Path', Paths) then
    exit;
  Paths := ';' + Paths + ';';
  P := Pos(';' + Uppercase(Dir) + ';', Uppercase(Paths));
  if P = 0 then
    exit;
  Delete(Paths, P, Length(Dir) + 1);
  Paths := Copy(Paths, 2, Length(Paths) - 2);
  RegWriteExpandStringValue(EnvRoot, EnvKey, 'Path', Paths);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddToPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
