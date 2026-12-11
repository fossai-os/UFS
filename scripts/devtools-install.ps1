<#
.SYNOPSIS
  Installs portable developer tools for UFS into one folder (default F:\DevTools).
  Nothing is installed system-wide and PATH is not modified: use env.ps1 / env.cmd.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\devtools-install.ps1
  powershell -ExecutionPolicy Bypass -File scripts\devtools-install.ps1 -Root D:\Tools -Only go,node
#>
param(
    [string]$Root = $(if ($env:UFS_DEVTOOLS) { $env:UFS_DEVTOOLS } else { 'F:\DevTools' }),
    [string[]]$Only = @('go', 'jdk', 'gradle', 'node', 'dart', 'python'),
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

New-Item -ItemType Directory -Force -Path $Root, "$Root\cache", "$Root\_downloads" | Out-Null
$versionsFile = Join-Path $Root 'versions.txt'
$versions = @{}
if (Test-Path $versionsFile) {
    foreach ($line in Get-Content $versionsFile) {
        $p = $line -split "`t"
        if ($p.Count -ge 2) { $versions[$p[0]] = $line }
    }
}

function Write-Step($msg) { Write-Host "==> $msg" -ForegroundColor Cyan }

# Downloads a small text file; some servers send text as application/octet-stream (bytes).
function Get-Text([string]$Url) {
    $c = (Invoke-WebRequest -Uri $Url -UseBasicParsing).Content
    if ($c -is [byte[]]) { $c = [Text.Encoding]::ASCII.GetString($c) }
    return [string]$c
}

function Get-Verified([string]$Url, [string]$Sha256) {
    $name = [IO.Path]::GetFileName(([Uri]$Url).AbsolutePath)
    $dest = Join-Path "$Root\_downloads" $name
    if (-not (Test-Path $dest) -or ((Get-FileHash $dest -Algorithm SHA256).Hash -ne $Sha256.ToUpper())) {
        Write-Host "    download $Url"
        Invoke-WebRequest -Uri $Url -OutFile $dest -UseBasicParsing
    }
    $actual = (Get-FileHash $dest -Algorithm SHA256).Hash
    if ($actual -ne $Sha256.ToUpper()) {
        Remove-Item $dest -Force
        throw "SHA-256 mismatch for $name (expected $Sha256, got $actual)"
    }
    Write-Host "    sha256 ok"
    return $dest
}

# Extracts a zip whose content is a single top-level folder into $Target.
function Expand-Single([string]$Zip, [string]$Target) {
    $tmp = Join-Path $Root "_extract_$([Guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        # .NET ZipFile is used instead of tar.exe: bsdtar chokes on directory entries of some
        # archives (Go) and cannot restore timestamps on exFAT.
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($Zip, $tmp)
        $items = @(Get-ChildItem $tmp)
        $src = if ($items.Count -eq 1 -and $items[0].PSIsContainer) { $items[0].FullName } else { $tmp }
        if (Test-Path $Target) { Remove-Item $Target -Recurse -Force }
        Move-Item $src $Target
    } finally {
        if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
    }
}

function Save-Version([string]$Tool, [string]$Version, [string]$Url, [string]$Sha) {
    $versions[$Tool] = "$Tool`t$Version`t$Url`t$Sha"
    ($versions.Keys | Sort-Object | ForEach-Object { $versions[$_] }) | Set-Content -Path $versionsFile -Encoding ASCII
}

function Need([string]$Tool, [string]$Dir) {
    if ($Only -notcontains $Tool) { return $false }
    if ((Test-Path $Dir) -and -not $Force) { Write-Host "    $Tool already present in $Dir (use -Force to reinstall)"; return $false }
    return $true
}

# ---------------- Go ----------------
Write-Step 'Go'
if (Need 'go' "$Root\go") {
    $rel = (Invoke-RestMethod 'https://go.dev/dl/?mode=json')[0]
    $f = $rel.files | Where-Object { $_.os -eq 'windows' -and $_.arch -eq 'amd64' -and $_.kind -eq 'archive' } | Select-Object -First 1
    $url = "https://go.dev/dl/$($f.filename)"
    Expand-Single (Get-Verified $url $f.sha256) "$Root\go"
    Save-Version 'go' $rel.version $url $f.sha256
}

# ---------------- JDK 21 (Eclipse Temurin) ----------------
Write-Step 'JDK 21 (Temurin)'
if (Need 'jdk' "$Root\jdk21") {
    $a = (Invoke-RestMethod 'https://api.adoptium.net/v3/assets/latest/21/hotspot?architecture=x64&image_type=jdk&os=windows&vendor=eclipse')[0]
    $pkg = $a.binary.package
    Expand-Single (Get-Verified $pkg.link $pkg.checksum) "$Root\jdk21"
    Save-Version 'jdk' $a.release_name $pkg.link $pkg.checksum
}

