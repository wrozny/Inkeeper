<#
Everything that has to pass before a change is done. -Part runs one part: Lint, Core or Window.
#>
param([ValidateSet('All', 'Lint', 'Core', 'Window')][string]$Part = 'All')

Set-Location (Split-Path $PSScriptRoot)

function Invoke-Step([string]$Name, [scriptblock]$Command) {
    Write-Host "== $Name"
    $global:LASTEXITCODE = 0
    & $Command
    if ($LASTEXITCODE -ne 0) { Write-Host "FAILED: $Name"; exit 1 }
}

function Test-Text([string]$Rule, [string]$Pattern, $Files) {
    $hits = $Files | Select-String -Pattern $Pattern -CaseSensitive -Encoding utf8
    if ($hits) { $hits | ForEach-Object { Write-Host $_ }; Write-Host "FAILED: $Rule"; exit 1 }
}

if ($Part -in 'All', 'Lint') {
    $ui = Get-ChildItem crates\inkeeper\ui\*.slint
    Test-Text 'colours belong in theme.slint' '#[0-9a-fA-F]{3,8}\b' ($ui | Where-Object Name -ne 'theme.slint')
    Test-Text 'use the controls from controls.slint' `
        'import .*\b(Button|CheckBox|ComboBox|LineEdit|TextEdit|SpinBox|Switch|TabWidget|Palette)\b.*std-widgets' `
        ($ui | Where-Object Name -ne 'theme.slint')
    Test-Text 'texts go through @tr' '\b(text|label|title|placeholder|explanation): "[^"]*[a-z]{2}' `
        ($ui | Select-String -Pattern '"Inkeeper"' -NotMatch -Encoding utf8 | ForEach-Object { $_.Line })
    $texts = $ui | Select-String -Pattern '@tr\("((?:[^"\\]|\\.)+)"' -AllMatches -Encoding utf8 |
        ForEach-Object { $_.Matches } | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
    foreach ($file in Get-ChildItem crates\inkeeper\lang\*\LC_MESSAGES\inkeeper.po) {
        $entries = Get-Content $file -Encoding utf8 | Where-Object { $_ -clike 'msgid *' } |
            ForEach-Object { $_.Substring(7, $_.Length - 8) }
        $missing = $texts | Where-Object { $entries -cnotcontains $_ }
        if ($missing) { Write-Host "FAILED: no translation in $file"; $missing | Write-Host; exit 1 }
        $unused = $entries | Where-Object { $_ -and $texts -cnotcontains $_ }
        if ($unused) { Write-Host "FAILED: unused translation in $file"; $unused | Write-Host; exit 1 }
    }
    Invoke-Step 'format' { cargo fmt --all --check }
    Invoke-Step 'clippy' { cargo clippy --all-targets --locked -- -D warnings }
}
if ($Part -in 'All', 'Core') {
    Invoke-Step 'build test server' { cargo build --locked -p test-server }
    Invoke-Step 'core tests' { cargo test --locked -p inkeeper-core }
}
if ($Part -in 'All', 'Window') {
    # The test server of Slint is compiled in only here, never into a release.
    $env:SLINT_EMIT_DEBUG_INFO = '1'
    Invoke-Step 'build test window' { cargo build --locked -p inkeeper -p inkeeper-mcp -p test-server --features inkeeper/test-driver }
    Invoke-Step 'window logic' { cargo test --locked -p inkeeper --features inkeeper/test-driver }
    Invoke-Step 'window scenarios' { python tests\e2e\run.py }
}
Write-Host 'All checks passed.'
