$ErrorActionPreference='Stop'
# Independent setseq XSH-RR initialization and first low byte for the demo.
foreach($sample in 0,1){
    $stream=[IO.MemoryStream]::new()
    $writer=[IO.BinaryWriter]::new($stream)
    $writer.Write([Text.Encoding]::ASCII.GetBytes('lite.random/1'))
    $writer.Write([byte]1)
    $writer.Write([uint64]42)
    $writer.Write([byte]2)
    $writer.Write([byte]1)
    $tag=3
    foreach($item in 'demo','m.Echo','','byte/1'){
        $writer.Write([byte]$tag)
        $tag += 1
        $bytes=[Text.Encoding]::UTF8.GetBytes($item)
        $writer.Write($bytes.Length)
        $writer.Write($bytes)
    }
    $writer.Write([byte]7)
    $writer.Write([uint64]$sample)
    $digest=[Security.Cryptography.SHA256]::Create().ComputeHash($stream.ToArray())
    $state=[bigint][BitConverter]::ToUInt64($digest,0)
    $seq=[bigint][BitConverter]::ToUInt64($digest,8)
    $inc=2*$seq+1
    $initial=(($state+$inc)*[bigint]6364136223846793005+$inc) % ([bigint]1 -shl 64)
    $x=((($initial -shr 18) -bxor $initial) -shr 27) -band ([bigint]4294967295)
    $rotation=[int]($initial -shr 59)
    $output=($x -shr $rotation) -bor ($x -shl (32-$rotation))
    $writer.Dispose()
    '{0} {1} {2:x2}' -f $sample,([BitConverter]::ToString($digest).Replace('-','').ToLowerInvariant()),[byte]($output -band 255)
}