# ---------------- Gradle ----------------
Write-Step 'Gradle'
if (Need 'gradle' "$Root\gradle") {
    $g = Invoke-RestMethod 'https://services.gradle.org/versions/current'
    $sha = (Get-Text $g.checksumUrl).Trim()
    Expand-Single (Get-Verified $g.downloadUrl $sha) "$Root\gradle"
    Save-Version 'gradle' $g.version $g.downloadUrl $sha
}

# ---------------- Node.js LTS ----------------
Write-Step 'Node.js LTS'
if (Need 'node' "$Root\node") {
    $n = (Invoke-RestMethod 'https://nodejs.org/dist/index.json') |
        Where-Object { $_.lts -ne $false -and ($_.files -contains 'win-x64-zip') } | Select-Object -First 1
    $file = "node-$($n.version)-win-x64.zip"
    $url = "https://nodejs.org/dist/$($n.version)/$file"
    $sums = Get-Text "https://nodejs.org/dist/$($n.version)/SHASUMS256.txt"
    $sha = (($sums -split "`n") | Where-Object { $_ -match [Regex]::Escape($file) + '$' } | Select-Object -First 1).Split(' ')[0]
    Expand-Single (Get-Verified $url $sha) "$Root\node"
    Save-Version 'node' $n.version $url $sha
}

# ---------------- Dart SDK ----------------
Write-Step 'Dart SDK'
if (Need 'dart' "$Root\dart") {
    $base = 'https://storage.googleapis.com/dart-archive/channels/stable/release'
    $ver = (Invoke-RestMethod "$base/latest/VERSION").version
    $url = "$base/$ver/sdk/dartsdk-windows-x64-release.zip"
    $sha = ((Get-Text "$url.sha256sum").Trim() -split '\s+')[0]
    Expand-Single (Get-Verified $url $sha) "$Root\dart"
    Save-Version 'dart' $ver $url $sha
}

# ---------------- Python 3.13 via uv ----------------
Write-Step 'Python 3.13 (uv)'
if (Need 'python' "$Root\python") {
    $uv = (Get-Command uv -ErrorAction SilentlyContinue).Source
    if (-not $uv) { $uv = Join-Path $env:USERPROFILE '.local\bin\uv.exe' }
    if (-not (Test-Path $uv)) { throw 'uv not found: install uv or put uv.exe in PATH' }
    $env:UV_CACHE_DIR = "$Root\cache\uv"
    & $uv python install 3.13 --install-dir "$Root\python"
    # On exFAT uv cannot create its "minor version" directory link and exits with an error,
    # although the interpreter itself is installed. Only a missing python.exe is fatal.
    $py = Get-ChildItem "$Root\python" -Directory | Where-Object { $_.Name -like 'cpython-3.13*' -and (Test-Path (Join-Path $_.FullName 'python.exe')) } | Select-Object -First 1
    if (-not $py) { throw 'uv python install failed' }
    if ($LASTEXITCODE -ne 0) { Write-Host '    (uv could not create a version link - harmless on exFAT)' }
    $pyVer = & (Join-Path $py.FullName 'python.exe') -c "import sys;print(sys.version.split()[0])"
    Save-Version 'python' $pyVer 'uv python install 3.13' '-'
}

# ---------------- env scripts ----------------
Write-Step 'env.ps1 / env.cmd'
Copy-Item (Join-Path $PSScriptRoot 'devtools-env.ps1') (Join-Path $Root 'env.ps1') -Force
. (Join-Path $Root 'env.ps1') -Quiet
$cmd = @('@echo off', 'rem Generated by devtools-install.ps1 - sets UFS portable tools for this cmd session')
foreach ($k in 'UFS_DEVTOOLS', 'GOROOT', 'GOPATH', 'GOMODCACHE', 'GOCACHE', 'JAVA_HOME', 'GRADLE_HOME', 'GRADLE_USER_HOME',
    'npm_config_cache', 'npm_config_prefix', 'PUB_CACHE', 'UV_CACHE_DIR', 'UV_PYTHON_INSTALL_DIR', 'PIP_CACHE_DIR') {
    $v = [Environment]::GetEnvironmentVariable($k, 'Process')
    if ($v) { $cmd += "set `"$k=$v`"" }
}
$cmd += "set `"PATH=$($env:UFS_DEVTOOLS_PATH);%PATH%`""
$cmd | Set-Content -Path (Join-Path $Root 'env.cmd') -Encoding ASCII

Write-Step 'Check'
& (Join-Path $PSScriptRoot 'devtools-check.ps1') -Root $Root
