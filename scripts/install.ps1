# Installs dl on Windows into %LOCALAPPDATA%\Programs\dl and adds it to the user PATH.
# Prefers a prebuilt binary from the GitHub release (needs `gh` logged in, the
# repo is private); falls back to building from this checkout with cargo.
param([switch]$FromSource)
$ErrorActionPreference = 'Stop'
$repo = 'anarchangeldev/cc-progress-widget'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\dl'
$here = Split-Path -Parent $PSScriptRoot
$asset = 'dl-windows-x86_64.exe'
New-Item -ItemType Directory -Force $dest | Out-Null
$ok = $false

if (-not $FromSource -and (Get-Command gh -ErrorAction SilentlyContinue)) {
  $tmp = Join-Path $env:TEMP ("dl-install-" + [guid]::NewGuid())
  New-Item -ItemType Directory -Force $tmp | Out-Null
  $tags = gh release list --repo $repo --limit 5 --json tagName -q '.[].tagName' 2>$null
  foreach ($tag in $tags) {
    gh release download $tag --repo $repo --pattern $asset --dir $tmp --clobber 2>$null
    if (Test-Path (Join-Path $tmp $asset)) {
      Copy-Item (Join-Path $tmp $asset) (Join-Path $dest 'dl.exe') -Force
      Write-Host "installed release $tag -> $dest\dl.exe"
      $ok = $true
      break
    }
  }
  Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if (-not $ok) {
  if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'No release binary found and cargo is missing. Install Rust (https://rustup.rs) or gh, then rerun.'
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
