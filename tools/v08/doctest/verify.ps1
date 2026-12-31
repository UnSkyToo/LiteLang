# Independent Windows x64 acceptance checks. Keep the first failure on disk.
param(
    [Parameter(Mandatory)][string]$Lite,
    [Parameter(Mandatory)][string]$Destination,
    [switch]$BeforeDocEmbed
)
$ErrorActionPreference = 'Stop'
$Lite = (Resolve-Path -LiteralPath $Lite).Path
$kit = Split-Path -Parent $Lite
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$run = (New-Item -ItemType Directory -Path $Destination).FullName
$utf8 = [Text.UTF8Encoding]::new($false, $true)
function Assert-DocumentResult($OK, [string]$Message) {
    if (!$OK) {
        [IO.File]::WriteAllText("$run/first-difference.txt", $Message, $utf8)
        throw $Message
    }
}
function Invoke-DocumentCase([string]$Label, [int]$Expected, [string[]]$Arguments) {
    $spec = [Diagnostics.ProcessStartInfo]::new($Lite)
    $spec.UseShellExecute = $false
    $spec.WorkingDirectory = $run
    $spec.Environment['TEMP'] = $run
    $spec.Environment['TMP'] = $run
    $spec.RedirectStandardOutput = $true
    $spec.RedirectStandardError = $true
    foreach ($arg in $Arguments) { $spec.ArgumentList.Add($arg) }
    $spec.ArgumentList.Add('--json')
    [IO.File]::WriteAllText("$run/$Label.args.json", ($spec.ArgumentList | ConvertTo-Json -Compress), $utf8)
    $process = [Diagnostics.Process]::Start($spec)
    $out = [IO.File]::Create("$run/$Label.json")
    $err = [IO.File]::Create("$run/$Label.err")
    try {
        $one = $process.StandardOutput.BaseStream.CopyToAsync($out)
        $two = $process.StandardError.BaseStream.CopyToAsync($err)
        if (!$process.WaitForExit(90000)) {
            $process.Kill($true)
            throw "$Label timeout"
        }
        $one.GetAwaiter().GetResult() | Out-Null
        $two.GetAwaiter().GetResult() | Out-Null
        [IO.File]::WriteAllText("$run/$Label.exit", $process.ExitCode.ToString())
        Assert-DocumentResult ($process.ExitCode -eq $Expected -and $err.Length -eq 0) "$Label exit or stderr"
    } finally {
        $out.Dispose()
        $err.Dispose()
        $process.Dispose()
    }
    $content = [IO.File]::ReadAllText("$run/$Label.json", $utf8)
    Assert-DocumentResult ($content.EndsWith([char]10)) "$Label missing LF"
    return ($content | ConvertFrom-Json -Depth 100)
}
$fixture = [IO.File]::ReadAllText("$root/tests/v08/doctest/comments.lite", $utf8)
$crlf = [Text.RegularExpressions.Regex]::Replace($fixture, '\r?\n', ([string][char]13 + [char]10))
[IO.File]::WriteAllText("$run/comments.lite", $crlf, $utf8)
$bytes = $utf8.GetBytes($crlf)
$docs = @{}
foreach ($name in 'Read','Color','Echo','Left','Right','Plain','Gap','Invalid','Hidden','Value') {
    $expected = [int]($name -in 'Invalid','Hidden','Value')
    $docs[$name] = Invoke-DocumentCase $name $expected @('doc',$name,'--file','comments.lite')
}
Assert-DocumentResult ($docs.Color.documentation.raw -ceq '/// 颜色列表。' -and $docs.Color.declared.generated.Count -eq 2) 'annotation adjacency'
Assert-DocumentResult (!$docs.Plain.documentation -and !$docs.Gap.documentation) 'comment barrier'
Assert-DocumentResult ($docs.Echo.documentation.references[0].target -ceq 'T') 'generic'
Assert-DocumentResult (!$docs.Left.declared.constructible -and $docs.Right.declared.constructible -and
    ($docs.Left.declared.members.name -join ',') -ceq 'Count,Value') 'private member or constructor'
