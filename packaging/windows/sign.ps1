# Signature du code sous Windows (Authenticode).
#
#   packaging/windows/sign.ps1 import            importe le certificat dans le magasin de l'utilisateur
#   packaging/windows/sign.ps1 sign <fichiers>   signe et vérifie des exécutables
#
# Variables (secrets de la CI, jamais dans le dépôt) :
#   WINDOWS_CERTIFICATE           certificat de signature de code (.pfx) en base64
#   WINDOWS_CERTIFICATE_PASSWORD  mot de passe du .pfx
#
# `import` écrit dans GITHUB_ENV (s'il existe) WINDOWS_CERT_THUMBPRINT et SIGNTOOL, que `sign` et
# l'installateur (/Scupride=…) réutilisent.
param(
  [Parameter(Mandatory = $true, Position = 0)][ValidateSet('import', 'sign')][string]$Mode,
  [Parameter(ValueFromRemainingArguments = $true)][string[]]$Files
)
$ErrorActionPreference = 'Stop'

# Horodatage RFC 3161 : la signature reste valable après l'expiration du certificat.
$TimestampUrl = 'http://timestamp.digicert.com'

function Find-SignTool {
  $found = Get-Command signtool.exe -ErrorAction SilentlyContinue
  if ($found) { return $found.Source }
  $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
  $tool = Get-ChildItem $kits -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match '\\x64\\' } |
    Sort-Object FullName -Descending |
    Select-Object -First 1
  if (-not $tool) { throw 'signtool.exe introuvable (SDK Windows 10)' }
  return $tool.FullName
}

switch ($Mode) {
  'import' {
    if (-not $env:WINDOWS_CERTIFICATE) { throw 'variable manquante : WINDOWS_CERTIFICATE' }
    if (-not $env:WINDOWS_CERTIFICATE_PASSWORD) { throw 'variable manquante : WINDOWS_CERTIFICATE_PASSWORD' }
    $pfx = Join-Path ([IO.Path]::GetTempPath()) ("cupride-" + [guid]::NewGuid() + ".pfx")
    try {
      [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_CERTIFICATE))
      $password = ConvertTo-SecureString $env:WINDOWS_CERTIFICATE_PASSWORD -AsPlainText -Force
      $cert = Import-PfxCertificate -FilePath $pfx -Password $password -CertStoreLocation Cert:\CurrentUser\My
    } finally {
      Remove-Item $pfx -Force -ErrorAction SilentlyContinue
    }
    $signtool = Find-SignTool
    Write-Host "Certificat importé : $($cert.Subject)"
    if ($env:GITHUB_ENV) {
      "WINDOWS_CERT_THUMBPRINT=$($cert.Thumbprint)" | Out-File $env:GITHUB_ENV -Append -Encoding utf8
      "SIGNTOOL=$signtool" | Out-File $env:GITHUB_ENV -Append -Encoding utf8
    }
  }
  'sign' {
    if (-not $env:WINDOWS_CERT_THUMBPRINT) { throw 'certificat non importé (sign.ps1 import)' }
    if (-not $Files) { throw 'aucun fichier à signer' }
    $signtool = if ($env:SIGNTOOL) { $env:SIGNTOOL } else { Find-SignTool }
    foreach ($file in $Files) {
      & $signtool sign /sha1 $env:WINDOWS_CERT_THUMBPRINT /fd sha256 /tr $TimestampUrl /td sha256 /d CuprIDE $file
      if ($LASTEXITCODE -ne 0) { throw "signature refusée : $file" }
      & $signtool verify /pa /v $file | Out-Null
      if ($LASTEXITCODE -ne 0) { throw "signature invalide : $file" }
      Write-Host "Signé : $file"
    }
  }
}
