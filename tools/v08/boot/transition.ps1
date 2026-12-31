#requires -Version 7.0
# A63. Dedicated scratch installations and toy projects only. No global activation.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$OldKit,
      [Parameter(Mandatory)][string]$Kit,
      [Parameter(Mandatory)][string]$KitHash,
      [Parameter(Mandatory)][string]$Parent,
      [Parameter(Mandatory)][string]$ParentHash,
      [Parameter(Mandatory)][string]$ManifestHash,
      [Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Get-Item "$PSScriptRoot/../../..").FullName
. "$repo/tools/v07/g/process.ps1"
. "$repo/bootstrap/stage.ps1"
$run = (New-Item -ItemType Directory -Path $Destination).FullName
$selector = "$repo/bootstrap/switch.ps1"
$directory = "$run/本地 安装"
$result = [ordered]@{source=$ManifestHash; parent=$ParentHash; kit=$KitHash; status='incomplete'; steps=@()}
function Select-BootKit($Chosen) {
    $cfg = @{Root=$directory; Version=$Chosen.Version; Sha256=$Chosen.ManifestSha256}
    $null = & $selector -Action Select @cfg
    $active = & $selector -Action Resolve @cfg
    if ($active.Lite -cne $Chosen.Lite -or $active.LiteSha256 -cne $Chosen.LiteSha256) { throw 'Unexpected activation' }
    $active
}
function Test-Activation($Chosen, $Project, [string]$Label, [string]$LockHash) {
    $active = Select-BootKit $Chosen
    $vars = @{LITE_TOOLCHAIN=$active.Toolchain; LIB=$libs}
    $file = "$Project/main.lite"
    $lock = "$Project/lite.toolchain.lock"
    Assert-BootFile $file $sampleHash
    Assert-BootFile $lock $LockHash
    $text = Invoke-Lite07Process -Exe $active.Lite -Argv $cmd -Cwd $Project -Log "$run/$Label/build" -Vars $vars
    $report = $text | ConvertFrom-Json -AsHashtable -Depth 80
    $built = Get-BootProducts $report @('main') $Project
    $stdout = Invoke-Lite07Process -Exe $built.main.exe.file -Cwd $Project -Log "$run/$Label/run" -Expected 42
    if ($stdout.Length -or (Get-Item "$run/$Label/run/stderr").Length) { throw "Unexpected output $Label" }
    Assert-BootFile $file $sampleHash
    Assert-BootFile $lock $LockHash
    $result.steps += @{name=$Label; version=$active.Version; hash=$active.ManifestSha256; exe=$built.main.exe.sha256}
}
try {
    Assert-BootFile $Kit $KitHash
    Assert-BootFile $Parent $ParentHash
    $old = & $selector -Action Install -Root $directory -Version 0.7.0 -Source $OldKit
    $new = & $selector -Action Install -Root $directory -Version 0.8.0 -Source $Kit -Sha256 $KitHash
    $base = $new.Directory
    $manifest = "$base/bootstrap/source.json"
    Assert-BootFile $manifest $ManifestHash
    $spec = Get-Content -Raw -LiteralPath $manifest | ConvertFrom-Json -AsHashtable
    $prior = Get-Content -Raw -LiteralPath $Parent | ConvertFrom-Json -AsHashtable
    if (!$prior.audit -or $prior.stage -cne 'C2' -or $prior.status -cne 'complete' -or
        $prior.source -cne $ManifestHash -or $spec.coreOnly) { throw 'Unapproved C2 receipt' }
    foreach ($key in $prior.install.Keys) { Assert-BootFile "$base/$key" $prior.install[$key] }
    $cfg = @{Parent=$Parent; ParentHash=$ParentHash; Installed=$base; Audit=$true}
    $unpacked = & "$repo/bootstrap/rebuild.ps1" @cfg -Stage Unpack -Source $base -Manifest $manifest -ManifestHash $ManifestHash -Destination "$run/unpacked"
    $result.unpacked = $unpacked.sha256
    $rebuilt = Get-Content -Raw -LiteralPath $unpacked.record | ConvertFrom-Json -AsHashtable
    foreach ($key in $prior.install.Keys) { Assert-BootFile "$($unpacked.install)/$key" $prior.install[$key] }
    foreach ($group in 'targets','clients') {
        foreach ($target in $prior[$group].Keys) {
            foreach ($kind in 'ir','object','instances','exe') {
                Assert-BootFile $rebuilt[$group][$target][$kind].file $prior[$group][$target][$kind].sha256
            }
        }
    }
    # One compatible, observable change. No edits to the installed tree.
    $next = "$run/next/S"
    $entry = 'selfhost/src/cmd/lite/main.lite'
    foreach ($key in $spec.files.Keys) { Copy-BootFile "$base/$key" "$next/$key" $spec.files[$key] }
    $text = [IO.File]::ReadAllText("$next/$entry")
    $banner = 'LiteLang 0.8.0  Windows x64'
    if ($text.Split($banner,[StringSplitOptions]::None).Count -ne 2) { throw 'Unexpected help banner' }
    [IO.File]::WriteAllText("$next/$entry",$text.Replace($banner,"$banner (next)"))
    $spec.files[$entry] = Get-Lite07Hash "$next/$entry"
    Write-Lite07Json "$run/next/input.json" $spec
    $changed = Get-Lite07Hash "$run/next/input.json"
    $result.nextSource = $changed
    $trial = & "$repo/bootstrap/rebuild.ps1" @cfg -Stage Next -BaselineHash $ManifestHash -Source $next -Manifest "$run/next/input.json" -ManifestHash $changed -Destination "$run/next/build"
    $result.next = $trial.sha256
    $before = Invoke-Lite07Process -Exe $new.Lite -Argv @('--help') -Cwd $run -Log "$run/help-before"
    $after = Invoke-Lite07Process -Exe "$($trial.install)/lite.exe" -Argv @('--help') -Cwd $run -Log "$run/help-after"
    if (!$before.Contains($banner) -or $after -cne $before.Replace($banner,"$banner (next)")) { throw 'Wrong next-version behavior' }
    $program = (New-Item -ItemType Directory -Path "$run/project07").FullName
    $upgraded = (New-Item -ItemType Directory -Path "$run/project08").FullName
    $sampleHash = $spec.files['examples/add.lite']
    Copy-BootFile "$base/examples/add.lite" "$program/main.lite" $sampleHash
    Copy-BootFile "$base/examples/add.lite" "$upgraded/main.lite" $sampleHash
    $libs = (Get-Content -Raw "$run/unpacked/log/prepare/command.json" | ConvertFrom-Json -AsHashtable).env.LIB
    $cmd = @('build','main.lite') + $spec.flags
    $lockArgs = @('toolchain','lock','--linker','lld','--json')
    $active = Select-BootKit $old
    $null = Invoke-Lite07Process -Exe $active.Lite -Argv $lockArgs -Cwd $program -Log "$run/create-lock" -Vars @{LIB=$libs; LITE_TOOLCHAIN=$old.Toolchain}
    $oldHash = $spec.previous.lock
    Test-Activation $old $program 'before' $oldHash
    $active = Select-BootKit $new
    $vars = @{LIB=$libs; LITE_TOOLCHAIN=$active.Toolchain}
    $newLock = "$upgraded/lite.toolchain.lock"
    Copy-BootFile "$program/lite.toolchain.lock" $newLock $oldHash
    $failed = Invoke-Lite07Process -Exe $active.Lite -Argv $cmd -Cwd $upgraded -Log "$run/stale-lock" -Vars $vars -Expected 2
    $failure = $failed | ConvertFrom-Json -AsHashtable
    if ($failure.ok -or $failure.stage -cne 'toolchain' -or $failure.publication -cne 'not_published' -or
        $failure.diagnostics[0].message -cnotmatch 'toolchain mismatch for version') { throw 'Wrong stale lock result' }
    Assert-BootFile $newLock $oldHash
    $null = Invoke-Lite07Process -Exe $active.Lite -Argv ($lockArgs + '--upgrade') -Cwd $upgraded -Log "$run/upgrade-lock" -Vars $vars
    Assert-BootFile "$newLock.$oldHash.bak" $oldHash
    Test-Activation $new $upgraded 'forward' $prior.childLock
    Test-Activation $old $program 'rollback' $oldHash
    Test-Activation $new $upgraded 'again' $prior.childLock
    Assert-BootFile "$program/main.lite" $sampleHash
    Assert-BootFile "$program/lite.toolchain.lock" $oldHash
    Assert-BootFile "$newLock.$oldHash.bak" $oldHash
    if ($result.steps[0].exe -cne $result.steps[2].exe -or $result.steps[1].exe -cne $result.steps[3].exe) {
        throw 'Changed output across rollback'
    }
    $result.status = 'complete'
} catch {
    $result.difference = $_.Exception.Message
    $result.location = $_.ScriptStackTrace
    throw
} finally {
    Write-Lite07Json "$run/transition.json" $result
}
Get-Lite07Hash "$run/transition.json"
