#requires -Version 7.0
# External acceptance only. Each branch has its own immutable source and outputs.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Chain,
    [Parameter(Mandatory)][string]$ParentHash,
    [Parameter(Mandatory)][ValidateSet('First','Second','Restore','Unpack','Next')][string]$Case,
    [string]$Kit, [string]$KitHash
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Resolve-Path "$PSScriptRoot/../../..").Path
. "$PSScriptRoot/process.ps1"
$chain = (Get-Item -LiteralPath $Chain).FullName
$candidate = "$chain/C2/record.json"
if ((Get-Lite07Hash $candidate) -cne $ParentHash) { throw 'Wrong C2' }
$c2 = Get-Content -Raw -LiteralPath $candidate | ConvertFrom-Json -AsHashtable
if (!$c2.audit -or $c2.status -cne 'complete' -or $c2.stage -cne 'C2') { throw 'Not an audited C2 candidate' }
$base = "$chain/input.json"
if ((Get-Lite07Hash $base) -cne $c2.source) { throw 'Wrong S' }
$cfg = @{
    Parent=$candidate; ParentHash=$ParentHash; Manifest=$base; ManifestHash=$c2.source
    Stage=$Case; Source="$chain/S"; Destination="$chain/$Case"; Audit=$true
}
$sub = (New-Item -ItemType Directory "$chain/review-$Case").FullName
$target = 'selfhost/src/backend/mir_emit_ops.lite'
if ($Case -in 'Unpack','Next') {
    if (!(Test-Path -LiteralPath $Kit -PathType Container) -or
        (Get-Lite07Hash "$Kit/SHA256SUMS") -cne $KitHash) { throw 'Unauthenticated unpack' }
    $listed = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($row in [IO.File]::ReadAllLines("$Kit/SHA256SUMS")) {
        if ($row -cnotmatch '^([a-f0-9]{64})  ([^:]+)$') { throw 'Unexpected kit checksum record' }
        $relative = $Matches[2]
        if (!$listed.Add($relative) -or $relative.StartsWith('/') -or $relative.Contains('\') -or
            $relative.Split('/') -contains '..' -or (Get-Lite07Hash "$Kit/$relative") -cne $Matches[1]) {
            throw "Unexpected kit member $relative"
        }
    }
    $installed = (Get-Item -LiteralPath $Kit).FullName
    foreach ($f in Get-ChildItem -LiteralPath $installed -Recurse -Force) {
        $relative = [IO.Path]::GetRelativePath($installed, $f.FullName).Replace('\','/')
        if (($f.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            (!$f.PSIsContainer -and $relative -cne 'SHA256SUMS' -and !$listed.Contains($relative))) {
            throw "Unlisted or redirected kit member $relative"
        }
    }
    $cfg.Installed = $installed
    $cfg.Source = $installed
    $cfg.Manifest = "$installed/bootstrap/source.json"
    if ((Get-Lite07Hash $cfg.Manifest) -cne $c2.source) { throw 'Wrong kit source manifest' }
}
if ($Case -in 'First','Second','Next','Restore') {
    $source = (New-Item -ItemType Directory "$sub/S").FullName
    $original = Get-Content -Raw -LiteralPath $cfg.Manifest | ConvertFrom-Json -AsHashtable
    foreach ($key in $original.files.Keys) {
        if ((Get-Lite07Hash "$($cfg.Source)/$key") -cne $original.files[$key]) { throw "Changed source $key" }
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent "$source/$key"))
        [IO.File]::Copy("$($cfg.Source)/$key", "$source/$key")
    }
    if ($Case -eq 'Restore') {
        foreach ($branch in 'First','Second') {
            $mutant = Get-Content -Raw -LiteralPath "$chain/review-$branch/intent.json" | ConvertFrom-Json
            if ($mutant.before -cne $original.files[$target] -or
                $mutant.after -cne (Get-Lite07Hash "$chain/review-$branch/S/$target")) { throw 'No matching mutation' }
            $changed = [IO.File]::ReadAllText("$chain/review-$branch/S/$target")
            $restored = $changed.Replace($mutant.to, $mutant.from)
            if ($restored -cne [IO.File]::ReadAllText("$source/$target")) { throw "Non-local change in $branch" }
            [IO.File]::WriteAllText("$source/$target", $restored)
        }
    } else {
        $cfg.Stage = 'Variant'
        $from = 'if (op == "<") { return "slt"; }'
        $to = 'if (op == "<") { return "sle"; }'
        if ($Case -eq 'Second') {
            $from = 'if (op == ">") { return "sgt"; }'
            $to = 'if (op == ">") { return "sge"; }'
        }
        if ($Case -eq 'Next') {
            $cfg.Stage = 'Next'
            $target = 'selfhost/src/cmd/lite/main.lite'
            $from = 'let cmd = args[0];'
            $to = $from + [char]10 + '    if (cmd == "--compatibility-probe" && args.Count == 1) { return Print("next probe", 0); }'
        }
        $inputText = [IO.File]::ReadAllText("$source/$target")
        if ($inputText.IndexOf($from) -lt 0 -or $inputText.IndexOf($from) -ne $inputText.LastIndexOf($from)) {
            throw "Mutation site ambiguous or missing in $target"
        }
        [IO.File]::WriteAllText("$source/$target", $inputText.Replace($from,$to))
        Write-Lite07Json "$sub/intent.json" ([ordered]@{
            baseline = $c2.source; file = $target; from = $from; to = $to
            before = $original.files[$target]; after = Get-Lite07Hash "$source/$target"
        })
        $cfg.BaselineHash = $c2.source
    }
    $cfg.Source = $source
    $cfg.Manifest = "$sub/manifest.json"
    $cfg.ManifestHash = & "$repo/bootstrap/inputs.ps1" -Source $source -Destination $cfg.Manifest
    if (($Case -eq 'Restore') -ne ($cfg.ManifestHash -ceq $c2.source)) { throw 'Source delta mismatch' }
}
$result = & "$repo/bootstrap/rebuild.ps1" @cfg
$actual = Get-Content -Raw -LiteralPath $result.record | ConvertFrom-Json -AsHashtable
if ($Case -in 'Unpack','Restore') {
    foreach ($name in $c2.targets.Keys) {
        foreach ($kind in 'ir','object','exe','instances') {
            if ($actual.targets[$name][$kind].sha256 -cne $c2.targets[$name][$kind].sha256) {
                throw "Unexpected $Case result $name/$kind"
            }
        }
    }
}
if ($Case -eq 'Next') {
    $test = Invoke-Lite07Process "$($result.install)/lite.exe" @('--compatibility-probe') $sub "$sub/next-test"
    if ($test -cne ('next probe' + [char]10)) { throw 'Next generation probe failed' }
    $null = Invoke-Lite07Process "$installed/lite.exe" @('--compatibility-probe') $sub "$sub/previous-test" @{} 2
}
Write-Lite07Json "$sub/result.json" $result
$result
