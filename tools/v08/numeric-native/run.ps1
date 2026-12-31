#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Native,
    [string]$Toolchain
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$compiler = (Resolve-Path -LiteralPath $Native).Path
if (!$Toolchain) { $Toolchain = Join-Path (Split-Path $compiler) 'toolchain' }
$tools = (Resolve-Path -LiteralPath $Toolchain).Path
$run = (New-Item -ItemType Directory "$root/target/v08/NB/matrix/$([guid]::NewGuid().ToString('N'))").FullName
Write-Host $run
Copy-Item "$root/tests/v08/numeric-native/*" $run
Copy-Item $PSCommandPath "$run/run.ps1"
. "$root/tools/toolchain/common.ps1"
$bin = Enter-LiteMsvc
$oldTools = $env:LITE_TOOLCHAIN
$env:LITE_TOOLCHAIN = $tools
$toolFiles = @($compiler, "$tools/lib/runtime.txt", "$tools/bin/opt.exe", "$tools/bin/llc.exe",
               "$tools/bin/lld-link.exe", "$bin/cl.exe", "$tools/lib/lite_rt.lib", "$tools/lib/lite_rt_test.lib",
               "$root/runtime/lite.h", "$root/runtime/numeric.c")
$log = [Collections.Generic.List[object]]::new()

function Invoke-Probe([string]$tag, [string]$file, [string[]]$arguments, [int]$expected = 0) {
    $p = [Diagnostics.Process]::new()
    $p.StartInfo.FileName = $file
    $p.StartInfo.WorkingDirectory = (Get-Location).Path
    $p.StartInfo.UseShellExecute = $false
    $p.StartInfo.CreateNoWindow = $true
    $p.StartInfo.RedirectStandardOutput = $true
    $p.StartInfo.RedirectStandardError = $true
    foreach ($a in $arguments) { $p.StartInfo.ArgumentList.Add($a) }
    $item = [ordered]@{tag=$tag; file=$file; args=$arguments; expected=$expected; exit=$null}
    $log.Add($item)
    $out = [IO.File]::Create("$run/$tag.stdout")
    $err = [IO.File]::Create("$run/$tag.stderr")
    try {
        [void]$p.Start()
        $a = $p.StandardOutput.BaseStream.CopyToAsync($out)
        $b = $p.StandardError.BaseStream.CopyToAsync($err)
        if (!$p.WaitForExit(60000)) { $p.Kill($true); throw "$tag timed out" }
        $a.Wait()
        $b.Wait()
        $item.exit = $p.ExitCode
        if ($p.ExitCode -ne $expected) { throw "$tag expected exit $expected but got $($p.ExitCode)" }
    } finally { $out.Dispose(); $err.Dispose(); $p.Dispose() }
}

function Assert-Bytes([string]$file, [string]$wanted) {
    $actual = [IO.File]::ReadAllBytes("$run/$file")
    $bytes = [Text.Encoding]::UTF8.GetBytes($wanted)
    if ([Convert]::ToBase64String($actual) -cne [Convert]::ToBase64String($bytes)) {
        [IO.File]::WriteAllBytes("$run/$file.expected",$bytes)
        throw "$file byte mismatch"
    }
}

function Invoke-CrossCheck([string]$tag, [string]$ir, [string]$source, $phases) {
    $verify = $phases | Where-Object stage -eq 'opt'
    $generate = $phases | Where-Object stage -eq 'llc'
    Invoke-Probe "$tag-opt" "$tools/bin/opt.exe" @('-S',$verify.argv[1],$ir,'-o',"$tag.ll")
    Invoke-Probe "$tag-llc" "$tools/bin/llc.exe" @('-filetype=obj','-mtriple=x86_64-pc-windows-msvc',
        '-mcpu=x86-64',$generate.argv[3],"$tag.ll",'-o',"$tag.obj")
    Invoke-Probe "$tag-msvc" "$bin/cl.exe" @('/nologo','/std:c11','/O2','/fp:strict','/MT','/W4','/WX',
        "/I$root/runtime","/Fe$tag.exe","/Fo$tag-c.obj",$source,"$tag.obj","$tools/lib/lite_rt_test.lib")
    Invoke-Probe "$tag-run" "$run/$tag.exe" @()
}

