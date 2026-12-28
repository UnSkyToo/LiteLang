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
    $python = if ($env:LITE_PYTHON) { $env:LITE_PYTHON } else { "python" }
    Invoke-LiteCheck $python @("-I", "$root\tests\v03_protocol\test_conformance.py")
    if ($Release) {
        Invoke-LiteCheck cargo @("build", "--locked", "--release", "--bins")
        Invoke-LiteCheck "$root\target\release\lite.exe" @("build", "selfhost/lexer.lite", "--no-gc")
        Invoke-LiteCheck "$root\target\release\lite.exe" @("build", "selfhost/parser.lite", "--no-gc")
        Invoke-LiteCheck $python @("-I", "$root\tools\release.py")
    } else {
        Invoke-LiteCheck cargo @("build", "--locked", "--bins")
        $lite = "$root\target\debug\lite.exe"
        Invoke-LiteCheck $lite @("build", "selfhost/lexer.lite", "--no-gc")
        Invoke-LiteCheck $lite @("build", "selfhost/parser.lite", "--no-gc")
        Invoke-LiteCheck $python @("-I", "$root\tools\parser_conformance.py",
            "--parser", "$root\selfhost\parser.exe", "--reference", "$root\target\debug\parser-reference.exe",
            "--out", "$root\target\parser-conformance.json")
        Invoke-LiteCheck $python @("-I", "$root\tools\conformance.py", "--lite", $lite,
            "--lexer", "$root\selfhost\lexer.exe", "--reference", "$root\target\debug\lexer-reference.exe",
            "--out", "$root\target\conformance.json")
    }
} finally {
    Pop-Location
}
