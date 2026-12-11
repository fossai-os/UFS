# Prints versions of all UFS developer tools (portable ones from env.ps1 plus Rust/.NET).
param([string]$Root = $(if ($env:UFS_DEVTOOLS) { $env:UFS_DEVTOOLS } else { 'F:\DevTools' }))
$env:UFS_DEVTOOLS = $Root
. (Join-Path $PSScriptRoot 'devtools-env.ps1') -Quiet

$checks = [ordered]@{
    'rustc'  = { rustc --version }
    'cargo'  = { cargo --version }
    'dotnet' = { dotnet --version }
    'go'     = { go version }
    'java'   = { cmd /c "java -version 2>&1" | Select-Object -First 1 }
    'gradle' = { (gradle --version --quiet 2>$null | Select-String 'Gradle ').Line }
    'node'   = { node --version }
    'npm'    = { cmd /c "npm --version" }
    'dart'   = { dart --version 2>&1 }
    'python' = { python --version }
}
$failed = 0
foreach ($k in $checks.Keys) {
    try {
        $out = (& $checks[$k]) | Out-String
        if ([string]::IsNullOrWhiteSpace($out)) { throw 'no output' }
        Write-Host ("{0,-7} OK   {1}" -f $k, $out.Trim())
    } catch {
        $failed++
        Write-Host ("{0,-7} FAIL {1}" -f $k, $_.Exception.Message) -ForegroundColor Red
    }
}
if ($failed) { exit 1 }
