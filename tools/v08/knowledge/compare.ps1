#requires -Version 7.4
# X10 public material comparison. No participant, task bank or model involved.
param([Parameter(Mandatory)][string]$Kit,[Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$kitPath = (Resolve-Path -LiteralPath $Kit).Path
$lite = Join-Path $kitPath lite.exe
if (Test-Path -LiteralPath $Destination) { throw 'Use a fresh directory' }
$dir = (New-Item -ItemType Directory -Path $Destination).FullName
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$limit = 4096
$manual = Get-Content "$kitPath/docs/spec/README.md" -Encoding utf8
$topics = @('first-program','unicode','binary-io')
$rows = foreach ($topic in $topics) {
    # A reads the public manual row and its two linked files in full.
    $line = @($manual | Where-Object { $_.Contains("[$topic](") })
    if ($line.Count -ne 1) { throw "Manual row $topic" }
    $positive = [IO.File]::ReadAllText("$kitPath/knowledge/examples/$topic.lite")
    $negative = [IO.File]::ReadAllText("$kitPath/knowledge/examples/$topic.fail.lite")
    $plain = $line[0] + [char]10 + $positive + $negative
    [IO.File]::WriteAllText("$dir/$topic.md",$plain,$utf8)
    & $lite learn --topic $topic --max-bytes $limit --json > "$dir/$topic.json"
    if ($LASTEXITCODE) { throw "Missing topic $topic" }
    $reply = Get-Content "$dir/$topic.json" -Raw | ConvertFrom-Json
    $item = $reply.records[0]
    if (!$reply.ok -or $item.positive.source -cne $positive -or $item.negative.source -cne $negative -or
        !$item.rule.migration -or $reply.verification -cne 'unverified') { throw "Different material $topic" }
    $a = (Get-Item "$dir/$topic.md").Length
    $b = (Get-Item "$dir/$topic.json").Length
    if ($a -gt $limit -or $b -gt $limit) { throw "Over budget $topic" }
    $page = '<!doctype html><html lang="zh"><meta charset="UTF-8"><title>LiteLang X10</title>' +
        '<h1>' + [Net.WebUtility]::HtmlEncode($item.rule.title) + '</h1><p>资料实验，未验证</p><p>' +
        [Net.WebUtility]::HtmlEncode($item.rule.when + '，' + $item.rule.allow + $item.rule.deny + $item.rule.migration) +
        '</p><h2>正例</h2><pre>' + [Net.WebUtility]::HtmlEncode($positive) +
        '</pre><h2>反例</h2><pre>' + [Net.WebUtility]::HtmlEncode($negative) + '</pre></html>'
    [IO.File]::WriteAllText("$dir/$topic.html",$page,$utf8)
    [ordered]@{topic=$topic;manualBytes=$a;learnBytes=$b;deltaBytes=$b-$a;htmlBytes=$utf8.GetByteCount($page);
        migrationInManual=$plain.Contains($item.rule.migration);migrationInLearn=$true}
}
[ordered]@{manifest=(Get-FileHash "$kitPath/knowledge/manifest.json").Hash;limitPerTopic=$limit;rows=$rows;
    sessions=0;firstAnswers=$null;revisions=$null;successRate=$null} | ConvertTo-Json -Depth 5 > "$dir/comparison.json"
