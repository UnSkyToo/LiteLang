# Independent development oracle. The SDK alone performs discovery, checking
# and generation. Each failing input and the first differing response survive.
param(
    [Parameter(Mandatory)][string]$Lite,
    [switch]$PlanOnly,
    [switch]$Compiler
)
$ErrorActionPreference = "Stop"
$Lite = (Resolve-Path -LiteralPath $Lite).Path
$repo = (Resolve-Path "$PSScriptRoot/../../..").Path
$run = Join-Path $repo ("target/v08/UT/verify/" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $run | Out-Null
Write-Output $run
$utf8 = [Text.UTF8Encoding]::new($false)
$fixture = Join-Path $repo "tests/v08/unit"
$project = Join-Path $fixture "lite.toml"
$expected = @(
    "probe/client/Public", "probe/data/ByteLength/ascii", "probe/data/ByteLength/chinese",
    "probe/data/ByteLength/empty", "probe/data/Identity", "probe/data/Once",
    "probe/data/RequireStops", "probe/data/UnexpectedThrow"
)
$negative = @(
    @("duplicate", "tests/unit/bytes.test.lite", 'case ascii', 'case empty', 'duplicate test or row'),
    @("signature", "tests/unit/bytes.test.lite", 'Once(mut testing.Context', 'Once(testing.Context', 'invalid parameter mode'),
    @("arity", "tests/unit/bytes.test.lite", 'case empty("", 0)', 'case empty("")', 'case arity mismatch'),
    @("type", "tests/unit/bytes.test.lite", 'case empty("", 0)', 'case empty("", true)', 'E0104'),
    @("dynamic", "tests/unit/bytes.test.lite", 'case empty("", 0)', 'case empty("", Hidden())', 'expected literal'),
    @("empty", "tests/unit/bytes.test.lite", 'case empty("", 0)', 'case empty()', 'case arity mismatch'),
    @("generic", "tests/unit/bytes.test.lite", 'Once(mut', 'Once<T>(mut', 'generic test'),
    @("resource", "tests/unit/bytes.test.lite", '@Resource("store")', '@Resource("ghost")', 'unknown resource'),
    @("access", "tests/integration/api.test.lite", 'data.Answer()', 'data.Hidden()', 'E0604'),
    @("mapping", "lite.test.toml", '= "client"', '= "data"', 'unauthorized'),
    @("product", "src/data/bytes.lite", 'int Hidden()', 'test void Wrong() {} int Hidden()', 'E1801'),
    @("collision", "tests/unit/bytes.test.lite", 'Counter Fixture()', 'int Hidden() { return 1; } Counter Fixture()', 'E0101'),
    @("escape", "tests/unit/bytes.test.lite", 'var a = Fixture();', 'let escaped = move t; var a = Fixture();', 'E0203'),
    @("wrongContext", "tests/unit/bytes.test.lite", 'Counter Fixture()', 'test void Wrong(mut Counter t) {} Counter Fixture()', 'E0104'),
    @("unknown", "lite.test.toml", '[integration]', '[implicit]', 'unknown or duplicate table')
)
@{lite=$Lite; digest=(Get-FileHash $Lite).Hash; fixture=$fixture; expected=$expected; negative=$negative;
  planOnly=[bool]$PlanOnly; compiler=[bool]$Compiler} | ConvertTo-Json -Depth 5 | Set-Content "$run/expected.json" -Encoding utf8

function Invoke-UnitPlan([string]$Label, [string]$Manifest, [string[]]$Flags, [string]$Reason) {
    $parameters = @("test-plan", "--project", $Manifest, "--json") + $Flags
    $parameters | ConvertTo-Json | Set-Content "$run/$Label.command.json" -Encoding utf8
    if ($Flags -contains "--build") {
        $txt = & "$repo/tools/v08/develop.ps1" -Task {
            & $Lite @parameters 2> "$run/$Label.stderr" | Tee-Object -FilePath "$run/$Label.json"
            if ($LASTEXITCODE -ne 0) { throw "$Label failed with exit $LASTEXITCODE" }
        }
        $exit = 0
    } else {
        $txt = & $Lite @parameters 2> "$run/$Label.stderr"
        $exit = $LASTEXITCODE
    }
    $txt | Set-Content "$run/$Label.json" -Encoding utf8
    $result = $txt | ConvertFrom-Json
    if ($Reason) {
        if ($exit -ne 2 -or $result.ok -ne $false -or $result.error -cnotmatch $Reason) {
            throw "$Label expected $Reason, got $exit $txt"
        }
    } elseif ($exit -ne 0 -or $result.schema -cne "lite.test-plan/1" -or $result.snapshot -cnotmatch '^[a-f0-9]{64}$') {
        throw "$Label invalid plan $exit $txt"
    }
    return $result
}

function Assert-UnitIds($Plan, [string[]]$Ids) {
    if (($Plan.cases.id -join "|") -cne ($Ids -join "|")) { throw "unexpected IDs $($Plan.cases.id)" }
}

$plan = Invoke-UnitPlan "valid" $project @() ""
Assert-UnitIds $plan $expected
if ($plan.output -ne "" -or $plan.cases[5].resource -cne "store" -or !$plan.cases[3].retrySafe -or
    $plan.cases[1].retrySafe -or $plan.cases[4].kind -cne "property") { throw "bad metadata" }
$bench = Invoke-UnitPlan "bench" $project @("--kind","bench") ""
Assert-UnitIds $bench @("probe/measure/Read/large","probe/measure/Read/small")
$all = Invoke-UnitPlan "all" $project @("--kind","all") ""
Assert-UnitIds $all ($expected + $bench.cases.id)
foreach ($case in $negative) {
    $label,$name,$from,$to,$reason = $case
    $dir = Join-Path $run $label
    Copy-Item -LiteralPath $fixture -Destination $dir -Recurse
    $file = Join-Path $dir $name
    $inputText = [IO.File]::ReadAllText($file,$utf8)
    if (!$inputText.Contains($from)) { throw "fixture drift $label" }
    [IO.File]::WriteAllText($file,$inputText.Replace($from,$to),$utf8)
    $rejected = Invoke-UnitPlan $label "$dir/lite.toml" @() $reason
    if ($label -eq "type") {
        $changed = [IO.File]::ReadAllText($file,$utf8)
        $start = $utf8.GetByteCount($changed.Substring(0,$changed.IndexOf($to,[StringComparison]::Ordinal)))
        $end = $start + $utf8.GetByteCount($to)
        if (!$rejected.error.Contains("tests/unit/bytes.test.lite:$start..$end probe/data/ByteLength/empty ")) {
            throw "wrong source row $($rejected.error)"
        }
    }
}
$contextual = Join-Path $run "contextual"
Copy-Item -LiteralPath $fixture -Destination $contextual -Recurse
@'
type case { int Value; }
case Ordinary(int n) { return case(n); }
'@ | Add-Content "$contextual/src/data/bytes.lite" -Encoding utf8
$ordinaryName = Invoke-UnitPlan "contextual" "$contextual/lite.toml" @() ""
Assert-UnitIds $ordinaryName $expected
if ($ordinaryName.snapshot -eq $plan.snapshot) { throw "product edit did not invalidate snapshot" }
$extra = Join-Path $run "insert"
Copy-Item -LiteralPath $fixture -Destination $extra -Recurse
$rows = Join-Path $extra "tests/unit/bytes.test.lite"
[IO.File]::WriteAllText($rows,[IO.File]::ReadAllText($rows,$utf8).Replace('case empty', 'case additional("x", 1)' + [char]10 + 'case empty'),$utf8)
$added = Invoke-UnitPlan "added" "$extra/lite.toml" @() ""
Assert-UnitIds $added (@($expected[0],"probe/data/ByteLength/additional") + $expected[1..7])
if ($added.snapshot -eq $plan.snapshot) { throw "test input did not invalidate snapshot" }

function Invoke-UnitCase([string]$Program, [string]$Id, [int]$ExpectedExit, [string[]]$ExtraArgs) {
    $leaf = $Id.Replace("/","_")
    $wd = Join-Path $run $leaf
    New-Item -ItemType Directory $wd | Out-Null
    Push-Location $wd
    try {
        & $Program $Id @ExtraArgs 1> stdout.txt 2> stderr.txt
        $code = $LASTEXITCODE
        if ($code -ne $ExpectedExit) { throw "$Id expected $ExpectedExit got $code" }
        if ($ExpectedExit -eq 1 -and (Get-Content -Raw stderr.txt) -cnotmatch 'Require tests/unit/bytes.test.lite:\d+\.\.\d+ \[bool\] items.Count > 0') {
            throw "missing assertion source"
        }
    } finally { Pop-Location }
}

if (!$PlanOnly) {
    # Compile an ordinary product in an isolated copy with the deliberately
    # invalid fixture present. No test symbol may enter its input closure.
    $ordinary = Join-Path $run "ordinary"
    Copy-Item -LiteralPath $fixture -Destination $ordinary -Recurse
    $raw = & "$repo/tools/v08/develop.ps1" -Task {
        & $Lite build --project "$ordinary/lite.toml" --target app --profile dev --linker lld --jobs 1 --no-cache --json --json-version 2 |
            Tee-Object -FilePath "$run/ordinary.json"
        if ($LASTEXITCODE -ne 0) { throw "ordinary build failed" }
    }
    $raw | Set-Content "$run/ordinary.json" -Encoding utf8
    if ($raw -match 'std\.test|std\.generator|tests/unit/|utentry') { throw "test contamination" }
    $product = $raw | ConvertFrom-Json
    & $product.output
    if ($LASTEXITCODE -ne 42) { throw "wrong product exit" }
    $built = Invoke-UnitPlan "compiled" $project @("--build","$run/build") ""
    if ($built.snapshot -ne $plan.snapshot -or !(Test-Path $built.output)) { throw "inconsistent build" }
    $src = Get-Content -Raw "$run/build/generated/src/data/utfile0.lite" -Encoding utf8
    if (!$src.Contains("a.Equal(2, 3);") -or !$src.Contains("t.EqualAt(1, a.Next(),")) { throw "assertion identity" }
    foreach ($id in $expected) {
        $exit = 0
        $argList = @()
        if ($id -eq "probe/data/RequireStops") { $exit = 1 }
        if ($id -eq "probe/data/UnexpectedThrow") { $exit = 2 }
        if ($id -eq "probe/data/Identity") { $argList = @("42","0","-","$run/sample.txt") }
        Invoke-UnitCase $built.output $id $exit $argList
    }
    Invoke-UnitCase $built.output "probe/data/Unknown" 3 @()
    if (!(Test-Path "$run/sample.txt")) { throw "missing sample" }
}
if ($Compiler) {
    $flags = @()
    if (!$PlanOnly) { $flags = @("--build","$run/compiler") }
    $real = Invoke-UnitPlan "selfhost" "$repo/selfhost/lite.toml" $flags ""
    $names = @("changes/EditsUseOriginalBytes","fronttests/TreeIsolation","fronttests/Utf8TokenRange/comment",
        "fronttests/Utf8TokenRange/plain","nativetests/DataBounds","nativetests/NativeReturn",
        "semantics.check/RowDoesNotAffectOrdering/ascending","semantics.check/RowDoesNotAffectOrdering/descending",
        "semantics.check/RowDoesNotAffectOrdering/same","semantics.check/StableDiagnosticTies",
        "semantictests/GenericIdentity","semantictests/InvalidPrograms/name",
        "semantictests/InvalidPrograms/ownership","semantictests/InvalidPrograms/typeerror")
    Assert-UnitIds $real @($names | ForEach-Object { "compiler/$_" })
    if (!$PlanOnly) {
        foreach ($id in $real.cases.id) { Invoke-UnitCase $real.output $id 0 @() }
    }
}
"passed" | Set-Content "$run/status.txt"
Write-Output "passed"
