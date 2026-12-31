#requires -Version 7.0
# Confine both writers to a fresh fixture. A failed restore must never
# replace an intervening edit, even though it belongs to the same plan.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Lite,[Parameter(Mandatory)][string]$Run)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($Run -notmatch '^[a-zA-Z0-9_-]+$') { throw 'Invalid run id' }
$exe = (Get-Item -LiteralPath $Lite).FullName
$root = (New-Item -ItemType Directory -Path "$PSScriptRoot/../../../target/v08/AG/recovery/$Run").FullName
$fixture = (Resolve-Path "$PSScriptRoot/../../../tests/v08/agent").Path
Copy-Item -LiteralPath $fixture -Destination "$root/project" -Recurse
$one = "$root/project/src/first/main.lite"
$two = "$root/project/src/sample/step.lite"
$three = "$root/project/src/second/main.lite"
$original = [IO.File]::ReadAllText($one)
$expected = $original.Replace('sample.Next(', 'sample.Advance(') + "// concurrent editor" + [char]10
# Slow the second replacement without modifying the language example.
[IO.File]::AppendAllText($two,'//' + ('x' * 1048576) + [char]10)
$before = (Get-FileHash -LiteralPath $two).Hash
$unwritten = (Get-FileHash -LiteralPath $three).Hash
$preview = @('rename','--project',"$root/project/lite.toml",'--all-targets','--symbol','sample.Next','--to','Advance','--json-version','2')
& $exe @preview > "$root/preview.json"
if ($LASTEXITCODE) { throw 'preview failed' }
$plan = Get-Content -LiteralPath "$root/preview.json" -Raw | ConvertFrom-Json -Depth 80
$argv = $preview + @('--apply','--allow-public','--plan-id',$plan.result.plan_id)
$start = [Diagnostics.ProcessStartInfo]::new($exe)
$start.UseShellExecute = $false
$start.CreateNoWindow = $true
$start.RedirectStandardOutput = $true
$start.RedirectStandardError = $true
foreach ($arg in $argv) { $start.ArgumentList.Add($arg) }
$data = [ordered]@{exe=(Get-FileHash -LiteralPath $exe).Hash; args=$argv; edited=$false; status='incomplete'}
$guard = [IO.File]::Open($two,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::ReadWrite)
try {
    $proc = [Diagnostics.Process]::Start($start)
    $out = $proc.StandardOutput.ReadToEndAsync()
    $err = $proc.StandardError.ReadToEndAsync()
    while (!$proc.HasExited) {
        try {
            if ([IO.File]::ReadAllText($one).Contains('sample.Advance(')) {
                [IO.File]::WriteAllText($one,$expected)
                $data.edited = $true
                break
            }
        } catch [IO.IOException] { continue }
        [Threading.Thread]::Sleep(1)
    }
    $proc.WaitForExit()
    $data.exit = $proc.ExitCode
    [IO.File]::WriteAllText("$root/output.json",$out.Result)
    [IO.File]::WriteAllText("$root/stderr.txt",$err.Result)
    if (!$data.edited) { throw 'concurrent edit did not occur' }
    $reply = $out.Result | ConvertFrom-Json -Depth 80
    if ($proc.ExitCode -ne 2 -or $reply.ok -or !$reply.diagnostics[0].message.Contains(' recovery=')) { throw 'unconfirmed recovery' }
    if ([IO.File]::ReadAllText($one) -cne $expected -or (Get-FileHash -LiteralPath $two).Hash -ne $before -or
        (Get-FileHash -LiteralPath $three).Hash -ne $unwritten) { throw 'unexpected overwrite' }
    $dirs = @(Get-ChildItem -LiteralPath "$root/project" -Directory -Filter 'lite-recovery-*')
    if ($dirs.Count -ne 1) { throw 'missing recovery folder' }
    $recovery = $dirs[0].FullName
    $manifest = Get-Content -LiteralPath "$recovery/recovery.json" -Raw | ConvertFrom-Json -Depth 80
    if ($manifest.files.Count -ne 3 -or [IO.File]::ReadAllText("$recovery/0.bak") -cne $original) { throw 'missing backup' }
    for ($i=0;$i -lt 3;$i++) {
        if ((Get-FileHash -LiteralPath "$recovery/$i.bak").Hash -ne $manifest.files[$i].original) { throw "invalid backup $i" }
    }
    $data.status = 'passed'
} catch {
    $data.firstDifference = $_.Exception.Message
    throw
} finally {
    $guard.Dispose()
    [IO.File]::WriteAllText("$root/record.json",($data | ConvertTo-Json -Depth 10))
}
"verified external edit and three recovery files in $root"
