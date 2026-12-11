<#
.SYNOPSIS
  Puts UFS portable developer tools on PATH for the CURRENT PowerShell session only.
  Usage:  . F:\DevTools\env.ps1      (or  . scripts\devtools-env.ps1)
  Tools folder: $env:UFS_DEVTOOLS, default F:\DevTools.
#>
param([switch]$Quiet)

$root = if ($env:UFS_DEVTOOLS) { $env:UFS_DEVTOOLS } else { 'F:\DevTools' }
if (-not (Test-Path $root)) { Write-Warning "UFS dev tools folder not found: $root"; return }
$env:UFS_DEVTOOLS = $root
$paths = New-Object System.Collections.Generic.List[string]

if (Test-Path "$root\go\bin") {
    $env:GOROOT = "$root\go"
    $env:GOPATH = "$root\cache\gopath"
    $env:GOMODCACHE = "$root\cache\gopath\pkg\mod"
    $env:GOCACHE = "$root\cache\gobuild"
    $paths.Add("$root\go\bin"); $paths.Add("$root\cache\gopath\bin")
}
if (Test-Path "$root\jdk21\bin") {
    $env:JAVA_HOME = "$root\jdk21"
    $paths.Add("$root\jdk21\bin")
}
if (Test-Path "$root\gradle\bin") {
    $env:GRADLE_HOME = "$root\gradle"
    $env:GRADLE_USER_HOME = "$root\cache\gradle"
    $paths.Add("$root\gradle\bin")
}
if (Test-Path "$root\node\node.exe") {
    $env:npm_config_cache = "$root\cache\npm"
    $env:npm_config_prefix = "$root\node-global"
    $paths.Add("$root\node"); $paths.Add("$root\node-global")
}
if (Test-Path "$root\dart\bin") {
    $env:PUB_CACHE = "$root\cache\pub"
    $paths.Add("$root\dart\bin"); $paths.Add("$root\cache\pub\bin")
}
$py = Get-ChildItem "$root\python" -Directory -ErrorAction SilentlyContinue | Where-Object Name -like 'cpython-3.13*' | Select-Object -First 1
if ($py) {
    $env:UV_CACHE_DIR = "$root\cache\uv"
    $env:UV_PYTHON_INSTALL_DIR = "$root\python"
    $env:PIP_CACHE_DIR = "$root\cache\pip"
    $paths.Add($py.FullName); $paths.Add("$($py.FullName)\Scripts")
}
foreach ($d in 'svn\bin', 'svn', 'gitea', 'gogs') {
    if (Test-Path "$root\$d") { $paths.Add("$root\$d") }
}

$env:UFS_DEVTOOLS_PATH = ($paths -join ';')
$current = $env:PATH -split ';' | Where-Object { $_ -and ($paths -notcontains $_) }
$env:PATH = (@($paths) + @($current)) -join ';'
if (-not $Quiet) { Write-Host "UFS dev tools from $root are on PATH for this session." }
