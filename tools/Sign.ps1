# Sign Windows files in place with Gustav's code-signing certificate, and check
# each signature. The key stays at Certum; Windows reaches it through SimplySign
# Desktop, which has to be connected. The thumbprint is public: it is in every
# signature. A renewed certificate has another one. Same as Hidra's.
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Files,
    [string]$Thumbprint = 'FDD461901BECD53EA37A7CEC291D7BA74BA581E5'
)
$ErrorActionPreference = 'Stop'
$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1 -ExpandProperty FullName
if (-not $signtool) { throw 'signtool.exe is missing: install the Windows SDK.' }
foreach ($file in $Files) {
    # The cloud key and the timestamp server fail now and then.
    for ($attempt = 1; ; $attempt++) {
        $log = & $signtool sign /sha1 $Thumbprint /fd sha256 /tr http://time.certum.pl /td sha256 /d 'Paneful' $file 2>&1
        if ($LASTEXITCODE -eq 0) { break }
        if ($attempt -ge 3) { throw "Signing $file failed. Is SimplySign Desktop connected?`n$($log -join "`n")" }
        Start-Sleep -Seconds (3 * $attempt)
    }
    & $signtool verify /pa /q $file
    if ($LASTEXITCODE -ne 0) { throw "The signature on $file does not verify." }
    Write-Host "Signed $file"
}
