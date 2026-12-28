# Run from PowerShell 7 on Windows x64. Prerequisite: tools/setup-llvm.ps1.
[CmdletBinding()]
param([switch]$Release)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

function Invoke-LiteCheck {
    param([string]$Tool, [string[]]$Arguments)
    & $Tool @Arguments
    if ($LASTEXITCODE) { throw "$Tool $Arguments failed ($LASTEXITCODE)" }
}

Push-Location $root
try {
    Invoke-LiteCheck cargo @("fmt", "--all", "--", "--check")
    Invoke-LiteCheck cargo @("clippy", "--locked", "--all-targets", "--", "-D", "warnings")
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
    & "$root\runtime\tests\run.ps1"
    & "$root\runtime\tests\table.ps1"
    & "$root\runtime\tests\platform.ps1"
    $python = if ($env:LITE_PYTHON) { $env:LITE_PYTHON } else { "python" }
    Invoke-LiteCheck $python @("-I", "$root\tools\embed_std.py", "--check")
    Invoke-LiteCheck $python @("-I", "$root\tests\v03_protocol\test_conformance.py")
    Invoke-LiteCheck $python @("-I", "$root\tests\v04_protocol\test_conformance.py")
    $profileName = if ($Release) { "release" } else { "debug" }
    $buildArgs = @("build", "--locked", "--bins")
    if ($Release) { $buildArgs += "--release" }
    Invoke-LiteCheck cargo $buildArgs
    $lite = "$root\target\$profileName\lite.exe"
    Invoke-LiteCheck $python @("-I", "$root\tests\v04_provider\check.py", $lite)
    foreach ($name in "lexer","parser","resolver") {
        Invoke-LiteCheck $lite @("build", "--project", "selfhost/lite.toml", "--target", $name, "--no-gc")
    }
    if ($Release) {
        Invoke-LiteCheck $python @("-I", "$root\tools\release.py")
        Invoke-LiteCheck $python @("-I", "$root\tools\check_delivery.py", "--packages")
    } else {
        Invoke-LiteCheck $python @("-I", "$root\tools\parser_conformance.py",
            "--parser", "$root\selfhost\.lite\parser\parser.exe", "--reference", "$root\target\debug\parser-reference.exe",
            "--out", "$root\target\parser-conformance.json")
        Invoke-LiteCheck $python @("-I", "$root\tools\conformance.py", "--lite", $lite,
            "--lexer", "$root\selfhost\.lite\lexer\lexer.exe", "--reference", "$root\target\debug\lexer-reference.exe",
            "--out", "$root\target\conformance.json")
        Invoke-LiteCheck $python @("-I", "$root\tools\resolver_conformance.py", "--project", "$root\selfhost\lite.toml",
            "--resolver", "$root\selfhost\.lite\resolver\resolver.exe", "--reference", "$root\target\debug\resolver-reference.exe",
            "--out", "$root\target\resolver-conformance.json")
    }
} finally {
    Pop-Location
}
