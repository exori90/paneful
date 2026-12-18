# Build a release and its installer: target\dist\paneful-setup-<version>.exe
# The version is the one in Cargo.toml. Needs Inno Setup 6
# (winget install JRSoftware.InnoSetup).
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 is missing: winget install JRSoftware.InnoSetup' }

cargo build --release --locked --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }

& $iscc /Qp "/DVersion=$version" "/DBin=$root\target\release" "$root\installer\paneful.iss"
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed.' }
Get-Item "$root\target\dist\paneful-setup-$version.exe" | Select-Object FullName, Length
