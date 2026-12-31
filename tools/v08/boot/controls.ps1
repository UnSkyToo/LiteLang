#requires -Version 7.0
# M0/M1 external checks. Keep failed attempts and original inputs intact.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Recovery, [Parameter(Mandatory)][string]$Prepared, [Parameter(Mandatory)][string]$PreparedHash,
      [Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Get-Item -LiteralPath "$PSScriptRoot/../../..").FullName
. "$repo/tools/v07/g/process.ps1"
. "$repo/bootstrap/stage.ps1"
$out = (New-Item -ItemType Directory -Path $Destination).FullName
$c0 = (Get-Item -LiteralPath "$Recovery/C0").FullName
$preparedRoot = (Get-Item -LiteralPath $Prepared).FullName
$result = [ordered]@{status='incomplete'; checks=[ordered]@{}}
function Expect-Rejection([string]$Name,[scriptblock]$Action,[string]$Expected) {
    try { & $Action | Out-Null }
    catch {
        if ($_.Exception.Message -cnotmatch $Expected) { throw }
        $result.checks[$Name] = @{expected=$Expected; observed=$_.Exception.Message}
        return
    }
    throw "Accepted $Name"
}
try {
    Assert-BootFile "$preparedRoot/record.json" $PreparedHash
    $record = Get-Content -Raw -LiteralPath "$preparedRoot/record.json" | ConvertFrom-Json -AsHashtable
    if (!$record.audit -or $record.stage -cne 'C1' -or $record.status -cne 'prepared') { throw 'Not a prepared C1' }
    $result.prepared = Get-Lite07Hash "$preparedRoot/record.json"
    Assert-BootFile "$preparedRoot/temporary.lock" '2e680c7ec581b542ffc9d68ba903ed3cea4ee2d7c80cdfe31de6f732ada8a1d6'
    foreach ($item in $record.actions) {
        & "$repo/tools/v08/va/check.ps1" -Log "$preparedRoot/log/$($item.name)" -AuditSha256 $item.audit | Out-Null
    }
    $result.checks.events = 'verified'
    $lock = ConvertFrom-StringData ([IO.File]::ReadAllText("$preparedRoot/temporary.lock"))
    Assert-BootFile "$c0/native.exe" $lock.native
    Assert-BootFile "$c0/lite.exe" $lock.lite
    Assert-BootFile "$Recovery/samples/SHA256SUMS" 'cf07113efc48e6954748dd7c9808eb69ec47ad2a5d77e17036e27f38b2f333e3'
    $sums = @{}
    foreach ($line in [IO.File]::ReadAllLines("$Recovery/samples/SHA256SUMS")) {
        $hash,$name = $line.Split('  ',2,[StringSplitOptions]::None)
        $sums.Add($name,$hash)
    }
    $expected = @{add=''; builder="LiteLang\n"; cycle=''; player="阿青 100 -> 90\n"}
    foreach ($name in $expected.Keys) {
        $app = "$Recovery/samples/$name.exe"
        Assert-BootFile $app $sums["$name.exe"]
        $exit = if ($name -ceq 'add') { 42 } else { 0 }
        $text = Invoke-Lite07Process -Exe $app -Cwd $out -Log "$out/$name" -Expected $exit
        if ($text -cne $expected[$name].Replace('\n',[string][char]10) -or (Get-Item "$out/$name/stderr").Length) {
            throw "Wrong sample $name"
        }
        $result.checks[$name] = 'passed'
    }
    Expect-Rejection 'substituted release' {
        & "$repo/bootstrap/prepare.ps1" -Kit "$c0/native.exe" -Destination "$out/foreign"
    } 'Unexpected v0.7.0 Windows x64 kit SHA-256'
    Expect-Rejection 'prepared receipt as parent' {
        $Stage = 'C2'
        $spec = @{version='0.8.0'}
        Confirm-StageParent "$preparedRoot/record.json" $result.prepared
    } 'Expected a complete C1 build'
    $main = $record.prepare.exe
    Assert-BootFile $main.file $main.sha256
    $std = "$preparedRoot/source/std"
    $modules = @($record.generated.Keys | Where-Object { $_.StartsWith('std.') } |
        ForEach-Object { $_.Split('.')[1] } | Sort-Object)
    $old = "$out/foreign.lite"
    Copy-Item -LiteralPath "$c0/selfhost/src/semantics/builtin/sources.lite" -Destination $old
    $original = Get-Lite07Hash $old
    Expect-Rejection 'foreign table' { Assert-BootFile $old $record.generated['sources.lite'] } 'Missing, redirected or changed input'
    foreach ($case in 'overwrite','duplicate','missing') {
        $dest = "$out/$case.lite"
        $argsList = @($std,$dest) + $modules
        if ($case -ceq 'overwrite') { $argsList[1] = $old; $why = 'cannot create fresh output' }
        if ($case -ceq 'duplicate') { $argsList += $modules[0]; $why = 'invalid or unordered module' }
        if ($case -ceq 'missing') {
            [void](New-Item -ItemType Directory -Path "$out/incomplete")
            Get-ChildItem -LiteralPath $std -File | Where-Object Name -ne 'io.lite' | Copy-Item -Destination "$out/incomplete"
            $argsList[0] = "$out/incomplete"
            $why = 'unexpected std member count'
        }
        $null = Invoke-Lite07Process -Exe $main.file -Argv $argsList -Cwd $out -Log "$out/$case" -Expected 2
        $message = [IO.File]::ReadAllText("$out/$case/stderr")
        if (!$message.StartsWith($why) -or (Test-Path -LiteralPath $dest)) { throw "Wrong rejection for $case" }
        Assert-BootFile $old $original
        $result.checks[$case] = $message
    }
    $argsList = @('build','main.lite','--profile','release','--optimize','speed','--debug','none','--linker','lld',
                  '--no-cache','--no-gc','--reproducible','--locked','--json','--json-version','2')
    $envBlock = (Get-Content -Raw -LiteralPath "$preparedRoot/log/prepare/command.json" | ConvertFrom-Json -AsHashtable).env
    foreach ($case in 'wrong-lock','old-cache') {
        $dir = (New-Item -ItemType Directory -Path "$out/$case").FullName
        Copy-Item -Recurse -LiteralPath "$preparedRoot/prepare/.lite" -Destination "$dir/.lite"
        if ($case -ceq 'wrong-lock') {
            Copy-Item "$preparedRoot/prepare/main.lite" "$dir/main.lite"
            Copy-Item "$c0/bootstrap/L0.txt" "$dir/lite.toolchain.lock"
            $why = 'format 1 seed lock incompatible'
            $phase = 'toolchain'
        } else {
            Copy-Item "$preparedRoot/temporary.lock" "$dir/lite.toolchain.lock"
            $why = 'missing entry main.lite'
            $phase = 'source'
        }
        $vars = @{LIB=$envBlock.LIB; LITE_TOOLCHAIN="$c0/toolchain"}
        $text = Invoke-Lite07Process -Exe "$c0/native.exe" -Argv $argsList -Cwd $dir -Vars $vars -Log "$dir/log" -Expected 2
        $errorReport = $text | ConvertFrom-Json -AsHashtable
        if ($errorReport.ok -or $errorReport.publication -cne 'not_published' -or $errorReport.output -or
            $errorReport.cache -cne 'disabled' -or $errorReport.stage -cne $phase -or
            $errorReport.diagnostics.Count -ne 1 -or $errorReport.diagnostics[0].code -cne "native.$phase" -or
            !$errorReport.diagnostics[0].message.StartsWith($why)) { throw "Wrong refusal $case" }
        $result.checks[$case] = $errorReport.diagnostics
    }
    $result.status = 'passed'
} catch {
    $result.difference = $_.Exception.Message
    $result.location = $_.ScriptStackTrace
    throw
} finally {
    Write-Lite07Json "$out/record.json" $result
}
Get-Lite07Hash "$out/record.json"
