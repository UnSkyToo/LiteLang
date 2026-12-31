#requires -Version 7.0
# Only public members. Compiler, SDK and runtime sources are frozen by inputs.ps1.
[CmdletBinding()]
param([string]$Source = (Get-Item "$PSScriptRoot/../../..").FullName)
$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath $Source).FullName
$files = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
foreach ($name in 'AGENTS.md','bootstrap/README.md','bootstrap/switch.ps1','bootstrap/L0.txt',
                  'selfhost/lite.test.toml','selfhost/lite.arch.toml','selfhost/lite.quality.toml',
                  'tools/setup-runtime.ps1','tools/toolchain/common.ps1',
                  'tests/checker/protocol.md','tests/v03_protocol/nodes.txt','tests/v03_protocol/nodes-v2.txt',
                  'tests/v03_protocol/nodes-v3.txt','tests/v08/syntax-events/nodes-v4.txt',
                  'tests/v03/main.lite','tests/v03/sum.lite','tests/v03/ast.lite',
                  'tests/v04_language/lookup.lite','tests/v04_language/report.lite','tools/v07/b/switch.ps1') {
    [void]$files.Add($name)
}
# Follow only explicit registrations. The current corpus lives in registered
# cases and std/generator.lite. Never discover tests or fixtures by extension.
$section = ''
foreach ($raw in [IO.File]::ReadAllLines("$root/selfhost/lite.test.toml")) {
    $line = $raw.Split('#',2)[0].Trim()
    if (!$line) { continue }
    if ($line -cmatch '^\[([a-z]+)\]$') { $section = $Matches[1]; continue }
    if ($section -cin 'test','retry','resources') { continue }
    if ($section -cnotin 'unit','integration','regression','bench','support' -or
        $line -cnotmatch '^"([a-z][a-z0-9_./]+\.lite)"\s*=\s*"[a-z][a-z0-9_.]*"$') {
        throw "Invalid test registration $line"
    }
    $relative = $Matches[1]
    if (!$relative.StartsWith("$section/") -or $relative.Contains('..') -or
        $relative -match '(^|/)(private|holdout|variant|answers?|oracle)(/|$)' -or
        !$files.Add("selfhost/tests/$relative")) { throw "Unsafe or duplicate test $relative" }
}
function Add-PublicTree([string]$tree) {
    foreach ($file in Get-ChildItem -LiteralPath "$root/$tree" -Force) {
        if ($file.Name -in '.lite','holdout','private','variant','answer','answers','oracle','target','dist') { continue }
        if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected reparse point $file" }
        if ($file.PSIsContainer) { Add-PublicTree "$tree/$($file.Name)"; continue }
        $name = [IO.Path]::GetRelativePath($root,$file.FullName).Replace('\','/')
        if ($name -eq 'knowledge/manifest.json') { continue }
        if ($tree.StartsWith('tests/') -and $file.Extension -cnotin '.lite','.toml') { continue }
        if ($file.Extension -cin '.md','.json','.jsonl','.lite','.toml','.txt') { [void]$files.Add($name) }
    }
}
foreach ($tree in 'docs','examples','knowledge','tests/fixtures/v03','tests/fixtures/v04/selfhost',
                  'tests/fixtures/v04/std','tests/fixtures/v04/controls') { Add-PublicTree $tree }
$files