Assert-DocumentResult ($docs.Value.error -eq 'ambiguous public declaration' -and !$docs.Hidden.ok) 'lookup visibility'
Assert-DocumentResult (($docs.Invalid.documentation.references.error -join ',') -ceq
    'invalid_param,,duplicate_tag,private_reference,ambiguous_reference,invalid_error,unknown_reference') 'bad reference classification'
$read = $docs.Read
Assert-DocumentResult ($read.documentation.references.Count -eq 5 -and $read.unknown -contains 'requires_gc') 'literal code or NoGC'
foreach ($reference in ($read.documentation.references + $docs.Invalid.documentation.references)) {
    $site = $reference.site
    $expected = if ($reference.kind -eq 'returns') { '@returns' } else { $reference.name }
    Assert-DocumentResult ($utf8.GetString($bytes, $site.start, ($site.end - $site.start)) -ceq $expected) 'original bytes'
}
$body = $crlf.Replace('return offset;', 'return offset + 1;')
[IO.File]::WriteAllText("$run/comments.lite", $body, $utf8)
$different = Invoke-DocumentCase body 0 @('doc','Read','--file','comments.lite')
Assert-DocumentResult ($different.snapshot -ne $read.snapshot -and $different.verification -eq 'not_run' -and
    ($different.declared | ConvertTo-Json -Depth 16) -ceq ($read.declared | ConvertTo-Json -Depth 16)) 'body-only change'
$modified = $crlf.Replace('中文示例。','新正文。')
[IO.File]::WriteAllText("$run/comments.lite", $modified, $utf8)
$changed = Invoke-DocumentCase changed 0 @('doc','Read','--file','comments.lite')
Assert-DocumentResult ($changed.snapshot -ne $read.snapshot -and $changed.verification -eq 'not_run' -and
    $changed.declared.definition.start -ne $read.declared.definition.start) 'stale positions'
[IO.File]::WriteAllText("$run/comments.lite", $modified.Replace('int offset','int index').Replace('offset <','index <').Replace('return offset','return index'), $utf8)
$rename = Invoke-DocumentCase renamed 1 @('doc','Read','--file','comments.lite')
Assert-DocumentResult ($rename.documentation.references.error -contains 'invalid_param') 'stale renamed parameter'
$api = Invoke-DocumentCase binary 0 @('doc','std.binary.ReadU16LE','--examples')
Assert-DocumentResult ($api.declared.throws -ceq 'std.binary.BinaryError' -and $api.declared.result -ceq 'int' -and
    ($api.declared.params.type -join ',') -ceq 'ListView<byte>,int') 'binary signature'
