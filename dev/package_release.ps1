param(
  [string]$Version = '',
  [int]$Build = 0,
  [string]$Notes = '',
  [string]$NotesFile = '',
  [string]$Key = '',
  [string]$OutDir = '',
  [string[]]$Previous = @(),
  [string]$SevenZip = 'C:\Program Files\7-Zip\7z.exe',
  [string]$HerdrCoreVersion = '0.1.23',
  [switch]$SkipToolsBuild
)

# Neo Yard Windows release packaging.
#   pwsh -NoProfile -File dev/package_release.ps1 -Version 0.1.0 -Build 100 -Key keys/update.secret
#
# Produces under release/v<Version>/:
#   Yard-Setup-<Ver>.exe                      self-extracting installer (yard-installer stub + NFPKG payload)
#   Yard-<Ver>-windows-x86_64.zip             NSH update archive (nsh package output, fed to `nsh update-manifest`)
#   neo-yard-windows-x86_64.zip               versionless manual-download zip
#   latest.json / latest.json.sig             NSH update manifest + Ed25519 signature (when -Key is given)
#   *.patch                                   optional zstd delta patches (when -Previous is given)
#
# Prerequisites:
#   - `agents/yard-agent-linux-x86_64` and `agents/yard-agent-windows-x86_64.exe` staged in the
#     repo root (CI downloads the agents job artifacts there; `nsh.json` `windows.assets` ships them).
#   - `herdr-core/` is fetched & SHA-256 verified by `dev/fetch_herdr_core.ps1` (pinned version).
#   - `helper/yard-uninstaller.exe` is staged by this script from the Zig tools build.
#   - `-Key` defaults to keys/update.secret (generated once with `nsh keygen keys/update`; its `.pub`
#     is committed in nsh.json `updater.publicKey`). Without -Key the manifest step is skipped.

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$utf8 = [System.Text.UTF8Encoding]::new($false)

function Write-Utf8([string]$path, [string]$text) {
  $parent = Split-Path -Parent $path
  if ($parent -and -not (Test-Path $parent)) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
  [System.IO.File]::WriteAllText($path, $text, $utf8)
}

