# Independently encode lite.random/1 and advance PCG using unbounded integers.
$ErrorActionPreference = 'Stop'
function Get-PropertyVector([string] $Name, [uint64] $Sample) {
    $buffer = [IO.MemoryStream]::new()
    $writer = [IO.BinaryWriter]::new($buffer)
    $writer.Write([Text.Encoding]::UTF8.GetBytes('lite.random/1'))
    $writer.Write([byte]1)
    $writer.Write([uint64]42)
    $writer.Write([byte]2)
    $writer.Write([byte]1)
    $tag = 3
    foreach ($field in 'demo',$Name,'','lite.generator/1') {
        $writer.Write([byte]$tag)
        $bytes = [Text.Encoding]::UTF8.GetBytes($field)
        $writer.Write([uint32]$bytes.Length)
        $writer.Write($bytes)
        $tag += 1
    }
    $writer.Write([byte]7)
    $writer.Write($Sample)
    $hash = [Security.Cryptography.SHA256]::HashData($buffer.ToArray())
    $writer.Dispose()
    $buffer.Dispose()
    $mod = [bigint]1 -shl 64
    $inc = (([bigint][BitConverter]::ToUInt64($hash,8) -shl 1) + 1) % $mod
    $state = (([bigint][BitConverter]::ToUInt64($hash,0) + $inc) * 6364136223846793005L + $inc) % $mod
    $draws = foreach ($i in 1..4) {
        $rot = [int]($state -shr 59)
        $word = ((($state -shr 18) -bxor $state) -shr 27) -band 4294967295L
        $state = ($state * 6364136223846793005L + $inc) % $mod
        (($word -shr $rot) -bor ($word -shl (32 - $rot))) -band 4294967295L
    }
    "$Name $Sample G1.i,$($draws[0] % 65536).y,$($draws[1] % 256).b,$($draws[2] % 2).i,$($draws[3] % 65536)"
}
Get-PropertyVector 'order/Pair' 97
Get-PropertyVector 'order/Pair' 98
Get-PropertyVector 'order/Other' 97
