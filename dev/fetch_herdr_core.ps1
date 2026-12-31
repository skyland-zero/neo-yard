param(
  [string]$Version = '0.1.23',
  [string]$OutDir = '',
  [string]$ReleasesUrl = 'https://releases.herdr.dev',
  [switch]$Force
)

# Downloads and SHA-256 verifies official unmodified herdr-core (Apache-2.0)
# release binaries for bundling inside Neo Yard:
#   herdr-core/
#     VERSION
#     windows-x86_64/herdr-core.exe
#     windows-x86_64/conpty/...
#     windows-x86_64/THIRD-PARTY-NOTICES   (if shipped in archive)
#     linux-x86_64/herdr-core

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $OutDir) { $OutDir = Join-Path $root 'herdr-core' }
if (-not [System.IO.Path]::IsPathRooted($OutDir)) { $OutDir = Join-Path $root $OutDir }

$ReleasesUrl = $ReleasesUrl.TrimEnd('/')
$pinnedSha256 = @{
  '0.1.23' = @{
    'windows-x86_64' = '453e31fdb4827b087ae0e8e596e73882fe66be0d6c9e9d27afe4a90f8b31d723'
    'linux-x86_64'   = 'c2779a183d8dae5183e08a3492b7fcb24e95d5da26386428365a884a9c02066d'
  }
}

function Get-Sha256Hex([string]$path) {
  $stream = [System.IO.File]::OpenRead($path)
  try {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    return -join ($sha.ComputeHash($stream) | ForEach-Object { $_.ToString('x2') })
  } finally {
    $stream.Close()
  }
}

function Test-Staged {
  $verFile = Join-Path $OutDir 'VERSION'
  if (-not (Test-Path $verFile)) { return $false }
  $cur = (Get-Content -Raw $verFile).Trim()
  if ($cur -ne $Version) { return $false }
  foreach ($rel in @(
    'windows-x86_64\herdr-core.exe',
    'windows-x86_64\conpty\conpty.dll',
    'windows-x86_64\conpty\x64\OpenConsole.exe',
    'linux-x86_64\herdr-core'
  )) {
    if (-not (Test-Path (Join-Path $OutDir $rel))) { return $false }
  }
  return $true
}

if (-not $Force -and (Test-Staged)) {
  Write-Host "[herdr-core] already staged v$Version at $OutDir"
  exit 0
}

$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
if (-not (Test-Path $tar)) { throw "missing Windows tar.exe at $tar" }
if (-not (Get-Command curl.exe -ErrorAction SilentlyContinue)) { throw 'missing curl.exe' }

