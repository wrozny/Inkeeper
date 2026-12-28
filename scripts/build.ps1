<#
Builds the release and packs it into dist\inkeeper-<version>-setup.exe.
Needs NSIS: winget install NSIS.NSIS
#>
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)

$nsis = @(
    (Get-Command makensis -ErrorAction SilentlyContinue).Source
    "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
    "$env:ProgramFiles\NSIS\makensis.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $nsis) {
    Write-Host 'NSIS is missing. Install it with: winget install NSIS.NSIS'
    exit 1
}

cargo build --release --locked -p inkeeper -p inkeeper-mcp
if ($LASTEXITCODE -ne 0) { exit 1 }

$version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
New-Item -ItemType Directory -Force dist | Out-Null
$setup = Join-Path (Get-Location) "dist\inkeeper-$version-setup.exe"
& $nsis /V2 /WX /INPUTCHARSET UTF8 "/DVERSION=$version" "/DFROM=$(Get-Location)\target\release" "/DOUT=$setup" scripts\installer.nsi
if ($LASTEXITCODE -ne 0) { exit 1 }
Write-Host "$setup ($([math]::Round((Get-Item $setup).Length / 1MB, 1)) MB)"
