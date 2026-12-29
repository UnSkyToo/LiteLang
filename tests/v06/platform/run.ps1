#requires -Version 7.0
# Run against the current seed and independent checker. Supply -Native to
# require the same native callers through the independent backend as well.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Lite,
    [Parameter(Mandatory)][string]$Checker,
    [string]$Native,
    [string]$Work = "$PSScriptRoot/../../../target/v06/platform"
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$Lite = (Resolve-Path -LiteralPath $Lite).Path
$Checker = (Resolve-Path -LiteralPath $Checker).Path
if ($Native) { $Native = (Resolve-Path -LiteralPath $Native).Path }
$dir = New-Item -ItemType Directory -Path (Join-Path $Work ("run-" + [guid]::NewGuid().ToString('N')))
Write-Host "Evidence $($dir.FullName)"
$cases = [ordered]@{
    binary = ''
    files = 'env.cwd fs.list fs.publish fs.read fs.remove fs.write'
    process = 'env.args env.cwd env.read process.run'
    forged = 'E0604 RawCommit'
    construct = 'E0604 FileWriter'
    private = 'E0604 Handle'
    borrow = 'E0204 writer'
    reuse = 'E0205 writer'
}
Push-Location -LiteralPath $dir.FullName
try {
    foreach ($case in $cases.Keys) {
        $file = "$case.lite"
        Copy-Item -LiteralPath "$PSScriptRoot/$file" -Destination $file
        $expect = $cases[$case]
        $negative = $expect.StartsWith('E')
        $exit = [int]$negative
        & $Lite check $file --no-gc --json > "$case.seed.json"
        if ($LASTEXITCODE -ne $exit) { throw "seed check $case" }
        $seed = Get-Content -Raw "$case.seed.json" | ConvertFrom-Json
        & $Checker --no-gc $file > "$case.events.jsonl"
        if ($LASTEXITCODE -ne $exit) { throw "checker $case" }
        & $Checker --no-gc --count-only $file > "$case.count.jsonl"
        if ($LASTEXITCODE -ne $exit) { throw "count-only $case" }
        $lines = Get-Content "$case.events.jsonl"
        if ($lines[-1] -cne (Get-Content -Raw "$case.count.jsonl").TrimEnd()) {
            throw "summary disagreement $case"
        }
        $events = $lines | ConvertFrom-Json
        $summary = $events[-1]
        if ($summary.event -cne 'Summary' -or $summary.errors -ne $exit -or $summary.truncated) {
            throw "incomplete checker summary $case"
        }
        if ($negative) {
            $code, $token = $expect.Split(' ')
            $text = Get-Content -Raw $file
            $start = [Text.Encoding]::UTF8.GetByteCount($text.Substring(0, $text.LastIndexOf($token)))
            $end = $start + $token.Length
            $issue = $events | Where-Object event -CEQ Diagnostic
            if ($issue.code -cne $code -or $issue.file -cne $file -or
                $issue.start -ne $start -or $issue.end -ne $end) { throw "checker diagnostic $case" }
            $reports = @($seed)
            if ($Native) {
                & $Native build $file --no-gc --test-runtime --no-cache --json --json-version 2 > "$case.native.build.json"
                if ($LASTEXITCODE -ne 1) { throw "native source rejection $case" }
                $report = Get-Content -Raw "$case.native.build.json" | ConvertFrom-Json
                if ($report.backend -cne 'selfhost' -or $report.status -cne 'source_error' -or
                    $report.publication -cne 'not_published') { throw "native rejection state $case" }
                $reports += $report
            }
            foreach ($report in $reports) {
                if ($report.diagnostics.Count -ne 1) { throw "diagnostic count $case" }
                $item = $report.diagnostics[0]
                if ($item.code -cne $code -or $item.primary.file -cne $file -or
                    $item.primary.start -ne $start -or $item.primary.end -ne $end) {
                    throw "build diagnostic $case"
                }
                if ($item.related.Count -ne $issue.related.Count) { throw "related count $case" }
                for ($i = 0; $i -lt $issue.related.Count; ++$i) {
                    foreach ($field in 'file', 'start', 'end') {
                        if ($item.related[$i].$field -cne $issue.related[$i].$field) {
                            throw "related location $case"
                        }
                    }
                }
            }
            continue
        }
        $text = Get-Content -Raw $file
        $main = [Text.Encoding]::UTF8.GetByteCount($text.Substring(0, $text.LastIndexOf('Main(')))
        $entry = @($events | Where-Object {
            $_.event -ceq 'Effects' -and $_.file -ceq $file -and $_.start -eq $main
        })
        if ($entry.Count -ne 1 -or $entry[0].requires_gc -or $entry[0].status -cne 'known' -or
            ($entry[0].effects -join ' ') -cne $expect -or ($seed.effects -join ' ') -cne $expect) {
            throw "effects $case"
        }
        foreach ($backend in @('seed', 'native')) {
            if ($backend -eq 'native' -and !$Native) { continue }
            $stem = "$case.$backend"
            if ($backend -eq 'seed') {
                & $Lite build $file --no-gc --test-runtime --json > "$stem.build.json"
                if ($LASTEXITCODE) { throw "build $stem" }
                $exe = (Resolve-Path -LiteralPath "$case.exe").Path
            } else {
                & $Native build $file --no-gc --test-runtime --no-cache --json --json-version 2 > "$stem.build.json"
                if ($LASTEXITCODE) { throw "build $stem" }
                $report = Get-Content -Raw "$stem.build.json" | ConvertFrom-Json
                $exe = $report.output
                if (!$report.ok -or $report.backend -cne 'selfhost' -or $report.publication -cne 'published' -or
                    ![IO.Path]::IsPathFullyQualified($exe) -or $exe -cne $report.artifacts.exe) {
                    throw "missing publication $stem"
                }
                $published = Get-Content -LiteralPath $report.manifest -Raw | ConvertFrom-Json
                if (!$report.generation -or $published.generation -cne $report.generation -or
                    $published.output -cne $exe -or $published.snapshot -cne $report.snapshot -or
                    ($report.phases.stage -join ' ') -cne 'opt llc link' -or
                    ($report.phases.exit -join ' ') -cne '0 0 0') { throw "build stages or generation $stem" }
                foreach ($part in 'exe','ir','object','map','instances') {
                    $path = $published.artifacts.$part
                    if ($path -cne $report.artifacts.$part -or
                        $published.sha256.$part -cne $report.sha256.$part -or
                        (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $report.sha256.$part) {
                        throw "artifact digest $stem $part"
                    }
                }
            }
            $cwd = New-Item -ItemType Directory -Path "$stem work 中文"
            Push-Location -LiteralPath $cwd.FullName
            try {
                & $exe > "../$stem.stdout" 2> "../$stem.stderr"
                $result = $LASTEXITCODE
                if ($result -ne 0 -or (Get-ChildItem -Force) -or
                    (Get-Item "../$stem.stdout").Length -ne 0 -or
                    (Get-Content -Raw "../$stem.stderr") -cnotmatch '^lite:alloc calls=\d+ live=0\s*$') {
                    throw "native result $stem exit $result"
                }
            } finally { Pop-Location }
        }
    }
    Write-Host "Passed $($cases.Count) platform cases (independent backend enabled = $([bool]$Native))"
} finally { Pop-Location }