$work = Join-Path $env:TEMP ('neo-yard-hc-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
try {
  $manifestUrl = "$ReleasesUrl/core/$Version/manifest.json"
  Write-Host "[herdr-core] fetching manifest $manifestUrl..."
  $manifestPath = Join-Path $work 'manifest.json'
  & curl.exe -fsSL $manifestUrl -o $manifestPath
  if ($LASTEXITCODE -ne 0) { throw "failed to download $manifestUrl" }
  $manifest = Get-Content -Raw $manifestPath | ConvertFrom-Json
  if ([string]$manifest.version -ne $Version) {
    throw "manifest version mismatch: expected $Version, got $($manifest.version)"
  }

  $stage = Join-Path $work 'staged'
  New-Item -ItemType Directory -Force -Path $stage | Out-Null

  # Windows x86_64
  $winMeta = $manifest.targets.'windows-x86_64'
  if (-not $winMeta.url -or -not $winMeta.sha256) { throw 'manifest missing windows-x86_64 target' }
  $winExpected = [string]$winMeta.sha256
  if ($pinnedSha256.ContainsKey($Version) -and $winExpected.ToLowerInvariant() -ne $pinnedSha256[$Version]['windows-x86_64']) {
    throw "windows-x86_64 sha256 differs from pinned checksum for v$Version"
  }
  $winZip = Join-Path $work 'herdr-core-windows-x86_64.zip'
  Write-Host "[herdr-core] downloading windows-x86_64..."
  & curl.exe -fsSL $winMeta.url -o $winZip
  if ($LASTEXITCODE -ne 0) { throw "failed to download $($winMeta.url)" }
  $winActual = Get-Sha256Hex $winZip
  if ($winActual -ne $winExpected.ToLowerInvariant()) {
    throw "windows-x86_64 checksum mismatch: expected $winExpected, got $winActual"
  }
  $winExtract = Join-Path $work 'win'
  New-Item -ItemType Directory -Force -Path $winExtract | Out-Null
  & $tar -xf $winZip -C $winExtract
  if ($LASTEXITCODE -ne 0) { throw 'failed to extract herdr-core-windows-x86_64.zip' }
  if (-not (Test-Path (Join-Path $winExtract 'herdr-core.exe')) -or -not (Test-Path (Join-Path $winExtract 'conpty\conpty.dll'))) {
    throw 'windows-x86_64 archive missing herdr-core.exe or conpty\conpty.dll'
  }
  $winDst = Join-Path $stage 'windows-x86_64'
  New-Item -ItemType Directory -Force -Path $winDst | Out-Null
  Copy-Item -Force (Join-Path $winExtract 'herdr-core.exe') (Join-Path $winDst 'herdr-core.exe')
  Copy-Item -Recurse -Force (Join-Path $winExtract 'conpty') (Join-Path $winDst 'conpty')
  foreach ($extra in @('THIRD-PARTY-NOTICES', 'LICENSE', 'LICENSE.txt')) {
    $ep = Join-Path $winExtract $extra
    if (Test-Path $ep) { Copy-Item -Force $ep (Join-Path $winDst $extra) }
  }

  # Linux x86_64
  $linMeta = $manifest.targets.'linux-x86_64'
  if (-not $linMeta.url -or -not $linMeta.sha256) { throw 'manifest missing linux-x86_64 target' }
  $linExpected = [string]$linMeta.sha256
  if ($pinnedSha256.ContainsKey($Version) -and $linExpected.ToLowerInvariant() -ne $pinnedSha256[$Version]['linux-x86_64']) {
    throw "linux-x86_64 sha256 differs from pinned checksum for v$Version"
  }
  $linTgz = Join-Path $work 'herdr-core-linux-x86_64.tar.gz'
  Write-Host "[herdr-core] downloading linux-x86_64..."
  & curl.exe -fsSL $linMeta.url -o $linTgz
  if ($LASTEXITCODE -ne 0) { throw "failed to download $($linMeta.url)" }
  $linActual = Get-Sha256Hex $linTgz
  if ($linActual -ne $linExpected.ToLowerInvariant()) {
    throw "linux-x86_64 checksum mismatch: expected $linExpected, got $linActual"
  }
  $linExtract = Join-Path $work 'lin'
  New-Item -ItemType Directory -Force -Path $linExtract | Out-Null
  & $tar -xzf $linTgz -C $linExtract
  if ($LASTEXITCODE -ne 0) { throw 'failed to extract herdr-core-linux-x86_64.tar.gz' }
  if (-not (Test-Path (Join-Path $linExtract 'herdr-core'))) {
    throw 'linux-x86_64 archive missing herdr-core binary'
  }
  $linDst = Join-Path $stage 'linux-x86_64'
  New-Item -ItemType Directory -Force -Path $linDst | Out-Null
  Copy-Item -Force (Join-Path $linExtract 'herdr-core') (Join-Path $linDst 'herdr-core')
  foreach ($extra in @('THIRD-PARTY-NOTICES', 'LICENSE', 'LICENSE.txt')) {
    $ep = Join-Path $linExtract $extra
    if (Test-Path $ep) { Copy-Item -Force $ep (Join-Path $linDst $extra) }
  }

  [System.IO.File]::WriteAllText((Join-Path $stage 'VERSION'), "$Version`n", [System.Text.UTF8Encoding]::new($false))

  if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $OutDir) | Out-Null
  Move-Item -Force $stage $OutDir

  Write-Host "[herdr-core] staged v$Version at $OutDir"
  Get-ChildItem -Recurse -File $OutDir | Sort-Object FullName | ForEach-Object {
    $rel = $_.FullName.Substring($OutDir.Length).TrimStart('\', '/')
    Write-Host ("  {0}  {1:N2} MB" -f $rel, ($_.Length / 1MB))
  }
} finally {
  if (Test-Path $work) { Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue }
}