function Get-ModelOutput {
    # Truncating division, arithmetic shift and reduction modulo 2^width
    # are deliberately separate operations in this oracle.
    $vectors = @(
        '64 s -9223372036854775808 -3 63', '64 s 9223372036854775807 123456789 37',
        '64 s -5357103087960145421 4294967297 9', '64 u 18446744073709551615 4294967297 63',
        '64 u 123456789123456789 9223372036854775809 29', '32 u 4294967295 2147483649 31',
        '32 u 2147483649 65537 5', '32 s -2147483648 -70003 3', '32 s 2147483647 3 31',
        '8 u 255 7 0', '8 u 128 129 7'
    )
    $text = [Text.StringBuilder]::new()
    foreach ($vector in $vectors) {
        $w,$s,$left,$right,$n = $vector.Split(' ')
        $x = [bigint]::Parse($left)
        $y = [bigint]::Parse($right)
        $modulus = [bigint]::Pow(2,[int]$w)
        $min = if ($s -eq 's') { -[bigint]::Divide($modulus,2) } else { [bigint]0 }
        $max = $min + $modulus - 1
        $reduce = { param([bigint]$v) (($v - $min) % $modulus + $modulus) % $modulus + $min }
        $a = & $reduce ($x+$y)
        $b = & $reduce ($x-$y)
        $c = & $reduce ($x*$y)
        $sat = [bigint]::Min([bigint]::Max($x+$y,$min),$max)
        [void]$text.Append("$a $b $c $sat`n")
        $div = [bigint]::Divide($x,$y)
        $rem = [bigint]::Remainder($x,$y)
        $shr = [bigint]::op_RightShift($x,[int]$n)
        $shl = & $reduce ([bigint]::op_LeftShift($x,[int]$n))
        $inv = & $reduce (-$x-1)
        $or = [bigint]::op_BitwiseOr($x,$y)
        $xor = [bigint]::op_ExclusiveOr($x,$y)
        $and = [bigint]::op_BitwiseAnd($x,$y)
        [void]$text.Append("$div $rem $shr $shl $inv $or $xor $and`n")
    }
    $text.ToString()
}

function Test-Rejected {
    $cases = [ordered]@{
        '1u32 << 32' = 'E0007 shift_out_of_range'
        '1i64 >> -1' = 'E0007 shift_out_of_range'
        '-9223372036854775808i64 % -1i64' = 'E0007 integer_overflow'
        '-9223372036854775808i64 / -1i64' = 'E0007 integer_overflow'
        '0u32 - 1u32' = 'E0007 integer_overflow'
        '5 * 1000000000' = 'E0007 integer_overflow'
        '0u64 / 0u64' = 'E0007 division_by_zero'
        '1u32 + 1i32' = 'E0104 invalid_operands'
        '-1u64' = 'E0104 unsigned_negation'
    }
    $index = 0
    foreach ($expr in $cases.Keys) {
        ++$index
        $tag = "reject$index"
        $source = "int Main() { let value = $expr; return 0; }"
        [IO.File]::WriteAllText("$run/$tag.lite",$source)
        Invoke-Probe $tag $compiler @('build',"$tag.lite",'--emit','mir','--no-cache','--jobs','1','--json') 1
        $r = Get-Content "$tag.stdout" -Raw | ConvertFrom-Json
        $d = $r.diagnostics[0]
        if ($r.ok -or $r.status -ne 'source_error' -or $r.publication -ne 'not_published' -or
            $r.phases.Count -ne 0 -or "$($d.code) $($d.message)" -cne $cases[$expr] -or
            $d.primary.file -ne "$tag.lite" -or $d.primary.start -lt $source.IndexOf($expr) -or
            $d.primary.end -gt ($source.IndexOf($expr)+$expr.Length)) { throw "$tag invalid rejection" }
    }
}

function Test-Traps([string]$tag, [string]$exe) {
    $lines = Get-Content traps.lite
    $keys = 'divmin','remmin','negmin','divzero','remzero','signedzero','add','sub','mul','negative',
            'width','word','byte','narrow','div32','rem32','first'
    foreach ($key in $keys) {
        $i = 0
        while ($i -lt $lines.Count -and !$lines[$i].Contains('key == "' + $key + '"')) { ++$i }
        if ($i -ge $lines.Count) { throw "missing $key" }
        # Prefix includes the grouping '(' in the source span. In the
        # two-fault case the addition starts at the inner group.
        $column = $lines[$i].IndexOf('print((') + 7
        if ($key -eq 'first') { ++$column }
        $reason = if ($key.EndsWith('zero')) { 'division by zero' } else { 'integer overflow' }
        Invoke-Probe "$tag-$key" $exe @($key) 1
        Assert-Bytes "$tag-$key.stdout" "before`n"
        Assert-Bytes "$tag-$key.stderr" "lite: traps.lite:$($i+1):$($column): $reason`r`n"
    }
}

