#requires -Version 7.4
# Standalone verification. Never discover tests from a user's directory.
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$Destination,
    [switch]$Seed,
    [switch]$CheckOnly
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$kitPath = (Resolve-Path -LiteralPath $Kit).Path
$lite = Join-Path $kitPath lite.exe
$root = $kitPath
if ($Seed) { $root = (Resolve-Path "$PSScriptRoot/../../..").Path }
if (Test-Path -LiteralPath $Destination) { throw 'Use a new destination' }
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$expected = Get-Content "$PSScriptRoot/oracle.json" -Raw -Encoding utf8 | ConvertFrom-Json
Copy-Item "$root/docs/spec/rules.json" $dir
Copy-Item "$PSScriptRoot/oracle.json" $dir
Copy-Item $PSCommandPath $dir
function Invoke-LiteReport([string]$name,[int]$code,[string[]]$arguments) {
    @($lite) + $arguments | ConvertTo-Json -AsArray -Compress | Add-Content commands.jsonl
    & $lite @arguments > "$name.json" 2> "$name.err"
    $actual = $LASTEXITCODE
    if ($actual -ne $code -or (Get-Item "$name.err").Length) { throw "$name expected $code, got $actual" }
    return Get-Content "$name.json" -Raw -Encoding utf8 | ConvertFrom-Json
}
Push-Location $dir
try {
    & $lite --version > version.txt
    $version = if ($Seed) {'lite 0.7.0'} else {'lite 0.8.0'}
    if ($LASTEXITCODE -or (Get-Content version.txt) -cne $version) { throw 'Unexpected kit' }
    Get-FileHash $lite | ConvertTo-Json > compiler.json
    $rules = Get-Content rules.json -Raw -Encoding utf8 | ConvertFrom-Json
    if ($expected.Count -ne 18 -or $rules.Count -ne 18) { throw 'Topic count' }
    $n = 0
    foreach ($e in $expected) {
        $name = $e.topic
        $r = $rules[$n++]
        if ($r.id -cne $e.id -or $r.topic -cne $name) { throw "Identity $name" }
        foreach ($key in 'negative','positive') {
            if (($r.$key | ConvertTo-Json -Compress) -cne ($e.$key | ConvertTo-Json -Compress)) { throw "Changed expectation $name" }
        }
        if ($Seed -and $name -eq 'testing') { continue }
        $pos = "$name.lite"
        $neg = "$name.fail.lite"
        Copy-Item "$root/knowledge/examples/$pos" $pos
        Copy-Item "$root/knowledge/examples/$neg" $neg
        $check = @('--no-gc','--json','--json-version','2')
        $good = Invoke-LiteReport "$name.good" 0 (@('check',$pos) + $check)
        if (!$good.ok -or !$good.coverage.complete -or $good.page.truncated -or $good.diagnostics_total -ne 0) { throw "$name blocked" }
        $bad = Invoke-LiteReport "$name.bad" 1 (@('check',$neg) + $check)
        $d = $bad.diagnostics[0]
        $x = $e.negative
        if ($bad.ok -or $bad.page.truncated -or $bad.diagnostics_total -ne 1 -or $bad.diagnostics.Count -ne 1 -or
            $d.code -cne $x.code -or $d.reason -cne $x.reason -or $d.phase -cne $x.phase -or
            $d.primary.file -cne $neg -or $d.primary.start -ne $x.start -or $d.primary.end -ne $x.end) {
            throw "Unexpected negative $name"
        }
        if (!$CheckOnly) {
            $build = Invoke-LiteReport "$name.build" 0 @('build',$pos,'--no-gc','--jobs','1','--no-cache','--linker','lld','--json')
            if (!$build.ok -or $build.publication -cne 'published' -or $build.output -cne $build.artifacts.exe -or
                !(Resolve-Path -LiteralPath $build.output).Path.StartsWith("$dir\",[StringComparison]::OrdinalIgnoreCase)) {
                throw "Missing fresh executable $name"
            }
            & $build.output > "$name.out" 2> "$name.err"
            $exit = $LASTEXITCODE
            $exit | Set-Content "$name.exit"
            if ($exit -ne $e.positive.exit) { throw "$name exit $exit" }
            foreach ($stream in 'out','err') {
                $field = 'std' + $stream
                $bytes = [IO.File]::ReadAllBytes("$dir/$name.$stream")
                if ([Convert]::ToHexString($bytes) -cne [Convert]::ToHexString($utf8.GetBytes($e.positive.$field))) {
                    throw "$name $stream mismatch"
                }
            }
        }
        $name | Add-Content completed.txt
    }
} catch {
    $_ | Out-String | Set-Content first-difference.txt
    throw
} finally { Pop-Location }
