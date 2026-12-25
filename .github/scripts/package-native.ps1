# Builds the native app as the real LaunchPilot (feature real-app) and packs it
# with Tauri's own NSIS bundler: same template, hooks, product name, folder and
# uninstall entry as the 0.9.x installers. Starts and installs nothing.
#
# `tauri bundle` packs target\release\launchpilot.exe without building it, so the
# native exe is put there under the web app's file name, for the time of the call.
#
# Needs: npm ci; TAURI_SIGNING_PRIVATE_KEY (and _PASSWORD). Prints the folder with
# the installer, its .sig and latest.json. -Config: more JSON for the bundler, for
# example the public half of a throwaway key.
param([string[]]$Config = @())
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot\..\.."
function Assert-Ok($what) { if ($LASTEXITCODE -ne 0) { throw "$what failed ($LASTEXITCODE)" } }
if (-not $env:TAURI_SIGNING_PRIVATE_KEY) { throw 'TAURI_SIGNING_PRIVATE_KEY is not set' }

# Build scripts and proc macros of dependencies must not see the signing key.
$key, $password = $env:TAURI_SIGNING_PRIVATE_KEY, $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
$env:TAURI_SIGNING_PRIVATE_KEY = $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $null
try {
  cargo build --release --locked --manifest-path src-tauri/Cargo.toml -p launchpilot-native --features real-app
  Assert-Ok 'cargo build'
} finally {
  $env:TAURI_SIGNING_PRIVATE_KEY, $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $key, $password
}
$target = (cargo metadata --format-version 1 --no-deps --manifest-path src-tauri/Cargo.toml | ConvertFrom-Json).target_directory
$release = Join-Path $target 'release'

$version = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
$native = Join-Path $release 'launchpilot-native.exe'
$info = (Get-Item $native).VersionInfo
if ($info.ProductName -ne 'LaunchPilot') { throw "$native is a preview build ($($info.ProductName))" }
if ($info.ProductVersion -ne $version) { throw "$native is $($info.ProductVersion), tauri.conf.json says $version" }

if ([Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($native)) -match 'VCRUNTIME\d+\.dll') {
  throw "$native needs the Visual C++ runtime, which the installer does not bring"
}

# Deleted first, never overwritten: cargo hard-links this file to its own copy
# in deps\, and writing through the link would put the native exe into that.
$packed = Join-Path $release 'launchpilot.exe'
$out = Join-Path $release 'bundle\nsis'
if (Test-Path $packed) { Remove-Item $packed }
if (Test-Path $out) { Remove-Item $out -Recurse }
Copy-Item $native $packed
try {
  $more = $Config | ForEach-Object { '--config', $_ }
  # No patching: that marker is for tauri-plugin-updater, which is not in this exe.
  npx --no-install tauri bundle --ci --bundles nsis --no-binary-patching --config .github/tauri-native.json @more
  Assert-Ok 'tauri bundle'
} finally {
  Remove-Item $packed # the next web build puts its own exe back
}

$setup = Join-Path $out "LaunchPilot_${version}_x64-setup.exe"
$signature = Get-Content "$setup.sig" -Raw
$signed = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($signature))
if ($signed -notmatch "\tversion:$([regex]::Escape($version))\r?\n") { throw "the signature does not name version $version" }
[ordered]@{
  version   = $version
  notes     = ''
  pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
  platforms = @{ 'windows-x86_64' = [ordered]@{
      signature = $signature
      url       = "https://github.com/vxkShelby/Launch-Pilot/releases/download/v$version/$(Split-Path $setup -Leaf)"
    } }
} | ConvertTo-Json -Depth 4 | Set-Content (Join-Path $out 'latest.json')
$out
