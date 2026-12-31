# Run from the repository root. All compiler output stays in a fresh A run.
param(
    [Parameter(Mandatory)][string]$Kit,
    [string]$NativeKit,
    [string]$Run = [Guid]::NewGuid().ToString('N')
)
$ErrorActionPreference = 'Stop'
if ($Run -notmatch '^[a-zA-Z0-9_-]+$') { throw 'invalid run id' }
$dir = "target/v08/A/verify/$Run"
if (Test-Path -LiteralPath $dir) { throw 'run already exists' }
New-Item -ItemType Directory "$dir/src/probe" | Out-Null
foreach ($mod in 'syntax','semantics','metadata') {
    Copy-Item -LiteralPath "selfhost/src/$mod" -Destination "$dir/src" -Recurse
}
Copy-Item -LiteralPath tests/v08/metadata -Destination "$dir/cases" -Recurse
Copy-Item -LiteralPath tools/v08/metadata/probe.lite -Destination "$dir/src/probe/main.lite"
Copy-Item -LiteralPath $PSCommandPath -Destination "$dir/verify.ps1"
@'
[project]
name = "metaprobe"
source = "src"
[targets]
probe = "probe"
'@ | Set-Content "$dir/lite.toml" -Encoding utf8
$inputs = Get-ChildItem $dir -File -Recurse
$inputs | Get-FileHash | Export-Csv "$dir/input.csv"
Get-FileHash "$Kit/native.exe" | Export-Csv "$dir/tools.csv"
function Invoke-MetadataBuild([string]$Compiler, [string]$Manifest, [string]$Target) {
    $a = 'build','--project',$Manifest,'--target',$Target,'--jobs','1','--no-gc','--no-cache','--profile','dev','--json','--json-version','2'
    "$Compiler $a" | Add-Content "$dir/command.txt"
    & $Compiler @a > "$dir/$Target.json" 2> "$dir/$Target.err"
    if ($LASTEXITCODE -ne 0) { throw "$Target build failed in $dir" }
    return (Get-Content "$dir/$Target.json" -Raw | ConvertFrom-Json).artifacts.exe
}
$probe = Invoke-MetadataBuild "$Kit/native.exe" "$dir/lite.toml" probe
$app = "$dir/cases/positive/lite.toml"
"$probe --project $app --target app" | Add-Content "$dir/command.txt"
& $probe --project $app --target app > "$dir/positive.out" 2> "$dir/positive.err"
"positive $LASTEXITCODE" | Add-Content "$dir/exit.txt"
if ($LASTEXITCODE -ne 0) { throw "positive probe failed in $dir" }

# The oracle specifies source tokens independently. Compute byte coordinates
# from the fixture itself so checkout line endings never change their meaning.
$rules = @(
    @{Case='unknown'; Code='E1901'; Token='DeriveOther'; Last=$true},
    @{Case='target'; Code='E1902'; Token='@Category("slow")'},
    @{Case='argument'; Code='E1903'; Token='"EnumName"'},
    @{Case='wrong_rule'; Code='E1903'; Token='Codec'},
    @{Case='duplicate'; Code='E1904'; Token='@Derive(EnumName)'; Last=$true; Related=$true},
    @{Case='payload'; Code='E1905'; Token='string'; Related=$true},
    @{Case='conflict'; Code='E1906'; Token='EnumName'; Last=$true; Related=$true},
    @{Case='missing'; Code='E0108'; Token='EnumName'},
    @{Case='arity'; Code='E0109'; Token='State.Cold.EnumName(1)'}
)
foreach ($rule in $rules) {
    $name = $rule.Case
    $file = "$dir/cases/negative/$name.lite"
    $src = [IO.File]::ReadAllText((Resolve-Path $file))
    $token = $rule.Token
    $offset = $src.IndexOf($token,[StringComparison]::Ordinal)
    if ($rule.Last) { $offset = $src.LastIndexOf($token,[StringComparison]::Ordinal) }
    if ($offset -lt 0) { throw "missing oracle token in $name" }
    $first = [Text.Encoding]::UTF8.GetByteCount($src.Substring(0,$offset))
    $end = $first + [Text.Encoding]::UTF8.GetByteCount($token)
    $expected = @("$($rule.Code) $first $end $token")
    if ($rule.Related) { $expected += 'related 0 17 @Derive(EnumName)' }
    $expected | Set-Content "$dir/$name.expected" -Encoding utf8
    "$probe $file" | Add-Content "$dir/command.txt"
    & $probe $file > "$dir/$name.out" 2> "$dir/$name.err"
    "$name $LASTEXITCODE" | Add-Content "$dir/exit.txt"
    if ($LASTEXITCODE -ne 1 -or ((Get-Content "$dir/$name.out" -Encoding utf8) -join "`n") -cne ($expected -join "`n")) {
        throw "unexpected diagnostics in $dir/$name.out"
    }
}
Write-Output "metadata probe passed in $dir"
if ($NativeKit) {
    Get-FileHash "$NativeKit/native.exe" | Export-Csv "$dir/tools.csv" -Append
    $program = Invoke-MetadataBuild "$NativeKit/native.exe" $app app
    $program | Add-Content "$dir/command.txt"
    & $program > "$dir/native.out" 2> "$dir/native.err"
    "native $LASTEXITCODE" | Add-Content "$dir/exit.txt"
    if ($LASTEXITCODE -ne 0) { throw "derived code failed in $dir" }
    Write-Output "native EnumName passed in $dir"
}
