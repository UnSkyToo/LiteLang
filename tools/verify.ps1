# Run from PowerShell 7 on Windows x64. Prerequisite: tools/setup-llvm.ps1.
[CmdletBinding()]
param([switch]$Release)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$work = Join-Path $root "target/v05/release"
$checks = Join-Path $work ("checks-" + [guid]::NewGuid().ToString("N") + ".jsonl")
$jobs = $env:CARGO_BUILD_JOBS
$threads = $env:RUST_TEST_THREADS
$offline = $env:CARGO_NET_OFFLINE

function Invoke-LiteCheck {
    param([string]$Tool, [string[]]$Arguments)
    $start = [DateTimeOffset]::UtcNow
    & $Tool @Arguments | Tee-Object -Variable lines
    $status = $LASTEXITCODE
    [ordered]@{ tool = $Tool; args = $Arguments; start = $start.ToString("o")
        elapsed_ms = [int64]([DateTimeOffset]::UtcNow - $start).TotalMilliseconds
        stdout = [string[]]@($lines)
        exit = $status } | ConvertTo-Json -Compress | Add-Content -LiteralPath $checks -Encoding utf8
    if ($status) { throw "$Tool $Arguments failed ($status)" }
}

Push-Location $root
try {
    $env:CARGO_BUILD_JOBS = "2"
    $env:RUST_TEST_THREADS = "2"
    if ($Release) { $env:CARGO_NET_OFFLINE = "true" }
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

    # The compiler discovers MSVC itself. Direct C tests and the independent
    # relink also need cl, link, dumpbin and the SDK in this shell.
    if ($env:VSCMD_ARG_TGT_ARCH -ne "x64") {
        $locator = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
        $vs = & $locator -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if (!$vs) { throw "Install x64 MSVC Build Tools and Windows SDK" }
        Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
        Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments "-arch=amd64 -host_arch=amd64" | Out-Null
    }
    foreach ($suite in "run","table","platform") {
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
    $profileName = if ($Release) { "release" } else { "debug" }
    $buildArgs = @("build", "--locked", "--bins")
    if ($Release) { $buildArgs += "--release" }
    Invoke-LiteCheck cargo $buildArgs
    $lite = "$root\target\$profileName\lite.exe"
    Invoke-LiteCheck $python @("-I", "$root\tests\v04_provider\check.py", $lite, "--work", $work)
    foreach ($name in "lexer","parser","resolver","checker") {
        Invoke-LiteCheck $lite @("build", "--project", "selfhost/lite.toml", "--target", $name, "--no-gc")
    }
    $checker = "$root\selfhost\.lite\checker\checker.exe"
    Invoke-LiteCheck $checker @("--project", "selfhost/lite.toml", "--all-targets", "--no-gc", "--count-only")
    if ($Release) {
        Invoke-LiteCheck $python @("-I", "$root\tools\release.py", "--checks", $checks,
            "--source-sha256", $sourceHash)
        Invoke-LiteCheck $python @("-I", "$root\tools\check_delivery.py", "--packages")
    } else {
        Invoke-LiteCheck $python @("-I", "$root\tools\parser_conformance.py",
            "--parser", "$root\selfhost\.lite\parser\parser.exe", "--reference", "$root\target\debug\parser-reference.exe",
            "--out", "$work\parser-conformance.json")
        Invoke-LiteCheck $python @("-I", "$root\tools\conformance.py", "--lite", $lite,
            "--lexer", "$root\selfhost\.lite\lexer\lexer.exe", "--reference", "$root\target\debug\lexer-reference.exe",
            "--out", "$work\conformance.json")
        Invoke-LiteCheck $python @("-I", "$root\tools\resolver_conformance.py", "--project", "$root\selfhost\lite.toml",
            "--resolver", "$root\selfhost\.lite\resolver\resolver.exe", "--reference", "$root\target\debug\resolver-reference.exe",
            "--out", "$work\resolver-conformance.json")
        Invoke-LiteCheck $python @("-I", "$root\tools\checker_conformance.py", "--project", "$root\selfhost\lite.toml",
            "--checker", $checker, "--reference", "$root\target\debug\checker-reference.exe",
            "--out", "$work\checker-conformance.json")
    }
} finally {
    $env:CARGO_BUILD_JOBS = $jobs
    $env:RUST_TEST_THREADS = $threads
    $env:CARGO_NET_OFFLINE = $offline
    Pop-Location
}
