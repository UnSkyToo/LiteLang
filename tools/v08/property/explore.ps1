# Bounded X02 oracle for public syntax v3. The target is an injected syntax
# error in a known historical program. This is not edge-guided exploration.
[CmdletBinding()]
param(
    [string] $SDK = 'target/v08/BOOT/recover/01/C0',
    [string] $Run = [Guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
if ($Run -cnotmatch '^[A-Za-z0-9_-]+$') { throw 'Invalid run name' }
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$parser = (Resolve-Path "$SDK/parser.exe").Path
$seed = (Resolve-Path "$SDK/examples/add.lite").Path
$dir = New-Item -ItemType Directory -Path "$root/target/v08/PV/explore/$Run"
$dir.FullName
Get-FileHash $parser,$seed,$PSCommandPath | ConvertTo-Json > "$dir/inputs.json"
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$base = $utf8.GetString([IO.File]::ReadAllBytes($seed))
if ($base -cnotmatch 'int Main\(\) \{ return Add\(40, 2\); \}') { throw 'Unexpected seed' }
$globalBudget = 10
$trials = [Collections.Generic.List[string]]::new()
$watch = [Diagnostics.Stopwatch]::StartNew()
function Test-ParserInput([string] $Label, [byte[]] $Bytes, [string] $Expected, [int] $Offset) {
    if ($trials.Count -ge $globalBudget -or $Bytes.Length -gt 512) { throw 'Exploration budget exhausted' }
    $trials.Add($Label)
    [IO.File]::WriteAllBytes("$dir/$Label.bin",$Bytes)
    "$Label $($Bytes.Length) $Expected $Offset" | Add-Content "$dir/expected.log"
    $start = [Diagnostics.ProcessStartInfo]::new($parser)
    $start.WorkingDirectory = $dir.FullName
    $start.CreateNoWindow = $true
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.StandardOutputEncoding = $utf8
    $child = [Diagnostics.Process]::Start($start)
    $read = $child.StandardOutput.ReadToEndAsync()
    $child.StandardInput.BaseStream.Write($Bytes,0,$Bytes.Length)
    $child.StandardInput.Close()
    if (!$child.WaitForExit(30000)) {
        $child.Kill($true)
        $child.WaitForExit()
        throw "Timeout at $Label"
    }
    $raw = $read.GetAwaiter().GetResult()
    $code = $child.ExitCode
    $child.Dispose()
    [IO.File]::WriteAllText("$dir/$Label.jsonl",$raw,$utf8)
    "$Label exit=$code" | Add-Content "$dir/observed.log"
    if (!$raw.EndsWith("`n") -or $utf8.GetByteCount($raw) -gt 1048576) { throw "Output at $Label" }
    $events = @($raw.TrimEnd("`n").Split("`n") | ConvertFrom-Json)
    $summary = $events[-1]
    if ($summary.event -ne 'Summary' -or $summary.truncated -ne $false -or $summary.version -ne 3 -or
        $summary.bytes -ne $Bytes.Length) { throw "Incomplete at $Label" }
    $diags = @($events | Where-Object event -EQ 'Diagnostic')
    if ($Expected -eq 'ok') {
        if ($code -ne 0 -or $summary.status -ne 'ok' -or $summary.errors -ne 0 -or $diags.Count) { throw "Unexpected failure at $Label" }
        return $false
    }
    if ($code -ne 1 -or $summary.status -ne 'error' -or $summary.errors -ne 1 -or $diags.Count -ne 1) {
        throw "Wrong failure at $Label"
    }
    $d = $diags[0]
    if ($d.start -ne $Offset -or $d.end -ne $Offset + 1) { throw "Byte interval at $Label" }
    if ($Expected -eq 'invalid_utf8') {
        if ($d.code -ne 'E0000' -or $d.recovery -ne 'stop') { throw "Encoding at $Label" }
        return $false
    }
    if ($d.code -ne 'E0005' -or $d.recovery -ne 'synchronize' -or $d.found -cne $Expected -or
        $d.expected.Count -ne 1 -or $d.expected[0] -cne 'expression' -or $d.skipped.start -ne $Offset - 7 -or
        $d.skipped.end -ne $Offset + 2) { throw "Wrong diagnostic at $Label" }
    return $d.found -ceq '+' -and $utf8.GetString($Bytes).EndsWith("return +; }`n")
}

function Test-Fragment([string] $Label, [string] $Source, [string] $Symbol) {
    $start = $Source.LastIndexOf("return $Symbol;")
    if ($start -lt $Source.IndexOf('int Main()') -or $start -lt 0) { throw 'Lost return in Main' }
    return Test-ParserInput $Label $utf8.GetBytes($Source) $Symbol $utf8.GetByteCount($Source.Substring(0,$start+7))
}

$null = Test-ParserInput 'historical' $utf8.GetBytes($base) 'ok' 0
$bad = $utf8.GetBytes($base)
$bad[0] = 255
$null = Test-ParserInput 'byte' $bad 'invalid_utf8' 0
$null = Test-ParserInput 'token' $utf8.GetBytes($base.Replace('40, 2','0, 2')) 'ok' 0
$prefix = $base.Substring(0,$base.IndexOf('int Main()'))
$decl = 'let n = 7; '
$extra = 'let note = "汉"; '
$best = $prefix + "int Main() { $extra$decl" + "return +; }`n"
if (!(Test-Fragment 'original' $best '+') -or !(Test-Fragment 'reproduce' $best '+')) { throw 'Missing target' }
if (Test-Fragment 'different' $best.Replace('return +;', 'return );') ')') { throw 'Unrelated fault accepted' }
foreach ($piece in $prefix,$extra,$decl) {
    $candidate = $best.Replace($piece,'')
    if ($utf8.GetByteCount($candidate) -ge $utf8.GetByteCount($best)) { throw 'No decrease' }
    if (Test-Fragment "delete$($trials.Count)" $candidate '+') { $best = $candidate }
}
if ($best -cne "int Main() { return +; }`n" -or !(Test-Fragment 'replay' $best '+')) { throw 'Replay mismatch' }
"attempts=$($trials.Count) budget=$globalBudget best_bytes=$($utf8.GetByteCount($best)) elapsed_ms=$($watch.ElapsedMilliseconds)" |
    Tee-Object "$dir/result.log"
