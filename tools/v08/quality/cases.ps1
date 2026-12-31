# Fixture preparation only. The implementation under test never calls this script.
function Set-QualitySource([string]$File, [string]$Text) {
    [void][IO.Directory]::CreateDirectory((Split-Path $File))
    [IO.File]::WriteAllText($File,$Text,[Text.UTF8Encoding]::new($false))
}

function New-QualityInputs([string]$Project, [string]$Output, [string]$Arch) {
    $source = [IO.File]::ReadAllText("$Project/src/syntax/scanner/scan.lite")
    $imports = 'import std.io as stream;' + [char]10
    $edit = 'int SkipTrivia(string source, int start) {'
    $trace = ' match (stream.WriteLine("debug")) { Ok => {} Err(_) => {} }'
    $mutations = [ordered]@{
        base = $source
        import = $imports + $source
        output = $imports + $source.Replace($edit, $edit + $trace)
        bom = $source.Replace('pos = 3;', 'pos = 0;')
        variant = $source.Replace('Found(Token), End(Span)', 'Found(Token), End(Span), NeedMore(Span)')
    }
    if (($mutations.Values | Sort-Object -Unique).Count -ne 5) { throw 'Scanner source changed. Review mutation sites.' }
    foreach ($name in $mutations.Keys) {
        # All four candidates fork the same copy, even during parallel development.
        if ($name -ne 'base') { $Project = "$Output/base" }
        $dest = (New-Item -ItemType Directory "$Output/$name").FullName
        Copy-Item "$Project/lite.toml" $dest
        Copy-Item "$Project/src" $dest -Recurse
        Copy-Item $Arch $dest
        if (Test-Path "$Project/lite.quality.toml") { Copy-Item "$Project/lite.quality.toml" $dest }
        Set-QualitySource "$dest/src/syntax/scanner/scan.lite" $mutations[$name]
    }
}

function New-QualityFixture([string]$Directory, [hashtable]$Files, [string]$Policy='version = 1') {
    Set-QualitySource "$Directory/lite.toml" @"
[project]
name = "review"
source = "src"
[targets]
app = "app"
"@
    Set-QualitySource "$Directory/lite.arch.toml" $Policy
    foreach ($file in $Files.Keys) { Set-QualitySource "$Directory/src/$file.lite" $Files[$file] }
}

function New-QualityPairs([string]$Output) {
    $client = 'import wrapper; int Main() { return wrapper.Value(); }'
    $leaf = 'pub int Value() { return 1; }'
    foreach ($module in 'one','two') {
        New-QualityFixture "$Output/$module" @{
            'app/main' = $client
            'wrapper/lib' = "import $module as inner; pub int Value() { return inner.Value(); }"
            "$module/lib" = $leaf
        }
    }
    $app = 'import syntax.scanner; int Main() { return scanner.Value(); }'
    New-QualityFixture "$Output/ok" @{ 'app/main'=$app; 'syntax/scanner/lib'=$leaf }
    New-QualityFixture "$Output/bridge" @{
        'app/main'=$app
        'syntax/scanner/lib'='import relay as indirection; pub int Value() { return indirection.Value(); }'
        'relay/lib'='import std.fs as disk; import syntax.scanner; pub int Value() { return 1; }'
    } "version = 1`nforbid_new_cycles = false"
    $fields = @"
version = 1
[[exception]]
id = "scanner.imports"
target = "app"
subject = "syntax.scanner"
reason = "std.io"
owner = "scanner"
justification = "legacy adapter"
review = "while_present"
"@
    foreach ($sample in 'old','stale','replacement','expired','broader') {
        $lib = "import std.io; $leaf"
        $policy = $fields
        if ($sample -eq 'stale') { $lib = $leaf }
        if ($sample -eq 'replacement') { $lib = "import std.fs; $leaf" }
        if ($sample -eq 'expired') { $policy = $policy.Replace('while_present','expired') }
        if ($sample -eq 'broader') { $policy = $policy.Replace('"std.io"','"*"'); $lib = "import std.fs; $leaf" }
        New-QualityFixture "$Output/$sample" @{ 'app/main'=$app; 'syntax/scanner/lib'=$lib } $policy
    }
    $api = 'pub enum Mode { On, Off } pub type Point { pub int X; pub constructor; } pub int Default() { return 1; }'
    $call = 'import api; int Main() { return api.Default(); }'
    foreach ($sample in 'api','reordered','private','default') {
        $source = $api
        if ($sample -eq 'reordered') { $source = $source.Replace('On, Off','Off, On') }
        if ($sample -eq 'private') { $source = $source.Replace('pub constructor;', '') }
        if ($sample -eq 'default') { $source = $source.Replace('return 1;', 'return 2;') }
        New-QualityFixture "$Output/$sample" @{ 'app/main'=$call; 'api/lib'=$source }
    }
}
