# Run the LiteLang validator against an explicitly supplied C1+ native tool.
# -LocalModules isolates work-tree sources when a development compiler still
# embeds an older std. Its results cannot qualify the embedded SDK.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $SDK,
    [string] $Toolchain = "$SDK/toolchain",
    [switch] $LocalModules,
    [string] $Run = [Guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
if ($Run -cnotmatch '^[A-Za-z0-9_-]+$') { throw 'Invalid run name' }
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$native = (Resolve-Path "$SDK/native.exe").Path
$kit = (Resolve-Path $Toolchain).Path
$dir = New-Item -ItemType Directory -Path "$root/target/v08/PV/core/$Run"
$dir.FullName
$files = [ordered]@{
    main = @("$root/tests/v08/property/core.lite","$root/tests/v08/property/named.lite")
    propertycheck = @("$root/sdk/src/propertycheck/record.lite","$root/sdk/src/propertycheck/shrink.lite")
}
if ($LocalModules) {
    $files.binary = @("$root/std/binary.lite")
    $files.random = @("$root/std/random.lite")
    $files.generator = @("$root/std/generator.lite")
    $files.testing = @("$root/std/test.lite")
}
$inputs = @($native,$PSCommandPath)
foreach ($module in $files.Keys) {
    New-Item -ItemType Directory -Path "$dir/src/$module" | Out-Null
    foreach ($file in $files[$module]) {
        $inputs += $file
        $source = Get-Content -Raw -Encoding UTF8 $file
        if ($LocalModules) {
            if ($module -eq 'random') {
                $source = $source.Substring(0,$source.IndexOf('u64 RawSeed')) +
                    $source.Substring($source.IndexOf('pub enum RandomError'))
            }
            $source = $source.Replace('import std.test as testing;', 'import testing;')
            foreach ($name in 'binary','random','generator') {
                $source = $source.Replace("import std.$name;", "import $name;")
            }
        }
        [IO.File]::WriteAllText("$dir/src/$module/$([IO.Path]::GetFileName($file))",$source)
    }
}
Get-FileHash -LiteralPath $inputs | ConvertTo-Json > "$dir/inputs.json"
@'
[project]
name = "pv"
source = "src"

[targets]
pv = "main"
'@ | Set-Content -Encoding utf8NoBOM "$dir/lite.toml"
. "$root/tools/toolchain/common.ps1"
$oldKit = $env:LITE_TOOLCHAIN
Push-Location $dir
try {
    Enter-LiteMsvc | Out-Null
    $env:LITE_TOOLCHAIN = $kit
    $options = @('build','--project','lite.toml','--target','pv','--profile','dev','--linker','lld',
        '--jobs','1','--no-cache','--no-gc','--json')
    "local=$LocalModules toolchain=$kit $native $options" > command.txt
    'exit=0 replayed G1.i,5.n,3 remaining=26' > expected.txt
    $result = & $native @options 2> stderr.log | Tee-Object build.json | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw "Failed to build. See $dir/build.json" }
    & $result.output > trials.log 2> trial-errors.log
    $status = $LASTEXITCODE
    Get-Content trials.log
    $last = Get-Content trials.log -Tail 1
    "exit=$status $last" > observed.txt
    if ((Get-Content -Raw expected.txt) -cne (Get-Content -Raw observed.txt)) {
        throw "Validation failed. See $dir/observed.txt"
    }
} finally {
    Pop-Location
    $env:LITE_TOOLCHAIN = $oldKit
}
