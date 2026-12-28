# Installs dl on Windows into %LOCALAPPDATA%\Programs\dl and adds it to the user PATH.
# Downloads the prebuilt binary of the latest GitHub release; falls back to
# building from this checkout with cargo (-FromSource forces that).
param([switch]$FromSource)
$ErrorActionPreference = 'Stop'
$repo = 'anarchangeldev/cc-progress-widget'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\dl'
$here = Split-Path -Parent $PSScriptRoot
$asset = 'dl-windows-x86_64.exe'
New-Item -ItemType Directory -Force $dest | Out-Null
$ok = $false

if (-not $FromSource) {
  try {
    $url = "https://github.com/$repo/releases/latest/download/$asset"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile (Join-Path $dest 'dl.exe')
    Write-Host "installed latest release -> $dest\dl.exe"
    $ok = $true
  } catch {
    Write-Host "no release binary: $($_.Exception.Message)"
  }
}
if (-not $ok) {
  if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'No release binary could be downloaded and cargo is missing. Install Rust (https://rustup.rs), then rerun.'
  }
  Write-Host 'building from source with cargo...'
  Push-Location (Join-Path $here 'dl')
  try { cargo build --release } finally { Pop-Location }
  Copy-Item (Join-Path $here 'dl\target\release\dl.exe') (Join-Path $dest 'dl.exe') -Force
  Write-Host "built -> $dest\dl.exe"
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (-not (($userPath -split ';') -contains $dest)) {
  [Environment]::SetEnvironmentVariable('Path', ($userPath.TrimEnd(';') + ';' + $dest), 'User')
  Write-Host "added $dest to the user PATH (open a new terminal / restart Claude to pick it up)"
}
$env:Path = "$env:Path;$dest"
& (Join-Path $dest 'dl.exe') --version
Write-Host ''
Write-Host 'Claude panel: in Claude Code run'
Write-Host "  /plugin install progress-panel --marketplace $repo"
