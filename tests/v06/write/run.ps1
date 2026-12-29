# Run after building the current compiler and runtime.
param(
    [string]$Lite = "$PSScriptRoot\..\..\..\target\debug\lite.exe",
    [string]$Native,
    [ValidateSet('msvc', 'lld')][string]$Linker = 'msvc',
    [string]$OutDir = "$PSScriptRoot\..\..\..\target\v06\fs"
)
$ErrorActionPreference = 'Stop'
$Lite = (Resolve-Path -LiteralPath $Lite).Path
if ($Native) { $Native = (Resolve-Path -LiteralPath $Native).Path }
$run = New-Item -ItemType Directory -Path (Join-Path $OutDir ("children-" + [guid]::NewGuid()))
Write-Output "Evidence $($run.FullName)"
Copy-Item -LiteralPath "$PSScriptRoot\children.lite" -Destination $run.FullName
Push-Location -LiteralPath $run.FullName
try {
    & $Lite check children.lite --no-gc --json > check.json
    if ($LASTEXITCODE) { throw 'check failed' }
    $check = Get-Content check.json -Raw | ConvertFrom-Json
    if (!$check.ok -or $check.requires_gc -or ($check.effects -join ' ') -cne
        'env.args env.cwd env.read fs.list fs.publish fs.read fs.remove fs.write process.run') {
        throw 'unexpected effects'
    }
    if ($Native) {
        & $Native build children.lite --no-gc --test-runtime --linker $Linker --no-cache --json --json-version 2 > build.json
        if ($LASTEXITCODE) { throw 'native build failed' }
        $build = Get-Content -Raw build.json | ConvertFrom-Json
        if (!$build.ok -or $build.publication -cne 'published' -or $build.backend -cne 'selfhost' -or
            $build.config.linker -cne $Linker) { throw 'unexpected native publication' }
        $exe = $build.output
    } else {
        & $Lite build children.lite --no-gc --test-runtime --json > build.json
        if ($LASTEXITCODE) { throw 'seed build failed' }
        $exe = (Resolve-Path -LiteralPath children.exe).Path
    }
    $cwd = New-Item -ItemType Directory -Path '父目录 😀'
    $sentinel = Join-Path $cwd.FullName 'current.txt'
    [IO.File]::WriteAllText($sentinel, 'unchanged')
    Push-Location -LiteralPath $cwd.FullName
    try {
        & $exe > ..\stdout 2> ..\stderr
        $status = $LASTEXITCODE
        $status | Set-Content -LiteralPath ..\exit
        if ($status -ne 0 -or (Get-Item ..\stdout).Length -or
            (Get-Content -Raw ..\stderr) -cnotmatch '\Alite:alloc calls=\d+ live=0\r?\n\z' -or
            [IO.File]::ReadAllText($sentinel) -cne 'unchanged' -or
            @(Get-ChildItem -Force).Count -ne 1) { throw "child test failed ($status)" }
        Write-Output 'Cross-process contention, generation and cleanup passed.'
    } finally { Pop-Location }
} finally { Pop-Location }
