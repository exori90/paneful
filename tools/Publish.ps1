# Build, sign and package a release: target\dist\paneful-setup-<version>.exe
# The version is the one in Cargo.toml. Needs the Windows SDK, Inno Setup 6
# (winget install JRSoftware.InnoSetup) and a connected SimplySign Desktop.
# There is no unsigned installer: the exe asks for uiAccess (to move windows of
# programs that run as administrator), and Windows refuses to start it unsigned.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 is missing: winget install JRSoftware.InnoSetup' }

# Its own folder, so a normal build never picks up the uiAccess manifest.
$target = "$root\target\publish"
$env:PANEFUL_UIACCESS = '1'
try {
    cargo build --release --locked --manifest-path "$root\Cargo.toml" --target-dir $target --workspace
    if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }
} finally {
    Remove-Item Env:PANEFUL_UIACCESS
}
$bin = "$target\release"
& "$PSScriptRoot\Sign.ps1" "$bin\paneful.exe" "$bin\paneful-tabs.exe"

# $q is a quote and $f the quoted file, in Inno Setup's own notation.
$shell = (Get-Process -Id $PID).Path
& $iscc /Qp "/DVersion=$version" "/DBin=$bin" "/Ssign=`$q$shell`$q -NoProfile -File `$q$PSScriptRoot\Sign.ps1`$q `$f" "$root\installer\paneful.iss"
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed.' }
Get-Item "$root\target\dist\paneful-setup-$version.exe" | Select-Object FullName, Length
