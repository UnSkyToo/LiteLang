# PowerShell 7, Win64. Use an explicit child environment even for local smoke checks.
function Get-Lite07Hash([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()
}

function Write-Lite07Json([string]$Path, $Value) {
    [IO.File]::WriteAllText($Path, (ConvertTo-Json -InputObject $Value -Depth 60) + "`n")
}

function Invoke-Lite07Process {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$Exe, [string[]]$Argv, [string]$Cwd,
          [Parameter(Mandatory)][string]$Log, [hashtable]$Vars = @{},
          [int]$Expected = 0, [string]$InputText = "", [int]$Timeout = 1800)
    $exePath = (Get-Item -LiteralPath $Exe).FullName
    $logPath = (New-Item -ItemType Directory -Path $Log -ErrorAction Stop).FullName
    $psi = [Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $exePath
    $psi.WorkingDirectory = (Get-Item -LiteralPath $Cwd).FullName
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.Environment.Clear()
    $psi.Environment["SystemRoot"] = $env:SystemRoot
    $psi.Environment["PATH"] = Join-Path $env:SystemRoot 'System32'
    $psi.Environment["TMP"] = $psi.Environment["TEMP"] = (New-Item -ItemType Directory -Path "$logPath/tmp").FullName
    foreach ($key in $Vars.Keys) { $psi.Environment[$key] = $Vars[$key] }
    foreach ($arg in $Argv) { $psi.ArgumentList.Add($arg) }
    $psi.RedirectStandardInput = $psi.RedirectStandardOutput = $psi.RedirectStandardError = $true
    $environment = [ordered]@{}
    foreach ($key in $psi.Environment.Keys) { $environment[$key] = $psi.Environment[$key] }
    $record = [ordered]@{
        program = $exePath; sha256 = Get-Lite07Hash $exePath; argv = $Argv
        cwd = $psi.WorkingDirectory; start = [DateTimeOffset]::UtcNow.ToString("o")
        env = $environment; expected = $Expected; exit = $null
    }
    Write-Lite07Json "$logPath/command.json" $record
    [IO.File]::WriteAllText("$logPath/stdin", $InputText)
    $out = [IO.File]::Create("$logPath/stdout")
    $err = [IO.File]::Create("$logPath/stderr")
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $child = [Diagnostics.Process]::new()
    $child.StartInfo = $psi
    try {
        if (!$child.Start()) { throw "Did not start $exePath" }
        $takeOut = $child.StandardOutput.BaseStream.CopyToAsync($out)
        $takeErr = $child.StandardError.BaseStream.CopyToAsync($err)
        if ($InputText.Length) { $child.StandardInput.BaseStream.Write([Text.Encoding]::UTF8.GetBytes($InputText)) }
        $child.StandardInput.Close()
        if (!$child.WaitForExit($Timeout * 1000)) {
            $child.Kill($true)
            $child.WaitForExit()
            throw "Timed out in $logPath"
        }
        [Threading.Tasks.Task]::WaitAll(@($takeOut, $takeErr))
        $record.exit = $child.ExitCode
    } finally {
        $record.elapsed_ms = $timer.ElapsedMilliseconds
        $child.Dispose()
        $out.Dispose()
        $err.Dispose()
        Write-Lite07Json "$logPath/command.json" $record
    }
    if ($record.exit -ne $Expected) {
        throw "Exit $($record.exit), expected $Expected in $logPath. $([IO.File]::ReadAllText("$logPath/stderr"))"
    }
    [IO.File]::ReadAllText("$logPath/stdout", [Text.UTF8Encoding]::new($false, $true))
}