if (-not $Version -or $Build -le 0) {
  $nshCfg = Get-Content (Join-Path $root 'nsh.json') -Raw | ConvertFrom-Json
  if (-not $Version) { $Version = [string]$nshCfg.version }
  if ($Build -le 0) { $Build = [int]$nshCfg.build }
}
if ($Version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$') { throw "invalid version: $Version" }
if ($Build -le 0) { throw "invalid build number: $Build" }

if ($NotesFile) {
  if (-not (Test-Path $NotesFile)) { throw "notes file not found: $NotesFile" }
  $Notes = Get-Content $NotesFile -Raw
}
if (-not $Notes) { $Notes = "Yard v$Version`n- 常规更新" }
$Notes = $Notes.TrimEnd()

if (-not $Key) {
  $candidate = Join-Path $root 'keys\update.secret'
  if (Test-Path $candidate) { $Key = $candidate }
} elseif (-not (Test-Path $Key)) {
  throw "signing key not found: $Key"
}
if ($Key) { $Key = (Resolve-Path $Key).Path }

if (-not $OutDir) { $OutDir = Join-Path $root 'release' }
if (-not [System.IO.Path]::IsPathRooted($OutDir)) { $OutDir = Join-Path $root $OutDir }
$verOut = Join-Path $OutDir ("v" + $Version)
New-Item -ItemType Directory -Force -Path $verOut | Out-Null

$agentsDir = Join-Path $root 'agents'
$helperDir = Join-Path $root 'helper'
foreach ($agent in @('yard-agent-linux-x86_64', 'yard-agent-windows-x86_64.exe')) {
  $p = Join-Path $agentsDir $agent
  if (-not (Test-Path $p)) {
    throw "missing staged agent: agents/$agent (CI downloads the agents artifacts there; locally copy the built yard-agent binaries, or build them with cargo build -p yard-agent --release)"
  }
}

# 0. Official unmodified herdr-core (hc) binaries for Windows local fallback + remote SSH deploy.
& (Join-Path $PSScriptRoot 'fetch_herdr_core.ps1') -Version $HerdrCoreVersion -OutDir (Join-Path $root 'herdr-core')
if ($LASTEXITCODE -ne 0) { throw 'fetch_herdr_core.ps1 failed' }

$work = Join-Path $env:TEMP ("neo-yard-release-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
try {
  # 1. Native Windows tools (installer stub, uninstaller helper, release tool).
  if ($SkipToolsBuild -and (Test-Path (Join-Path $root 'tools\zig-out\bin\yard-installer.exe'))) {
    $binDir = Join-Path $root 'tools\zig-out\bin'
  } else {
    Write-Host '[release] building native Windows tools (zig)...'
    $zigOut = Join-Path $work 'zigout'
    Push-Location (Join-Path $root 'tools')
    try {
      & zig build -Dtarget=x86_64-windows -Dcpu=baseline -Doptimize=ReleaseFast -Dstrip=true --prefix $zigOut
      if ($LASTEXITCODE -ne 0) { throw 'zig build (tools) failed' }
    } finally { Pop-Location }
    $binDir = Join-Path $zigOut 'bin'
  }
  $tool = Join-Path $binDir 'yard-release-tool.exe'
  $stub = Join-Path $binDir 'yard-installer.exe'
  $uninstaller = Join-Path $binDir 'yard-uninstaller.exe'
  foreach ($p in @($tool, $stub, $uninstaller)) {
    if (-not (Test-Path $p)) { throw "missing built tool: $p" }
  }
  $objdump = (Get-Command llvm-objdump -ErrorAction SilentlyContinue).Source
  if (-not $objdump -and (Test-Path 'C:\Program Files\LLVM\bin\llvm-objdump.exe')) {
    $objdump = 'C:\Program Files\LLVM\bin\llvm-objdump.exe'
  }
  if ($objdump) {
    foreach ($p in @($stub, $uninstaller)) {
      $zmm = (& $objdump -d $p 2>$null | Select-String -Pattern '%zmm' | Measure-Object).Count
      if ($zmm -gt 0) {
        throw "$(Split-Path -Leaf $p) contains $zmm AVX-512 (%zmm) instructions; rebuild with -Dtarget=x86_64-windows -Dcpu=baseline"
      }
      Write-Host "[release] CPU compatibility check OK: $(Split-Path -Leaf $p) (0 %zmm)"
    }
  }

  # 2. Stage the uninstaller helper where nsh.json `windows.assets` expects it.
  New-Item -ItemType Directory -Force -Path $helperDir | Out-Null
  Copy-Item -Force $uninstaller (Join-Path $helperDir 'yard-uninstaller.exe')

  # 3. NSH package: dir + zip + update archive + nsh-updater.json (windows.assets bundled).
  # Reuse the libghostty-vt static library the dev/test build already produced (build.rs
  # always builds it ReleaseFast), so the `runner` profile does not rebuild it from Zig
  # source in target/runner (which costs minutes and needs its own zig-cache).
  if (-not $env:GHOSTTY_VT_LIB_DIR) {
    $candidates = @()
    $candidates += Get-ChildItem (Join-Path $root 'target\debug\build\ghostty-vt-sys\*\out\zig-out\lib\ghostty-vt-static.lib') -ErrorAction SilentlyContinue
    $cached = Join-Path $root '.cache\ghostty-vt\ghostty-vt-static.lib'
    if (Test-Path $cached) { $candidates += Get-Item $cached }
    $ghosttyLib = $candidates | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($ghosttyLib) {
      $env:GHOSTTY_VT_FROM_SOURCE = '0'
      $env:GHOSTTY_VT_LIB_DIR = $ghosttyLib.DirectoryName
      Write-Host "[release] reusing prebuilt libghostty-vt: $($ghosttyLib.DirectoryName)"
    }
  }
  $nshOut = Join-Path $work 'nshpkg'
  Write-Host "[release] nsh package (windows) v$Version build $Build..."
  Push-Location $root
  try {
    & nsh package --target windows -o $nshOut --app-version $Version --build $Build
    if ($LASTEXITCODE -ne 0) { throw 'nsh package failed' }
  } finally { Pop-Location }

  $appDir = Join-Path $nshOut 'Yard'
  $appExe = Join-Path $appDir 'Yard.exe'
  if (-not (Test-Path $appExe)) { throw "missing packaged executable: $appExe" }
  foreach ($rel in @('nsh\app.json', 'nsh\assets\nsh-updater.json', 'nsh\assets\LICENSE',
                     'nsh\assets\helper\yard-uninstaller.exe',
                     'nsh\assets\agents\yard-agent-linux-x86_64',
                     'nsh\assets\agents\yard-agent-windows-x86_64.exe',
                     'nsh\assets\herdr-core\VERSION',
                     'nsh\assets\herdr-core\windows-x86_64\herdr-core.exe',
                     'nsh\assets\herdr-core\windows-x86_64\conpty\conpty.dll',
                     'nsh\assets\herdr-core\windows-x86_64\conpty\x64\OpenConsole.exe',
                     'nsh\assets\herdr-core\linux-x86_64\herdr-core')) {
    if (-not (Test-Path (Join-Path $appDir $rel))) { throw "packaged app is missing $rel (check nsh.json windows.assets and the staged agents/herdr-core/helper files)" }
  }

  $updateZipName = "Yard-$Version-windows-x86_64.zip"
  $updateZip = Join-Path $nshOut $updateZipName
  if (-not (Test-Path $updateZip)) { throw "missing NSH update archive: $updateZip" }
  Copy-Item -Force $updateZip (Join-Path $verOut $updateZipName)
  $manualZip = Join-Path $nshOut 'Yard.zip'
  if (-not (Test-Path $manualZip)) { throw "missing packaged zip: $manualZip" }
  Copy-Item -Force $manualZip (Join-Path $verOut 'neo-yard-windows-x86_64.zip')

  # 4. Self-extracting installer: NFPKG payload (the nsh package dir as-is) + stub + footer.
  $pkgPath = Join-Path $work 'pkg-full.nfpkg'
  & $tool pack $appDir $pkgPath --sevenzip $SevenZip
  if ($LASTEXITCODE -ne 0) { throw 'yard-release-tool pack failed' }
  $setupName = "Yard-Setup-$Version.exe"
  $setupPath = Join-Path $verOut $setupName
  & $tool make-installer $stub $pkgPath $setupPath
  if ($LASTEXITCODE -ne 0) { throw 'yard-release-tool make-installer failed' }

  # 5. Signed NSH update manifest (latest.json + latest.json.sig) and optional deltas.
  if ($Key) {
    $notesPath = Join-Path $work 'notes.txt'
    Write-Utf8 $notesPath $Notes
    $baseUrl = "https://github.com/skyland-zero/neo-yard/releases/download/v$Version"
    $manifestArgs = @(
      'update-manifest', (Join-Path $verOut $updateZipName),
      '--key', $Key,
      '--notes', $notesPath,
      '--base-url', $baseUrl,
      '-o', $verOut
    )
    foreach ($prev in $Previous) {
      if (-not $prev) { continue }
      if (-not [System.IO.Path]::IsPathRooted($prev)) { $prev = Join-Path $root $prev }
      if (-not (Test-Path $prev)) { throw "previous archive not found: $prev" }
      $manifestArgs += @('--previous', $prev)
    }
    Push-Location $root
    try {
      & nsh @manifestArgs
      if ($LASTEXITCODE -ne 0) { throw 'nsh update-manifest failed' }
    } finally { Pop-Location }
  } else {
    Write-Host '[release] no signing key (-Key): skipped nsh update-manifest (latest.json / .sig)'
  }

  Write-Host ''
  Write-Host "[release] done: $verOut"
  Get-ChildItem $verOut -File | Sort-Object Name | ForEach-Object {
    Write-Host ("  {0}  {1:N1} MB" -f $_.Name, ($_.Length / 1MB))
  }
} finally {
  if (Test-Path $work) { Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue }
}
