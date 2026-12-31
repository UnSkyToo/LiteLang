#requires -Version 7.0
# Independent arithmetic audit only. Never writes or regenerates expectations.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Get-ReferenceWords([uint64]$Seed, [uint64]$Sequence, [int]$Count) {
    # Raw PCG XSH-RR setseq initialization, including both discarded steps.
    $mod = [bigint]1 -shl 64
    $increment = [bigint]$Sequence * 2 + 1
    $state = [bigint]0
    for ($i = -2; $i -lt $Count; $i++) {
        if ($i -eq -1) { $state = ($state + $Seed) % $mod }
        $prior = $state
        $state = ($prior * 6364136223846793005L + $increment) % $mod
        if ($i -ge 0) {
            $bits = ((($prior -shr 18) -bxor $prior) -shr 27) % 4294967296L
            $r = [int]($prior -shr 59)
            [uint32]((($bits -shr $r) + ($bits -shl (32 - $r))) % 4294967296L)
        }
    }
}

function Get-ReferenceTuple([int]$Case) {
    $ms = [IO.MemoryStream]::new()
    $w = [IO.BinaryWriter]::new($ms)
    $purpose = $Case
    $seed = [uint64]42
    $sample = [uint64]0
    $fields = @('demo','sort.Less','行','v1')
    if ($Case -gt 5) { $purpose = 1 }
    switch ($Case) {
        6 { $sample = 1 }
        7 { $fields = @('ab','c','','v1') }
        8 { $fields = @('a','bc','','v1') }
        9 {
            $fields = @('demo',"sort`0Less",'行','v2')
            $seed = $sample = [uint64]::MaxValue
        }
    }
    $w.Write([Text.Encoding]::ASCII.GetBytes('lite.random/1'))
    $w.Write([byte]1)
    $w.Write([uint64]$seed)
    $w.Write([byte]2)
    $w.Write([byte]$purpose)
    $tag = 3
    foreach ($field in $fields) {
        $raw = [Text.Encoding]::UTF8.GetBytes($field)
        $w.Write([byte]$tag)
        $w.Write([uint32]$raw.Length)
        $w.Write($raw)
        $tag++
    }
    $w.Write([byte]7)
    $w.Write([uint64]$sample)
    $w.Dispose()
    $raw = $ms.ToArray()
    $digest = [Security.Cryptography.SHA256]::HashData($raw)
    $state = [BitConverter]::ToUInt64($digest,0)
    $seq = [BitConverter]::ToUInt64($digest,8) -band [uint64][long]::MaxValue
    $words = Get-ReferenceWords $state $seq 2
    "$Case $([Convert]::ToHexString($digest).ToLowerInvariant()) $state $seq $($words[0]) $($words[1])"
}

$words = Get-ReferenceWords 42 54 10
$hex = ($words[0..5] | ForEach-Object { $_.ToString('x8') }) -join ' '
if ($hex -cne 'a15c02b7 7b47f409 ba1d3330 83d2f293 bfa4784b cbed606e') { throw $hex }
if ((Get-ReferenceWords 0 0 1) -ne 3837872008L) { throw 'Wrong stream zero' }
if ((Get-ReferenceWords ([uint64]::MaxValue) ([long]::MaxValue) 1) -ne 645251143) { throw 'Wrong maximum stream' }
if ($words[0] -lt 2147483649L -or $words[1] -ge 2147483649L -or
    ([long]$words[1] - 2147483648L) -ne -79170551 -or
    ([long]$words[3] - 2147483648L) -ne 64156307) { throw 'Wrong rejection witness' }
$items = 0..5
for ($i = 5; $i -gt 0; $i--) {
    $j = $words[5-$i] % ($i+1)
    $items[$i], $items[$j] = $items[$j], $items[$i]
}
if (($items -join ',') -ne '5,4,1,0,2,3') { throw 'Wrong permutation' }

# Exhaust every one-byte source for every admissible small span.
for ($n = 1; $n -le 256; $n++) {
    $exact = [int[]]::new($n)
    $biased = [int[]]::new($n)
    $limit = 256 - (256 % $n)
    foreach ($x in 0..255) {
        $biased[$x % $n]++
        if ($x -lt $limit) { $exact[$x % $n]++ }
    }
    foreach ($bucket in $exact) {
        if ($bucket * $n -ne $limit) { throw "Biased bucket at $n" }
    }
    if ($n -eq 10) {
        if (($biased -join ',') -ne '26,26,26,26,26,26,25,25,25,25' -or $limit -ne 250) {
            throw 'Wrong modulo-bias counterexample'
        }
        "256 -> 10: kept=$limit rejected=6 histogram=$($exact -join ',')"
    }
}
$samples = @($words | ForEach-Object { $_ % 10 })
$missing = @(0..9 | Where-Object { $_ -notin $samples })
if (($missing -join ',') -ne '0,1,2,8,9') { throw "Unexpected omission $missing" }
"X01: draws=$($samples -join ',') missed=$($missing -join ',')"
$vectors = [IO.File]::ReadAllLines("$PSScriptRoot/../../../tests/v08/random/vectors.txt")
if ($vectors.Count -ne 9) { throw 'Expected nine complete cases' }
foreach ($case in 1..9) {
    $actual = Get-ReferenceTuple $case
    if ($vectors[$case-1] -cne $actual) { throw "Vector $case differs: $actual" }
}
"PCG $hex, 9 identities and 65536 small-domain trials verified"
