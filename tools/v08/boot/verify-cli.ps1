#requires -Version 7.2
# Independent CLI regression. Each run gets a fresh directory and project lock.
# Before reproduces the S03 failure. Guard never authorizes a build.
# Lexer, Full and Repro are separate scheduled runs (Repro uses two jobs).
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Kit,
    [Parameter(Mandatory)][ValidatePattern('^[a-f0-9]{64}$')][string]$Inventory,
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][ValidateSet('Before','Guard','Lexer','Full','Repro')][string]$Mode,
    [string]$InputProbe, [string]$ProbeHash
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$base = (Get-Item -LiteralPath $Kit).FullName
$out = (New-Item -ItemType Directory -Path $Destination).FullName
$result = [ordered]@{inventory=$Inventory; mode=$Mode; status='incomplete'; cases=[ordered]@{}}
function Confirm-File([string]$Path, [string]$Pin) {
    if (!$Pin -or (Get-FileHash -LiteralPath $Path).Hash -ne $Pin) { throw "Unapproved $Path" }
}
function Copy-Input([string]$Name) {
    $src = Join-Path $base $Name
    $dst = Join-Path $out $Name
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst))
    [IO.File]::Copy($src,$dst,$false)
    Confirm-File $dst $pins[$Name]
}
function Test-Inputs([string]$Label, [string]$Expected, [string]$Key='', [string]$Text='', [switch]$Absent) {
    if ($Key) {
        $path = Join-Path $out $Key
        if (!$Absent) { [IO.File]::WriteAllText($path,$Text) }
    }
    $result.cases[$Label] = [ordered]@{expected=$Expected; actual=$null}
    $response = Invoke-Lite07Process -Exe $verify -Argv $command -Cwd $project -Log "$out/$Label" -Vars $vars -Expected 2 -Timeout 60
    $data = $response | ConvertFrom-Json -AsHashtable
    $result.cases[$Label].actual = $data.reason
    if ($data.status -cne 'failed' -or $data.ok -or $data.complete -or $data.full_bootstrap -or
        $data.step -cne 'inputs' -or $data.evidence -or $data.report -or $data.verified_targets.Count -or
        $data.reason -cne $Expected -or (Get-Item "$out/$Label/stderr").Length) {
        throw "Wrong rejection $Label ($($data.reason))"
    }
    Confirm-File "$project/lite.toolchain.lock" $result.lock
    if ($Key) {
        if (!$Absent) { [IO.File]::Move($path,"$out/$Label/rejected.lite") }
        if ($pins.ContainsKey($Key)) { Copy-Input $Key }
    }
}
try {
    Confirm-File "$base/SHA256SUMS" $Inventory
    $pins = @{}
    foreach ($line in [IO.File]::ReadAllLines("$base/SHA256SUMS")) {
        if ($line -cnotmatch '^([0-9a-f]{64})  ([a-zA-Z0-9._/-]+)$' -or $Matches[2] -match '(^/|//|\.\.)') {
            throw 'Invalid SDK inventory'
        }
        $pins.Add($Matches[2],$Matches[1])
    }
    foreach ($name in $pins.Keys) { Confirm-File (Join-Path $base $name) $pins[$name] }
    . "$base/tools/v07/g/process.ps1"
    $spec = Get-Content -Raw -LiteralPath "$base/bootstrap/source.json" | ConvertFrom-Json -AsHashtable
    $result.source = $pins['bootstrap/source.json']
    foreach ($name in $spec.files.Keys) {
        if ($name.StartsWith('selfhost/src/') -or $name.StartsWith('std/') -or
            $name -cin 'selfhost/lite.toml','bootstrap/modules.txt','bootstrap/embed.lite') {
            if ($spec.files[$name] -cne $pins[$name]) { throw "Wrong source $name" }
            Copy-Input $name
        }
    }
    $table = 'selfhost/src/semantics/builtin/sources.lite'
    if ($pins[$table] -cne $spec.generated) { throw 'Wrong reference table' }
    if ($Mode -ne 'Full') { Copy-Input $table }
    $project = "$out/selfhost"
    $lite = "$base/lite.exe"
    $verify = $lite
    if ($InputProbe -or $ProbeHash) {
        if ($Mode -ne 'Guard') { throw 'Input probe cannot authorize a build' }
        Confirm-File $InputProbe $ProbeHash
        $verify = (Get-Item -LiteralPath $InputProbe).FullName
        $result.probe = $ProbeHash
    }
    $x86 = [Environment]::GetFolderPath('ProgramFilesX86')
    $vc = "$x86\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC\$($spec.platform.msvc)\lib\x64"
    $sdk = "$x86\Windows Kits\10\Lib\$($spec.platform.sdk)"
    $vars = @{LIB="$vc;$sdk\ucrt\x64;$sdk\um\x64"; LITE_TOOLCHAIN="$base\toolchain"}
    $lock = Invoke-Lite07Process -Exe $lite -Argv @('toolchain','lock','--linker','lld','--json') -Cwd $project -Log "$out/lock" -Vars $vars | ConvertFrom-Json -AsHashtable
    if (!$lock.ok -or $lock.lite -cne $pins['lite.exe'] -or $lock.native -cne $pins['native.exe']) { throw 'Wrong builder pair' }
    $result.lock = $lock.sha256
    Confirm-File "$project/lite.toolchain.lock" $result.lock
    $stage = if ($Mode -eq 'Lexer') { 'lexer' } else { 'full' }
    $command = @('verify','--bootstrap','--stage',$stage)
    if ($Mode -eq 'Repro') { $stage='repro'; $command = @('verify','--repro','--all-targets') }
    $command += @('--project','lite.toml','--locked','--json','--json-version','2')
    if ($Mode -in 'Before','Guard') {
        # Deliberately invalid evidence root. If a rejection disappears, the
        # next guard stops the run before any child compilation.
        $vars.LITE_VERIFY_ROOT = (Get-Item $project).FullName
        if ($Mode -eq 'Before') {
            $tool = (Get-Item "$out/bootstrap/embed.lite").FullName
            Test-Inputs 'before' "digest mismatch $tool"
        } else {
            $stop = if ($InputProbe) { 'locked lite/native pair does not match running kit' } else { 'evidence root inside project' }
            Test-Inputs 'valid' $stop
            [IO.File]::Move("$out/$table","$out/saved-table.lite")
            Test-Inputs 'absent' $stop $table -Absent
            Test-Inputs 'foreign' 'stale generated sources.lite' $table ([IO.File]::ReadAllText("$out/$table") + ' ')
            Test-Inputs 'embed' 'bootstrap/embed.lite digest mismatch' 'bootstrap/embed.lite' ([IO.File]::ReadAllText("$out/bootstrap/embed.lite") + ' ')
            $modules = [IO.File]::ReadAllText("$out/bootstrap/modules.txt")
            Test-Inputs 'order' 'bootstrap/modules.txt mismatch' 'bootstrap/modules.txt' ($modules.Replace("ascii$([char]10)bench","bench$([char]10)ascii"))
            Test-Inputs 'standard' 'standard source mismatch std/io.lite' 'std/io.lite' ([IO.File]::ReadAllText("$out/std/io.lite") + ' ')
            Test-Inputs 'implicit' 'implicit option.lite mismatch' 'std/option.lite' ''
            Test-Inputs 'extra' 'unexpected std member count' 'std/extra.lite' ' '
            $manifest = [IO.File]::ReadAllText("$project/lite.toml")
            Test-Inputs 'target' 'expected lite = cmd.lite' 'selfhost/lite.toml' ($manifest.Replace('"cmd.lite"','"cmd.other"'))
        }
    } else {
        $vars.LITE_VERIFY_ROOT = "$out/e"
        $text = Invoke-Lite07Process -Exe $lite -Argv $command -Cwd $project -Log "$out/verify" -Vars $vars -Timeout 7200
        $r = $text | ConvertFrom-Json -AsHashtable
        $targets = if ($stage -ceq 'lexer') { 'lexer' } else { 'checker,lexer,lite,native,parser,resolver' }
        if ($r.status -cne 'passed' -or !$r.ok -or !$r.complete -or $r.stage -cne $stage -or
            $r.full_bootstrap -ne ($stage -ceq 'full') -or $r.step -cne 'complete' -or $r.independent_audit -or
            ($r.verified_targets -join ',') -cne $targets -or $null -ne $r.first_difference -or
            (Get-Item "$out/verify/stderr").Length) { throw 'Incomplete verification' }
        Confirm-File $r.report (Get-Lite07Hash "$out/verify/stdout")
        $pairs = @{}
        foreach ($pair in $r.comparisons) {
            if ($pair.required_equal -ne ($pair.layer -cne 'map') -or ($pair.required_equal -and !$pair.equal)) {
                throw "Comparison mismatch $($pair.target)/$($pair.layer)"
            }
            Confirm-File $pair.left.path $pair.left.sha256
            Confirm-File $pair.right.path $pair.right.sha256
            if ($pair.equal -ne ($pair.left.sha256 -ceq $pair.right.sha256)) { throw 'Wrong comparison result' }
            $pairs.Add("$($pair.target)/$($pair.layer)",$true)
        }
        foreach ($target in $r.verified_targets) {
            foreach ($layer in 'ir','object','exe','map','instances','optimized_ir') {
                if (!$pairs.ContainsKey("$target/$layer")) { throw "Missing $target/$layer" }
            }
        }
        if (!$pairs.ContainsKey('/archive') -or $pairs.Count -ne 1+6*$r.verified_targets.Count) { throw 'Missing archive or unexpected products' }
        if ($stage -ceq 'full') {
            if (Test-Path -LiteralPath "$out/$table") { throw 'Original table was written' }
            foreach ($round in 'a','路径 b') {
                $dir = "$($r.evidence)/$round"
                Confirm-File "$dir/project/src/semantics/builtin/sources.lite" $spec.generated
                Confirm-File "$dir/prepare/main.lite" $spec.files['bootstrap/embed.lite']
                $req = Get-Content -Raw "$dir/prepare/embed-log/request.json" | ConvertFrom-Json -AsHashtable
                if (($req.args[2..($req.args.Count-1)] -join ',') -cne ($spec.standard -join ',')) { throw "Wrong module order $round" }
                $report = ConvertFrom-StringData ([IO.File]::ReadAllText("$dir/prepare/embed-log/stdout"))
                if ($report.std -cne $spec.std -or $report['sources.lite'] -cne $spec.generated) { throw "Wrong std $round" }
            }
        }
        $result.evidence = $r.evidence
    }
    Confirm-File "$project/lite.toolchain.lock" $result.lock
    $result.status = 'passed'
} catch {
    $result.difference = $_.Exception.Message
    $result.location = $_.ScriptStackTrace
    throw
} finally {
    [IO.File]::WriteAllText("$out/result.json", (ConvertTo-Json $result -Depth 12) + [char]10)
}
Get-FileHash "$out/result.json"