Push-Location $run
try {
    Get-FileHash -LiteralPath ($toolFiles + @(Get-ChildItem -File | ForEach-Object FullName)) |
        Select-Object Path,Hash | ConvertTo-Json | Set-Content inputs.json
    if ("sha256.numeric.c=$(Get-LiteDigest "$root/runtime/numeric.c")" -notin (Get-Content "$tools/lib/runtime.txt")) {
        throw 'Mismatch between numeric.c and runtime inventory'
    }
    Invoke-Probe 'version' $compiler @('--version')
    Invoke-Probe 'verify' $compiler @('verify','--mir','--json')
    if (!(Get-Content -Raw verify.stdout | ConvertFrom-Json).ok) { throw 'MIR verification failed' }
    Test-Rejected
    $model = Get-ModelOutput
    [IO.File]::WriteAllText("$run/model.expected",$model)
    Invoke-Probe 'mir' $compiler @('build','matrix.lite','--emit','mir','--no-gc','--no-cache','--jobs','1','--json')
    $document = (Get-Content -Raw mir.stdout | ConvertFrom-Json).artifacts.mir
    $graph = Get-Content -Raw $document | ConvertFrom-Json -Depth 100
    $limits = @{u64='18446744073709551615'; i64='-9223372036854775808'; u32='4294967295'}
    foreach ($op in $graph.bodies.code) {
        if ($op.op -ne 'Decimal') { continue }
        if ($op.value -isnot [string] -or $op.source.end -le $op.source.start) { throw 'invalid decimal MIR' }
        $name = $op.out.type.name
        if ($op.value -ceq $limits[$name]) { $limits.Remove($name) }
    }
    if ($limits.Count -ne 0 -or 'NumericError' -cnotin $graph.layouts.type.name) { throw 'missing MIR type or value' }
    $names = @('matrix','pcg','methods','abi','traps','model','local-const')
    foreach ($mode in 'dev','release','size') {
        $profile = if ($mode -eq 'dev') { 'dev' } else { 'release' }
        $opt = @{dev='fast-build'; release='speed'; size='size'}[$mode]
        $mir = if ($mode -eq 'dev') { 'off' } else { 'on' }
        foreach ($name in $names) {
            $tag = "$mode-$name"
            $flags = @('build',"$name.lite",'--no-gc','--no-cache','--jobs','1','--linker','lld',
                '--profile',$profile,'--optimize',$opt,'--mir-opt',$mir,'--json')
            if ($name -ne 'traps') { $flags += '--test-runtime' }
            Invoke-Probe "$tag-build" $compiler $flags
            $r = Get-Content "$tag-build.stdout" -Raw | ConvertFrom-Json
            if (!$r.ok -or $r.config.gc -or $r.config.optimize -ne $opt -or $r.config.mir_opt -ne $mir) {
                throw "$tag configuration mismatch"
            }
            $exe = $r.artifacts.exe
            if ($name -eq 'matrix') {
                $instances = (Get-Content -Raw $r.artifacts.instances | ConvertFrom-Json).instances
                $types = @($instances | Where-Object name -eq Identity | ForEach-Object { $_.type_arguments[0] })
                if ($types.Count -ne 3 -or 'int' -cnotin $types -or 'byte' -cnotin $types -or 'Reply' -cnotin $types) {
                    throw "$tag duplicate or missing alias instance"
                }
                $ir = [IO.File]::ReadAllText($r.artifacts.ir)
                foreach ($op in 'sext i32','zext i32','zext i8','lshr i64','ashr i64','sdiv i64',
                        'srem i64','udiv i64','urem i64','icmp ugt i64','shl i8','icmp uge i32') {
                    if (!$ir.Contains($op)) { throw "$tag missing $op" }
                }
                if ($ir -cmatch '\b(nsw|nuw)\b|zext i64 \S+ to i64') { throw "$tag invalid integer IR" }
            }
            if ($name -eq 'traps') { Test-Traps $tag $exe; continue }
            Invoke-Probe $tag $exe @()
            $expected = if ($name -eq 'matrix') { [IO.File]::ReadAllText("$run/matrix.stdout") } else { '' }
            if ($name -eq 'model') { $expected = $model }
            Assert-Bytes "$tag.stdout" $expected
            $alloc = [IO.File]::ReadAllText("$run/$tag.stderr")
            if ($alloc -cnotmatch '\Alite:alloc calls=(\d+) live=0\r\n\z') { throw "$tag resource mismatch" }
            if ($name -notin 'matrix','model' -and [int]$Matches[1] -ne 0) { throw "$tag allocated" }
            if ($name -eq 'abi') {
                # Export only the selected function, keeping its body and physical signature.
                $raw = [IO.File]::ReadAllText($r.artifacts.ir)
                $sig = 'define internal void @F\.(\d+)\(ptr %out, i32 %arg0, i32 %arg1, i64 %arg2, i64 %arg3, i8 %arg4, i32 %arg5\)'
                if ($raw -cnotmatch $sig) { throw 'unexpected Win64 bridge signature' }
                $symbol = "@F.$($Matches[1])("
                $exported = $raw.Replace("define internal void $symbol","define void $symbol").Replace(
                    $symbol,'@bridge(').Replace('define i32 @main()', 'define i32 @lite_entry()')
                [IO.File]::WriteAllText("$run/$mode-export.ll",$exported)
                Invoke-CrossCheck "$mode-C" "$mode-export.ll" 'oracle.c' $r.phases
                Invoke-CrossCheck "$mode-X07" 'x07.ll.in' 'x07.c' $r.phases
            }
        }
    }
    "passed commands=$($log.Count)" | Tee-Object status.txt
} catch {
    $_.ToString() | Set-Content first-difference.txt
    throw
} finally {
    $log | ConvertTo-Json -Depth 5 | Set-Content commands.json
    Pop-Location
    $env:LITE_TOOLCHAIN = $oldTools
}
