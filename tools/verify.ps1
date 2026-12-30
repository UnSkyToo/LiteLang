# Windows x64 verification side only. The offline startup path is bootstrap/rebuild.ps1.
[CmdletBinding()]
param([switch]$Release, [string]$Evidence, [string]$Preview)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$work = Join-Path $root ("target/v07/G/checks/" + [guid]::NewGuid().ToString("N"))
if ($Evidence) { $Evidence = (Resolve-Path -LiteralPath $Evidence).Path }
$checks = Join-Path $work "checks.jsonl"
$jobs = $env:CARGO_BUILD_JOBS
$threads = $env:RUST_TEST_THREADS
$offline = $env:CARGO_NET_OFFLINE

function Invoke-LiteCheck {
    param([string]$Tool, [string[]]$Arguments)
    $start = [DateTimeOffset]::UtcNow
    $stderr = Join-Path $work ([guid]::NewGuid().ToString("N") + ".stderr")
    & $Tool @Arguments 2> $stderr | Tee-Object -Variable lines
    $status = $LASTEXITCODE
    if ((Get-Item -LiteralPath $stderr).Length) {
        [Console]::Error.Write([IO.File]::ReadAllText($stderr))
    }
    [ordered]@{ tool = $Tool; args = $Arguments; start = $start.ToString("o")
        elapsed_ms = [int64]([DateTimeOffset]::UtcNow - $start).TotalMilliseconds
        stdout = [string[]]@($lines); stderr_file = $stderr
        exit = $status } | ConvertTo-Json -Compress | Add-Content -LiteralPath $checks -Encoding utf8
    if ($status) { throw "$Tool $Arguments failed ($status)" }
}

