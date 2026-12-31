#requires -Version 7.4
# Check real core responses, including a blocked operation. The fixture
# project is copied into an isolated directory before any command is run.
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$install = (Resolve-Path -LiteralPath $Kit).Path
$fixtures = (Resolve-Path "$PSScriptRoot/../../../tests/v08/codec").Path
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
foreach ($name in 'before','after') {
    Copy-Item "$fixtures/x06" "$dir/$name" -Recurse
}
$request = [IO.File]::ReadAllText("$fixtures/request.json").Replace('selfhost/lite.toml','after/lite.toml').Replace('syntax.scanner.Next','model.Ticket')
[IO.File]::WriteAllText("$dir/request.json",$request,[Text.UTF8Encoding]::new($false))
Push-Location $dir
try {
    & "$install/lite.exe" agent plan --request request.json --json > plan.json 2> plan.err
    if ($LASTEXITCODE -ne 1) { throw 'expected a blocked plan' }
    & "$install/lite.exe" quality --compare before/lite.toml --project after/lite.toml --json > quality.json 2> quality.err
    if ($LASTEXITCODE -ne 1) { throw 'expected incomplete proof of quality' }
    foreach ($name in 'plan','quality') {
        & "$install/codec.exe" roundtrip "$name.json" > "$name.canonical.json" 2> "$name.read.err"
        if ($LASTEXITCODE -ne 0) { throw "failed to decode $name" }
        & "$install/codec.exe" roundtrip "$name.canonical.json" > "$name.second.json" 2> "$name.second.err"
        if ($LASTEXITCODE -ne 0 -or (Get-FileHash "$name.canonical.json").Hash -cne (Get-FileHash "$name.second.json").Hash) {
            throw "unstable $name"
        }
    }
    $plan = Get-Content plan.canonical.json -Raw | ConvertFrom-Json
    $quality = Get-Content quality.canonical.json -Raw | ConvertFrom-Json
    if ($plan.status -cne 'blocked' -or $plan.resolution -cne 'resolved' -or
        $plan.result.writeEligible -ne $false -or $plan.result.blockedBy -cnotcontains 'public_change_forbidden') {
        throw 'public change protection missing'
    }
    if ($quality.ok -ne $false -or !$quality.staticOnly -or $quality.release -cne 'blocked' -or
        $quality.gaps -cnotcontains 'behavior') { throw 'quality evidence gap missing' }
    Write-Output 'plan and quality responses preserved'
} finally { Pop-Location }