if (!$BeforeDocEmbed) {
    Assert-DocumentResult (($api.documentation.references.name -join ',') -ceq
        'data,offset,,BinaryError.OutOfBounds,binary.read-u16,binary.subview,binary.unhandled') 'missing standard docs'
}
$sample = $api.examples[0]
$original = [IO.File]::ReadAllBytes("$kit/examples/docs/read-u16.lite")
Assert-DocumentResult ($utf8.GetString($original) -ceq $sample.source -and $sample.segments.Count -eq 3) 'full example'
$display = $utf8.GetBytes($sample.display)
foreach ($segment in $sample.segments) {
    if ($null -eq $segment.display) { continue }
    $s = $segment.source
    $v = $segment.display
    Assert-DocumentResult ($utf8.GetString($original,$s[0],($s[1]-$s[0])) -ceq
        $utf8.GetString($display,$v[0],($v[1]-$v[0]))) 'fold projection'
}
$cases = [ordered]@{
    'binary.read-u16' = '343636302036353239380a2d31202d310a'
    'binary.subview' = '31363936312030202d31202d310a'
    'ast.cross-tree' = '780a'
    'arithmetic.divide' = '6265666f72650a'
    'binary.checked' = ''
    'binary.unhandled' = ''
    'io.linked' = ''
    'binary.boundary' = ''
}
foreach ($id in $cases.Keys) {
    $info = Invoke-DocumentCase "source-$id" 0 @('doc','--example',$id)
    $case = Invoke-DocumentCase $id 0 @('test','--doc','--example',$id)
    Assert-DocumentResult ($info.example.entry.digest -eq $case.entry.digest) "$id digest"
    if ($id -eq 'binary.boundary') {
        Assert-DocumentResult (!$case.ok -and !$case.counted -and $case.status -eq 'skipped') 'illustration executed'
        continue
    }
    Assert-DocumentResult ($case.ok -and $case.counted -and $case.status -eq 'passed') "$id verdict"
    if ($cases[$id]) {
        Assert-DocumentResult ($case.observed.process.stdoutHex -ceq $cases[$id]) "$id stdout"
    }
    if ($id -eq 'arithmetic.divide') {
        $p = $case.observed.process
        Assert-DocumentResult ($p.exit -eq 1 -and $p.stderrHex -ceq '6c6974653a207372632f6d61696e2f6d61696e2e6c6974653a323a31323a206469766973696f6e206279207a65726f0d0a') 'trap'
    }
    if ($id -eq 'binary.unhandled') {
        $e = $case.observed.diagnostics[0]
        Assert-DocumentResult ($e.code -ceq 'E0801' -and $e.phase -ceq 'type' -and $e.reason -ceq 'unhandled_error' -and
            $e.primary.start -eq 73 -and $e.primary.end -eq 103) 'compile failure'
    }
}
$untrusted = Invoke-DocumentCase untrusted 2 @('test','--doc','--example','../comments.lite')
Assert-DocumentResult ($untrusted.error -like 'unknown example *') 'arbitrary source'
# X10 is an offline rendering experiment. It cannot authorize a test run.
function ConvertTo-DocHtml($Doc) {
    $symbol = [Net.WebUtility]::HtmlEncode($Doc.declared.symbol)
    $text = [Net.WebUtility]::HtmlEncode($Doc.documentation.markdown)
    $sign = [Net.WebUtility]::HtmlEncode(($Doc.declared | ConvertTo-Json -Depth 16))
    $html = "<!doctype html><html lang=zh><meta charset=utf-8><title>$symbol</title><h1>$symbol</h1><pre>$text</pre><pre>$sign</pre>"
    foreach ($example in $Doc.examples) {
        $id = [Net.WebUtility]::HtmlEncode($example.entry.id)
        $source = [Net.WebUtility]::HtmlEncode($example.source)
        $html += "<h2>$id</h2><pre>$source</pre>"
    }
    return $html + '</html>'
}
$html = ConvertTo-DocHtml $api
[IO.File]::WriteAllText("$run/X10.html", $html, $utf8)
Assert-DocumentResult ($html.Contains('ListView&lt;byte&gt;') -and !$html.Contains('ListView<byte>')) 'HTML escaped generics'
[ordered]@{
    format = 'experimental'
    htmlBytes = $utf8.GetByteCount($html)
    jsonBytes = (Get-Item "$run/binary.json").Length
    original = $read.snapshot
    bodyOnly = $different.snapshot
    commentsOnly = $changed.snapshot
    sessionComparison = 'not_run'
} | ConvertTo-Json | Set-Content "$run/X10.json" -Encoding utf8
[ordered]@{
    frontend = (Get-FileHash -LiteralPath $Lite).Hash
    compiler = (Get-FileHash -LiteralPath "$kit/lite.exe").Hash
    manifest = (Get-FileHash -LiteralPath "$kit/docs/examples/manifest.json").Hash
    embeddedDocsChecked = !$BeforeDocEmbed
    examples = $cases.Keys
} | ConvertTo-Json | Set-Content -LiteralPath "$run/receipt.json" -Encoding utf8
Get-Content -LiteralPath "$run/receipt.json"