Push-Location $root
try {
    $env:CARGO_BUILD_JOBS = "2"
    $env:RUST_TEST_THREADS = "2"
    if ($Release) { $env:CARGO_NET_OFFLINE = "true" }
    . "$PSScriptRoot/toolchain/common.ps1"
    Enter-LiteMsvc | Out-Null
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    Write-Host "Verification log $checks"
    $python = if ($env:LITE_PYTHON) { $env:LITE_PYTHON } else { "python" }
    if ($Release) {
        Invoke-LiteCheck $python @("-I", "$root\tools\history_v04.py", "--reports")
        $snapshot = Invoke-LiteCheck $python @("-I", "$root\tools\check_delivery.py")
        $snapshot
        $sourceHash = ($snapshot | ConvertFrom-Json).repository.sources_sha256
    }
    Invoke-LiteCheck cargo @("fmt", "--all", "--", "--check")
    Invoke-LiteCheck cargo @("clippy", "--locked", "--all-targets", "--", "-D", "warnings")
    Invoke-LiteCheck cargo @("test", "--locked")
    Invoke-LiteCheck cargo @("test", "--locked", "--all-targets", "--", "--include-ignored")

    if ($Release) {
        Invoke-LiteCheck "$PSHOME\pwsh.exe" @("-NoProfile", "-File", "$root\tests\toolchain06\run.ps1", "-RebuildRuntime")
    }
    foreach ($suite in "run","table","platform","process","write") {
        Invoke-LiteCheck "$PSHOME\pwsh.exe" @("-NoProfile", "-File", "$root\runtime\tests\$suite.ps1",
            "-OutDir", "$work\runtime-$suite")
    }
    Invoke-LiteCheck $python @("-I", "$root\tools\embed_std.py", "--check")
    Invoke-LiteCheck $python @("-I", "$root\tests\v03_protocol\test_conformance.py")
    Invoke-LiteCheck $python @("-I", "$root\tests\v04_protocol\test_conformance.py")
    Invoke-LiteCheck $python @("-I", "$root\tools\checker_conformance.py", "--self-test",
        "--project", "$root\selfhost\lite.toml")
    Invoke-LiteCheck $python @("-I", "$root\tests\checker\bench\test_bench.py")
    Invoke-LiteCheck $python @("-I", "$root\tests\ai_v05\test_protocol.py")
    Invoke-LiteCheck $python @("-I", "$root\tools\checker_hand.py", "--self-test")
    foreach ($suite in "delivery","events","diff","bootstrap","measure") {
        Invoke-LiteCheck $python @("-I", "$root\tests\v06\$suite\test_$suite.py")
    }
    $profileName = if ($Release) { "release" } else { "debug" }
    $buildArgs = @("build", "--locked", "--bins")
    if ($Release) { $buildArgs += "--release" }
    Invoke-LiteCheck cargo $buildArgs
    $ref = "$root\target\$profileName"
    Invoke-LiteCheck $python @("-I", "$root\tests\v04_provider\check.py", "$ref\lite.exe", "--work", $work)
    if (!$Preview) { $Preview = "$root\dist\preview-0.7.0" }
    $kit = (Get-Item -LiteralPath $Preview).FullName
    $lite = Join-Path $kit 'lite.exe'
    $checker = Join-Path $kit 'checker.exe'
    foreach ($name in "lite","native") {
        $version = Invoke-LiteCheck (Join-Path $kit "$name.exe") @("--version")
        if ($version -cne "$name 0.7.0") { throw "Wrong preview $version" }
        Write-Host $version
    }
    Invoke-LiteCheck $python @("-I", "-B", "$root\tools\v07\g\smoke.py", "--bin", $kit, "--source", $root)
    foreach ($name in "lexer","parser","resolver","checker","native","lite") {
        Invoke-LiteCheck $checker @("--project", "selfhost/lite.toml", "--target", $name, "--no-gc", "--count-only")
    }
    Invoke-LiteCheck $checker @("--project", "selfhost/lite.toml", "--all-targets", "--no-gc", "--count-only")
    Invoke-LiteCheck $lite @("check", "--project", "selfhost/lite.toml", "--all-targets", "--no-gc")
    Invoke-LiteCheck $lite @("verify", "--mir", "--json")
    Invoke-LiteCheck $python @("-I", "$root\tools\parser_conformance.py",
        "--parser", "$kit\parser.exe", "--reference", "$ref\parser-reference.exe",
        "--protocol", "3", "--out", "$work\parser-conformance.json")
    Invoke-LiteCheck $python @("-I", "$root\tools\conformance.py", "--lite", $lite,
        "--lexer", "$kit\lexer.exe", "--reference", "$ref\lexer-reference.exe",
        "--stress", "--out", "$work\conformance.json")
    Invoke-LiteCheck $python @("-I", "$root\tools\resolver_conformance.py", "--project", "$root\selfhost\lite.toml",
        "--resolver", "$kit\resolver.exe", "--reference", "$ref\resolver-reference.exe",
        "--out", "$work\resolver-conformance.json")
    Invoke-LiteCheck $python @("-I", "$root\tools\checker_conformance.py", "--project", "$root\selfhost\lite.toml",
        "--checker", $checker, "--reference", "$ref\checker-reference.exe",
        "--out", "$work\checker-conformance.json")
    Invoke-LiteCheck $python @("-I", "$root\tools\v06_events.py", "--reports", $work,
        "--out", "$work\events-current.json")
    if ($Release) {
        $end = Invoke-LiteCheck $python @("-I", "$root\tools\check_delivery.py")
        if (($end | ConvertFrom-Json).repository.sources_sha256 -cne $sourceHash) { throw 'Repository changed during verification' }
        if ($Evidence) {
            Invoke-LiteCheck $python @("-I", "-B", "$root\tools\release07\seal.py",
                "--checks", $checks, "--evidence", $Evidence, "--source-sha256", $sourceHash)
        } elseif ($PSBoundParameters.ContainsKey('Preview')) {
            Write-Host "Preview verified. Both ZIPs and the acceptance index require a separate check."
        } else {
            Invoke-LiteCheck $python @("-I", "$root\tools\check_delivery.py", "--packages")
        }
    }
} finally {
    $env:CARGO_BUILD_JOBS = $jobs
    $env:RUST_TEST_THREADS = $threads
    $env:CARGO_NET_OFFLINE = $offline
    Pop-Location
}
