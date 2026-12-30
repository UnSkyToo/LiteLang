#requires -Version 7.0
# Run one stage, never resume a partial output or replace a user's lock.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('C1','C2','C3','Replay','Variant','Restore','Unpack','Next')][string]$Stage,
    [string]$Source = (Split-Path -Parent $PSScriptRoot),
    [Parameter(Mandatory)][string]$Manifest,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{64}$')][string]$ManifestHash,
    [Parameter(Mandatory)][string]$Destination,
    [string]$Kit, [string]$Helper, [string]$Parent, [string]$ParentHash, [string]$Installed,
    [string]$BaselineHash,
    [ValidateSet(1,2)][int]$Jobs = 1,
    [switch]$Reverse, [switch]$Audit
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ((Get-FileHash -LiteralPath $Manifest).Hash -ne $ManifestHash) { throw 'Unapproved input manifest' }
$spec = Get-Content -Raw -LiteralPath $Manifest | ConvertFrom-Json -AsHashtable
$root = (Get-Item -LiteralPath $Source).FullName
$runner = (Split-Path -Parent $PSScriptRoot)
if ($spec.format -ne 1 -or $spec.version -cne '0.7.0' -or
    ($spec.targets -join ',') -cne 'checker,lexer,lite,native,parser,resolver' -or
    $spec.previous.lock -cne 'c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab') {
    throw 'Wrong source manifest format or platform'
}
foreach ($name in 'bootstrap/stage.ps1','bootstrap/rebuild.ps1','bootstrap/prepare.ps1','tools/v07/g/process.ps1') {
    if ((Get-FileHash -LiteralPath "$runner/$name").Hash -ne $spec.files[$name]) { throw "Changed host script $name" }
}
. "$runner/tools/v07/g/process.ps1"
. "$PSScriptRoot/stage.ps1"
$observer = "$runner/tools/v07/va/audit.ps1"
$actions = [Collections.Generic.List[object]]::new()
$out = (New-Item -ItemType Directory -Path $Destination).FullName
[void](New-Item -ItemType Directory "$out/log")
$receipt = [ordered]@{
    format=1; version=$spec.version; stage=$Stage; status='incomplete'; source=$ManifestHash
    audit=[bool]$Audit; jobs=$Jobs; reverse=[bool]$Reverse; actions=$actions
}
try {
    $frozen = @{}
    foreach ($name in $spec.files.Keys) {
        if ($name -cnotmatch '^[a-zA-Z0-9._/-]+$' -or $name.Contains('..') -or $name.StartsWith('/')) {
            throw "Invalid manifest name $name"
        }
        $frozen[(Join-Path $root $name)] = $spec.files[$name]
    }
    Confirm-BootFiles $frozen
    $generated = 'selfhost/src/semantics/builtin/sources.lite'
    if ($spec.files.Contains($generated)) { throw 'Generated table must be derived in a clean directory' }
    if (Test-Path -LiteralPath "$root/$generated") { Assert-BootFile "$root/$generated" $spec.generated }
    foreach ($tree in 'std','selfhost/src') {
        foreach ($member in Get-ChildItem -LiteralPath "$root/$tree" -Recurse -Force) {
            if ($member.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected reparse point $member" }
            if ($member.PSIsContainer) { continue }
            $relative = [IO.Path]::GetRelativePath($root, $member.FullName).Replace('\','/')
            if ($relative -cne $generated -and !$spec.files.Contains($relative)) { throw "Extra input $relative" }
        }
    }
    $initial = Read-StageLock "$root/bootstrap/L0.txt"
    $base = [Environment]::GetFolderPath('ProgramFilesX86')
    $sdk = "$base\Windows Kits\10\Lib\$($spec.platform.sdk)"
    $libDirs = @("$base\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC\$($spec.platform.msvc)\lib\x64",
                 "$sdk\ucrt\x64", "$sdk\um\x64")
    $libs = $libDirs -join ';'
    $platformInputs = @{}
    foreach ($key in $initial.Keys) {
        if (!$key.StartsWith('lib.')) { continue }
        $path = $null
        foreach ($dir in $libDirs) {
            $next = Join-Path $dir $key.Substring(4)
            if ([IO.File]::Exists($next)) { $path = $next; break }
        }
        if (!$path) { throw "Missing $key" }
        $platformInputs.Add($path, $initial[$key])
    }
    $setup = Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) 'Microsoft\VisualStudio\Setup\x64\Microsoft.VisualStudio.Setup.Configuration.Native.dll'
    if (Test-Path -LiteralPath $setup) { $platformInputs.Add($setup, $spec.platform.setup) }
    Confirm-BootFiles $platformInputs
    $builder = "$out/builder"
    $tools = [IO.Path]::GetFullPath("$builder/toolchain")
    $compilers = @{}
    $kitFiles = [ordered]@{}
    if ($Stage -ceq 'C1') {
        if ($Jobs -ne 1 -or $Parent -or $Installed -or $ParentHash) { throw 'C1 must start from C0 alone' }
        Assert-BootFile $Kit $spec.previous.kit
        Assert-BootFile $Helper $spec.platform.jobs
        $legacy = Join-Path (Split-Path -Parent (Get-Item -LiteralPath $Helper).FullName) 'lite-legacy.exe'
        Assert-BootFile $legacy $spec.platform.legacy
        $prep = & "$PSScriptRoot/prepare.ps1" -Kit $Kit -Destination $builder -Std "$root/std"
        if ($prep.Lib -cne $libs) { throw 'Unexpected platform search order' }
        Copy-BootFile $Helper "$tools/bin/lite-jobs.exe" $spec.platform.jobs
        # Shipped only for retirement of old user-build sidecars. The
        # configured bootstrap actions have no authority to start it.
        Copy-BootFile $legacy "$tools/bin/lite-legacy.exe" $spec.platform.legacy
        $compilers['native'] = $spec.previous.native
        $receipt.parent = $spec.previous.kit
        $driver = $prep.Native
        # Enumerate only the files extracted by the pinned single-archive allowlist.
        foreach ($item in Get-ChildItem -File -Recurse -LiteralPath $tools) {
            $key = [IO.Path]::GetRelativePath($builder, $item.FullName).Replace('\','/')
            $kitFiles[$key] = Get-Lite07Hash $item.FullName
        }
    } else {
        if ($Kit -or $Helper) { throw 'Later stages must not mount C0' }
        $prior = Confirm-StageParent $Parent $ParentHash
        $receipt.parent = $ParentHash
        if (!$Installed) { $Installed = Join-Path (Split-Path -Parent $Parent) 'install' }
        $Installed = (Get-Item -LiteralPath $Installed).FullName
        foreach ($name in 'lite','native') {
            $compilers[$name] = $prior.targets[$name].exe.sha256
            Copy-BootFile "$Installed/$name.exe" "$builder/$name.exe" $compilers[$name]
        }
        foreach ($key in $prior.install.Keys) {
            if (!$key.StartsWith('toolchain/')) { continue }
            $kitFiles[$key] = $prior.install[$key]
            Copy-BootFile "$Installed/$key" "$builder/$key" $kitFiles[$key]
        }
        $driver = [IO.Path]::GetFullPath("$builder/lite.exe")
    }
    foreach ($name in $compilers.Keys) { Assert-BootFile "$builder/$name.exe" $compilers[$name] }
    foreach ($key in $kitFiles.Keys) { $platformInputs[(Join-Path $builder $key)] = $kitFiles[$key] }
    Assert-BootFile "$tools/bin/lite-jobs.exe" $spec.platform.jobs
    Assert-BootFile "$tools/bin/lite-legacy.exe" $spec.platform.legacy
    $receipt.platform = $platformInputs
    $receipt.builders = $compilers
    $lock = "$out/temporary.lock"
    $receipt.lock = New-StageLock $initial $compilers $lock
    $flags = [string[]]$spec.flags
    $sources = @{}
    $std = @{}
    $gen = (New-Item -ItemType Directory -Path "$out/prepare").FullName
    $work = (New-Item -ItemType Directory -Path "$out/source").FullName
    $ordered = [string[]]@($spec.files.Keys)
    if ($Reverse) { [array]::Reverse($ordered) }
    foreach ($name in $ordered) {
        if (!$name.StartsWith('selfhost/') -and !$name.StartsWith('std/')) { continue }
        $dst = Join-Path $work $name
        Copy-BootFile (Join-Path $root $name) $dst $spec.files[$name]
        if ($name.StartsWith('std/')) { $std[$dst] = $spec.files[$name] }
        else { $sources[$dst] = $spec.files[$name] }
    }
    $runnerFiles = @{}
    foreach ($name in $compilers.Keys) { $runnerFiles[[IO.Path]::GetFullPath("$builder/$name.exe")] = $compilers[$name] }
    $genFiles = $runnerFiles.Clone()
    $genFiles["$gen/main.lite"] = $spec.files['bootstrap/embed.lite']
    $genFiles["$gen/lite.toolchain.lock"] = $receipt.lock
    Copy-BootFile "$root/bootstrap/embed.lite" "$gen/main.lite" $spec.files['bootstrap/embed.lite']
    Copy-BootFile $lock "$gen/lite.toolchain.lock" $receipt.lock
    $cmd = @('build','main.lite') + $flags
    $text = Invoke-StageCommand 'prepare' $driver $cmd $gen $genFiles 1 @("$gen/main.lite","$gen/lite.toolchain.lock")
    $built = Get-BootProducts ($text | ConvertFrom-Json -AsHashtable -Depth 80) @('main') $gen
    $receipt.prepare = $built.main
    $output = Join-Path $work $generated
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $output))
    $embed = $std.Clone()
    $embed[$built.main.exe.file] = $built.main.exe.sha256
    $table = Invoke-StageCommand 'embed' $built.main.exe.file @("$work/std",$output) $work $embed -Reads @($std.Keys)
    Assert-BootFile $output $spec.generated
    $report = ConvertFrom-StringData $table
    if ($report.std -cne $initial.std -or $report.abi -cne $spec.abi -or $report.target -cne $spec.target -or
        $report['sources.lite'] -cne $spec.generated) { throw 'Wrong embedded table metadata' }
    foreach ($module in $spec.standard + @($spec.implicit)) {
        $key = if ($module -ceq $spec.implicit) { "implicit.$module.lite" } else { "std.$module.lite" }
        $file = "std/$module.lite"
        if ($report[$key] -cne "$((Get-Item -LiteralPath "$work/$file").Length):$($spec.files[$file])") {
            throw "Wrong embedded member $module"
        }
    }
    $receipt.generated = $report
    $sources[$output] = $spec.generated
    $projectLock = "$work/selfhost/lite.toolchain.lock"
    Copy-BootFile $lock $projectLock $receipt.lock
    $sources[$projectLock] = $receipt.lock
    $buildInputs = $runnerFiles + $sources
    $manifestFile = "$work/selfhost/lite.toml"
    $products = [ordered]@{}
    if ($Stage -eq 'C1') {
        foreach ($target in $spec.targets) {
            $command = @('build','--project','selfhost/lite.toml','--target',$target) + $flags
            $needed = @($manifestFile,$projectLock,"$work/selfhost/src/cmd/$target/main.lite")
            $text = Invoke-StageCommand "build-$target" $driver $command $work $buildInputs 1 $needed
            $rows = Get-BootProducts ($text | ConvertFrom-Json -AsHashtable -Depth 80) @($target) "$work/selfhost"
            $products[$target] = $rows[$target]
        }
    } else {
        $command = @('build','--project','selfhost/lite.toml','--all-targets','--jobs',"$Jobs") + $flags
        $text = Invoke-StageCommand 'build-all' $driver $command $work $buildInputs 6 @($sources.Keys) -Workers $Jobs
        $products = Get-BootProducts ($text | ConvertFrom-Json -AsHashtable -Depth 80) $spec.targets "$work/selfhost"
    }
    $receipt.targets = $products
    $install = [ordered]@{}
    foreach ($name in $spec.targets) {
        $exe = $products[$name].exe
        Copy-BootFile $exe.file "$out/install/$name.exe" $exe.sha256
        $install["$name.exe"] = $exe.sha256
    }
    $pair = @("version=$($spec.version)","lite=$($install['lite.exe'])","native=$($install['native.exe'])")
    [IO.File]::WriteAllText("$out/install/builders.txt", ($pair -join [char]10) + [char]10)
    $install['builders.txt'] = Get-Lite07Hash "$out/install/builders.txt"
    foreach ($key in $kitFiles.Keys) {
        Copy-BootFile "$builder/$key" "$out/install/$key" $kitFiles[$key]
        $install[$key] = $kitFiles[$key]
    }
    $receipt.install = $install
    Test-BootPrograms $install
    Confirm-BootFiles $buildInputs
    Confirm-BootFiles $platformInputs
    Confirm-BootFiles $frozen
    foreach ($key in $install.Keys) { Assert-BootFile "$out/install/$key" $install[$key] }
    $receipt.status = 'complete'
} catch {
    $receipt.difference = $_.Exception.Message
    $receipt.location = $_.ScriptStackTrace
    throw
} finally {
    Write-Lite07Json "$out/record.json" $receipt
}
[pscustomobject]@{stage=$Stage; record="$out/record.json"; sha256=Get-Lite07Hash "$out/record.json"; install="$out/install"}
