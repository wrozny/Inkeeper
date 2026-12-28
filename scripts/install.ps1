<#
Builds Inkeeper and installs it for the current user. Run again to update, also while it is open.
Servers and settings are in %USERPROFILE%\.inkeeper and stay as they are.
#>
param(
    [string]$Target = "$env:LOCALAPPDATA\Programs\Inkeeper",
    [switch]$NoShortcut
)
$ErrorActionPreference = 'Stop'
# Relative to where the script was called from, not to the project.
$Target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Target)
Set-Location (Split-Path $PSScriptRoot)

cargo build --release --locked -p inkeeper -p inkeeper-mcp
if ($LASTEXITCODE -ne 0) { exit 1 }

New-Item -ItemType Directory -Force $Target | Out-Null
# Left behind by earlier updates. Those still in use stay until the next one.
foreach ($name in 'inkeeper.exe', 'inkeeper-mcp.exe') {
    Get-ChildItem $Target -Filter "$name.*.old" | Remove-Item -Force -ErrorAction SilentlyContinue
}
foreach ($name in 'inkeeper.exe', 'inkeeper-mcp.exe') {
    $installed = Join-Path $Target $name
    # The new one is there completely before the old one goes.
    Copy-Item "target\release\$name" "$installed.new" -Force
    # Windows does not overwrite a running program but lets it be renamed.
    $aside = "$installed.$(Get-Date -Format yyyyMMddHHmmss).old"
    if (Test-Path $installed) { Move-Item $installed $aside }
    Move-Item "$installed.new" $installed
    if (Test-Path $aside) { Remove-Item $aside -Force -ErrorAction SilentlyContinue }
}
if (-not $NoShortcut) {
    $menu = [Environment]::GetFolderPath('Programs')
    $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut("$menu\Inkeeper.lnk")
    $shortcut.TargetPath = Join-Path $Target 'inkeeper.exe'
    $shortcut.WorkingDirectory = $Target
    $shortcut.Save()
}
Write-Host "Installed in $Target. Restart Inkeeper and your agents to use this version."
