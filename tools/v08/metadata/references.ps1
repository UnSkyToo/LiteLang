# Use the same checks for both supported query envelopes.
param(
    [Parameter(Mandatory)][string]$Lite,
    [string]$Run = [Guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
if ($Run -notmatch '^[a-zA-Z0-9_-]+$') { throw 'invalid run id' }
$dir = "target/v08/A/references/$Run"
if (Test-Path -LiteralPath $dir) { throw 'run already exists' }
New-Item -ItemType Directory $dir | Out-Null
Copy-Item tests/v08/metadata/positive -Destination "$dir/app" -Recurse
Copy-Item -LiteralPath $PSCommandPath -Destination "$dir/references.ps1"
Get-ChildItem "$dir/app" -File -Recurse | Get-FileHash | Export-Csv "$dir/input.csv"
Get-FileHash $Lite | Export-Csv "$dir/tool.csv"
$source = Get-Content "$dir/app/src/app/main.lite" -Raw -Encoding utf8
function Get-MetadataByteOffset([string]$Text, [string]$Word) {
    $offset = $Text.IndexOf($Word, [StringComparison]::Ordinal)
    if ($offset -lt 0) { throw "missing fixture token $Word" }
    return [Text.Encoding]::UTF8.GetByteCount($Text.Substring(0,$offset))
}
foreach ($module in 'left','right') {
    $prefixes = if ($module -eq 'left') { 'c.Next().','left.PartEnd.Quote.' } else {
        'right.PartEnd.Different.','right.PartEnd.Again.'
    }
    $positions = foreach ($prefix in $prefixes) {
        (Get-MetadataByteOffset $source ($prefix + 'EnumName')) + $prefix.Length
    }
    $path = "src/$module/names.lite"
    $request = Get-MetadataByteOffset (Get-Content "$dir/app/$path" -Raw -Encoding utf8) '@Derive(EnumName)'
    foreach ($version in 1,2) {
        foreach ($op in 'definition','references') {
            $a = $op,'--project',"$dir/app/lite.toml",'--target','app','--file','src/app/main.lite','--offset',"$($positions[1])",'--json'
            if ($version -eq 2) { $a += '--json-version','2' }
            $log = "$dir/$module-v$version-$op"
            "$Lite $a" | Add-Content "$dir/command.txt"
            & $Lite @a > "$log.json" 2> "$log.err"
            if ($LASTEXITCODE -ne 0) { throw "failed $log" }
            $answer = Get-Content "$log.json" -Raw -Encoding utf8 | ConvertFrom-Json
            $result = if ($version -eq 2) { $answer.result } else { $answer }
            $origin = $result.generated_from
            if ($answer.version -ne $version -or !$answer.coverage.complete -or $answer.page.truncated -or
                $result.symbol.name -cne "$module.PartEnd.EnumName" -or $origin.file -cne $path -or
                $origin.start -ne $request -or $origin.end -ne ($request + 17)) { throw "wrong origin in $log" }
            if ($op -eq 'references') {
                $refs = $result.references
                if ($refs.Count -ne 2) { throw "wrong reference count in $log" }
                foreach ($index in 0,1) {
                    $ref = $refs[$index]
                    if ($ref.file -cne 'src/app/main.lite' -or $ref.start -ne $positions[$index] -or
                        $ref.end -ne ($positions[$index] + 8)) { throw "wrong reference in $log" }
                }
            }
        }
    }
}
Write-Output "metadata references passed in $dir"
