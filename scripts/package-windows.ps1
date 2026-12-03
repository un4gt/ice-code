#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $ReleaseDir = (Join-Path $PSScriptRoot '../target/release'),
    [string] $OutputDir = (Join-Path $PSScriptRoot '../target/dist'),
    [string] $VCRuntimeDll
)

$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
$web = (Get-Item -LiteralPath (Join-Path $root 'apps/web/dist')).FullName
if (!(Test-Path -LiteralPath (Join-Path $web 'index.html') -PathType Leaf)) {
    throw "Missing built Web frontend in $web"
}
if (!$VCRuntimeDll) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $candidates = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\vcruntime140.dll'
    $VCRuntimeDll = $candidates | Get-Item | Sort-Object { $_.VersionInfo.FileVersionRaw } -Descending |
        Select-Object -First 1 -ExpandProperty FullName
    if (!$VCRuntimeDll) { throw 'Pass -VCRuntimeDll with the x64 MSVC redistributable DLL.' }
}

$files = [ordered]@{}
foreach ($name in 'ice-desktop.exe', 'ice_grammars.dll', 'ice.exe', 'ice-server.exe') {
    $files[$name] = (Get-Item -LiteralPath (Join-Path $ReleaseDir $name)).FullName
}
$files['VCRUNTIME140.dll'] = (Get-Item -LiteralPath $VCRuntimeDll).FullName
$files['LICENSE.t3code'] = (Get-Item -LiteralPath (Join-Path $root 'LICENSE.t3code')).FullName
foreach ($file in Get-ChildItem -LiteralPath $web -File -Recurse -Force) {
    $relative = [IO.Path]::GetRelativePath($web, $file.FullName).Replace('\', '/')
    if ($relative -match '(^|/)(node_modules|@anthropic-ai|claude|claude-agent-sdk|node\.exe|claude\.exe|sidecar\.mjs)(/|$)') {
        throw "Unexpected runtime dependency in the Web build: $relative"
    }
    $files["apps/web/dist/$relative"] = $file.FullName
}

$directory = [IO.Directory]::CreateDirectory($OutputDir).FullName
$package = 'ice-code-{0:yyyy-MM-dd}-windows-x64' -f (Get-Date)
$output = Join-Path $directory "$package.zip"
$temp = Join-Path $directory ([guid]::NewGuid().ToString('N') + '.tmp')
try {
    $archive = [IO.Compression.ZipFile]::Open($temp, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($entry in $files.GetEnumerator()) {
            $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, $entry.Value, "$package/$($entry.Key)", [IO.Compression.CompressionLevel]::Optimal
            )
        }
    } finally {
        $archive.Dispose()
    }
    [IO.File]::Move($temp, $output, $true)
    Get-Item -LiteralPath $output
} finally {
    [IO.File]::Delete($temp)
}
