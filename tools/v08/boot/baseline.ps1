#requires -Version 7.0
# M0 development replay. Read the published sources, never a mutable checkout.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Kit, [Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Get-Item -LiteralPath $Kit).FullName
if ((Get-FileHash -LiteralPath "$root/SHA256SUMS").Hash -ne '572dc2bf18583291176f7e16857a075878e0d182e3b7d4915c7df4cc5e906172') {
    throw 'Unexpected v0.7.0 inventory'
}
$members = @{}
foreach ($line in [IO.File]::ReadAllLines("$root/SHA256SUMS")) {
    $sha, $name = $line.Split('  ',2,[StringSplitOptions]::None)
    if ((Get-FileHash -LiteralPath "$root/$name").Hash -ne $sha) { throw "Wrong v0.7.0 member $name" }
    $members.Add($name,$sha)
}
. "$root/tools/v07/g/process.ps1"
. "$root/bootstrap/stage.ps1"
$spec = Get-Content -Raw -LiteralPath "$root/bootstrap/source.json" | ConvertFrom-Json -AsHashtable
$out = (New-Item -ItemType Directory -Path $Destination).FullName
$actions = [Collections.Generic.List[object]]::new()
$lock = (Get-Item -LiteralPath "$PSScriptRoot/../../../bootstrap/L0-v08.txt").FullName
$lockHash = '2e680c7ec581b542ffc9d68ba903ed3cea4ee2d7c80cdfe31de6f732ada8a1d6'
$record = [ordered]@{source=$members['bootstrap/source.json']; lock=$lockHash; actions=$actions; audit=$false; status='incomplete'}
$Audit = $false
try {
    Assert-BootFile $lock $lockHash
    $initial = ConvertFrom-StringData ([IO.File]::ReadAllText($lock))
    $base = [Environment]::GetFolderPath('ProgramFilesX86')
    $sdk = "$base\Windows Kits\10\Lib\$($spec.platform.sdk)"
    $libs = "$base\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC\$($spec.platform.msvc)\lib\x64;$sdk\ucrt\x64;$sdk\um\x64"
    $tools = Join-Path $root 'toolchain'
    $platformInputs = @{}
    foreach ($key in $initial.Keys) {
        if (!$key.StartsWith('lib.')) { continue }
        $lib = $libs.Split(';') | ForEach-Object { Join-Path $_ $key.Substring(4) } |
            Where-Object { [IO.File]::Exists($_) } | Select-Object -First 1
        if (!$lib) { throw "Missing $key" }
        $platformInputs.Add($lib,$initial[$key])
    }
    foreach ($member in $members.Keys) {
        if ($member.StartsWith('toolchain/')) { $platformInputs.Add("$root/$member",$members[$member]) }
    }
    $driver = "$root/native.exe"
    $programs = @{$driver=$initial.native; "$root/lite.exe"=$initial.lite}
    $gen = (New-Item -ItemType Directory -Path "$out/prepare").FullName
    $work = (New-Item -ItemType Directory -Path "$out/source").FullName
    $std = @{}
    $inputs = $programs.Clone()
    foreach ($name in $spec.files.Keys) {
        if (!$name.StartsWith('selfhost/') -and !$name.StartsWith('std/')) { continue }
        $dst = Join-Path $work $name
        Copy-BootFile "$root/$name" $dst $spec.files[$name]
        if ($name.StartsWith('std/')) { $std[$dst] = $spec.files[$name] }
        else { $inputs[$dst] = $spec.files[$name] }
    }
    Copy-BootFile $lock "$gen/lite.toolchain.lock" $lockHash
    Copy-BootFile "$root/bootstrap/embed.lite" "$gen/main.lite" $spec.files['bootstrap/embed.lite']
    $genInputs = $programs + @{"$gen/main.lite"=$spec.files['bootstrap/embed.lite']; "$gen/lite.toolchain.lock"=$lockHash}
    $cmd = @('build','main.lite') + $spec.flags
    $text = Invoke-StageCommand 'prepare' $driver $cmd $gen $genInputs 1
    $built = Get-BootProducts ($text | ConvertFrom-Json -AsHashtable -Depth 80) @('main') $gen
    $record.prepare = $built.main
    $output = "$work/selfhost/src/semantics/builtin/sources.lite"
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $output))
    $std[$built.main.exe.file] = $built.main.exe.sha256
    $report = Invoke-StageCommand 'embed' $built.main.exe.file @("$work/std",$output) $work $std
    Assert-BootFile $output $spec.generated
    if ((ConvertFrom-StringData $report).std -cne $initial.std) { throw 'Wrong standard library' }
    $inputs[$output] = $spec.generated
    Copy-BootFile $lock "$work/selfhost/lite.toolchain.lock" $lockHash
    $inputs["$work/selfhost/lite.toolchain.lock"] = $lockHash
    $record.products = [ordered]@{}
    $install = @{}
    foreach ($target in $spec.targets) {
        $limit = [DateTime]::UtcNow.AddMinutes(10)
        while ((Get-CimInstance Win32_OperatingSystem).FreeVirtualMemory -lt 3MB) {
            if ([DateTime]::UtcNow -ge $limit) { throw "Less than 3 GiB available commit for $target" }
            Start-Sleep -Seconds 10
        }
        $cmd = @('build','--project','selfhost/lite.toml','--target',$target) + $spec.flags
        $text = Invoke-StageCommand "build-$target" $driver $cmd $work $inputs 1
        $built = Get-BootProducts ($text | ConvertFrom-Json -AsHashtable -Depth 80) @($target) "$work/selfhost"
        $record.products[$target] = $built[$target]
        $install["$target.exe"] = $members["$target.exe"]
        Copy-BootFile $built[$target].exe.file "$out/install/$target.exe" $install["$target.exe"]
    }
    Test-BootPrograms $install
    $record.status = 'complete'
} catch {
    $record.difference = $_.Exception.Message
    $record.location = $_.ScriptStackTrace
    throw
} finally {
    Write-Lite07Json "$out/record.json" $record
}
Get-Lite07Hash "$out/record.json"
