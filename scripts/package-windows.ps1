#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $ReleaseDir = (Join-Path $PSScriptRoot '../target/release'),
    [string] $OutputDir = (Join-Path $PSScriptRoot '../target/dist'),
    [string] $VCRuntimeDll,
    [string] $WebDist = $env:ICE_WEB_DIST
)

$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
if (!$WebDist) { $WebDist = Join-Path $root 'apps/web/dist' }
$web = (Get-Item -LiteralPath $WebDist).FullName
python (Join-Path $PSScriptRoot 'ci/web_bundle.py') $web
if ($LASTEXITCODE) { throw "Invalid ICE Code Web bundle in $web" }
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
    $files["web-dist/$relative"] = $file.FullName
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
