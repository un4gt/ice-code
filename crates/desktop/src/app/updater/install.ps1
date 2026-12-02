$ErrorActionPreference = 'Stop'
$target = $env:ICE_DESKTOP_UPDATE_TARGET
$staged = $env:ICE_DESKTOP_UPDATE_STAGE
$backup = $staged + '.old'
$info = New-Object System.Diagnostics.ProcessStartInfo
$info.FileName = $target
$info.Arguments = $env:ICE_DESKTOP_UPDATE_ARGS
$info.WorkingDirectory = [Environment]::CurrentDirectory
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
foreach ($name in 'ICE_DESKTOP_UPDATE_TARGET','ICE_DESKTOP_UPDATE_STAGE','ICE_DESKTOP_UPDATE_ARGS') {
    $info.EnvironmentVariables.Remove($name)
}
[Console]::Out.WriteLine('READY')
[Console]::Out.Flush()
if ([Console]::In.ReadLine() -ne 'install') { exit 1 }
$null = [Console]::In.ReadToEnd()
$replaced = $false
try {
    # The pipe may close just before Windows releases the process image.
    for ($attempt = 0; ; $attempt++) {
        try {
            [IO.File]::Replace($staged, $target, $backup)
            $replaced = $true
            break
        } catch [IO.IOException] {
            if ($attempt -ge 30 -or [IO.File]::Exists($backup)) { throw }
            Start-Sleep -Milliseconds 150
        }
    }
    $app = [Diagnostics.Process]::Start($info)
    try {
        if ($app.WaitForExit(1000) -and $app.ExitCode -ne 0) { throw 'Updated desktop exited at startup' }
    } finally { $app.Dispose() }
} catch {
    if ([IO.File]::Exists($backup)) {
        if ([IO.File]::Exists($target)) {
            if ($replaced) { [IO.File]::Replace($backup, $target, $staged) }
        } else {
            [IO.File]::Move($backup, $target)
        }
    }
    $info.EnvironmentVariables['ICE_DESKTOP_UPDATE_RECOVERY'] = 'restored'
    $app = [Diagnostics.Process]::Start($info)
    $app.Dispose()
}
foreach ($file in $backup,$staged) {
    try { [IO.File]::Delete($file) } catch [IO.IOException] {}
}
