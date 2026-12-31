# Independent X01/X03 development audit. Never edits the source tree under test.
[CmdletBinding()]
param(
    [string] $SDK = 'target/v08/BOOT/recover/01/C0',
    [string] $Run = [Guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
if ($Run -cnotmatch '^[A-Za-z0-9_-]+$') { throw 'Invalid run name' }
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$lite = (Resolve-Path "$SDK/lite.exe").Path
$output = New-Item -ItemType Directory -Path "$root/target/v08/PV/order/$Run"
$output.FullName
$path = "$root/selfhost/src/semantics/check/report_order.lite"
$merge = "$root/selfhost/src/semantics/merge/merge.lite"
$model = "$root/tests/v08/property/order.lite"
Get-FileHash $lite,$path,$merge,$model,$PSCommandPath | ConvertTo-Json > "$output/inputs.json"
$raw = Get-Content -Raw -Encoding UTF8 $path
$first = $raw.IndexOf('type ReportKey')
$limit = $raw.IndexOf('List<ReportKey> ReportIssues')
$lower = $raw.IndexOf('int ReportLowerBound')
$end = $raw.IndexOf('void ReportDiagnostics')
if ($first -lt 0 -or $limit -le $first -or $lower -le $limit -or $end -le $lower) { throw 'Unexpected report source' }
$source = "import semantics.merge;`n" + $raw.Substring($first,$limit-$first) + $raw.Substring($lower,$end-$lower)
$cases = @(
    @('control','','',0,0),
    @('right','Start < body.End','Start <= body.End',0,42),
    @('direction','a.Start < b.Start','a.Start > b.Start',41,41),
    @('equal','a.End < b.End','a.End <= b.End',0,44),
    @('short','Path && errors[begin]','Path || errors[begin]',0,42),
    @('equivalent','errors.Count == 0','errors.Count <= 0',0,0),
    @('invalid','a.File != b.File','a.File < b.File',-1,-1),
    @('reserved','a.Code != b.Code','a.Code == b.Code',0,45)
)
$cases | ConvertTo-Json > "$output/expected.json"
$errors = 0
foreach ($case in $cases) {
    $name,$before,$after,$weak,$strong = $case
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $dir = New-Item -ItemType Directory -Path "$output/$name"
    New-Item -ItemType Directory -Path "$dir/src/main","$dir/src/semantics/merge" | Out-Null
    Copy-Item -LiteralPath $merge -Destination "$dir/src/semantics/merge/merge.lite"
    Copy-Item -LiteralPath $model -Destination "$dir/src/main/order.lite"
    $body = $source
    if ($before) {
        if ($source.IndexOf($before) -lt 0 -or $source.IndexOf($before) -ne $source.LastIndexOf($before)) { throw $name }
        $body = $source.Replace($before,$after)
    }
    $body | Set-Content -NoNewline -Encoding utf8NoBOM "$dir/src/main/report.lite"
    @'
[project]
name = "order"
source = "src"

[targets]
order = "main"
'@ | Set-Content -Encoding utf8NoBOM "$dir/lite.toml"
    $manifest = "$dir/lite.toml"
    $result = & $lite build --project $manifest --target order --no-gc --no-cache --json 2> "$dir/stderr.log" |
        Tee-Object "$dir/build.json" | ConvertFrom-Json
    $code = $LASTEXITCODE
    $observed = @()
    if ($code -eq 0) {
        foreach ($mode in 'weak','strong') {
            $options = @()
            if ($mode -eq 'weak') { $options += 'weak' }
            $child = [Diagnostics.ProcessStartInfo]::new($result.output)
            $child.WorkingDirectory = $dir.FullName
            $child.CreateNoWindow = $true
            $child.UseShellExecute = $false
            $child.RedirectStandardOutput = $true
            foreach ($option in $options) { $child.ArgumentList.Add($option) }
            $p = [Diagnostics.Process]::Start($child)
            if (!$p.WaitForExit(30000)) {
                $p.Kill($true)
                $p.WaitForExit()
                $observed += 'timeout'
            } else { $observed += $p.ExitCode }
            $p.StandardOutput.ReadToEnd() | Set-Content -NoNewline "$dir/$mode.log"
            $p.Dispose()
        }
    } elseif ($name -eq 'invalid' -and $code -eq 1 -and $result.diagnostics.Count -eq 1 -and
              $result.diagnostics[0].code -eq 'E0104' -and $result.diagnostics[0].phase -eq 'type' -and
              $result.diagnostics[0].reason -eq 'invalid_operands' -and
              $result.diagnostics[0].primary.file -eq 'src/main/report.lite') {
        $observed = @(-1,-1)
    } else {
        & $lite check --project $manifest --target order --json > "$dir/check.json"
        $observed = @('blocked','blocked')
    }
    $ok = $observed[0] -eq $weak -and $observed[1] -eq $strong
    if (!$ok) { $errors += 1 }
    "$name weak=$($observed[0]) strong=$($observed[1]) expected=$weak,$strong verified=$ok elapsed_ms=$($watch.ElapsedMilliseconds)" |
        Tee-Object -Append "$output/results.log"
    if ($name -eq 'control' -and !$ok) { break }
}
if ($errors) { throw "See $output/results.log" }
